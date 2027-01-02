# Module 2: Async Worker Queue, Rate Limiter, and Alerting Gateway

A Rust service (`worker`) built with `tokio`, `axum`, `sqlx` (SQLite in WAL mode), `reqwest` (`native-tls` via Windows Schannel), `tracing`, `serde`, and `thiserror`.

> **Important caveats**
> - **At-least-once call semantics**: An outbound call to Module 5 can repeat if the process crashes or is killed after Module 5 succeeds but before `mark_done` commits to SQLite. Send/honor the `Idempotency-Key` header (`job_id`) on Module 5.
> - **Module 5 contract mismatch (analyzed)**: `akilradheswar/m5-llm-orchestrator` was analyzed read-only (see [M5_INTEGRATION_ANALYSIS.md](M5_INTEGRATION_ANALYSIS.md)). It currently has **no HTTP server** and exposes an intent-classification schema (`intent`/`summary`/`category`), not the entity-resolution `MATCH`/`NO_MATCH`/`UNKNOWN` contract. A thin HTTP adapter contract for Akil is documented in [M5_INTEGRATION_ANALYSIS.md](M5_INTEGRATION_ANALYSIS.md).
> - **Slack was never tested for real**: Webhook delivery (both `slack` and `json` formats) has only been verified against fake local HTTP servers (`ALERT_WEBHOOK_URL` was not set).
> - **`contracts/contracts.json` & Module 1 verified**: `IncomingData` accepts `null` for `company_hint` and `address` per `RawRecord`, and `POST /telemetry` is tested against `m1_ingestion_rust::models::RunTelemetry` (see [NOTES.md](NOTES.md)).

## Architecture

- `src/job.rs` — `Job`, `JobStatus` (`pending`, `processing`, `done`, `failed`), `Decision` (`MATCH`, `NO_MATCH`, `UNKNOWN`), `JobResult`.
- `src/error.rs` — `JobError` with `is_retryable()` and privacy-safe short error codes (`http_429`, `http_<status>`, `timeout`, `connection_refused`, `invalid_response`, `permanent_error`).
- `src/store.rs` — SQLite WAL store (`synchronous=FULL`, `busy_timeout=5s`), atomic `claim_next` / `claim_next_from`, `release_unstarted`, `recover_interrupted` (returning `failed_job_ids`), `counts`, and automatic `result` column upgrade for older DBs.
- `src/rate_limit.rs` — reservation-based shared async token bucket (`acquire()` never holds a lock while sleeping).
- `src/retry.rs` — overflow-safe exponential backoff (`base * 2^(attempts-1)`), `0–25%` jitter (floored), cap, and `Retry-After` floor (even above the cap).
- `src/worker.rs` — concurrency-capped pool (`Semaphore`), rate limit + timeout per attempt, panic isolation (`handler_panicked`), `max_records_per_run` without stranding retries or touching unstarted jobs, drain and service modes, and `CancellationToken` shutdown.
- `src/handler.rs` & `src/http_handler.rs` — `JobHandler` trait, scripted `MockHandler`, and `HttpHandler` (no redirects, no system proxy, `Idempotency-Key`, strict confidence validation, maps `MANUAL_REVIEW` to `UNKNOWN`).
- `src/alerts.rs` — log-first, non-blocking (`try_send`) alert service and background webhook task (`5s` timeout, `3` tries, no redirects, 5-failure individual cap + idle summary, `> 20%` failure-rate alert after `20` finished jobs).
- `src/api.rs` — `axum` endpoints with `deny_unknown_fields`, raw-`Bytes` parsing (error responses never echo request bodies), and bounded HTTP shutdown.
- `src/config.rs` & `src/main.rs` — environment variable loading, startup validation, `LLM_SERVICE_URL` / `ALERT_WEBHOOK_URL` redaction, worker supervision, and double Ctrl+C shutdown.

## Settings (Environment Variables)

Invalid values stop startup with a clear error message and nonzero exit code.

| Variable | Default | Notes |
|---|---|---|
| `CONCURRENCY` | `4` | Must be `> 0` |
| `REQUESTS_PER_SECOND` | `1` | Must be `> 0` |
| `BURST` | `1` | Must be `> 0` |
| `MAX_RETRIES` | `2` | `0` allowed (`max_retries + 1` total attempts) |
| `MAX_RECORDS_PER_RUN` | `1000` | Must be `> 0`; unstarted jobs stay `pending` |
| `REQUEST_TIMEOUT_MS` | `60000` | Must be `> 0` |
| `BACKOFF_BASE_MS` | `1000` | Must be `> 0` |
| `BACKOFF_MAX_MS` | `60000` | Must be `> 0` and `>= BACKOFF_BASE_MS` |
| `BIND_ADDR` | `127.0.0.1:8080` | Valid `host:port` socket address |
| `DB_PATH` | `jobs.db` | Non-empty path; created if missing |
| `HANDLER` | `http` | `http` or `mock` (no automatic fallback to `mock`) |
| `LLM_SERVICE_URL` | none | Required `http://` or `https://` URL when `HANDLER=http`; never logged |
| `ALERT_WEBHOOK_URL` | none | Optional `http://` or `https://` URL; never logged (warns and logs-only if unset) |
| `ALERT_WEBHOOK_FORMAT` | `slack` | `slack` (`{"text": "..."}`) or `json` |

