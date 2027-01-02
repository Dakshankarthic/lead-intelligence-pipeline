use std::collections::HashMap;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, Method, Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio::time::{Instant, sleep};
use tower::ServiceExt;

use worker::alerts::{AlertService, WebhookConfig};
use worker::api;
use worker::config::{Config, WebhookFormat};
use worker::http_handler::HttpHandler;
use worker::job::Job;
use worker::store::{JobStore, StatusCounts};
use worker::worker::WorkerPool;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn hex_id(ch: char) -> String {
    std::iter::repeat_n(ch, 64).collect()
}

fn job_payload(job_id: &str, record_id: &str) -> Value {
    json!({
        "job_id": job_id,
        "schema_version": "1.0",
        "record_id": record_id,
        "business_id": "biz_44821",
        "content_hash": job_id,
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
    })
}

fn json_response(status: StatusCode, body: &str) -> Response {
    let mut resp = (status, body.to_string()).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    resp
}

struct ChildGuard(Option<Child>);

impl ChildGuard {
    fn kill_and_wait(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.kill_and_wait();
    }
}

fn free_local_addr() -> Result<String, Box<dyn std::error::Error>> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    Ok(addr.to_string())
}

#[derive(Clone)]
struct Burst429State {
    calls: Arc<Mutex<HashMap<String, u32>>>,
}

async fn burst_429_handler(State(state): State<Burst429State>, headers: HeaderMap) -> Response {
    let id = headers
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let count = {
        let mut map = state.calls.lock().unwrap_or_else(|p| p.into_inner());
        let entry = map.entry(id).or_insert(0);
        *entry += 1;
        *entry
    };

    if count == 1 {
        let mut resp = json_response(StatusCode::TOO_MANY_REQUESTS, "");
        resp.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("0"));
        resp
    } else {
        json_response(
            StatusCode::OK,
            r#"{"decision":"MATCH","match_confidence":0.91,"reason_codes":["EXACT_NAME"]}"#,
        )
    }
}

#[tokio::test]
async fn burst_of_429s_recovers_and_loses_no_jobs() -> TestResult {
    let state = Burst429State {
        calls: Arc::new(Mutex::new(HashMap::new())),
    };
    let app = Router::new()
        .route("/match", post(burst_429_handler))
        .with_state(state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let llm_addr = listener.local_addr()?;
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let dir = tempfile::tempdir()?;
    let store = JobStore::open(dir.path().join("jobs.db")).await?;
    let ids: Vec<String> = ['1', '2', '3', '4', '5'].into_iter().map(hex_id).collect();
    for (i, id) in ids.iter().enumerate() {
        store
            .enqueue(&Job {
                id: id.clone(),
                payload: job_payload(id, &format!("rec_{i}")),
            })
            .await?;
    }

    let config = Config {
        concurrency: 4,
        requests_per_second: 100,
        burst: 10,
        max_retries: 2,
        request_timeout_ms: 2_000,
        backoff_base_ms: 10,
        backoff_max_ms: 50,
        max_records_per_run: 100,
    };
    let handler = HttpHandler::new(format!("http://{llm_addr}/match"), Duration::from_secs(2))?;
    let pool = WorkerPool::new(store.clone(), handler, config)?;
    pool.run_drain().await?;

    assert_eq!(
        store.counts().await?,
        StatusCounts {
            done: 5,
            ..StatusCounts::default()
        }
    );
    let calls = state
        .calls
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    for id in &ids {
        assert_eq!(calls.get(id).copied(), Some(2));
    }

    server.abort();
    store.close().await;
    Ok(())
}

#[derive(Clone)]
struct MixedBatchState {
    calls: Arc<Mutex<HashMap<String, u32>>>,
}

async fn mixed_batch_handler(State(state): State<MixedBatchState>, headers: HeaderMap) -> Response {
    let id = headers
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let count = {
        let mut map = state.calls.lock().unwrap_or_else(|p| p.into_inner());
        let entry = map.entry(id.clone()).or_insert(0);
        *entry += 1;
        *entry
    };

    if id == hex_id('a') {
        json_response(
            StatusCode::OK,
            r#"{"decision":"MATCH","match_confidence":0.95,"reason_codes":["EXACT"]}"#,
        )
    } else if id == hex_id('b') {
        json_response(
            StatusCode::OK,
            r#"{"decision":"NO_MATCH","match_confidence":0.10,"reason_codes":["DIFF"]}"#,
        )
    } else if id == hex_id('c') {
        json_response(
            StatusCode::OK,
            r#"{"decision":"UNKNOWN","reason_codes":["AMBIGUOUS"]}"#,
        )
    } else if id == hex_id('d') {
        if count == 1 {
            let mut resp = json_response(StatusCode::TOO_MANY_REQUESTS, "");
            resp.headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("0"));
            resp
        } else {
            json_response(
                StatusCode::OK,
                r#"{"decision":"MATCH","match_confidence":0.88,"reason_codes":["RETRY_OK"]}"#,
            )
        }
    } else if id == hex_id('e') {
        json_response(StatusCode::BAD_REQUEST, "permanent")
    } else {
        json_response(StatusCode::SERVICE_UNAVAILABLE, "down")
    }
}

