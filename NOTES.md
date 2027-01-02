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
