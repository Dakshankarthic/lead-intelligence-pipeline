use std::error::Error as StdError;
use std::io::ErrorKind;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::Client;
use reqwest::redirect::Policy;
use serde::Serialize;
use serde_json::{Value, json};
use thiserror::Error;
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;
use tokio::task::JoinHandle;
use tokio::time::sleep;
use tracing::{error, warn};

use crate::config::WebhookFormat;

pub const MAX_INDIVIDUAL_FAILURE_ALERTS: u64 = 5;
pub const MIN_JOBS_FOR_FAILURE_RATE: u64 = 20;
pub const DEFAULT_ALERT_QUEUE_CAPACITY: usize = 64;
pub const DEFAULT_WEBHOOK_TIMEOUT: Duration = Duration::from_secs(5);
pub const DEFAULT_WEBHOOK_RETRY_DELAY: Duration = Duration::from_millis(100);
pub const DEFAULT_ALERT_FLUSH_TIMEOUT: Duration = Duration::from_secs(5);
pub const MAX_WEBHOOK_ATTEMPTS: u32 = 3;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum AlertEvent {
    JobFailed {
        job_id: String,
        error_code: String,
        failed_count: u64,
    },
    JobFailureSummary {
        total_failed: u64,
    },
    RecordLimitReached {
        limit: usize,
        started_jobs: usize,
    },
    HighFailureRate {
        done_count: u64,
        failed_count: u64,
        failure_rate_percent: f64,
    },
    DriftDetected {
        run_id: String,
        source: String,
        alert_count: usize,
    },
    WorkerStopped {
        error_code: String,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RunStats {
    pub done_count: u64,
    pub failed_count: u64,
    pub individual_failures_sent: u64,
    pub summary_sent_for_total: u64,
    pub high_failure_rate_alerted: bool,
    pub record_limit_alerted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AlertError {
    #[error("failed to build alert webhook client")]
    ClientBuild,

    #[error("invalid ALERT_WEBHOOK_URL")]
    InvalidUrl,
}

#[derive(Clone, Debug)]
pub struct AlertService {
    stats: Arc<Mutex<RunStats>>,
    sender: Option<mpsc::Sender<AlertEvent>>,
}

pub struct AlertWorker {
    handle: JoinHandle<()>,
}

impl AlertWorker {
    pub async fn finish(self) {
        let _ = self.handle.await;
    }

    /// Waits up to `limit` for queued alerts to drain. Returns `false` if aborted on timeout.
    pub async fn finish_with_timeout(mut self, limit: Duration) -> bool {
        match tokio::time::timeout(limit, &mut self.handle).await {
            Ok(_) => true,
            Err(_) => {
                self.handle.abort();
                let _ = self.handle.await;
                warn!(
                    timeout_ms = u64::try_from(limit.as_millis()).unwrap_or(u64::MAX),
                    "timed out flushing alerts during shutdown; exiting"
                );
                false
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct WebhookConfig {
    pub url: String,
    pub format: WebhookFormat,
    pub queue_capacity: usize,
    pub timeout: Duration,
    pub retry_delay: Duration,
}

impl WebhookConfig {
    pub fn new(url: String, format: WebhookFormat) -> Self {
        Self {
            url,
            format,
            queue_capacity: DEFAULT_ALERT_QUEUE_CAPACITY,
            timeout: DEFAULT_WEBHOOK_TIMEOUT,
            retry_delay: DEFAULT_WEBHOOK_RETRY_DELAY,
        }
    }
}

impl AlertService {
    pub fn log_only() -> Self {
        Self {
            stats: Arc::new(Mutex::new(RunStats::default())),
            sender: None,
        }
    }

    pub fn with_webhook(config: WebhookConfig) -> Result<(Self, AlertWorker), AlertError> {
        let trimmed = config.url.trim().to_string();
        if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
            return Err(AlertError::InvalidUrl);
        }

        let client = Client::builder()
            .redirect(Policy::none())
            .no_proxy()
            .timeout(config.timeout)
            .build()
            .map_err(|_| AlertError::ClientBuild)?;

        let capacity = config.queue_capacity.max(1);
        let (sender, mut receiver) = mpsc::channel::<AlertEvent>(capacity);
        let format = config.format;
        let retry_delay = config.retry_delay;

        let handle = tokio::spawn(async move {
            while let Some(event) = receiver.recv().await {
                deliver_webhook(&client, &trimmed, format, &event, retry_delay).await;
            }
        });

        Ok((
            Self {
                stats: Arc::new(Mutex::new(RunStats::default())),
                sender: Some(sender),
            },
            AlertWorker { handle },
        ))
    }

    pub fn stats(&self) -> RunStats {
        *self
            .stats
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn record_job_done(&self) {
        let rate_event = {
            let mut stats = self
                .stats
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            stats.done_count = stats.done_count.saturating_add(1);
            maybe_high_failure_rate(&mut stats)
        };

        if let Some(event) = rate_event {
            self.emit(event, true);
        }
    }

    pub fn record_job_failed(&self, job_id: &str, error_code: &str) {
        let (failed_event, send_individual, rate_event) = {
            let mut stats = self
                .stats
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            stats.failed_count = stats.failed_count.saturating_add(1);
            let send_individual = stats.individual_failures_sent < MAX_INDIVIDUAL_FAILURE_ALERTS;
            if send_individual {
                stats.individual_failures_sent = stats.individual_failures_sent.saturating_add(1);
            }
            let event = AlertEvent::JobFailed {
                job_id: job_id.to_string(),
                error_code: error_code.to_string(),
                failed_count: stats.failed_count,
            };
            let rate = maybe_high_failure_rate(&mut stats);
            (event, send_individual, rate)
        };

        self.emit(failed_event, send_individual);

        if let Some(event) = rate_event {
            self.emit(event, true);
        }
    }

    pub fn record_record_limit_reached(&self, limit: usize, started_jobs: usize) {
        let should_send = {
            let mut stats = self
                .stats
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if stats.record_limit_alerted {
                false
            } else {
                stats.record_limit_alerted = true;
                true
            }
        };

        if should_send {
            self.emit(
                AlertEvent::RecordLimitReached {
                    limit,
                    started_jobs,
                },
                true,
            );
        }
    }

    pub fn record_drift(&self, run_id: &str, source: &str, alert_count: usize) {
        self.emit(
            AlertEvent::DriftDetected {
                run_id: run_id.to_string(),
                source: source.to_string(),
                alert_count,
            },
            true,
        );
    }

    pub fn record_worker_stopped(&self, error_code: &str) {
        self.emit(
            AlertEvent::WorkerStopped {
                error_code: error_code.to_string(),
            },
            true,
        );
    }

    pub fn flush_failure_summary(&self) {
        let maybe_total = {
            let mut stats = self
                .stats
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if stats.failed_count > MAX_INDIVIDUAL_FAILURE_ALERTS
                && stats.failed_count > stats.summary_sent_for_total
            {
                stats.summary_sent_for_total = stats.failed_count;
                Some(stats.failed_count)
            } else {
                None
            }
        };

        if let Some(total_failed) = maybe_total {
            self.emit(AlertEvent::JobFailureSummary { total_failed }, true);
        }
    }

    fn emit(&self, event: AlertEvent, send_webhook: bool) {
        log_alert(&event);
        if !send_webhook {
            return;
        }
        let Some(sender) = &self.sender else {
            return;
        };
        match sender.try_send(event) {
            Ok(()) => {}
            Err(TrySendError::Full(dropped)) => {
                warn!(
                    event = event_name(&dropped),
                    "alert queue full; webhook message dropped"
                );
            }
            Err(TrySendError::Closed(dropped)) => {
                warn!(
                    event = event_name(&dropped),
                    "alert queue closed; webhook message dropped"
                );
            }
        }
    }
}

fn maybe_high_failure_rate(stats: &mut RunStats) -> Option<AlertEvent> {
    if stats.high_failure_rate_alerted {
        return None;
    }
    let total = stats.done_count.saturating_add(stats.failed_count);
    if total < MIN_JOBS_FOR_FAILURE_RATE {
        return None;
    }
    // Exact integer check for failed / total > 0.20.
    if stats.failed_count.saturating_mul(5) <= total {
        return None;
    }
    stats.high_failure_rate_alerted = true;
    let failure_rate_percent = (stats.failed_count as f64 / total as f64) * 100.0;
    Some(AlertEvent::HighFailureRate {
        done_count: stats.done_count,
        failed_count: stats.failed_count,
        failure_rate_percent,
    })
}

fn event_name(event: &AlertEvent) -> &'static str {
    match event {
        AlertEvent::JobFailed { .. } => "job_failed",
        AlertEvent::JobFailureSummary { .. } => "job_failure_summary",
        AlertEvent::RecordLimitReached { .. } => "record_limit_reached",
        AlertEvent::HighFailureRate { .. } => "high_failure_rate",
        AlertEvent::DriftDetected { .. } => "drift_detected",
        AlertEvent::WorkerStopped { .. } => "worker_stopped",
    }
}

fn log_alert(event: &AlertEvent) {
    match event {
        AlertEvent::JobFailed {
            job_id,
            error_code,
            failed_count,
        } => {
            warn!(
                alert = "job_failed",
                job_id = %job_id,
                error_code = %error_code,
                failed_count
            );
        }
        AlertEvent::JobFailureSummary { total_failed } => {
            warn!(alert = "job_failure_summary", total_failed);
        }
        AlertEvent::RecordLimitReached {
            limit,
            started_jobs,
        } => {
            warn!(alert = "record_limit_reached", limit, started_jobs);
        }
        AlertEvent::HighFailureRate {
            done_count,
            failed_count,
            failure_rate_percent,
        } => {
            warn!(
                alert = "high_failure_rate",
                done_count, failed_count, failure_rate_percent
            );
        }
        AlertEvent::DriftDetected {
            run_id,
            source,
            alert_count,
        } => {
            warn!(
                alert = "drift_detected",
                run_id = %run_id,
                source = %source,
                alert_count
            );
        }
        AlertEvent::WorkerStopped { error_code } => {
            error!(alert = "worker_stopped", error_code = %error_code);
        }
    }
}

fn format_payload(event: &AlertEvent, format: WebhookFormat) -> Value {
    match format {
        WebhookFormat::Json => serde_json::to_value(event)
            .unwrap_or_else(|_| json!({ "event": "serialization_error" })),
        WebhookFormat::Slack => json!({ "text": format_slack_text(event) }),
    }
}

fn format_slack_text(event: &AlertEvent) -> String {
    match event {
        AlertEvent::JobFailed {
            job_id,
            error_code,
            failed_count,
        } => {
            format!(
                "job failed: job_id={job_id} error_code={error_code} failed_total={failed_count}"
            )
        }
        AlertEvent::JobFailureSummary { total_failed } => {
            format!("job failure summary: total_failed={total_failed}")
        }
        AlertEvent::RecordLimitReached {
            limit,
            started_jobs,
        } => {
            format!("record limit reached: started_jobs={started_jobs} limit={limit}")
        }
        AlertEvent::HighFailureRate {
            done_count,
            failed_count,
            failure_rate_percent,
        } => {
            format!(
                "high failure rate: rate={failure_rate_percent:.1}% failed={failed_count} done={done_count}"
            )
        }
        AlertEvent::DriftDetected {
            run_id,
            source,
            alert_count,
        } => {
            format!(
                "drift alerts detected: run_id={run_id} source={source} alert_count={alert_count}"
            )
        }
        AlertEvent::WorkerStopped { error_code } => {
            format!("worker stopped: error_code={error_code}")
        }
    }
}

async fn deliver_webhook(
    client: &Client,
    url: &str,
    format: WebhookFormat,
    event: &AlertEvent,
    retry_delay: Duration,
) {
    let payload = format_payload(event, format);
    let name = event_name(event);

    for attempt in 1..=MAX_WEBHOOK_ATTEMPTS {
        let outcome = client.post(url).json(&payload).send().await;
        match outcome {
            Ok(resp) if resp.status().is_success() => return,
            Ok(resp) => {
                warn!(
                    alert = name,
                    attempt,
                    status = resp.status().as_u16(),
                    "alert webhook returned non-success status"
                );
            }
            Err(err) => {
                let code = classify_webhook_error(&err);
                warn!(alert = name, attempt, code, "alert webhook request failed");
            }
        }

        if attempt < MAX_WEBHOOK_ATTEMPTS && !retry_delay.is_zero() {
            sleep(retry_delay).await;
        }
    }

    error!(alert = name, "alert webhook delivery exhausted retries");
}

fn classify_webhook_error(err: &reqwest::Error) -> &'static str {
    if err.is_timeout() {
        return "timeout";
    }
    let mut source: Option<&(dyn StdError + 'static)> = StdError::source(err);
    while let Some(current) = source {
        if let Some(io_err) = current.downcast_ref::<std::io::Error>() {
            return match io_err.kind() {
                ErrorKind::ConnectionRefused => "connection_refused",
                ErrorKind::ConnectionReset => "connection_reset",
                ErrorKind::TimedOut => "timeout",
                _ => "io_error",
            };
        }
        source = current.source();
    }
    if err.is_connect() {
        "connect_error"
    } else {
        "request_error"
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use axum::Router;
    use axum::body::Bytes;
    use axum::extract::State;
    use axum::http::{StatusCode, header};
    use axum::response::{IntoResponse, Response};
    use axum::routing::post;
    use tokio::net::TcpListener;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[derive(Clone)]
    struct WebhookMockState {
        received: Arc<Mutex<Vec<Value>>>,
        statuses: Arc<Mutex<Vec<StatusCode>>>,
        attempts: Arc<AtomicUsize>,
        target_hits: Arc<AtomicUsize>,
        delay: Duration,
        redirect_url: Arc<Mutex<Option<String>>>,
    }

    impl WebhookMockState {
        fn new() -> Self {
            Self {
                received: Arc::new(Mutex::new(Vec::new())),
                statuses: Arc::new(Mutex::new(Vec::new())),
                attempts: Arc::new(AtomicUsize::new(0)),
                target_hits: Arc::new(AtomicUsize::new(0)),
                delay: Duration::ZERO,
                redirect_url: Arc::new(Mutex::new(None)),
            }
        }
    }

    async fn hook_handler(State(state): State<WebhookMockState>, body: Bytes) -> Response {
        let idx = state.attempts.fetch_add(1, Ordering::SeqCst);
        if !state.delay.is_zero() {
            sleep(state.delay).await;
        }
        if let Ok(json_body) = serde_json::from_slice::<Value>(&body) {
            state
                .received
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(json_body);
        }
        let status = state
            .statuses
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(idx)
            .copied()
            .unwrap_or(StatusCode::OK);
        let mut resp = status.into_response();
        if status.is_redirection()
            && let Some(target) = state
                .redirect_url
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone()
            && let Ok(hv) = axum::http::HeaderValue::from_str(&target)
        {
            resp.headers_mut().insert(header::LOCATION, hv);
        }
        resp
    }

    async fn redirect_target(State(state): State<WebhookMockState>) -> StatusCode {
        state.target_hits.fetch_add(1, Ordering::SeqCst);
        StatusCode::OK
    }

    async fn spawn_webhook_server(
        state: WebhookMockState,
    ) -> Result<(String, JoinHandle<()>), Box<dyn std::error::Error>> {
        let app = Router::new()
            .route("/hook", post(hook_handler))
            .route("/target", post(redirect_target))
            .with_state(state);
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Ok((format!("http://{addr}"), handle))
    }

    fn fast_webhook(url: String, format: WebhookFormat) -> WebhookConfig {
        WebhookConfig {
            url,
            format,
            queue_capacity: 64,
            timeout: Duration::from_secs(2),
            retry_delay: Duration::from_millis(5),
        }
    }

    #[tokio::test]
    async fn each_alert_type_in_slack_and_json_formats() -> TestResult {
        for format in [WebhookFormat::Slack, WebhookFormat::Json] {
            let state = WebhookMockState::new();
            let (base_url, server) = spawn_webhook_server(state.clone()).await?;
            let (alerts, worker) =
                AlertService::with_webhook(fast_webhook(format!("{base_url}/hook"), format))?;

            alerts.record_job_failed("job-1", "http_503");
            alerts.record_record_limit_reached(2, 2);
            for _ in 0..16 {
                alerts.record_job_done();
            }
            // Now 16 done + 1 failed = 17; add 4 more failures => 16 done + 5 failed = 21 (>20%).
            for i in 2..=5 {
                alerts.record_job_failed(&format!("job-{i}"), "timeout");
            }
            alerts.record_job_failed("job-6", "permanent_error");
            alerts.flush_failure_summary();
            alerts.record_drift("run-1", "csv", 3);
            alerts.record_worker_stopped("store_error");

            drop(alerts);
            worker.finish().await;
            server.abort();

            let received = state
                .received
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            // 5 individual job_failed + 1 record_limit_reached + 1 high_failure_rate
            // + 1 job_failure_summary + 1 drift_detected + 1 worker_stopped = 10.
            assert_eq!(received.len(), 10);

            match format {
                WebhookFormat::Slack => {
                    for body in &received {
                        let map = body.as_object().ok_or("expected JSON object")?;
                        assert_eq!(map.len(), 1);
                        assert!(map.get("text").and_then(Value::as_str).is_some());
                    }
                }
                WebhookFormat::Json => {
                    let events: Vec<&str> = received
                        .iter()
                        .filter_map(|v| v.get("event").and_then(Value::as_str))
                        .collect();
                    assert!(events.contains(&"job_failed"));
                    assert!(events.contains(&"record_limit_reached"));
                    assert!(events.contains(&"high_failure_rate"));
                    assert!(events.contains(&"job_failure_summary"));
                    assert!(events.contains(&"drift_detected"));
                    assert!(events.contains(&"worker_stopped"));
                }
            }
        }
        Ok(())
    }

    #[test]
    fn no_webhook_url_logs_only_without_error() {
        let alerts = AlertService::log_only();
        alerts.record_job_failed("job-1", "timeout");
        alerts.record_record_limit_reached(10, 10);
        alerts.record_drift("run-1", "csv", 2);
        alerts.record_worker_stopped("store_error");
        alerts.flush_failure_summary();
        assert_eq!(alerts.stats().failed_count, 1);
    }

    #[tokio::test]
    async fn webhook_retries_on_error_timeout_and_does_not_follow_redirect() -> TestResult {
        // 500 twice then 200 -> 3 attempts total.
        let retry_state = WebhookMockState::new();
        *retry_state
            .statuses
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = vec![
            StatusCode::INTERNAL_SERVER_ERROR,
            StatusCode::INTERNAL_SERVER_ERROR,
            StatusCode::OK,
        ];
        let (retry_url, retry_server) = spawn_webhook_server(retry_state.clone()).await?;
        let (alerts, worker) = AlertService::with_webhook(fast_webhook(
            format!("{retry_url}/hook"),
            WebhookFormat::Json,
        ))?;
        alerts.record_worker_stopped("store_error");
        drop(alerts);
        worker.finish().await;
        retry_server.abort();
        assert_eq!(retry_state.attempts.load(Ordering::SeqCst), 3);

        // Redirect -> not followed, target hits == 0, retries 3 times.
        let redir_state = WebhookMockState::new();
        let (redir_url, redir_server) = spawn_webhook_server(redir_state.clone()).await?;
        *redir_state
            .redirect_url
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(format!("{redir_url}/target"));
        *redir_state
            .statuses
            .lock()
            .unwrap_or_else(|p| p.into_inner()) =
            vec![StatusCode::FOUND, StatusCode::FOUND, StatusCode::FOUND];
        let (alerts, worker) = AlertService::with_webhook(fast_webhook(
            format!("{redir_url}/hook"),
            WebhookFormat::Json,
        ))?;
        alerts.record_worker_stopped("store_error");
        drop(alerts);
        worker.finish().await;
        redir_server.abort();
        assert_eq!(redir_state.attempts.load(Ordering::SeqCst), 3);
        assert_eq!(redir_state.target_hits.load(Ordering::SeqCst), 0);

        // Timeout -> retries 3 times and finishes cleanly.
        let mut slow_state = WebhookMockState::new();
        slow_state.delay = Duration::from_millis(120);
        let (slow_url, slow_server) = spawn_webhook_server(slow_state.clone()).await?;
        let cfg = WebhookConfig {
            url: format!("{slow_url}/hook"),
            format: WebhookFormat::Slack,
            queue_capacity: 8,
            timeout: Duration::from_millis(30),
            retry_delay: Duration::from_millis(5),
        };
        let (alerts, worker) = AlertService::with_webhook(cfg)?;
        alerts.record_worker_stopped("store_error");
        drop(alerts);
        worker.finish().await;
        slow_server.abort();
        assert_eq!(slow_state.attempts.load(Ordering::SeqCst), 3);
        Ok(())
    }

    #[tokio::test]
    async fn five_failure_cap_and_idle_summary_only_over_five() -> TestResult {
        // Exactly 5 failures -> 5 individual messages, NO summary.
        let state_5 = WebhookMockState::new();
        let (url_5, srv_5) = spawn_webhook_server(state_5.clone()).await?;
        let (alerts_5, worker_5) =
            AlertService::with_webhook(fast_webhook(format!("{url_5}/hook"), WebhookFormat::Json))?;
        for i in 1..=5 {
            alerts_5.record_job_failed(&format!("job-{i}"), "http_503");
        }
        alerts_5.flush_failure_summary();
        drop(alerts_5);
        worker_5.finish().await;
        srv_5.abort();
        let rec_5 = state_5
            .received
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        assert_eq!(rec_5.len(), 5);
        assert!(rec_5.iter().all(|v| v["event"] == "job_failed"));

        // 8 failures -> 5 individual messages + 1 summary with total_failed = 8 (no duplicate).
        let state_8 = WebhookMockState::new();
        let (url_8, srv_8) = spawn_webhook_server(state_8.clone()).await?;
        let (alerts_8, worker_8) =
            AlertService::with_webhook(fast_webhook(format!("{url_8}/hook"), WebhookFormat::Json))?;
        for i in 1..=8 {
            alerts_8.record_job_failed(&format!("job-{i}"), "timeout");
        }
        alerts_8.flush_failure_summary();
        alerts_8.flush_failure_summary();
        drop(alerts_8);
        worker_8.finish().await;
        srv_8.abort();
        let rec_8 = state_8.received.lock().unwrap_or_else(|p| p.into_inner());
        assert_eq!(rec_8.len(), 6);
        assert_eq!(
            rec_8.last(),
            Some(&json!({ "event": "job_failure_summary", "total_failed": 8 }))
        );
        Ok(())
    }

    #[tokio::test]
    async fn full_alert_queue_never_blocks_and_drops_cleanly() -> TestResult {
        let mut slow_state = WebhookMockState::new();
        slow_state.delay = Duration::from_millis(80);
        let (url, server) = spawn_webhook_server(slow_state).await?;
        let cfg = WebhookConfig {
            url: format!("{url}/hook"),
            format: WebhookFormat::Json,
            queue_capacity: 1,
            timeout: Duration::from_millis(200),
            retry_delay: Duration::from_millis(5),
        };
        let (alerts, worker) = AlertService::with_webhook(cfg)?;

        let start = tokio::time::Instant::now();
        for i in 1..=10 {
            alerts.record_job_failed(&format!("job-{i}"), "timeout");
        }
        assert!(start.elapsed() < Duration::from_millis(50));

        drop(alerts);
        worker.finish().await;
        server.abort();
        Ok(())
    }

    #[test]
    fn high_failure_rate_threshold_and_once_per_run() {
        // 16 done + 4 failed = 20% exactly (not > 20%) -> no alert.
        let alerts = AlertService::log_only();
        for _ in 0..16 {
            alerts.record_job_done();
        }
        for i in 0..4 {
            alerts.record_job_failed(&format!("j-{i}"), "timeout");
        }
        assert!(!alerts.stats().high_failure_rate_alerted);

        // 5th failure => 5/21 > 20% -> triggers once.
        alerts.record_job_failed("j-4", "timeout");
        assert!(alerts.stats().high_failure_rate_alerted);

        // 19 failures followed by 1 done (20th job is done) => 19/20 = 95% > 20% -> triggers.
        let alerts_2 = AlertService::log_only();
        for i in 0..19 {
            alerts_2.record_job_failed(&format!("j-{i}"), "timeout");
        }
        assert!(!alerts_2.stats().high_failure_rate_alerted);
        alerts_2.record_job_done();
        assert!(alerts_2.stats().high_failure_rate_alerted);
    }

    #[test]
    fn no_job_data_in_any_alert_payload() {
        let events = [
            AlertEvent::JobFailed {
                job_id: "abc123".to_string(),
                error_code: "http_503".to_string(),
                failed_count: 1,
            },
            AlertEvent::JobFailureSummary { total_failed: 7 },
            AlertEvent::RecordLimitReached {
                limit: 10,
                started_jobs: 10,
            },
            AlertEvent::HighFailureRate {
                done_count: 15,
                failed_count: 5,
                failure_rate_percent: 25.0,
            },
            AlertEvent::DriftDetected {
                run_id: "run-1".to_string(),
                source: "csv".to_string(),
                alert_count: 2,
            },
            AlertEvent::WorkerStopped {
                error_code: "store_error".to_string(),
            },
        ];

        for event in &events {
            for format in [WebhookFormat::Json, WebhookFormat::Slack] {
                let payload = format_payload(event, format).to_string();
                assert!(!payload.contains("payload"));
                assert!(!payload.contains("incoming"));
                assert!(!payload.contains("candidate"));
                assert!(!payload.contains("business_name"));
                assert!(!payload.contains("company_hint"));
                assert!(!payload.contains("address"));
            }
        }
    }
}
