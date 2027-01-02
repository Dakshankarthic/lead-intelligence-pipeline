use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tracing::{error, info, warn};

use crate::alerts::AlertService;
use crate::job::{Decision, Job, JobStatus};
use crate::store::JobStore;

const MIN_FUZZY_SCORE: f64 = 0.60;
const MAX_FUZZY_SCORE: f64 = 0.90;
const SHA256_HEX_LEN: usize = 64;
const SUPPORTED_SCHEMA_VERSION: &str = "1.0";

#[derive(Clone)]
pub struct ApiState {
    pub store: JobStore,
    pub wake: Arc<Notify>,
    pub alerts: AlertService,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubmitJobRequest {
    pub job_id: String,
    pub schema_version: String,
    pub record_id: String,
    pub business_id: String,
    pub content_hash: String,
    pub fuzzy_score: f64,
    pub incoming: IncomingData,
    pub candidate: CandidateData,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IncomingData {
    #[serde(deserialize_with = "required_nullable_string")]
    pub company_hint: Option<String>,
    #[serde(deserialize_with = "required_nullable_string")]
    pub address: Option<String>,
    pub source: String,
}

fn required_nullable_string<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CandidateData {
    pub business_name: String,
    pub address: String,
}

#[derive(Debug, Serialize)]
struct SubmitJobResponse {
    job_id: String,
    status: JobStatus,
}

#[derive(Debug, Serialize)]
struct JobStatusResponse {
    job_id: String,
    record_id: String,
    business_id: String,
    status: JobStatus,
    decision: Option<Decision>,
    match_confidence: Option<f64>,
    reason_codes: Vec<String>,
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TelemetryRequest {
    pub run_id: String,
    pub source: String,
    pub pulled: u64,
    pub inserted: u64,
    pub skipped_duplicates: u64,
    pub malformed: u64,
    pub null_rate: Value,
    pub drift_alerts: Vec<Value>,
    pub duration_ms: u64,
}

#[derive(Debug, Serialize)]
struct TelemetryResponse {
    status: &'static str,
}

#[derive(Debug, Serialize)]
struct HealthResponse {
    pending: u64,
    processing: u64,
    done: u64,
    failed: u64,
}

#[derive(Debug, Serialize)]
struct ErrorBody {
    error: &'static str,
}

#[derive(Debug)]
struct ApiError {
    status: StatusCode,
    code: &'static str,
}

impl ApiError {
    fn new(status: StatusCode, code: &'static str) -> Self {
        Self { status, code }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(ErrorBody { error: self.code })).into_response()
    }
}

pub fn router(store: JobStore, wake: Arc<Notify>, alerts: AlertService) -> Router {
    let state = ApiState {
        store,
        wake,
        alerts,
    };
    Router::new()
        .route("/jobs", post(submit_job))
        .route("/jobs/{job_id}", get(get_job))
        .route("/telemetry", post(post_telemetry))
        .route("/health", get(health))
        .with_state(state)
}

/// Waits up to `limit` for the HTTP server task to finish graceful shutdown.
/// Aborts the server task if slow or idle clients keep connections open past `limit`.
pub async fn finish_server_shutdown(
    mut server_task: JoinHandle<std::io::Result<()>>,
    limit: Duration,
) -> bool {
    match tokio::time::timeout(limit, &mut server_task).await {
        Ok(Ok(Ok(()))) => true,
        Ok(Ok(Err(err))) => {
            error!(error = %err, "http server failed during shutdown");
            false
        }
        Ok(Err(_)) => {
            error!("http server task terminated unexpectedly during shutdown");
            false
        }
        Err(_) => {
            warn!(
                timeout_ms = u64::try_from(limit.as_millis()).unwrap_or(u64::MAX),
                "timed out waiting for slow http clients; aborting server"
            );
            server_task.abort();
            let _ = server_task.await;
            true
        }
    }
}

async fn submit_job(
    State(state): State<ApiState>,
    body: Bytes,
) -> Result<(StatusCode, Json<SubmitJobResponse>), ApiError> {
    let req: SubmitJobRequest = parse_json_body(&body)?;

    if !is_valid_sha256_hex(&req.job_id) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_job_id",
        ));
    }

    if req.schema_version != SUPPORTED_SCHEMA_VERSION {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_schema_version",
        ));
    }

    if !is_valid_sha256_hex(&req.content_hash) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_content_hash",
        ));
    }

    if !is_valid_fuzzy_score(req.fuzzy_score) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_fuzzy_score",
        ));
    }

    let payload = serde_json::to_value(&req)
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal_error"))?;

    let job = Job {
        id: req.job_id.clone(),
        payload,
    };

    let inserted = state.store.enqueue(&job).await.map_err(|err| {
        error!(job_id = %req.job_id, error = %err, "failed to enqueue job");
        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "store_error")
    })?;

    if inserted {
        state.wake.notify_one();
        info!(job_id = %req.job_id, status = "pending");
        return Ok((
            StatusCode::ACCEPTED,
            Json(SubmitJobResponse {
                job_id: req.job_id,
                status: JobStatus::Pending,
            }),
        ));
    }

    let existing = state.store.get_job(&req.job_id).await.map_err(|err| {
        error!(job_id = %req.job_id, error = %err, "failed to read existing job");
        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "store_error")
    })?;

    let Some(existing) = existing else {
        error!(job_id = %req.job_id, "duplicate enqueue missing existing job");
        return Err(ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "store_error",
        ));
    };

    info!(job_id = %req.job_id, status = status_str(existing.status));
    Ok((
        StatusCode::OK,
        Json(SubmitJobResponse {
            job_id: req.job_id,
            status: existing.status,
        }),
    ))
}