#[tokio::test]
async fn mixed_batch_counts_add_up_with_webhook_down() -> TestResult {
    let state = MixedBatchState {
        calls: Arc::new(Mutex::new(HashMap::new())),
    };
    let app = Router::new()
        .route("/match", post(mixed_batch_handler))
        .with_state(state);
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let llm_addr = listener.local_addr()?;
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // Bind and immediately drop a port so the webhook target is down.
    let dead_hook_addr = free_local_addr()?;
    let (alerts, alert_worker) = AlertService::with_webhook(WebhookConfig {
        url: format!("http://{dead_hook_addr}/hook"),
        format: WebhookFormat::Slack,
        queue_capacity: 16,
        timeout: Duration::from_millis(80),
        retry_delay: Duration::from_millis(5),
    })?;

    let dir = tempfile::tempdir()?;
    let store = JobStore::open(dir.path().join("jobs.db")).await?;
    let api_app = api::router(
        store.clone(),
        Arc::new(tokio::sync::Notify::new()),
        alerts.clone(),
    );

    let chars = ['a', 'b', 'c', 'd', 'e', 'f'];
    for (i, ch) in chars.iter().enumerate() {
        let id = hex_id(*ch);
        let req = Request::builder()
            .method(Method::POST)
            .uri("/jobs")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                job_payload(&id, &format!("rec_{i}")).to_string(),
            ))?;
        let resp = api_app.clone().oneshot(req).await?;
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
    }

    let config = Config {
        concurrency: 3,
        requests_per_second: 100,
        burst: 10,
        max_retries: 2,
        request_timeout_ms: 2_000,
        backoff_base_ms: 10,
        backoff_max_ms: 50,
        max_records_per_run: 100,
    };
    let handler = HttpHandler::new(format!("http://{llm_addr}/match"), Duration::from_secs(2))?;
    let pool = WorkerPool::with_alerts(store.clone(), handler, config, alerts.clone())?;
    pool.run_drain().await?;

    let counts = store.counts().await?;
    assert_eq!(
        counts.pending + counts.processing + counts.done + counts.failed,
        chars.len() as u64
    );
    assert_eq!(counts.done, 4);
    assert_eq!(counts.failed, 2);
    assert_eq!(counts.pending, 0);
    assert_eq!(counts.processing, 0);

    let permanent = store.get_job(&hex_id('e')).await?.ok_or("expected e")?;
    assert_eq!(permanent.attempts, 1);
    assert_eq!(permanent.last_error.as_deref(), Some("http_400"));

    let exhausted = store.get_job(&hex_id('f')).await?.ok_or("expected f")?;
    assert_eq!(exhausted.attempts, 3);
    assert_eq!(
        exhausted.last_error.as_deref(),
        Some("max_retries_exhausted:http_503")
    );

    drop(api_app);
    drop(pool);
    drop(alerts);
    let _ = alert_worker
        .finish_with_timeout(Duration::from_millis(120))
        .await;
    server.abort();
    store.close().await;
    Ok(())
}

#[derive(Clone)]
struct CrashServerState {
    calls: Arc<Mutex<HashMap<String, u32>>>,
    stall_id: String,
    stall_started: Arc<Notify>,
}

async fn crash_server_handler(
    State(state): State<CrashServerState>,
    headers: HeaderMap,
    _body: Bytes,
) -> Response {
    let id = headers
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let count = {
        let mut map = state.calls.lock().unwrap_or_else(|p| p.into_inner());
        let entry = map.entry(id.clone()).or_insert(0);
        *entry += 1;
        *entry
    };

    if id == state.stall_id && count == 1 {
        state.stall_started.notify_one();
        sleep(Duration::from_secs(10)).await;
    }

    json_response(
        StatusCode::OK,
        r#"{"decision":"MATCH","match_confidence":0.94,"reason_codes":["EXACT_NAME"]}"#,
    )
}

