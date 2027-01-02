# Module 2 Assumptions & Notes

## Stage 1 (Worker Pool)

- **Repository move postponed**: Stage 0 items 2–6 of `MODULE2_PLAN.md` are postponed; work continues standalone in `E:\ai-test-module` on branch `master`.
- **Privacy rule interpretation**:
  - Job logs emit only `job_id`, `status`, `latency_ms`, and `decision` (never payloads, response bodies, or panic messages).
  - Error strings stored in `last_error` use short codes only: `http_429`, `http_<status>`, `timeout`, `permanent_error`, `handler_panicked`, `handler_cancelled`, `interrupted_max_attempts`, and `max_retries_exhausted:<code>`.
  - `JobError::code()` maps `Permanent(_)` to `"permanent_error"` so raw text passed into `Permanent` cannot leak PII into `last_error`.
- **Schema upgrade**: `JobStore::open()` checks `PRAGMA table_info(jobs)` and runs `ALTER TABLE jobs ADD COLUMN result TEXT` if opening a pre-Stage-1 SQLite file that lacks the `result` column.
- **Latency measurement**: `latency_ms` measures handler attempt execution time (starting after the rate-limiter wait).
- **Mock handler**: `MockHandler::succeeding()` returns `UNKNOWN`, `0.0`, `["MOCK_HANDLER"]` (matching Stage 3's mock contract). `main.rs` logs a warning when running with it and uses `jobs.db` (ignored by `*.db*` in `.gitignore`) so repeated `cargo run` executions show persistence and duplicate-enqueue ignoring.
- **Settings scope**: `Config` currently holds defaults for Stage 1 settings (`concurrency: 4`, `requests_per_second: 1`, `burst: 1`, `max_retries: 2`, `request_timeout_ms: 60_000`, `backoff_base_ms: 1000`, `backoff_max_ms: 60_000`, `max_records_per_run: 1000`). Environment variable loading and Stages 2–5 settings (`BIND_ADDR`, `DB_PATH`, `HANDLER`, `LLM_SERVICE_URL`, `ALERT_WEBHOOK_URL`, `ALERT_WEBHOOK_FORMAT`) are deferred to their stages.
- **Panic isolation & database errors**: Each handler attempt runs inside an inner `tokio::spawn` wrapping `tokio::time::timeout`. If it panics, `JoinError::is_panic()` catches it without reading or logging the panic payload, and the job is marked `failed` with `"handler_panicked"`. Database errors from worker tasks are propagated immediately via `JoinSet` (never ignored); any sibling in-flight jobs remain `processing` and are recovered by `recover_interrupted` on the next startup.
- **At-least-once repeat caveat**: If the process crashes after a handler call succeeds but before `mark_done` commits to SQLite, `recover_interrupted` will re-queue the job and the call can repeat.
- **Service mode wakeup**: `WorkerPool::wake_handle()` returns an `Arc<Notify>` so future HTTP enqueue paths can wake `run_service()` immediately; a calm fallback poll interval (`1s`) handles out-of-band DB inserts without busy looping.
- **Local build environment**: `cargo` (`C:\Users\visha\.cargo\bin`) and Visual Studio 2019 Build Tools (`vcvars64.bat`) are activated temporarily per command; no certificate, Cargo config, or system settings were modified.

## Stage 2 (HTTP API)

- **`contracts.json` unavailable**: `/telemetry` assumes `run_id` and `source` are strings; `pulled`, `inserted`, `skipped_duplicates`, `malformed`, and `duration_ms` are unsigned integers (`u64`); `null_rate` is any JSON value; `drift_alerts` is an array (`Vec<Value>`). Unknown fields (including raw records) are rejected with `422`.
- **`POST /jobs` validation**: Rejects unknown fields at both top level and inside `incoming`/`candidate`. `job_id` and `content_hash` must be 64 ASCII hex characters (uppercase or lowercase); `schema_version` must be `"1.0"`; `fuzzy_score` must be finite and within `0.60..=0.90` inclusive.
- **Error body privacy**: Handlers deserialize raw `Bytes` with `serde_json::from_slice` and return static short error codes (`invalid_json`, `invalid_payload`, `invalid_job_id`, `invalid_schema_version`, `invalid_content_hash`, `invalid_fuzzy_score`, `job_not_found`, `store_error`), never echoing request bodies or serde messages.
- **`GET /jobs/{job_id}` fields**: Returns exactly the 8 contract fields. `record_id` and `business_id` are read from the stored job payload JSON (falling back to `""` only for legacy pre-Stage-2 rows). `error` is returned only when `status` is `failed`; `decision`, `match_confidence`, and `reason_codes` are populated only when `status` is `done`.
- **Telemetry drift alerts**: Non-empty `drift_alerts` logs only a warning with `run_id`, `source`, and `drift_alert_count`. Webhook delivery is deferred to Stage 4.
- **`HANDLER` default & startup**: Per the settings table, `HANDLER` defaults to `http`. Until Stage 3 adds the HTTP handler, starting without `HANDLER=mock` stops at startup with a clear error message and nonzero exit code.
- **Worker supervision**: `main.rs` runs the worker pool in service mode beside `axum::serve`. If the worker exits (with an error, panic, or unexpectedly), the API server stops immediately and the process exits nonzero.
- **`BIND_ADDR` and `DB_PATH`**: Default to `127.0.0.1:8080` and `jobs.db`, overridable by environment variables.
- **HTTP tests**: Use `tower::ServiceExt::oneshot` against temporary SQLite files (no real API calls or open network ports).

## Stage 3 (Calling Module 5 — Unconfirmed Contract)

- **Module 5 code unavailable**: Request/response shape follows `MODULE2_PLAN.md` and is **unconfirmed** against real Module 5 code:
  - `POST` job JSON payload to `LLM_SERVICE_URL` with header `Idempotency-Key: <job_id>`.
  - Expects JSON `{"decision": "MATCH" | "NO_MATCH" | "UNKNOWN" | "MANUAL_REVIEW", "match_confidence": 0.94, "reason_codes": ["..."]}`.
  - Harmless extra fields in the response body are ignored (never stored or logged).
  - `"MANUAL_REVIEW"` is mapped to `UNKNOWN` via `WireDecision` (and may omit `match_confidence`, storing `0.0`).
- **Confidence validation**: `MATCH` and `NO_MATCH` require a finite `match_confidence` in `0.0..=1.0`. `UNKNOWN` may omit it (or send `null`), in which case `0.0` is stored; if provided, it must also be finite in `0.0..=1.0`. Everything else returns `invalid_response` (non-retryable).
- **TLS / redirects / proxy**: Uses `reqwest` (`0.13.6`) with `native-tls` (Windows Schannel — no extra system software required), `redirect::Policy::none()`, and `.no_proxy()`. Redirect responses (`3xx`) are treated as non-retryable `http_<status>`.
- **`LLM_SERVICE_URL` privacy**: Required when `HANDLER=http` (default); redacted as `"<redacted>"` in `AppSettings`'s `Debug` impl and never logged or included in `reqwest` error messages. `HANDLER=mock` stays explicit with no automatic fallback.
- **Connection error codes**: Transport failures map to retryable `JobError::Connection { code }` using static codes derived from `std::io::ErrorKind` (`connection_refused`, `connection_reset`, `connection_aborted`, `not_connected`, `unexpected_eof`, `addr_not_available`, `broken_pipe`, `io_error`, `connect_error`, `body_read_error`, `request_error`), while timeouts map to `timeout`.
- **`Retry-After` parsing**: Supports both integer delay-seconds and HTTP-date values (via `httpdate`).
- **Fake server testing**: Verified strictly against a local `axum` fake server on `127.0.0.1:0` with no real API calls.

## Stage 4 (Limits and Alerts)

- **Startup recovery failures**: `recover_interrupted` returns `failed_job_ids` via `RETURNING id`. Each is passed to `AlertService::record_job_failed(id, "interrupted_max_attempts")`, so it is logged, counted toward the 5-message cap and failure rate, and alerted.
- **Record limit semantics**: `WorkerPool` tracks `started_ids: HashSet<String>` in memory per process run. Once `started_ids.len() >= max_records_per_run`, it uses `claim_next_from` / `next_pending_at_from` (SQLite `json_each`) so retries of started jobs still run and unstarted jobs remain `pending` untouched (never stranded). The `record_limit_reached` alert fires once per run when an unstarted `pending` job exists while at the limit.
- **Failure rate**: `failed_count / (done_count + failed_count)` in the current process run, checked both on failure and on completion (so 19 failures followed by 1 success still catches 19/20 > 20%). Integer check `failed_count * 5 > total` ensures strictly greater than 20%.
- **5-message cap & summary**: Individual `job_failed` webhook messages are sent for the first 5 failures; all failures are still logged. When the queue goes idle (no running tasks and no eligible pending work for this run), `job_failure_summary` is sent only if `failed_count > 5` and greater than the last summarized total.
- **Non-blocking alert queue**: Alerts are logged first, then queued with `mpsc::Sender::try_send` (default capacity `64`). If the queue is full or closed, a warning is logged that the webhook message was dropped; workers never block.
- **Webhook delivery**: Runs in its own task with `Policy::none()` (no redirects), `.no_proxy()`, `5s` timeout, and `3` tries. Failures are logged without the URL, response body, or raw `reqwest::Error`. If `ALERT_WEBHOOK_URL` is unset, startup logs a warning and continues in log-only mode.
- **Settings scope**: Added `ALERT_WEBHOOK_URL` (optional, redacted in `Debug`) and `ALERT_WEBHOOK_FORMAT` (default `slack`; accepts `slack` or `json`) to `AppSettings`. Numeric env overrides (`MAX_RECORDS_PER_RUN`, etc.) remain in `Config` defaults for now.
- **Privacy**: Alerts contain only `job_id`, `error_code`, and counts (or `run_id`, `source`, and `alert_count` for drift; `error_code` only for `worker_stopped`).

## Stage 5 (Graceful Shutdown)

- **Cancellation token**: Uses `tokio_util::sync::CancellationToken` (`tokio-util` `0.7.20`) so both Ctrl+C and tests share the same shutdown path.
- **Unstarted vs in-flight jobs**: A claimed job waiting on the rate limiter exits via `biased; select!` and calls `JobStore::release_unstarted(id)`, returning to `pending` and restoring `attempts` (`MAX(attempts - 1, 0)`). Once `handler.execute()` starts, it finishes and saves its result or retry (keeping its attempt count), while no new claims or retries start.
- **Delayed retries on shutdown**: `wait_when_idle` wakes immediately on `shutdown.cancelled()` and exits without running pending retries (leaving them `pending` with their `next_attempt_at` intact).
- **Bounded HTTP shutdown**: `axum::serve(...).with_graceful_shutdown(...)` stops accepting new connections immediately, and `api::finish_server_shutdown` aborts the server task after `5s` so slow or idle HTTP clients cannot block exit forever.
- **Bounded alert flush**: `flush_failure_summary()` runs after all in-flight worker tasks complete, all sender clones are dropped, and `AlertWorker::finish_with_timeout(5s)` aborts the webhook task if a dead webhook stalls exit.
- **Double Ctrl+C (Windows)**: First `tokio::signal::ctrl_c()` cancels the token for graceful shutdown (exit `0`). Second `ctrl_c()` logs an error and calls `std::process::exit(130)` immediately; any `processing` jobs are handled by `recover_interrupted` on next startup.

## Stage 6 (Failure Tests, Review, and Documentation)

- **Added numeric env-var overrides**: Code review against the `MODULE2_PLAN.md` settings table noticed the 8 numeric settings (`CONCURRENCY`, `REQUESTS_PER_SECOND`, `BURST`, `MAX_RETRIES`, `MAX_RECORDS_PER_RUN`, `REQUEST_TIMEOUT_MS`, `BACKOFF_BASE_MS`, `BACKOFF_MAX_MS`) were not yet loaded from environment variables. Added `Config::from_env()` / `Config::from_lookup()` and wired it in `main.rs`.
- **Stage 6 tests added** (`tests/failure_scenarios.rs`): burst of `429`s recovery, mixed batch with webhook down confirming counts add up, and a real OS child-process crash/kill + restart test verifying already-done jobs are never redone and no job is lost.
- **Final polish on `module-2` (`m2_worker_queue_rust`)**:
  - Mapped `MANUAL_REVIEW` from Module 5 to `UNKNOWN`.
  - Restricted `schema_version` to `"1.0"` and `content_hash` to 64 ASCII hex characters on `POST /jobs`.
  - Module 5 (Akil) endpoint is still pending / not yet provided; configure via `LLM_SERVICE_URL`.
  - Single real Windows console `Ctrl+C` was verified automatically (`CREATE_NEW_CONSOLE` + `GenerateConsoleCtrlEvent`): Worker 1 exited `0`, released the waiting job back to `pending`, Worker 2 recovered `0` stuck jobs, completed all 3 (`done: 3`), and exited `0` on `Ctrl+C`.
  - Double real Windows console `Ctrl+C` was verified automatically (`CREATE_NEW_CONSOLE` + `GenerateConsoleCtrlEvent` while flushing a drift alert to an unreachable local port): Worker stayed alive after the first `Ctrl+C`, logged `"second Ctrl+C received; exiting immediately"` on the second, and exited `130`.
  - Real Slack webhook test was skipped (`ALERT_WEBHOOK_URL` was not set in the environment). Real Slack webhooks remain unverified.

## Module 5 & Team Contract Verification (`akilradheswar/m5-llm-orchestrator`, `contracts/contracts.json`, `m1_ingestion_rust`)

- **Analyzed `akilradheswar/m5-llm-orchestrator` (read-only)**: Full findings and recommended HTTP adapter contract live in `M5_INTEGRATION_ANALYSIS.md`.
  - Module 5 currently has **no HTTP server** and exposes `process_request(user_text)` for intent classification (`sales`, `support`, `lead_qualification`, `other`), not entity-resolution candidate matching (`MATCH`, `NO_MATCH`, `UNKNOWN`).
  - Module 5's worst-case internal timeout (`20s` × failover × repair = `80s`, up to ~`304s` with internal 429 retries) exceeds M2's default `REQUEST_TIMEOUT_MS = 60000`, and overlapping retries can amplify upstream calls up to `9×`. Recommended keeping retry ownership in M2 and bounding M5 latency below `45s`.
  - Module 5's in-memory `manual_review_queue` is non-persistent and its `redact_pii()` does not redact company names or street addresses; M2 remains the durable source of truth and keeps logs/errors/alerts PII-free.
  - Module 2 keeps its `HttpHandler` contract faithful to the entity-resolution spec rather than guessing an unagreed adapter format.
- **Aligned with `contracts/contracts.json` (`RawRecord`)**: Updated `IncomingData.company_hint` and `IncomingData.address` to required nullable strings (`Option<String>` via `required_nullable_string`), matching `m1_ingestion_rust::models::RawRecord`. `content_hash` still accepts uppercase or lowercase 64-char ASCII hex (note: `contracts.json` describes lowercase SHA-256 hex digest).
- **Verified against `m1_ingestion_rust::models::RunTelemetry`**: Added `post_telemetry_accepts_exact_m1_run_telemetry_shape` covering `null_rate: 0.35`, `zero_records`, `volume_drop`, and `null_rate_spike` alerts; verified `202` and privacy-safe `drift_detected` webhook alert (`alert_count: 3`).
- **Static production code audit**: Verified `0` occurrences of `.unwrap(`, `.expect(`, `panic!`, `todo!`, `unimplemented!`, or `unreachable!` outside `#[cfg(test)]`, and `0` payload/URL/PII leaks in production log statements.