async fn get_job(
    State(state): State<ApiState>,
    Path(job_id): Path<String>,
) -> Result<(StatusCode, Json<JobStatusResponse>), ApiError> {
    let stored = state.store.get_job(&job_id).await.map_err(|err| {
        error!(job_id = %job_id, error = %err, "failed to load job");
        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "store_error")
    })?;

    let Some(stored) = stored else {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "job_not_found"));
    };

    let record_id = extract_string_field(&stored.payload, "record_id");
    let business_id = extract_string_field(&stored.payload, "business_id");

    let (decision, match_confidence, reason_codes, error) = match stored.status {
        JobStatus::Done => match stored.result {
            Some(result) => (
                Some(result.decision),
                Some(result.match_confidence),
                result.reason_codes,
                None,
            ),
            None => (None, None, Vec::new(), None),
        },
        JobStatus::Failed => (None, None, Vec::new(), stored.last_error),
        JobStatus::Pending | JobStatus::Processing => (None, None, Vec::new(), None),
    };

    Ok((
        StatusCode::OK,
        Json(JobStatusResponse {
            job_id: stored.id,
            record_id,
            business_id,
            status: stored.status,
            decision,
            match_confidence,
            reason_codes,
            error,
        }),
    ))
}

async fn post_telemetry(
    State(state): State<ApiState>,
    body: Bytes,
) -> Result<(StatusCode, Json<TelemetryResponse>), ApiError> {
    let req: TelemetryRequest = parse_json_body(&body)?;

    if !req.drift_alerts.is_empty() {
        state
            .alerts
            .record_drift(&req.run_id, &req.source, req.drift_alerts.len());
    }

    info!(run_id = %req.run_id, source = %req.source, "telemetry accepted");
    Ok((
        StatusCode::ACCEPTED,
        Json(TelemetryResponse { status: "accepted" }),
    ))
}

async fn health(
    State(state): State<ApiState>,
) -> Result<(StatusCode, Json<HealthResponse>), ApiError> {
    let counts = state.store.counts().await.map_err(|err| {
        error!(error = %err, "failed to query health counts");
        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "store_error")
    })?;

    Ok((
        StatusCode::OK,
        Json(HealthResponse {
            pending: counts.pending,
            processing: counts.processing,
            done: counts.done,
            failed: counts.failed,
        }),
    ))
}

fn parse_json_body<T: DeserializeOwned>(bytes: &Bytes) -> Result<T, ApiError> {
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "invalid_json"))?;
    serde_json::from_value(value)
        .map_err(|_| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid_payload"))
}

