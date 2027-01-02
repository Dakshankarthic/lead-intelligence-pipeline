use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use thiserror::Error;
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, TryAcquireError};
use tokio::task::{JoinError, JoinSet};
use tokio::time::{Instant, sleep, timeout};
use tokio_util::sync::CancellationToken;
use tracing::{error, info};

use crate::alerts::AlertService;
use crate::config::{Config, ConfigError};
use crate::error::JobError;
use crate::handler::JobHandler;
use crate::rate_limit::RateLimiter;
use crate::retry::{RetryDecision, decide_retry};
use crate::store::{ClaimedJob, JobStore, StoreError, now_unix_ms};

const SERVICE_IDLE_POLL: Duration = Duration::from_secs(1);
const MAX_SLEEP_MS: u64 = 86_400_000;

#[derive(Debug, Error)]
pub enum WorkerError {
    #[error("store error: {0}")]
    Store(#[from] StoreError),

    #[error("config error: {0}")]
    Config(#[from] ConfigError),

    #[error("worker semaphore closed unexpectedly")]
    SemaphoreClosed,

    #[error("worker task terminated unexpectedly")]
    TaskJoin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RunMode {
    Drain,
    Service,
}

#[derive(Debug)]
pub struct WorkerPool<H> {
    store: JobStore,
    handler: Arc<H>,
    rate_limiter: RateLimiter,
    config: Config,
    wake: Arc<Notify>,
    alerts: AlertService,
}

impl<H> WorkerPool<H>
where
    H: JobHandler + Send + Sync + 'static,
{
    pub fn new(store: JobStore, handler: H, config: Config) -> Result<Self, WorkerError> {
        Self::with_alerts(store, handler, config, AlertService::log_only())
    }

    pub fn with_alerts(
        store: JobStore,
        handler: H,
        config: Config,
        alerts: AlertService,
    ) -> Result<Self, WorkerError> {
        config.validate()?;
        let rate_limiter = RateLimiter::new(config.requests_per_second, config.burst)?;

        Ok(Self {
            store,
            handler: Arc::new(handler),
            rate_limiter,
            config,
            wake: Arc::new(Notify::new()),
            alerts,
        })
    }

    pub fn alerts(&self) -> &AlertService {
        &self.alerts
    }

    pub fn wake_handle(&self) -> Arc<Notify> {
        Arc::clone(&self.wake)
    }

    pub async fn run_drain(&self) -> Result<(), WorkerError> {
        self.run_loop(RunMode::Drain, CancellationToken::new())
            .await
    }

    pub async fn run_drain_with_shutdown(
        &self,
        shutdown: CancellationToken,
    ) -> Result<(), WorkerError> {
        self.run_loop(RunMode::Drain, shutdown).await
    }

    pub async fn run_service(&self) -> Result<(), WorkerError> {
        self.run_loop(RunMode::Service, CancellationToken::new())
            .await
    }

    pub async fn run_service_with_shutdown(
        &self,
        shutdown: CancellationToken,
    ) -> Result<(), WorkerError> {
        self.run_loop(RunMode::Service, shutdown).await
    }

    async fn run_loop(
        &self,
        mode: RunMode,
        shutdown: CancellationToken,
    ) -> Result<(), WorkerError> {
        let report = self
            .store
            .recover_interrupted(self.config.max_retries)
            .await?;
        info!(
            requeued = report.requeued,
            failed = report.failed,
            "recovered interrupted jobs"
        );
        for job_id in &report.failed_job_ids {
            self.alerts
                .record_job_failed(job_id, "interrupted_max_attempts");
        }

        let semaphore = Arc::new(Semaphore::new(self.config.concurrency));
        let mut tasks: JoinSet<Result<(), StoreError>> = JoinSet::new();
        let mut started_ids: HashSet<String> = HashSet::new();
        let mut started_ids_vec: Vec<String> = Vec::new();
        let mut first_error: Option<WorkerError> = None;

        loop {
            while let Some(joined) = tasks.try_join_next() {
                if let Err(err) = handle_task_join(joined) {
                    first_error = Some(err);
                    break;
                }
            }
            if first_error.is_some() || shutdown.is_cancelled() {
                break;
            }

            let permit = match Arc::clone(&semaphore).try_acquire_owned() {
                Ok(permit) => permit,
                Err(TryAcquireError::NoPermits) => {
                    tokio::select! {
                        maybe_joined = tasks.join_next() => {
                            if let Some(joined) = maybe_joined
                                && let Err(err) = handle_task_join(joined)
                            {
                                first_error = Some(err);
                                break;
                            }
                        }
                        _ = shutdown.cancelled() => {
                            break;
                        }
                    }
                    continue;
                }
                Err(TryAcquireError::Closed) => {
                    first_error = Some(WorkerError::SemaphoreClosed);
                    break;
                }
            };

            if shutdown.is_cancelled() {
                drop(permit);
                break;
            }

            let at_limit = started_ids.len() >= self.config.max_records_per_run;
            let claim_res = if at_limit {
                self.store
                    .claim_next_from(now_unix_ms(), &started_ids_vec)
                    .await
            } else {
                self.store.claim_next(now_unix_ms()).await
            };

            let maybe_claimed = match claim_res {
                Ok(claimed) => claimed,
                Err(err) => {
                    drop(permit);
                    first_error = Some(WorkerError::Store(err));
                    break;
                }
            };

            match maybe_claimed {
                Some(claimed) => {
                    if shutdown.is_cancelled() {
                        if let Err(err) = self.store.release_unstarted(&claimed.job.id).await {
                            first_error = Some(WorkerError::Store(err));
                        }
                        drop(permit);
                        break;
                    }
                    if started_ids.insert(claimed.job.id.clone()) {
                        started_ids_vec.push(claimed.job.id.clone());
                    }
                    self.spawn_job(&mut tasks, permit, claimed, shutdown.clone());
                }
                None => {
                    drop(permit);
                    if at_limit {
                        match self.store.has_pending_not_in(&started_ids_vec).await {
                            Ok(true) => self.alerts.record_record_limit_reached(
                                self.config.max_records_per_run,
                                started_ids.len(),
                            ),
                            Ok(false) => {}
                            Err(err) => {
                                first_error = Some(WorkerError::Store(err));
                                break;
                            }
                        }
                    }
                    match self
                        .wait_when_idle(mode, &mut tasks, at_limit, &started_ids_vec, &shutdown)
                        .await
                    {
                        Ok(true) => break,
                        Ok(false) => {}
                        Err(err) => {
                            first_error = Some(err);
                            break;
                        }
                    }
                }
            }
        }

        // Wait for all in-flight tasks to finish saving results or releasing unstarted jobs.
        while let Some(joined) = tasks.join_next().await {
            if let Err(err) = handle_task_join(joined)
                && first_error.is_none()
            {
                first_error = Some(err);
            }
        }

        self.alerts.flush_failure_summary();

        match first_error {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    fn spawn_job(
        &self,
        tasks: &mut JoinSet<Result<(), StoreError>>,
        permit: OwnedSemaphorePermit,
        claimed: ClaimedJob,
        shutdown: CancellationToken,
    ) {
        let store = self.store.clone();
        let handler = Arc::clone(&self.handler);
        let rate_limiter = self.rate_limiter.clone();
        let config = self.config.clone();
        let wake = Arc::clone(&self.wake);
        let alerts = self.alerts.clone();

        tasks.spawn(async move {
            let result = execute_claimed_job(
                store,
                handler,
                rate_limiter,
                config,
                alerts,
                claimed,
                shutdown,
            )
            .await;
            drop(permit);
            wake.notify_one();
            result
        });
    }

    /// Returns `Ok(true)` when the loop should exit (drain finished or shutdown cancelled).
    async fn wait_when_idle(
        &self,
        mode: RunMode,
        tasks: &mut JoinSet<Result<(), StoreError>>,
        at_limit: bool,
        started_ids_vec: &[String],
        shutdown: &CancellationToken,
    ) -> Result<bool, WorkerError> {
        let next_due = if at_limit {
            self.store.next_pending_at_from(started_ids_vec).await?
        } else {
            self.store.next_pending_at().await?
        };

        match next_due {
            None if tasks.is_empty() => {
                self.alerts.flush_failure_summary();
                match mode {
                    RunMode::Drain => Ok(true),
                    RunMode::Service => {
                        tokio::select! {
                            biased;
                            _ = shutdown.cancelled() => Ok(true),
                            _ = self.wake.notified() => Ok(false),
                            _ = sleep(SERVICE_IDLE_POLL) => Ok(false),
                        }
                    }
                }
            }
            None => {
                tokio::select! {
                    biased;
                    _ = shutdown.cancelled() => Ok(true),
                    maybe_joined = tasks.join_next() => {
                        if let Some(joined) = maybe_joined {
                            handle_task_join(joined)?;
                        }
                        Ok(false)
                    }
                }
            }
            Some(due_ms) => {
                let wait_ms = due_ms.saturating_sub(now_unix_ms());
                if wait_ms <= 0 {
                    return Ok(shutdown.is_cancelled());
                }
                let sleep_for = Duration::from_millis(
                    u64::try_from(wait_ms)
                        .unwrap_or(MAX_SLEEP_MS)
                        .min(MAX_SLEEP_MS),
                );

                tokio::select! {
                    biased;
                    _ = shutdown.cancelled() => Ok(true),
                    maybe_joined = tasks.join_next(), if !tasks.is_empty() => {
                        if let Some(joined) = maybe_joined {
                            handle_task_join(joined)?;
                        }
                        Ok(false)
                    }
                    _ = self.wake.notified() => Ok(false),
                    _ = sleep(sleep_for) => Ok(false),
                }
            }
        }
    }
}

async fn execute_claimed_job<H>(
    store: JobStore,
    handler: Arc<H>,
    rate_limiter: RateLimiter,
    config: Config,
    alerts: AlertService,
    claimed: ClaimedJob,
    shutdown: CancellationToken,
) -> Result<(), StoreError>
where
    H: JobHandler + Send + Sync + 'static,
{
    let job_id = claimed.job.id.clone();
    let attempts = claimed.attempts;

    tokio::select! {
        biased;
        _ = shutdown.cancelled() => {
            store.release_unstarted(&job_id).await?;
            info!(job_id = %job_id, status = "pending", latency_ms = 0u64);
            return Ok(());
        }
        _ = rate_limiter.acquire() => {}
    }

    if shutdown.is_cancelled() {
        store.release_unstarted(&job_id).await?;
        info!(job_id = %job_id, status = "pending", latency_ms = 0u64);
        return Ok(());
    }

    let attempt_timeout = Duration::from_millis(config.request_timeout_ms);
    let job_for_task = claimed.job;
    let start = Instant::now();
    let outcome =
        tokio::spawn(async move { timeout(attempt_timeout, handler.execute(&job_for_task)).await })
            .await;
    let latency_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);

    match outcome {
        Ok(Ok(Ok(result))) => {
            let decision = result.decision.as_str();
            store.mark_done(&job_id, &result).await?;
            alerts.record_job_done();
            info!(job_id = %job_id, status = "done", latency_ms, decision);
        }
        Ok(Ok(Err(err))) => {
            handle_retry_or_fail(
                &store, &config, &alerts, &job_id, &err, attempts, latency_ms,
            )
            .await?;
        }
        Ok(Err(_elapsed)) => {
            handle_retry_or_fail(
                &store,
                &config,
                &alerts,
                &job_id,
                &JobError::Timeout,
                attempts,
                latency_ms,
            )
            .await?;
        }
        Err(join_err) => {
            let error_code = if join_err.is_panic() {
                "handler_panicked"
            } else {
                "handler_cancelled"
            };
            store.mark_failed(&job_id, error_code).await?;
            alerts.record_job_failed(&job_id, error_code);
            error!(job_id = %job_id, status = "failed", latency_ms);
        }
    }

    Ok(())
}

async fn handle_retry_or_fail(
    store: &JobStore,
    config: &Config,
    alerts: &AlertService,
    job_id: &str,
    err: &JobError,
    attempts: u32,
    latency_ms: u64,
) -> Result<(), StoreError> {
    let random_unit: f64 = rand::random();

    match decide_retry(err, attempts, config, random_unit) {
        RetryDecision::Retry(delay) => {
            let delay_ms = i64::try_from(delay.as_millis()).unwrap_or(i64::MAX);
            let next_attempt_at = now_unix_ms().saturating_add(delay_ms);
            store
                .release_for_retry(job_id, &err.code(), next_attempt_at)
                .await?;
            info!(job_id = %job_id, status = "pending", latency_ms);
        }
        RetryDecision::Fail(reason) => {
            store.mark_failed(job_id, &reason).await?;
            alerts.record_job_failed(job_id, &reason);
            error!(job_id = %job_id, status = "failed", latency_ms);
        }
    }

    Ok(())
}

fn handle_task_join(joined: Result<Result<(), StoreError>, JoinError>) -> Result<(), WorkerError> {
    match joined {
        Ok(Ok(())) => Ok(()),
        Ok(Err(store_err)) => Err(WorkerError::Store(store_err)),
        Err(_join_err) => Err(WorkerError::TaskJoin),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use serde_json::json;

    use crate::handler::MockHandler;
    use crate::job::{Decision, Job, JobResult, JobStatus};
    use crate::store::StatusCounts;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn fast_config(max_retries: u32) -> Config {
        Config {
            concurrency: 4,
            requests_per_second: 1000,
            burst: 100,
            max_retries,
            request_timeout_ms: 500,
            backoff_base_ms: 10,
            backoff_max_ms: 50,
            max_records_per_run: 1000,
        }
    }

    fn make_job(id: &str) -> Job {
        Job {
            id: id.to_string(),
            payload: json!({ "sample": id }),
        }
    }

    fn match_result() -> JobResult {
        JobResult {
            decision: Decision::Match,
            match_confidence: 0.94,
            reason_codes: vec!["EXACT_NAME".to_string()],
        }
    }

    struct ConcurrencyTracker {
        in_flight: Arc<AtomicUsize>,
        max_in_flight: Arc<AtomicUsize>,
        delay: Duration,
    }

    impl JobHandler for ConcurrencyTracker {
        async fn execute(&self, _job: &Job) -> Result<JobResult, JobError> {
            let current = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_in_flight.fetch_max(current, Ordering::SeqCst);
            sleep(self.delay).await;
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            Ok(JobResult::mock())
        }
    }

    struct SleepingHandler {
        delay: Duration,
    }

    impl JobHandler for SleepingHandler {
        async fn execute(&self, _job: &Job) -> Result<JobResult, JobError> {
            sleep(self.delay).await;
            Ok(JobResult::mock())
        }
    }

    struct PanicHandler;

    impl JobHandler for PanicHandler {
        async fn execute(&self, _job: &Job) -> Result<JobResult, JobError> {
            panic!("secret-pii-value");
        }
    }

    struct RecordingHandler {
        seen: Arc<Mutex<Vec<String>>>,
    }

    impl JobHandler for RecordingHandler {
        async fn execute(&self, job: &Job) -> Result<JobResult, JobError> {
            self.seen
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(job.id.clone());
            Ok(match_result())
        }
    }

    #[tokio::test]
    async fn success_with_stored_result() -> TestResult {
        let dir = tempfile::tempdir()?;
        let store = JobStore::open(dir.path().join("jobs.db")).await?;
        let expected = match_result();

        store.enqueue(&make_job("job-1")).await?;
        let pool = WorkerPool::new(
            store.clone(),
            MockHandler::with_result(expected.clone()),
            fast_config(2),
        )?;
        pool.run_drain().await?;

        let stored = store
            .get_job("job-1")
            .await?
            .ok_or("expected job-1 in store")?;
        assert_eq!(stored.status, JobStatus::Done);
        assert_eq!(stored.attempts, 1);
        assert_eq!(stored.result, Some(expected));
        assert_eq!(stored.last_error, None);

        store.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn concurrency_limit_is_enforced() -> TestResult {
        let dir = tempfile::tempdir()?;
        let store = JobStore::open(dir.path().join("jobs.db")).await?;
        let in_flight = Arc::new(AtomicUsize::new(0));
        let max_in_flight = Arc::new(AtomicUsize::new(0));

        for i in 0..6 {
            store.enqueue(&make_job(&format!("job-{i}"))).await?;
        }

        let config = Config {
            concurrency: 2,
            ..fast_config(0)
        };
        let handler = ConcurrencyTracker {
            in_flight,
            max_in_flight: Arc::clone(&max_in_flight),
            delay: Duration::from_millis(40),
        };
        let pool = WorkerPool::new(store.clone(), handler, config)?;
        pool.run_drain().await?;

        let peak = max_in_flight.load(Ordering::SeqCst);
        assert_eq!(peak, 2);
        assert_eq!(
            store.counts().await?,
            StatusCounts {
                done: 6,
                ..StatusCounts::default()
            }
        );

        store.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn fail_twice_then_succeed() -> TestResult {
        let dir = tempfile::tempdir()?;
        let store = JobStore::open(dir.path().join("jobs.db")).await?;
        let expected = match_result();
        let handler = MockHandler::scripted(vec![
            Err(JobError::Server { status: 503 }),
            Err(JobError::Timeout),
            Ok(expected.clone()),
        ]);

        store.enqueue(&make_job("job-1")).await?;
        let pool = WorkerPool::new(store.clone(), handler.clone(), fast_config(2))?;
        pool.run_drain().await?;

        assert_eq!(handler.call_count(), 3);
        let stored = store
            .get_job("job-1")
            .await?
            .ok_or("expected job-1 in store")?;
        assert_eq!(stored.status, JobStatus::Done);
        assert_eq!(stored.attempts, 3);
        assert_eq!(stored.result, Some(expected));

        store.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn permanent_error_fails_without_retry() -> TestResult {
        let dir = tempfile::tempdir()?;
        let store = JobStore::open(dir.path().join("jobs.db")).await?;
        let handler = MockHandler::scripted(vec![Err(JobError::Permanent(
            "email=secret@example.com".to_string(),
        ))]);

        store.enqueue(&make_job("job-1")).await?;
        let pool = WorkerPool::new(store.clone(), handler.clone(), fast_config(3))?;
        pool.run_drain().await?;

        assert_eq!(handler.call_count(), 1);
        let stored = store
            .get_job("job-1")
            .await?
            .ok_or("expected job-1 in store")?;
        assert_eq!(stored.status, JobStatus::Failed);
        assert_eq!(stored.attempts, 1);
        assert_eq!(stored.result, None);
        assert_eq!(stored.last_error.as_deref(), Some("permanent_error"));

        store.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn retries_used_up_marks_failed() -> TestResult {
        let dir = tempfile::tempdir()?;
        let store = JobStore::open(dir.path().join("jobs.db")).await?;
        let handler = MockHandler::failing(JobError::Server { status: 503 });

        store.enqueue(&make_job("job-1")).await?;
        let pool = WorkerPool::new(store.clone(), handler.clone(), fast_config(2))?;
        pool.run_drain().await?;

        assert_eq!(handler.call_count(), 3);
        let stored = store
            .get_job("job-1")
            .await?
            .ok_or("expected job-1 in store")?;
        assert_eq!(stored.status, JobStatus::Failed);
        assert_eq!(stored.attempts, 3);
        assert_eq!(
            stored.last_error.as_deref(),
            Some("max_retries_exhausted:http_503")
        );

        store.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn timeout_retries_then_fails() -> TestResult {
        let dir = tempfile::tempdir()?;
        let store = JobStore::open(dir.path().join("jobs.db")).await?;
        let config = Config {
            request_timeout_ms: 30,
            ..fast_config(1)
        };
        let handler = SleepingHandler {
            delay: Duration::from_millis(250),
        };

        store.enqueue(&make_job("job-1")).await?;
        let pool = WorkerPool::new(store.clone(), handler, config)?;
        pool.run_drain().await?;

        let stored = store
            .get_job("job-1")
            .await?
            .ok_or("expected job-1 in store")?;
        assert_eq!(stored.status, JobStatus::Failed);
        assert_eq!(stored.attempts, 2);
        assert_eq!(
            stored.last_error.as_deref(),
            Some("max_retries_exhausted:timeout")
        );

        store.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn panicking_handler_marks_job_failed() -> TestResult {
        let dir = tempfile::tempdir()?;
        let store = JobStore::open(dir.path().join("jobs.db")).await?;

        store.enqueue(&make_job("job-1")).await?;
        let pool = WorkerPool::new(store.clone(), PanicHandler, fast_config(2))?;
        pool.run_drain().await?;

        let stored = store
            .get_job("job-1")
            .await?
            .ok_or("expected job-1 in store")?;
        assert_eq!(stored.status, JobStatus::Failed);
        assert_eq!(stored.attempts, 1);
        assert_eq!(stored.last_error.as_deref(), Some("handler_panicked"));

        store.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn recovery_without_redoing_done_jobs() -> TestResult {
        let dir = tempfile::tempdir()?;
        let db_path = dir.path().join("jobs.db");
        let far_future = now_unix_ms() + 86_400_000;

        {
            let store = JobStore::open(&db_path).await?;
            store.enqueue(&make_job("done-1")).await?;
            let claimed_done = store
                .claim_next(far_future)
                .await?
                .ok_or("expected done-1")?;
            store
                .mark_done(&claimed_done.job.id, &match_result())
                .await?;

            store.enqueue(&make_job("stuck-1")).await?;
            let claimed_stuck = store
                .claim_next(far_future)
                .await?
                .ok_or("expected stuck-1")?;
            assert_eq!(claimed_stuck.job.id, "stuck-1");
            assert_eq!(claimed_stuck.attempts, 1);

            store.enqueue(&make_job("pending-1")).await?;
            store.close().await;
        }

        let reopened = JobStore::open(&db_path).await?;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let handler = RecordingHandler {
            seen: Arc::clone(&seen),
        };
        let pool = WorkerPool::new(reopened.clone(), handler, fast_config(2))?;
        pool.run_drain().await?;

        let executed = seen
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        assert!(!executed.iter().any(|id| id == "done-1"));
        assert!(executed.iter().any(|id| id == "stuck-1"));
        assert!(executed.iter().any(|id| id == "pending-1"));
        assert_eq!(executed.len(), 2);

        let stuck = reopened
            .get_job("stuck-1")
            .await?
            .ok_or("expected stuck-1")?;
        assert_eq!(stuck.status, JobStatus::Done);
        assert_eq!(stuck.attempts, 2);
        assert_eq!(
            reopened.counts().await?,
            StatusCounts {
                done: 3,
                ..StatusCounts::default()
            }
        );

        reopened.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn delayed_retry_in_drain_mode() -> TestResult {
        let dir = tempfile::tempdir()?;
        let store = JobStore::open(dir.path().join("jobs.db")).await?;
        let expected = match_result();
        let handler = MockHandler::scripted(vec![
            Err(JobError::RateLimited {
                retry_after: Some(Duration::from_millis(80)),
            }),
            Ok(expected.clone()),
        ]);

        store.enqueue(&make_job("job-1")).await?;
        let pool = WorkerPool::new(store.clone(), handler.clone(), fast_config(2))?;
        let start = Instant::now();
        pool.run_drain().await?;

        assert!(start.elapsed() >= Duration::from_millis(70));
        assert_eq!(handler.call_count(), 2);
        let stored = store
            .get_job("job-1")
            .await?
            .ok_or("expected job-1 in store")?;
        assert_eq!(stored.status, JobStatus::Done);
        assert_eq!(stored.attempts, 2);
        assert_eq!(stored.result, Some(expected));

        store.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn service_mode_picks_up_new_job() -> TestResult {
        let dir = tempfile::tempdir()?;
        let store = JobStore::open(dir.path().join("jobs.db")).await?;
        let pool = Arc::new(WorkerPool::new(
            store.clone(),
            MockHandler::succeeding(),
            fast_config(1),
        )?);
        let wake = pool.wake_handle();

        let service_pool = Arc::clone(&pool);
        let service_task = tokio::spawn(async move { service_pool.run_service().await });

        sleep(Duration::from_millis(30)).await;
        store.enqueue(&make_job("late-job")).await?;
        wake.notify_one();

        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(job) = store.get_job("late-job").await?
                && job.status == JobStatus::Done
            {
                break;
            }
            if Instant::now() >= deadline {
                return Err("timed out waiting for service mode to process late-job".into());
            }
            sleep(Duration::from_millis(10)).await;
        }

        service_task.abort();
        let _ = service_task.await;
        store.close().await;
        Ok(())
    }

    struct RetryOncePerJobHandler {
        seen_ids: Arc<Mutex<HashSet<String>>>,
    }

    impl JobHandler for RetryOncePerJobHandler {
        async fn execute(&self, job: &Job) -> Result<JobResult, JobError> {
            let first_time = self
                .seen_ids
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(job.id.clone());
            if first_time {
                Err(JobError::Server { status: 503 })
            } else {
                Ok(match_result())
            }
        }
    }

    #[tokio::test]
    async fn record_limit_keeps_unstarted_pending_and_runs_retries_of_started_jobs() -> TestResult {
        let dir = tempfile::tempdir()?;
        let store = JobStore::open(dir.path().join("jobs.db")).await?;

        for i in 1..=5 {
            store.enqueue(&make_job(&format!("job-{i}"))).await?;
        }

        let config = Config {
            concurrency: 2,
            max_records_per_run: 2,
            ..fast_config(2)
        };
        let alerts = AlertService::log_only();
        let handler = RetryOncePerJobHandler {
            seen_ids: Arc::new(Mutex::new(HashSet::new())),
        };
        let pool = WorkerPool::with_alerts(store.clone(), handler, config.clone(), alerts.clone())?;
        pool.run_drain().await?;

        assert!(alerts.stats().record_limit_alerted);
        assert_eq!(
            store.counts().await?,
            StatusCounts {
                done: 2,
                pending: 3,
                ..StatusCounts::default()
            }
        );

        let j1 = store.get_job("job-1").await?.ok_or("expected job-1")?;
        let j2 = store.get_job("job-2").await?.ok_or("expected job-2")?;
        assert_eq!(j1.status, JobStatus::Done);
        assert_eq!(j1.attempts, 2);
        assert_eq!(j2.status, JobStatus::Done);
        assert_eq!(j2.attempts, 2);

        for unstarted_id in ["job-3", "job-4", "job-5"] {
            let job = store
                .get_job(unstarted_id)
                .await?
                .ok_or("expected unstarted job")?;
            assert_eq!(job.status, JobStatus::Pending);
            assert_eq!(job.attempts, 0);
        }

        // A restart continues processing the remaining pending jobs.
        let restart_pool = WorkerPool::new(
            store.clone(),
            MockHandler::succeeding(),
            Config {
                max_records_per_run: 10,
                ..config
            },
        )?;
        restart_pool.run_drain().await?;
        assert_eq!(
            store.counts().await?,
            StatusCounts {
                done: 5,
                ..StatusCounts::default()
            }
        );

        store.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn startup_recovery_failure_raises_alert_and_counts_as_failure() -> TestResult {
        use axum::Router;
        use axum::body::Bytes;
        use axum::http::StatusCode;
        use axum::routing::post;
        use tokio::net::TcpListener;

        use crate::alerts::WebhookConfig;
        use crate::config::WebhookFormat;

        let dir = tempfile::tempdir()?;
        let db_path = dir.path().join("jobs.db");
        let far_future = now_unix_ms() + 86_400_000;

        {
            let store = JobStore::open(&db_path).await?;
            store.enqueue(&make_job("stuck-exhausted")).await?;
            let claimed = store
                .claim_next(far_future)
                .await?
                .ok_or("expected stuck-exhausted")?;
            assert_eq!(claimed.attempts, 1);
            store.close().await;
        }

        let received = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
        let rec_clone = Arc::clone(&received);
        let hook_app = Router::new().route(
            "/hook",
            post(move |body: Bytes| {
                let rec = Arc::clone(&rec_clone);
                async move {
                    if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&body) {
                        rec.lock().unwrap_or_else(|p| p.into_inner()).push(v);
                    }
                    StatusCode::OK
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let hook_addr = listener.local_addr()?;
        let hook_server = tokio::spawn(async move {
            let _ = axum::serve(listener, hook_app).await;
        });

        let (alerts, alert_worker) = AlertService::with_webhook(WebhookConfig {
            url: format!("http://{hook_addr}/hook"),
            format: WebhookFormat::Json,
            queue_capacity: 16,
            timeout: Duration::from_secs(2),
            retry_delay: Duration::from_millis(5),
        })?;

        let reopened = JobStore::open(&db_path).await?;
        let pool = WorkerPool::with_alerts(
            reopened.clone(),
            MockHandler::succeeding(),
            fast_config(0),
            alerts.clone(),
        )?;
        pool.run_drain().await?;

        assert_eq!(alerts.stats().failed_count, 1);
        let stuck = reopened
            .get_job("stuck-exhausted")
            .await?
            .ok_or("expected stuck-exhausted")?;
        assert_eq!(stuck.status, JobStatus::Failed);
        assert_eq!(
            stuck.last_error.as_deref(),
            Some("interrupted_max_attempts")
        );

        drop(pool);
        drop(alerts);
        alert_worker.finish().await;
        hook_server.abort();
        reopened.close().await;

        let captured = received.lock().unwrap_or_else(|p| p.into_inner());
        assert_eq!(captured.len(), 1);
        assert_eq!(captured[0]["event"], "job_failed");
        assert_eq!(captured[0]["job_id"], "stuck-exhausted");
        assert_eq!(captured[0]["error_code"], "interrupted_max_attempts");
        assert_eq!(captured[0]["failed_count"], 1);
        Ok(())
    }

    struct NotifyingSlowHandler {
        started: Arc<Notify>,
        delay: Duration,
        seen: Arc<Mutex<Vec<String>>>,
    }

    impl JobHandler for NotifyingSlowHandler {
        async fn execute(&self, job: &Job) -> Result<JobResult, JobError> {
            self.seen
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(job.id.clone());
            self.started.notify_waiters();
            sleep(self.delay).await;
            Ok(match_result())
        }
    }

    #[tokio::test]
    async fn shutdown_when_idle_exits_cleanly() -> TestResult {
        let dir = tempfile::tempdir()?;
        let store = JobStore::open(dir.path().join("jobs.db")).await?;
        let pool = WorkerPool::new(store.clone(), MockHandler::succeeding(), fast_config(1))?;
        let shutdown = CancellationToken::new();
        let cancel = shutdown.clone();

        let task = tokio::spawn(async move { pool.run_service_with_shutdown(cancel).await });
        sleep(Duration::from_millis(30)).await;
        shutdown.cancel();

        timeout(Duration::from_secs(2), task).await???;
        store.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn shutdown_during_in_flight_call_finishes_and_saves_result() -> TestResult {
        let dir = tempfile::tempdir()?;
        let store = JobStore::open(dir.path().join("jobs.db")).await?;
        store.enqueue(&make_job("in-flight")).await?;

        let started = Arc::new(Notify::new());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let handler = NotifyingSlowHandler {
            started: Arc::clone(&started),
            delay: Duration::from_millis(120),
            seen,
        };
        let pool = WorkerPool::new(store.clone(), handler, fast_config(1))?;
        let shutdown = CancellationToken::new();
        let cancel = shutdown.clone();

        let task = tokio::spawn(async move { pool.run_service_with_shutdown(cancel).await });
        timeout(Duration::from_secs(2), started.notified()).await?;
        shutdown.cancel();

        timeout(Duration::from_secs(2), task).await???;
        let stored = store
            .get_job("in-flight")
            .await?
            .ok_or("expected in-flight")?;
        assert_eq!(stored.status, JobStatus::Done);
        assert_eq!(stored.attempts, 1);
        assert_eq!(stored.result, Some(match_result()));

        store.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn shutdown_while_waiting_for_rate_limiter_restores_attempt() -> TestResult {
        let dir = tempfile::tempdir()?;
        let store = JobStore::open(dir.path().join("jobs.db")).await?;
        store.enqueue(&make_job("j1")).await?;
        store.enqueue(&make_job("j2")).await?;

        let handler = MockHandler::with_result(match_result());
        let config = Config {
            concurrency: 2,
            requests_per_second: 1,
            burst: 1,
            max_retries: 2,
            request_timeout_ms: 5_000,
            backoff_base_ms: 10,
            backoff_max_ms: 50,
            max_records_per_run: 100,
        };
        let pool = WorkerPool::new(store.clone(), handler.clone(), config)?;
        let shutdown = CancellationToken::new();
        let cancel = shutdown.clone();

        let task = tokio::spawn(async move { pool.run_service_with_shutdown(cancel).await });

        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let j1 = store.get_job("j1").await?;
            let j2 = store.get_job("j2").await?;
            if let (Some(j1), Some(j2)) = (j1, j2)
                && j1.status == JobStatus::Done
                && j2.status == JobStatus::Processing
            {
                break;
            }
            if Instant::now() >= deadline {
                return Err("timed out waiting for j2 to enter rate-limiter wait".into());
            }
            sleep(Duration::from_millis(10)).await;
        }

        let start_cancel = Instant::now();
        shutdown.cancel();
        timeout(Duration::from_secs(2), task).await???;
        assert!(start_cancel.elapsed() < Duration::from_millis(600));
        assert_eq!(handler.call_count(), 1);

        let j1 = store.get_job("j1").await?.ok_or("expected j1")?;
        let j2 = store.get_job("j2").await?.ok_or("expected j2")?;
        assert_eq!(j1.status, JobStatus::Done);
        assert_eq!(j1.attempts, 1);
        assert_eq!(j2.status, JobStatus::Pending);
        assert_eq!(j2.attempts, 0);

        store.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn shutdown_with_delayed_retries_stops_without_starting_retry() -> TestResult {
        let dir = tempfile::tempdir()?;
        let store = JobStore::open(dir.path().join("jobs.db")).await?;
        store.enqueue(&make_job("delayed-job")).await?;

        let handler = MockHandler::scripted(vec![
            Err(JobError::RateLimited {
                retry_after: Some(Duration::from_secs(5)),
            }),
            Ok(match_result()),
        ]);
        let pool = WorkerPool::new(store.clone(), handler.clone(), fast_config(2))?;
        let shutdown = CancellationToken::new();
        let cancel = shutdown.clone();

        let task = tokio::spawn(async move { pool.run_service_with_shutdown(cancel).await });

        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(job) = store.get_job("delayed-job").await?
                && job.status == JobStatus::Pending
                && job.attempts == 1
            {
                break;
            }
            if Instant::now() >= deadline {
                return Err("timed out waiting for retry release".into());
            }
            sleep(Duration::from_millis(10)).await;
        }

        let start_cancel = Instant::now();
        shutdown.cancel();
        timeout(Duration::from_secs(2), task).await???;
        assert!(start_cancel.elapsed() < Duration::from_secs(1));
        assert_eq!(handler.call_count(), 1);

        let job = store
            .get_job("delayed-job")
            .await?
            .ok_or("expected delayed-job")?;
        assert_eq!(job.status, JobStatus::Pending);
        assert_eq!(job.attempts, 1);
        assert!(job.next_attempt_at > now_unix_ms());

        store.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn shutdown_with_dead_webhook_flushes_summary_within_time_limit() -> TestResult {
        use axum::Router;
        use axum::http::StatusCode;
        use axum::routing::post;
        use tokio::net::TcpListener;

        use crate::alerts::WebhookConfig;
        use crate::config::WebhookFormat;

        let dir = tempfile::tempdir()?;
        let store = JobStore::open(dir.path().join("jobs.db")).await?;
        for i in 1..=6 {
            store.enqueue(&make_job(&format!("fail-{i}"))).await?;
        }

        let dead_app = Router::new().route(
            "/hook",
            post(|| async {
                sleep(Duration::from_secs(5)).await;
                StatusCode::INTERNAL_SERVER_ERROR
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let dead_addr = listener.local_addr()?;
        let dead_server = tokio::spawn(async move {
            let _ = axum::serve(listener, dead_app).await;
        });

        let (alerts, alert_worker) = AlertService::with_webhook(WebhookConfig {
            url: format!("http://{dead_addr}/hook"),
            format: WebhookFormat::Slack,
            queue_capacity: 16,
            timeout: Duration::from_secs(2),
            retry_delay: Duration::from_millis(10),
        })?;

        let pool = WorkerPool::with_alerts(
            store.clone(),
            MockHandler::failing(JobError::Permanent("bad".to_string())),
            fast_config(0),
            alerts.clone(),
        )?;
        pool.run_drain_with_shutdown(CancellationToken::new())
            .await?;

        assert_eq!(alerts.stats().summary_sent_for_total, 6);
        drop(pool);
        drop(alerts);

        let flush_start = Instant::now();
        let drained = alert_worker
            .finish_with_timeout(Duration::from_millis(120))
            .await;
        assert!(!drained);
        assert!(flush_start.elapsed() < Duration::from_millis(500));

        dead_server.abort();
        store.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn shutdown_then_restart_loses_or_redoes_no_jobs() -> TestResult {
        let dir = tempfile::tempdir()?;
        let db_path = dir.path().join("jobs.db");
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));

        {
            let store = JobStore::open(&db_path).await?;
            store.enqueue(&make_job("j0-done")).await?;
            let claimed = store
                .claim_next(now_unix_ms() + 1_000)
                .await?
                .ok_or("expected j0-done")?;
            store.mark_done(&claimed.job.id, &match_result()).await?;

            store.enqueue(&make_job("j1-inflight")).await?;
            store.enqueue(&make_job("j2-waiting")).await?;
            store.enqueue(&make_job("j3-pending")).await?;

            let started = Arc::new(Notify::new());
            let handler = NotifyingSlowHandler {
                started: Arc::clone(&started),
                delay: Duration::from_millis(120),
                seen: Arc::clone(&seen),
            };
            let config = Config {
                concurrency: 2,
                requests_per_second: 1,
                burst: 1,
                max_retries: 2,
                request_timeout_ms: 5_000,
                backoff_base_ms: 10,
                backoff_max_ms: 50,
                max_records_per_run: 100,
            };
            let pool = WorkerPool::new(store.clone(), handler, config)?;
            let shutdown = CancellationToken::new();
            let cancel = shutdown.clone();
            let task = tokio::spawn(async move { pool.run_service_with_shutdown(cancel).await });

            timeout(Duration::from_secs(2), started.notified()).await?;
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                if let Some(j2) = store.get_job("j2-waiting").await?
                    && j2.status == JobStatus::Processing
                {
                    break;
                }
                if Instant::now() >= deadline {
                    return Err("timed out waiting for j2-waiting".into());
                }
                sleep(Duration::from_millis(10)).await;
            }

            shutdown.cancel();
            timeout(Duration::from_secs(2), task).await???;
            store.close().await;
        }

        // Restart and finish the rest.
        let reopened = JobStore::open(&db_path).await?;
        let restart_pool = WorkerPool::new(
            reopened.clone(),
            RecordingHandler {
                seen: Arc::clone(&seen),
            },
            fast_config(2),
        )?;
        restart_pool.run_drain().await?;

        assert_eq!(
            reopened.counts().await?,
            StatusCounts {
                done: 4,
                ..StatusCounts::default()
            }
        );

        let executed = seen.lock().unwrap_or_else(|p| p.into_inner()).clone();
        assert!(!executed.iter().any(|id| id == "j0-done"));
        assert_eq!(executed.iter().filter(|id| *id == "j1-inflight").count(), 1);
        assert_eq!(executed.iter().filter(|id| *id == "j2-waiting").count(), 1);
        assert_eq!(executed.iter().filter(|id| *id == "j3-pending").count(), 1);
        assert_eq!(executed.len(), 3);

        reopened.close().await;
        Ok(())
    }
}
