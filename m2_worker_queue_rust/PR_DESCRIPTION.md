# Module 2: Async Worker Queue, Rate Limiter, and Alerting Gateway

## Summary

Adds Module 2 under `m2_worker_queue_rust/` as a standalone Rust crate (`worker`) with persistent SQLite WAL queuing, token-bucket rate limiting, overflow-safe retry/backoff rules, bounded-concurrency worker execution, `axum` HTTP API, Module 5 HTTP client, per-run limits and alerting, graceful Windows Ctrl+C shutdown, and failure/recovery tests.

## Key Changes

- **SQLite store (`src/store.rs`)**: WAL mode, `synchronous=FULL`, 5s `busy_timeout`, idempotent `enqueue`, atomic `claim_next` / `claim_next_from` (`json_each`), `release_unstarted`, `recover_interrupted` returning `failed_job_ids`, `counts`, `get_job`, and automatic `result` column upgrade for legacy DBs.
- **Rate limiter & retry policy (`src/rate_limit.rs`, `src/retry.rs`)**: GCRA token bucket (no lock held while sleeping), overflow-safe exponential backoff with floored `0–25%` jitter, cap, and `Retry-After` respected even above the cap.
- **Worker pool (`src/worker.rs`)**: `Semaphore` permit acquired before claiming, rate limit + timeout per attempt, panic isolation (`handler_panicked`), `max_records_per_run` leaving unstarted jobs `pending` while still retrying started jobs, drain/service modes, and `CancellationToken` shutdown.
- **HTTP API (`src/api.rs`)**: `POST /jobs`, `GET /jobs/{job_id}`, `POST /telemetry`, and `GET /health` with `deny_unknown_fields`, raw-`Bytes` parsing (no body echoing), `202`/`200` duplicate handling, validation (`job_id` 64 hex chars, `schema_version` `"1.0"`, `content_hash` 64 hex chars, `fuzzy_score` in `0.60..=0.90` inclusive), exact 8-field job responses, and bounded HTTP shutdown.
- **Module 5 client (`src/http_handler.rs`)**: `reqwest` (`native-tls`/Schannel), no redirects, `.no_proxy()`, `Idempotency-Key`, `Retry-After` seconds & HTTP-date parsing, strict confidence checks (`MATCH`/`NO_MATCH` in `0.0..=1.0`, `UNKNOWN` optional -> `0.0`), `MANUAL_REVIEW` mapped to `UNKNOWN`, and retryable connection error codes without leaking URLs.
- **Limits & alerts (`src/alerts.rs`)**: log-first, non-blocking `try_send` queue, background sender (`5s` timeout, `3` tries, no redirects), `slack` and `json` formats, 5-failure individual cap + idle summary only when `failed > 5`, `> 20%` failure-rate alert after `20` finished jobs, startup recovery failure alerts, drift alerts, and `worker_stopped` flush before exit.
- **Config & startup (`src/config.rs`, `src/main.rs`)**: all 14 settings table env vars supported with validation, URL redaction in `Debug`, explicit `HANDLER=mock` (no automatic fallback), worker supervision, and double Ctrl+C (`0` graceful / `130` immediate).
- **Failure tests & docs (`tests/failure_scenarios.rs`, `README.md`, `NOTES.md`)**: burst of 429s, mixed batch with webhook down (counts add up), real OS child-process crash/restart test, PowerShell usage, and documented assumptions.

## Module 5 Endpoint Status

- **Module 5 (Akil) endpoint**: pending, not yet provided.
- Configure with `LLM_SERVICE_URL` when ready.
- Expected contract: `POST` the job JSON with an `Idempotency-Key` header, returning `decision`, `match_confidence`, and `reason_codes` (`MANUAL_REVIEW` is mapped to `UNKNOWN`).

## Important Caveats & Unverified Items

1. **Duplicate call after crash**: If the process crashes or is killed after Module 5 succeeds but before `mark_done` commits to SQLite, `recover_interrupted` re-queues the job and the call can repeat.
2. **Module 5 contract is unconfirmed**: Source code and endpoint URL were not yet provided.
3. **Slack was never tested for real**: Webhook delivery (`slack` and `json`) was verified only against fake local `axum` servers.
4. **`contracts.json` alignment**: `/telemetry` field types were implemented from assumptions documented in `NOTES.md` and should be confirmed against `contracts/contracts.json`.
5. **Double Ctrl+C**: Verified automatically on Windows (see Verification below).

## Verification

- `cargo fmt --check` — passed
- `cargo clippy --all-targets -- -D warnings` — passed (`0` warnings, `0` errors)
- `cargo test` — `87 passed; 0 failed; 0 ignored` (`84` unit + `3` integration, including real child-process crash/restart; no real external API or Slack calls)
- Real Windows console `Ctrl+C` test (`CREATE_NEW_CONSOLE` + `GenerateConsoleCtrlEvent(0, 0)` against `HANDLER=mock`) — Worker 1 exited `0`, released waiting job `b` back to `pending`, kept `a` done; Worker 2 recovered `0` stuck jobs, completed `c` and `b` (`done: 3, failed: 0`), and exited `0` on `Ctrl+C`.
- Real Windows console double `Ctrl+C` test (`HANDLER=mock`, temp DB, unreachable local `ALERT_WEBHOOK_URL` so flush paused after a `POST /telemetry` drift alert) — stayed alive after the 1st `Ctrl+C`, logged `"second Ctrl+C received; exiting immediately"` on the 2nd, and exited `130`.
- Real Slack webhook test — skipped (`ALERT_WEBHOOK_URL` was not set in the environment).