fn is_valid_sha256_hex(value: &str) -> bool {
    value.len() == SHA256_HEX_LEN && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn is_valid_fuzzy_score(score: f64) -> bool {
    score.is_finite() && (MIN_FUZZY_SCORE..=MAX_FUZZY_SCORE).contains(&score)
}

fn extract_string_field(payload: &Value, key: &str) -> String {
    payload
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn status_str(status: JobStatus) -> &'static str {
    match status {
        JobStatus::Pending => "pending",
        JobStatus::Processing => "processing",
        JobStatus::Done => "done",
        JobStatus::Failed => "failed",
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use axum::body::Body;
    use axum::http::{Method, Request, header};
    use http_body_util::BodyExt;
    use serde_json::json;
    use tower::ServiceExt;

    use crate::job::JobResult;
    use crate::store::now_unix_ms;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const VALID_ID_A: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const VALID_ID_B: &str = "ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789";
    const VALID_ID_C: &str = "1111111111111111111111111111111111111111111111111111111111111111";
    const VALID_ID_D: &str = "2222222222222222222222222222222222222222222222222222222222222222";

    fn sample_job_body(job_id: &str, fuzzy_score: f64) -> Value {
        json!({
            "job_id": job_id,
            "schema_version": "1.0",
            "record_id": "rec_10492",
            "business_id": "biz_44821",
            "content_hash": VALID_ID_A,
            "fuzzy_score": fuzzy_score,
            "incoming": {
                "company_hint": "Acme Corp",
                "address": "1 Main St",
                "source": "csv"
            },
            "candidate": {
                "business_name": "Acme Corporation",
                "address": "1 Main Street"
            }
        })
    }

    async fn setup_app() -> Result<(tempfile::TempDir, JobStore, Router), Box<dyn std::error::Error>>
    {
        let dir = tempfile::tempdir()?;
        let store = JobStore::open(dir.path().join("jobs.db")).await?;
        let app = router(
            store.clone(),
            Arc::new(Notify::new()),
            AlertService::log_only(),
        );
        Ok((dir, store, app))
    }

    async fn send_json(
        app: &Router,
        method: Method,
        uri: &str,
        raw_body: String,
    ) -> Result<(StatusCode, String), Box<dyn std::error::Error>> {
        let req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(raw_body))?;
        let resp = app.clone().oneshot(req).await?;
        let status = resp.status();
        let bytes = resp.into_body().collect().await?.to_bytes();
        let text = String::from_utf8(bytes.to_vec())?;
        Ok((status, text))
    }

    async fn send_get(
        app: &Router,
        uri: &str,
    ) -> Result<(StatusCode, String), Box<dyn std::error::Error>> {
        let req = Request::builder()
            .method(Method::GET)
            .uri(uri)
            .body(Body::empty())?;
        let resp = app.clone().oneshot(req).await?;
        let status = resp.status();
        let bytes = resp.into_body().collect().await?.to_bytes();
        let text = String::from_utf8(bytes.to_vec())?;
        Ok((status, text))
    }

    fn expected_job_keys() -> BTreeSet<String> {
        [
            "job_id",
            "record_id",
            "business_id",
            "status",
            "decision",
            "match_confidence",
            "reason_codes",
            "error",
        ]
        .into_iter()
        .map(str::to_string)
        .collect()
    }

    fn json_keys(value: &Value) -> Result<BTreeSet<String>, Box<dyn std::error::Error>> {
        let map = value.as_object().ok_or("expected JSON object")?;
        Ok(map.keys().cloned().collect())
    }

    #[tokio::test]
    async fn post_jobs_accepts_valid_and_duplicate_returns_200() -> TestResult {
        let (_dir, store, app) = setup_app().await?;
        let body = sample_job_body(VALID_ID_A, 0.78).to_string();

        let (status, text) = send_json(&app, Method::POST, "/jobs", body.clone()).await?;
        assert_eq!(status, StatusCode::ACCEPTED);
        let parsed: Value = serde_json::from_str(&text)?;
        assert_eq!(parsed, json!({ "job_id": VALID_ID_A, "status": "pending" }));

        let (dup_status, dup_text) = send_json(&app, Method::POST, "/jobs", body.clone()).await?;
        assert_eq!(dup_status, StatusCode::OK);
        let dup_parsed: Value = serde_json::from_str(&dup_text)?;
        assert_eq!(
            dup_parsed,
            json!({ "job_id": VALID_ID_A, "status": "pending" })
        );

        let claimed = store
            .claim_next(now_unix_ms() + 1_000)
            .await?
            .ok_or("expected claimed job")?;
        store.mark_done(&claimed.job.id, &JobResult::mock()).await?;

        let (after_status, after_text) = send_json(&app, Method::POST, "/jobs", body).await?;
        assert_eq!(after_status, StatusCode::OK);
        let after_parsed: Value = serde_json::from_str(&after_text)?;
        assert_eq!(
            after_parsed,
            json!({ "job_id": VALID_ID_A, "status": "done" })
        );

        store.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn post_jobs_rejects_unknown_fields_and_invalid_json_without_echoing() -> TestResult {
        let (_dir, store, app) = setup_app().await?;

        let mut top_extra = sample_job_body(VALID_ID_A, 0.78);
        if let Some(obj) = top_extra.as_object_mut() {
            obj.insert("extra".to_string(), json!("secret-pii-marker"));
        }
        let (status, text) = send_json(&app, Method::POST, "/jobs", top_extra.to_string()).await?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(!text.contains("secret-pii-marker"));

        let mut nested_extra = sample_job_body(VALID_ID_B, 0.78);
        if let Some(incoming) = nested_extra
            .get_mut("incoming")
            .and_then(Value::as_object_mut)
        {
            incoming.insert("email".to_string(), json!("alice@secret.example"));
        }
        let (status, text) =
            send_json(&app, Method::POST, "/jobs", nested_extra.to_string()).await?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(!text.contains("alice@secret.example"));

        let (bad_status, bad_text) = send_json(
            &app,
            Method::POST,
            "/jobs",
            "{\"secret\":\"do-not-echo".to_string(),
        )
        .await?;
        assert_eq!(bad_status, StatusCode::BAD_REQUEST);
        assert!(!bad_text.contains("do-not-echo"));

        store.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn post_jobs_validates_job_id_and_fuzzy_score_bounds() -> TestResult {
        let (_dir, store, app) = setup_app().await?;

        // Invalid job_ids
        for bad_id in [
            "abc",
            "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0",
        ] {
            let (status, _) = send_json(
                &app,
                Method::POST,
                "/jobs",
                sample_job_body(bad_id, 0.75).to_string(),
            )
            .await?;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        }

        // Score boundaries (inclusive 0.60 and 0.90 accepted; outside rejected)
        let (low_ok, _) = send_json(
            &app,
            Method::POST,
            "/jobs",
            sample_job_body(VALID_ID_A, 0.60).to_string(),
        )
        .await?;
        assert_eq!(low_ok, StatusCode::ACCEPTED);

        let (high_ok, _) = send_json(
            &app,
            Method::POST,
            "/jobs",
            sample_job_body(VALID_ID_B, 0.90).to_string(),
        )
        .await?;
        assert_eq!(high_ok, StatusCode::ACCEPTED);

        for bad_score in [0.5999, 0.9001, -0.5, 1.5] {
            let (status, _) = send_json(
                &app,
                Method::POST,
                "/jobs",
                sample_job_body(VALID_ID_C, bad_score).to_string(),
            )
            .await?;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        }

        // schema_version must be exactly "1.0"
        for bad_version in ["", "0.9", "1.0.0", "2.0"] {
            let mut body = sample_job_body(VALID_ID_C, 0.75);
            if let Some(obj) = body.as_object_mut() {
                obj.insert("schema_version".to_string(), json!(bad_version));
            }
            let (status, text) = send_json(&app, Method::POST, "/jobs", body.to_string()).await?;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
            assert_eq!(
                serde_json::from_str::<Value>(&text)?,
                json!({ "error": "invalid_schema_version" })
            );
        }

        // content_hash must be 64 hex characters
        for bad_hash in [
            "abc",
            "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef0",
        ] {
            let mut body = sample_job_body(VALID_ID_C, 0.75);
            if let Some(obj) = body.as_object_mut() {
                obj.insert("content_hash".to_string(), json!(bad_hash));
            }
            let (status, text) = send_json(&app, Method::POST, "/jobs", body.to_string()).await?;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
            assert_eq!(
                serde_json::from_str::<Value>(&text)?,
                json!({ "error": "invalid_content_hash" })
            );
        }

        // Uppercase 64-char hex content_hash accepted
        let mut upper_hash = sample_job_body(VALID_ID_C, 0.75);
        if let Some(obj) = upper_hash.as_object_mut() {
            obj.insert("content_hash".to_string(), json!(VALID_ID_B));
        }
        let (ok_upper, _) = send_json(&app, Method::POST, "/jobs", upper_hash.to_string()).await?;
        assert_eq!(ok_upper, StatusCode::ACCEPTED);

        store.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn get_job_returns_404_and_exact_fields_for_all_four_statuses() -> TestResult {
        let (_dir, store, app) = setup_app().await?;
        let future = now_unix_ms() + 86_400_000;

        let (not_found, _) = send_get(&app, &format!("/jobs/{VALID_ID_A}")).await?;
        assert_eq!(not_found, StatusCode::NOT_FOUND);

        for id in [VALID_ID_A, VALID_ID_B, VALID_ID_C, VALID_ID_D] {
            let (status, _) = send_json(
                &app,
                Method::POST,
                "/jobs",
                sample_job_body(id, 0.78).to_string(),
            )
            .await?;
            assert_eq!(status, StatusCode::ACCEPTED);
        }

        // Pending (VALID_ID_D remains pending)
        let (status, text) = send_get(&app, &format!("/jobs/{VALID_ID_D}")).await?;
        assert_eq!(status, StatusCode::OK);
        let pending_json: Value = serde_json::from_str(&text)?;
        assert_eq!(json_keys(&pending_json)?, expected_job_keys());
        assert_eq!(
            pending_json,
            json!({
                "job_id": VALID_ID_D,
                "record_id": "rec_10492",
                "business_id": "biz_44821",
                "status": "pending",
                "decision": null,
                "match_confidence": null,
                "reason_codes": [],
                "error": null
            })
        );

        // Processing (with a prior transient last_error that must NOT leak into error field)
        let c1 = store
            .claim_next(future)
            .await?
            .ok_or("expected first job")?;
        store
            .release_for_retry(&c1.job.id, "http_429", now_unix_ms())
            .await?;
        let c1_retry = store
            .claim_next(future)
            .await?
            .ok_or("expected retried first job")?;
        let (status, text) = send_get(&app, &format!("/jobs/{}", c1_retry.job.id)).await?;
        assert_eq!(status, StatusCode::OK);
        let proc_json: Value = serde_json::from_str(&text)?;
        assert_eq!(json_keys(&proc_json)?, expected_job_keys());
        assert_eq!(proc_json["status"], "processing");
        assert_eq!(proc_json["decision"], Value::Null);
        assert_eq!(proc_json["match_confidence"], Value::Null);
        assert_eq!(proc_json["reason_codes"], json!([]));
        assert_eq!(proc_json["error"], Value::Null);

        // Done
        let c2 = store
            .claim_next(future)
            .await?
            .ok_or("expected second job")?;
        store
            .mark_done(
                &c2.job.id,
                &JobResult {
                    decision: Decision::Match,
                    match_confidence: 0.94,
                    reason_codes: vec!["EXACT_NAME".to_string()],
                },
            )
            .await?;
        let (status, text) = send_get(&app, &format!("/jobs/{}", c2.job.id)).await?;
        assert_eq!(status, StatusCode::OK);
        let done_json: Value = serde_json::from_str(&text)?;
        assert_eq!(json_keys(&done_json)?, expected_job_keys());
        assert_eq!(
            done_json,
            json!({
                "job_id": c2.job.id,
                "record_id": "rec_10492",
                "business_id": "biz_44821",
                "status": "done",
                "decision": "MATCH",
                "match_confidence": 0.94,
                "reason_codes": ["EXACT_NAME"],
                "error": null
            })
        );

        // Failed
        let c3 = store
            .claim_next(future)
            .await?
            .ok_or("expected third job")?;
        store.mark_failed(&c3.job.id, "permanent_error").await?;
        let (status, text) = send_get(&app, &format!("/jobs/{}", c3.job.id)).await?;
        assert_eq!(status, StatusCode::OK);
        let failed_json: Value = serde_json::from_str(&text)?;
        assert_eq!(json_keys(&failed_json)?, expected_job_keys());
        assert_eq!(
            failed_json,
            json!({
                "job_id": c3.job.id,
                "record_id": "rec_10492",
                "business_id": "biz_44821",
                "status": "failed",
                "decision": null,
                "match_confidence": null,
                "reason_codes": [],
                "error": "permanent_error"
            })
        );

        // Health counts: 1 pending, 1 processing, 1 done, 1 failed
        let (health_status, health_text) = send_get(&app, "/health").await?;
        assert_eq!(health_status, StatusCode::OK);
        let health_json: Value = serde_json::from_str(&health_text)?;
        assert_eq!(
            health_json,
            json!({
                "pending": 1,
                "processing": 1,
                "done": 1,
                "failed": 1
            })
        );

        store.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn post_telemetry_accepts_valid_and_rejects_raw_records() -> TestResult {
        use std::sync::Mutex;

        use tokio::net::TcpListener;

        use crate::alerts::WebhookConfig;
        use crate::config::WebhookFormat;

        let dir = tempfile::tempdir()?;
        let store = JobStore::open(dir.path().join("jobs.db")).await?;

        let received = Arc::new(Mutex::new(Vec::<Value>::new()));
        let rec_clone = Arc::clone(&received);
        let hook_app = Router::new().route(
            "/hook",
            post(move |body: Bytes| {
                let rec = Arc::clone(&rec_clone);
                async move {
                    if let Ok(v) = serde_json::from_slice::<Value>(&body) {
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
            queue_capacity: 8,
            timeout: std::time::Duration::from_secs(2),
            retry_delay: std::time::Duration::from_millis(5),
        })?;
        let app = router(store.clone(), Arc::new(Notify::new()), alerts.clone());

        let valid = json!({
            "run_id": "run_001",
            "source": "csv",
            "pulled": 100,
            "inserted": 90,
            "skipped_duplicates": 8,
            "malformed": 2,
            "null_rate": { "address": 0.05 },
            "drift_alerts": [{ "field": "address", "delta": 0.12, "secret": "do-not-leak" }],
            "duration_ms": 420
        });
        let (status, _) = send_json(&app, Method::POST, "/telemetry", valid.to_string()).await?;
        assert_eq!(status, StatusCode::ACCEPTED);

        let with_records = json!({
            "run_id": "run_002",
            "source": "csv",
            "pulled": 1,
            "inserted": 1,
            "skipped_duplicates": 0,
            "malformed": 0,
            "null_rate": 0.0,
            "drift_alerts": [],
            "duration_ms": 10,
            "records": [{ "email": "private-pii@example.com" }]
        });
        let (bad_status, bad_text) =
            send_json(&app, Method::POST, "/telemetry", with_records.to_string()).await?;
        assert_eq!(bad_status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(!bad_text.contains("private-pii@example.com"));

        drop(app);
        drop(alerts);
        alert_worker.finish().await;
        hook_server.abort();
        store.close().await;

        let captured = received.lock().unwrap_or_else(|p| p.into_inner());
        assert_eq!(captured.len(), 1);
        assert_eq!(
            captured[0],
            json!({
                "event": "drift_detected",
                "run_id": "run_001",
                "source": "csv",
                "alert_count": 1
            })
        );
        assert!(!captured[0].to_string().contains("do-not-leak"));
        Ok(())
    }

    #[tokio::test]
    async fn post_jobs_accepts_nullable_incoming_fields_per_raw_record_contract() -> TestResult {
        let (_dir, store, app) = setup_app().await?;

        let mut nullable = sample_job_body(VALID_ID_A, 0.78);
        if let Some(incoming) = nullable.get_mut("incoming").and_then(Value::as_object_mut) {
            incoming.insert("company_hint".to_string(), Value::Null);
            incoming.insert("address".to_string(), Value::Null);
            incoming.insert("source".to_string(), json!("public_permits"));
        }
        let (status, text) = send_json(&app, Method::POST, "/jobs", nullable.to_string()).await?;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(
            serde_json::from_str::<Value>(&text)?,
            json!({ "job_id": VALID_ID_A, "status": "pending" })
        );

        let mut missing_hint = sample_job_body(VALID_ID_B, 0.78);
        if let Some(incoming) = missing_hint
            .get_mut("incoming")
            .and_then(Value::as_object_mut)
        {
            incoming.remove("company_hint");
        }
        let (missing_status, missing_text) =
            send_json(&app, Method::POST, "/jobs", missing_hint.to_string()).await?;
        assert_eq!(missing_status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(
            serde_json::from_str::<Value>(&missing_text)?,
            json!({ "error": "invalid_payload" })
        );

        store.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn post_telemetry_accepts_exact_m1_run_telemetry_shape() -> TestResult {
        use std::sync::Mutex;

        use tokio::net::TcpListener;

        use crate::alerts::WebhookConfig;
        use crate::config::WebhookFormat;

        let dir = tempfile::tempdir()?;
        let store = JobStore::open(dir.path().join("jobs.db")).await?;

        let received = Arc::new(Mutex::new(Vec::<Value>::new()));
        let rec_clone = Arc::clone(&received);
        let hook_app = Router::new().route(
            "/hook",
            post(move |body: Bytes| {
                let rec = Arc::clone(&rec_clone);
                async move {
                    if let Ok(v) = serde_json::from_slice::<Value>(&body) {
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
            queue_capacity: 8,
            timeout: Duration::from_secs(2),
            retry_delay: Duration::from_millis(5),
        })?;
        let app = router(store.clone(), Arc::new(Notify::new()), alerts.clone());

        // Exact shape emitted by m1_ingestion_rust::models::RunTelemetry.
        let m1_telemetry = json!({
            "run_id": "run-public_permits-1735820000000000000",
            "source": "public_permits",
            "pulled": 50,
            "inserted": 45,
            "skipped_duplicates": 3,
            "malformed": 2,
            "null_rate": 0.35,
            "drift_alerts": [
                { "kind": "zero_records", "source": "public_permits" },
                {
                    "kind": "volume_drop",
                    "source": "public_permits",
                    "current_count": 50,
                    "baseline_avg": 200.0,
                    "drop_pct": 75.0
                },
                {
                    "kind": "null_rate_spike",
                    "source": "public_permits",
                    "current_null_rate": 0.35,
                    "baseline_null_rate": 0.05
                }
            ],
            "duration_ms": 142
        });

        let (status, _) =
            send_json(&app, Method::POST, "/telemetry", m1_telemetry.to_string()).await?;
        assert_eq!(status, StatusCode::ACCEPTED);

        drop(app);
        drop(alerts);
        alert_worker.finish().await;
        hook_server.abort();
        store.close().await;

        let captured = received.lock().unwrap_or_else(|p| p.into_inner());
        assert_eq!(captured.len(), 1);
        assert_eq!(
            captured[0],
            json!({
                "event": "drift_detected",
                "run_id": "run-public_permits-1735820000000000000",
                "source": "public_permits",
                "alert_count": 3
            })
        );
        assert!(!captured[0].to_string().contains("baseline_avg"));
        Ok(())
    }

    #[tokio::test]
    async fn slow_idle_http_client_cannot_block_shutdown_forever() -> TestResult {
        use tokio::io::AsyncWriteExt;
        use tokio::net::{TcpListener, TcpStream};
        use tokio::time::Instant;
        use tokio_util::sync::CancellationToken;

        let (_dir, store, app) = setup_app().await?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let shutdown = CancellationToken::new();
        let server_shutdown = shutdown.clone();
        let server_task = tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(server_shutdown.cancelled_owned())
                .await
        });

        // Open a partial HTTP request and hold it open without finishing or closing.
        let mut client = TcpStream::connect(addr).await?;
        client
            .write_all(b"POST /jobs HTTP/1.1\r\nHost: localhost\r\nContent-Length: 100\r\n\r\n{")
            .await?;

        let start = Instant::now();
        shutdown.cancel();
        let ok = finish_server_shutdown(server_task, Duration::from_millis(80)).await;
        assert!(ok);
        assert!(start.elapsed() < Duration::from_millis(500));

        drop(client);
        store.close().await;
        Ok(())
    }
}