fn spawn_worker_process(
    db_path: &str,
    bind_addr: &str,
    llm_url: &str,
) -> Result<ChildGuard, Box<dyn std::error::Error>> {
    let child = Command::new(env!("CARGO_BIN_EXE_worker"))
        .env("HANDLER", "http")
        .env("LLM_SERVICE_URL", llm_url)
        .env("DB_PATH", db_path)
        .env("BIND_ADDR", bind_addr)
        .env("CONCURRENCY", "1")
        .env("REQUESTS_PER_SECOND", "50")
        .env("BURST", "10")
        .env("MAX_RETRIES", "2")
        .env("REQUEST_TIMEOUT_MS", "5000")
        .env("BACKOFF_BASE_MS", "20")
        .env("BACKOFF_MAX_MS", "100")
        .env_remove("ALERT_WEBHOOK_URL")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(ChildGuard(Some(child)))
}

async fn wait_for_health(client: &reqwest::Client, base_url: &str) -> TestResult {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(resp) = client.get(format!("{base_url}/health")).send().await
            && resp.status().is_success()
        {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err("timed out waiting for worker /health".into());
        }
        sleep(Duration::from_millis(25)).await;
    }
}

#[tokio::test]
async fn real_crash_mid_batch_recovers_without_redoing_done_jobs() -> TestResult {
    let ids: Vec<String> = ['1', '2', '3', '4', '5'].into_iter().map(hex_id).collect();
    let stall_started = Arc::new(Notify::new());
    let state = CrashServerState {
        calls: Arc::new(Mutex::new(HashMap::new())),
        stall_id: ids[2].clone(),
        stall_started: Arc::clone(&stall_started),
    };
    let llm_app = Router::new()
        .route("/match", post(crash_server_handler))
        .with_state(state.clone());
    let llm_listener = TcpListener::bind("127.0.0.1:0").await?;
    let llm_addr = llm_listener.local_addr()?;
    let llm_url = format!("http://{llm_addr}/match");
    let llm_server = tokio::spawn(async move {
        let _ = axum::serve(llm_listener, llm_app).await;
    });

    let dir = tempfile::tempdir()?;
    let db_path = dir.path().join("crash.db");
    let db_path_str = db_path.to_string_lossy().to_string();
    let bind_addr = free_local_addr()?;
    let api_base = format!("http://{bind_addr}");

    // Seed all 5 jobs directly before starting child 1 so claim order (1..5) is deterministic.
    {
        let seed_store = JobStore::open(&db_path).await?;
        for (i, id) in ids.iter().enumerate() {
            seed_store
                .enqueue(&Job {
                    id: id.clone(),
                    payload: job_payload(id, &format!("rec_{i}")),
                })
                .await?;
            sleep(Duration::from_millis(2)).await;
        }
        seed_store.close().await;
    }

    let client = reqwest::Client::builder().no_proxy().build()?;

    // Start child 1 and wait until jobs 1 & 2 are done and job 3 is stalled mid-flight.
    let mut child1 = spawn_worker_process(&db_path_str, &bind_addr, &llm_url)?;
    wait_for_health(&client, &api_base).await?;
    tokio::time::timeout(Duration::from_secs(5), stall_started.notified()).await?;

    // Double-check jobs 1 & 2 are already committed as done before hard-killing child 1.
    for done_id in &ids[..2] {
        let resp: Value = client
            .get(format!("{api_base}/jobs/{done_id}"))
            .send()
            .await?
            .json()
            .await?;
        assert_eq!(resp["status"], "done");
    }

    // Hard crash: kill only child 1 that this test started.
    child1.kill_and_wait();

    // Restart child 2 on the exact same DB file and wait for all 5 jobs to finish.
    let mut child2 = spawn_worker_process(&db_path_str, &bind_addr, &llm_url)?;
    wait_for_health(&client, &api_base).await?;

    let deadline = Instant::now() + Duration::from_secs(5);
    let final_health: Value = loop {
        let health: Value = client
            .get(format!("{api_base}/health"))
            .send()
            .await?
            .json()
            .await?;
        if health["done"] == 5 {
            break health;
        }
        if Instant::now() >= deadline {
            return Err(format!("timed out waiting for recovery, health={health}").into());
        }
        sleep(Duration::from_millis(25)).await;
    };

    child2.kill_and_wait();
    llm_server.abort();

    assert_eq!(
        final_health,
        json!({
            "pending": 0,
            "processing": 0,
            "done": 5,
            "failed": 0
        })
    );

    let calls = state.calls.lock().unwrap_or_else(|p| p.into_inner());
    // Jobs 1 & 2 were done before the crash and must never be redone.
    assert_eq!(calls.get(&ids[0]).copied(), Some(1));
    assert_eq!(calls.get(&ids[1]).copied(), Some(1));
    // Job 3 was interrupted mid-flight and recovered on restart.
    assert_eq!(calls.get(&ids[2]).copied(), Some(2));
    // Jobs 4 & 5 were pending and ran once after restart.
    assert_eq!(calls.get(&ids[3]).copied(), Some(1));
    assert_eq!(calls.get(&ids[4]).copied(), Some(1));

    Ok(())
}