## PowerShell Commands

### Build, Lint, and Test

```powershell
cd E:\ai-test-module
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo test
```

### Run with Mock Handler

```powershell
$env:HANDLER = "mock"
$env:DB_PATH = "jobs.db"
$env:BIND_ADDR = "127.0.0.1:8080"
cargo run
```

### Run with Module 5 HTTP Handler

```powershell
$env:HANDLER = "http"
$env:LLM_SERVICE_URL = "http://127.0.0.1:9000/match"
$env:DB_PATH = "jobs.db"
$env:BIND_ADDR = "127.0.0.1:8080"
# Optional:
# $env:ALERT_WEBHOOK_URL = "https://hooks.slack.com/services/REPLACE/ME/HERE"
# $env:ALERT_WEBHOOK_FORMAT = "slack"
cargo run
```

### Submit, Read, Telemetry, and Health Checks

```powershell
$jobId = "a" * 64
$body = @{
    job_id = $jobId
    schema_version = "1.0"
    record_id = "rec_10492"
    business_id = "biz_44821"
    content_hash = "b" * 64
    fuzzy_score = 0.78
    incoming = @{
        company_hint = "Acme Corp"
        address = "1 Main St"
        source = "csv"
    }
    candidate = @{
        business_name = "Acme Corporation"
        address = "1 Main Street"
    }
} | ConvertTo-Json -Depth 5

Invoke-RestMethod -Method Post -Uri "http://127.0.0.1:8080/jobs" -ContentType "application/json" -Body $body
Invoke-RestMethod -Method Get  -Uri "http://127.0.0.1:8080/jobs/$jobId"
Invoke-RestMethod -Method Get  -Uri "http://127.0.0.1:8080/health"

$telemetry = @{
    run_id = "run_001"
    source = "csv"
    pulled = 100
    inserted = 90
    skipped_duplicates = 8
    malformed = 2
    null_rate = @{ address = 0.05 }
    drift_alerts = @()
    duration_ms = 420
} | ConvertTo-Json -Depth 5

Invoke-RestMethod -Method Post -Uri "http://127.0.0.1:8080/telemetry" -ContentType "application/json" -Body $telemetry
```

### Graceful Shutdown (Windows)

- Press `Ctrl+C` once: stops accepting requests and claiming new jobs/retries, releases claimed-but-unsent jobs back to `pending` (restoring `attempts`), lets in-flight calls finish, flushes alerts (up to `5s`), bounds slow HTTP clients (`5s`), closes SQLite, and exits `0`. *(Verified with real Win32 console `Ctrl+C`.)*
- Press `Ctrl+C` a second time: exits immediately with code `130`; any `processing` rows are recovered at the next startup. *(Verified with real Win32 console double `Ctrl+C` during alert flush.)*

## HTTP API Summary

- **`POST /jobs`** — requires the exact 8-field payload (unknown fields rejected with `422`), `job_id` of 64 ASCII hex chars (`422`), `schema_version` of `"1.0"` (`422`), `content_hash` of 64 ASCII hex chars (`422`), `incoming.company_hint` and `incoming.address` present as string or `null` (matching `contracts/contracts.json` `RawRecord`), and `fuzzy_score` in `0.60..=0.90` inclusive (`422`). Returns `202` for new jobs and `200` (unchanged) for duplicate `job_id`. Response: `{"job_id": "...", "status": "..."}`.
- **`GET /jobs/{job_id}`** — returns `404` if unknown, or exactly:
  ```json
  {
    "job_id": "...",
    "record_id": "...",
    "business_id": "...",
    "status": "pending|processing|done|failed",
    "decision": null,
    "match_confidence": null,
    "reason_codes": [],
    "error": null
  }
  ```
  `decision`, `match_confidence`, and `reason_codes` are populated only when `status` is `done`. `error` is populated only when `status` is `failed`.
- **`POST /telemetry`** — accepts `run_id`, `source`, `pulled`, `inserted`, `skipped_duplicates`, `malformed`, `null_rate`, `drift_alerts`, `duration_ms` (unknown fields / raw records rejected with `422`). Non-empty `drift_alerts` triggers a privacy-safe alert (`run_id`, `source`, `alert_count`). Returns `202`.
- **`GET /health`** — returns `{"pending": 0, "processing": 0, "done": 0, "failed": 0}`.

## Privacy Guarantees

- Job logs emit only `job_id`, `status`, `latency_ms`, and `decision`.
- Stored `last_error` values and alert payloads use short codes and counts only — never request payloads, response bodies, panic messages, `LLM_SERVICE_URL`, or `ALERT_WEBHOOK_URL`.
- HTTP error responses return static codes (`invalid_json`, `invalid_payload`, `invalid_job_id`, `invalid_schema_version`, `invalid_content_hash`, `invalid_fuzzy_score`, `job_not_found`, `store_error`).
