use std::error::Error as StdError;
use std::io::ErrorKind;
use std::time::{Duration, SystemTime};

use reqwest::header::{HeaderMap, RETRY_AFTER};
use reqwest::redirect::Policy;
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use thiserror::Error;

use crate::error::JobError;
use crate::handler::JobHandler;
use crate::job::{Decision, Job, JobResult};

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum HttpHandlerError {
    #[error("failed to build HTTP client")]
    ClientBuild,

    #[error("invalid LLM_SERVICE_URL")]
    InvalidUrl,
}

#[derive(Clone)]
pub struct HttpHandler {
    client: Client,
    endpoint_url: String,
}

impl std::fmt::Debug for HttpHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpHandler")
            .field("endpoint_url", &"<redacted>")
            .finish()
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum WireDecision {
    Match,
    NoMatch,
    Unknown,
    ManualReview,
}

impl From<WireDecision> for Decision {
    fn from(wire: WireDecision) -> Self {
        match wire {
            WireDecision::Match => Self::Match,
            WireDecision::NoMatch => Self::NoMatch,
            WireDecision::Unknown | WireDecision::ManualReview => Self::Unknown,
        }
    }
}

#[derive(Debug, Deserialize)]
struct Module5Response {
    decision: WireDecision,
    match_confidence: Option<f64>,
    reason_codes: Vec<String>,
}

impl HttpHandler {
    pub fn new(endpoint_url: String, timeout: Duration) -> Result<Self, HttpHandlerError> {
        let trimmed = endpoint_url.trim().to_string();
        if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
            return Err(HttpHandlerError::InvalidUrl);
        }

        let client = Client::builder()
            .redirect(Policy::none())
            .no_proxy()
            .timeout(timeout)
            .build()
            .map_err(|_| HttpHandlerError::ClientBuild)?;

        Ok(Self {
            client,
            endpoint_url: trimmed,
        })
    }
}

impl JobHandler for HttpHandler {
    async fn execute(&self, job: &Job) -> Result<JobResult, JobError> {
        let response = self
            .client
            .post(&self.endpoint_url)
            .header("Idempotency-Key", &job.id)
            .json(&job.payload)
            .send()
            .await
            .map_err(|err| classify_reqwest_error(&err))?;

        let status = response.status();
        if status == StatusCode::TOO_MANY_REQUESTS {
            let retry_after = parse_retry_after(response.headers());
            return Err(JobError::RateLimited { retry_after });
        }

        if !status.is_success() {
            return Err(JobError::Server {
                status: status.as_u16(),
            });
        }

        let body = response
            .bytes()
            .await
            .map_err(|err| classify_reqwest_error(&err))?;

        parse_module5_response(&body)
    }
}

fn parse_module5_response(bytes: &[u8]) -> Result<JobResult, JobError> {
    let parsed: Module5Response =
        serde_json::from_slice(bytes).map_err(|_| JobError::InvalidResponse)?;

    let decision: Decision = parsed.decision.into();
    let match_confidence = match (decision, parsed.match_confidence) {
        (Decision::Unknown, None) => 0.0,
        (_, Some(score)) if score.is_finite() && (0.0..=1.0).contains(&score) => score,
        _ => return Err(JobError::InvalidResponse),
    };

    Ok(JobResult {
        decision,
        match_confidence,
        reason_codes: parsed.reason_codes,
    })
}

fn parse_retry_after(headers: &HeaderMap) -> Option<Duration> {
    let raw = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    if let Ok(seconds) = raw.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let target = httpdate::parse_http_date(raw).ok()?;
    Some(
        target
            .duration_since(SystemTime::now())
            .unwrap_or(Duration::ZERO),
    )
}

fn classify_reqwest_error(err: &reqwest::Error) -> JobError {
    if err.is_timeout() {
        return JobError::Timeout;
    }

    let mut source: Option<&(dyn StdError + 'static)> = StdError::source(err);
    while let Some(current) = source {
        if let Some(io_err) = current.downcast_ref::<std::io::Error>() {
            let code = match io_err.kind() {
                ErrorKind::ConnectionRefused => "connection_refused",
                ErrorKind::ConnectionReset => "connection_reset",
                ErrorKind::ConnectionAborted => "connection_aborted",
                ErrorKind::NotConnected => "not_connected",
                ErrorKind::UnexpectedEof => "unexpected_eof",
                ErrorKind::AddrNotAvailable => "addr_not_available",
                ErrorKind::BrokenPipe => "broken_pipe",
                ErrorKind::TimedOut => return JobError::Timeout,
                _ => "io_error",
            };
            return JobError::Connection { code };
        }
        source = current.source();
    }

    if err.is_connect() {
        JobError::Connection {
            code: "connect_error",
        }
    } else if err.is_body() {
        JobError::Connection {
            code: "body_read_error",
        }
    } else {
        JobError::Connection {
            code: "request_error",
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use axum::Router;
    use axum::body::Body;
    use axum::extract::State;
    use axum::http::{
        HeaderMap as AxumHeaderMap, Method, Request, StatusCode as AxumStatus, header,
    };
    use axum::response::{IntoResponse, Response};
    use axum::routing::{get, post};
    use http_body_util::BodyExt;
    use serde_json::{Value, json};
    use tokio::net::TcpListener;
    use tokio::sync::Mutex;
    use tokio::time::{Instant, sleep};
    use tower::ServiceExt;

    use crate::api;
    use crate::config::Config;
    use crate::store::JobStore;
    use crate::worker::WorkerPool;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const VALID_JOB_ID: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn sample_job() -> Job {
        Job {
            id: VALID_JOB_ID.to_string(),
            payload: json!({
                "job_id": VALID_JOB_ID,
                "schema_version": "1.0",
                "record_id": "rec_10492",
                "business_id": "biz_44821",
                "content_hash": VALID_JOB_ID,
                "fuzzy_score": 0.78,
                "incoming": {
                    "company_hint": "Acme Corp",
                    "address": "1 Main St",
                    "source": "csv"
                },
                "candidate": {
                    "business_name": "Acme Corporation",
                    "address": "1 Main Street"
                }
            }),
        }
    }

    async fn spawn_fake_server(
        app: Router,
    ) -> Result<(String, tokio::task::JoinHandle<()>), Box<dyn std::error::Error>> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Ok((format!("http://{addr}"), handle))
    }

    type FakeResponse = (AxumStatus, Vec<(String, String)>, String);

    #[derive(Clone)]
    struct CaptureState {
        next_response: Arc<Mutex<FakeResponse>>,
        last_idempotency_key: Arc<Mutex<Option<String>>>,
        last_body: Arc<Mutex<Option<Value>>>,
        target_hits: Arc<AtomicUsize>,
        delay: Arc<Mutex<Duration>>,
    }

    impl CaptureState {
        fn new(status: AxumStatus, body: &str) -> Self {
            Self {
                next_response: Arc::new(Mutex::new((status, Vec::new(), body.to_string()))),
                last_idempotency_key: Arc::new(Mutex::new(None)),
                last_body: Arc::new(Mutex::new(None)),
                target_hits: Arc::new(AtomicUsize::new(0)),
                delay: Arc::new(Mutex::new(Duration::ZERO)),
            }
        }

        async fn set_response(
            &self,
            status: AxumStatus,
            headers: Vec<(String, String)>,
            body: &str,
        ) {
            let mut slot = self.next_response.lock().await;
            *slot = (status, headers, body.to_string());
        }
    }

    async fn fake_match(
        State(state): State<CaptureState>,
        headers: AxumHeaderMap,
        body: axum::body::Bytes,
    ) -> Response {
        let key = headers
            .get("idempotency-key")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        *state.last_idempotency_key.lock().await = key;
        *state.last_body.lock().await = serde_json::from_slice(&body).ok();

        let wait = *state.delay.lock().await;
        if !wait.is_zero() {
            sleep(wait).await;
        }

        let (status, extra_headers, resp_body) = state.next_response.lock().await.clone();
        let mut response = (status, resp_body).into_response();
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("application/json"),
        );
        for (name, value) in extra_headers {
            if let (Ok(hname), Ok(hval)) = (
                axum::http::HeaderName::from_bytes(name.as_bytes()),
                axum::http::HeaderValue::from_str(&value),
            ) {
                response.headers_mut().insert(hname, hval);
            }
        }
        response
    }

    async fn fake_redirect_target(State(state): State<CaptureState>) -> Response {
        state.target_hits.fetch_add(1, Ordering::SeqCst);
        (
            AxumStatus::OK,
            r#"{"decision":"MATCH","match_confidence":1.0,"reason_codes":[]}"#,
        )
            .into_response()
    }

    fn fake_router(state: CaptureState) -> Router {
        Router::new()
            .route("/match", post(fake_match))
            .route(
                "/target",
                post(fake_redirect_target).get(fake_redirect_target),
            )
            .route("/health", get(|| async { AxumStatus::OK }))
            .with_state(state)
    }

    #[tokio::test]
    async fn http_handler_parses_all_three_decisions_and_sends_idempotency_key() -> TestResult {
        let state = CaptureState::new(
            AxumStatus::OK,
            r#"{"decision":"MATCH","match_confidence":0.94,"reason_codes":["EXACT_NAME"]}"#,
        );
        let (base_url, server) = spawn_fake_server(fake_router(state.clone())).await?;
        let handler = HttpHandler::new(format!("{base_url}/match"), Duration::from_secs(5))?;
        let job = sample_job();

        assert_eq!(
            handler.execute(&job).await,
            Ok(JobResult {
                decision: Decision::Match,
                match_confidence: 0.94,
                reason_codes: vec!["EXACT_NAME".to_string()],
            })
        );
        assert_eq!(
            *state.last_idempotency_key.lock().await,
            Some(VALID_JOB_ID.to_string())
        );
        assert_eq!(*state.last_body.lock().await, Some(job.payload.clone()));

        state
            .set_response(
                AxumStatus::OK,
                Vec::new(),
                r#"{"decision":"NO_MATCH","match_confidence":0.12,"reason_codes":["DIFF_ADDR"]}"#,
            )
            .await;
        assert_eq!(
            handler.execute(&job).await,
            Ok(JobResult {
                decision: Decision::NoMatch,
                match_confidence: 0.12,
                reason_codes: vec!["DIFF_ADDR".to_string()],
            })
        );

        state
            .set_response(
                AxumStatus::OK,
                Vec::new(),
                r#"{"decision":"UNKNOWN","reason_codes":["LOW_CONFIDENCE"]}"#,
            )
            .await;
        assert_eq!(
            handler.execute(&job).await,
            Ok(JobResult {
                decision: Decision::Unknown,
                match_confidence: 0.0,
                reason_codes: vec!["LOW_CONFIDENCE".to_string()],
            })
        );

        state
            .set_response(
                AxumStatus::OK,
                Vec::new(),
                r#"{"decision":"MANUAL_REVIEW","reason_codes":["NEEDS_HUMAN"]}"#,
            )
            .await;
        assert_eq!(
            handler.execute(&job).await,
            Ok(JobResult {
                decision: Decision::Unknown,
                match_confidence: 0.0,
                reason_codes: vec!["NEEDS_HUMAN".to_string()],
            })
        );

        state
            .set_response(
                AxumStatus::OK,
                Vec::new(),
                r#"{"decision":"MANUAL_REVIEW","match_confidence":0.65,"reason_codes":["NEEDS_HUMAN"]}"#,
            )
            .await;
        assert_eq!(
            handler.execute(&job).await,
            Ok(JobResult {
                decision: Decision::Unknown,
                match_confidence: 0.65,
                reason_codes: vec!["NEEDS_HUMAN".to_string()],
            })
        );

        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn http_handler_handles_429_with_retry_after() -> TestResult {
        let state = CaptureState::new(AxumStatus::TOO_MANY_REQUESTS, "rate limited");
        state
            .set_response(
                AxumStatus::TOO_MANY_REQUESTS,
                vec![("retry-after".to_string(), "7".to_string())],
                "",
            )
            .await;
        let (base_url, server) = spawn_fake_server(fake_router(state.clone())).await?;
        let handler = HttpHandler::new(format!("{base_url}/match"), Duration::from_secs(5))?;

        assert_eq!(
            handler.execute(&sample_job()).await,
            Err(JobError::RateLimited {
                retry_after: Some(Duration::from_secs(7)),
            })
        );

        let future_date = httpdate::fmt_http_date(SystemTime::now() + Duration::from_secs(10));
        state
            .set_response(
                AxumStatus::TOO_MANY_REQUESTS,
                vec![("retry-after".to_string(), future_date)],
                "",
            )
            .await;
        match handler.execute(&sample_job()).await {
            Err(JobError::RateLimited {
                retry_after: Some(delay),
            }) => {
                assert!(delay >= Duration::from_secs(5) && delay <= Duration::from_secs(12));
            }
            other => {
                return Err(format!("expected RateLimited with HTTP-date, got {other:?}").into());
            }
        }

        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn http_handler_handles_5xx_and_other_4xx() -> TestResult {
        let state = CaptureState::new(AxumStatus::SERVICE_UNAVAILABLE, "upstream body");
        let (base_url, server) = spawn_fake_server(fake_router(state.clone())).await?;
        let handler = HttpHandler::new(format!("{base_url}/match"), Duration::from_secs(5))?;

        let err_503 = handler.execute(&sample_job()).await;
        assert_eq!(err_503, Err(JobError::Server { status: 503 }));
        if let Err(err) = err_503 {
            assert!(err.is_retryable());
            assert_eq!(err.code(), "http_503");
        }

        state
            .set_response(AxumStatus::BAD_REQUEST, Vec::new(), "bad body")
            .await;
        let err_400 = handler.execute(&sample_job()).await;
        assert_eq!(err_400, Err(JobError::Server { status: 400 }));
        if let Err(err) = err_400 {
            assert!(!err.is_retryable());
            assert_eq!(err.code(), "http_400");
        }

        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn http_handler_rejects_invalid_bodies() -> TestResult {
        let state = CaptureState::new(AxumStatus::OK, "not-json");
        let (base_url, server) = spawn_fake_server(fake_router(state.clone())).await?;
        let handler = HttpHandler::new(format!("{base_url}/match"), Duration::from_secs(5))?;

        for body in [
            "not-json",
            r#"{"decision":"MAYBE","match_confidence":0.5,"reason_codes":[]}"#,
            r#"{"decision":"MATCH","reason_codes":[]}"#,
            r#"{"decision":"NO_MATCH","reason_codes":[]}"#,
            r#"{"decision":"MATCH","match_confidence":-0.1,"reason_codes":[]}"#,
            r#"{"decision":"MATCH","match_confidence":1.1,"reason_codes":[]}"#,
            r#"{"decision":"MATCH","match_confidence":0.5}"#,
            r#"{"decision":"UNKNOWN","match_confidence":1.5,"reason_codes":[]}"#,
        ] {
            state.set_response(AxumStatus::OK, Vec::new(), body).await;
            assert_eq!(
                handler.execute(&sample_job()).await,
                Err(JobError::InvalidResponse),
                "expected invalid_response for body: {body}"
            );
        }

        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn http_handler_does_not_follow_redirects() -> TestResult {
        let state = CaptureState::new(AxumStatus::FOUND, "");
        let (base_url, server) = spawn_fake_server(fake_router(state.clone())).await?;
        state
            .set_response(
                AxumStatus::FOUND,
                vec![("location".to_string(), format!("{base_url}/target"))],
                "",
            )
            .await;
        let handler = HttpHandler::new(format!("{base_url}/match"), Duration::from_secs(5))?;

        let result = handler.execute(&sample_job()).await;
        assert_eq!(result, Err(JobError::Server { status: 302 }));
        if let Err(err) = result {
            assert!(!err.is_retryable());
        }
        assert_eq!(state.target_hits.load(Ordering::SeqCst), 0);

        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn http_handler_times_out() -> TestResult {
        let state = CaptureState::new(
            AxumStatus::OK,
            r#"{"decision":"MATCH","match_confidence":0.9,"reason_codes":[]}"#,
        );
        *state.delay.lock().await = Duration::from_millis(200);
        let (base_url, server) = spawn_fake_server(fake_router(state)).await?;
        let handler = HttpHandler::new(format!("{base_url}/match"), Duration::from_millis(30))?;

        assert_eq!(handler.execute(&sample_job()).await, Err(JobError::Timeout));

        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn http_handler_connection_refused_is_retryable_with_specific_code() -> TestResult {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let closed_addr = listener.local_addr()?;
        drop(listener);

        let handler = HttpHandler::new(
            format!("http://{closed_addr}/match"),
            Duration::from_secs(10),
        )?;
        match handler.execute(&sample_job()).await {
            Err(err @ JobError::Connection { code }) => {
                assert!(err.is_retryable());
                assert_ne!(code, "timeout");
                assert_eq!(code, "connection_refused");
            }
            other => return Err(format!("expected Connection error, got {other:?}").into()),
        }
        Ok(())
    }

    #[tokio::test]
    async fn full_flow_post_jobs_through_http_handler_to_get_result() -> TestResult {
        let state = CaptureState::new(
            AxumStatus::OK,
            r#"{"decision":"MATCH","match_confidence":0.94,"reason_codes":["EXACT_NAME"]}"#,
        );
        let (base_url, server) = spawn_fake_server(fake_router(state.clone())).await?;
        let handler = HttpHandler::new(format!("{base_url}/match"), Duration::from_secs(5))?;

        let dir = tempfile::tempdir()?;
        let store = JobStore::open(dir.path().join("jobs.db")).await?;
        let config = Config {
            concurrency: 2,
            requests_per_second: 100,
            burst: 10,
            max_retries: 1,
            request_timeout_ms: 5_000,
            backoff_base_ms: 10,
            backoff_max_ms: 50,
            max_records_per_run: 100,
        };
        let pool = Arc::new(WorkerPool::new(store.clone(), handler, config)?);
        let app = api::router(
            store.clone(),
            pool.wake_handle(),
            crate::alerts::AlertService::log_only(),
        );

        let worker_pool = Arc::clone(&pool);
        let worker_task = tokio::spawn(async move { worker_pool.run_service().await });

        let post_req = Request::builder()
            .method(Method::POST)
            .uri("/jobs")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(sample_job().payload.to_string()))?;
        let post_resp = app.clone().oneshot(post_req).await?;
        assert_eq!(post_resp.status(), AxumStatus::ACCEPTED);

        let deadline = Instant::now() + Duration::from_secs(3);
        let final_body = loop {
            let get_req = Request::builder()
                .method(Method::GET)
                .uri(format!("/jobs/{VALID_JOB_ID}"))
                .body(Body::empty())?;
            let get_resp = app.clone().oneshot(get_req).await?;
            assert_eq!(get_resp.status(), AxumStatus::OK);
            let bytes = get_resp.into_body().collect().await?.to_bytes();
            let parsed: Value = serde_json::from_slice(&bytes)?;
            if parsed["status"] == "done" {
                break parsed;
            }
            if Instant::now() >= deadline {
                return Err("timed out waiting for full flow job completion".into());
            }
            sleep(Duration::from_millis(15)).await;
        };

        assert_eq!(
            final_body,
            json!({
                "job_id": VALID_JOB_ID,
                "record_id": "rec_10492",
                "business_id": "biz_44821",
                "status": "done",
                "decision": "MATCH",
                "match_confidence": 0.94,
                "reason_codes": ["EXACT_NAME"],
                "error": null
            })
        );
        assert_eq!(
            *state.last_idempotency_key.lock().await,
            Some(VALID_JOB_ID.to_string())
        );

        worker_task.abort();
        let _ = worker_task.await;
        server.abort();
        store.close().await;
        Ok(())
    }
}
