# Module 2: Async Worker Queue, Rate Limiter, and Alerting Gateway

## Summary

Adds Module 2 under `m2_worker_queue_rust/` as a standalone Rust crate (`worker`) with persistent SQLite WAL queuing, token-bucket rate limiting, overflow-safe retry/backoff rules, bounded-concurrency worker execution, `axum` HTTP API, Module 5 HTTP client, per-run limits and alerting, graceful Windows Ctrl+C shutdown, failure/recovery tests, and a full read-only integration analysis of Module 5 (`akilradheswar/m5-llm-orchestrator`), Module 1 (`m1_ingestion_rust`), and `contracts/contracts.json`.

## Key Changes

- **SQLite store (`src/store.rs`)**: WAL mode, `synchronous=FULL`, 5s `busy_timeout`, idempotent `enqueue`, atomic `claim_next` / `claim_next_from` (`json_each`), `release_unstarted`, `recover_interrupted` returning `failed_job_ids`, `counts`, `get_job`, and automatic `result` column upgrade for legacy DBs.
- **Rate limiter & retry policy (`src/rate_limit.rs`, `src/retry.rs`)**: GCRA token bucket (no lock held while sleeping), overflow-safe exponential backoff with floored `0–25%` jitter, cap, and `Retry-After` respected even above the cap.
- **Worker pool (`src/worker.rs`)**: `Semaphore` permit acquired before claiming, rate limit + timeout per attempt, panic isolation (`handler_panicked`), `max_records_per_run` leaving unstarted jobs `pending` while still retrying started jobs, drain/service modes, and `CancellationToken` shutdown.
- **HTTP API (`src/api.rs`)**: `POST /jobs`, `GET /jobs/{job_id}`, `POST /telemetry`, and `GET /health` with `deny_unknown_fields`, raw-`Bytes` parsing (no body echoing), `202`/`200` duplicate handling, validation (`job_id` 64 hex chars, `schema_version` `"1.0"`, `content_hash` 64 hex chars, `incoming.company_hint` and `incoming.address` required and nullable per `contracts/contracts.json` `RawRecord`, `fuzzy_score` in `0.60..=0.90` inclusive), exact 8-field job responses, and bounded HTTP shutdown.
- **Module 5 client (`src/http_handler.rs`)**: `reqwest` (`native-tls`/Schannel), no redirects, `.no_proxy()`, `Idempotency-Key`, `Retry-After` seconds & HTTP-date parsing, strict confidence checks (`MATCH`/`NO_MATCH` in `0.0..=1.0`, `UNKNOWN` optional -> `0.0`), `MANUAL_REVIEW` mapped to `UNKNOWN`, and retryable connection error codes without leaking URLs.
- **Limits & alerts (`src/alerts.rs`)**: log-first, non-blocking `try_send` queue, background sender (`5s` timeout, `3` tries, no redirects), `slack` and `json` formats, 5-failure individual cap + idle summary only when `failed > 5`, `> 20%` failure-rate alert after `20` finished jobs, startup recovery failure alerts, drift alerts, and `worker_stopped` flush before exit.
- **Config & startup (`src/config.rs`, `src/main.rs`)**: all 14 settings table env vars supported with validation, URL redaction in `Debug`, explicit `HANDLER=mock` (no automatic fallback), worker supervision, and double Ctrl+C (`0` graceful / `130` immediate).
- **Failure tests & docs (`tests/failure_scenarios.rs`, `README.md`, `NOTES.md`, `M5_INTEGRATION_ANALYSIS.md`)**: burst of 429s, mixed batch with webhook down (counts add up), real OS child-process crash/restart test, exact M1 `RunTelemetry` test, nullable `RawRecord` test, PowerShell usage, and full Module 5 adapter specification.

## Module 5 Integration Findings (Action Needed Before Live Wiring)

Full analysis: `m2_worker_queue_rust/M5_INTEGRATION_ANALYSIS.md` (read-only review of `akilradheswar/m5-llm-orchestrator`):

- **No HTTP server yet in Module 5**: `m5-llm-orchestrator` exposes only Python function `process_request(user_text)`.
- **Schema mismatch**: M5 currently performs intent classification (`intent`, `summary`, `category`), not candidate matching (`MATCH`, `NO_MATCH`, `UNKNOWN`, `MANUAL_REVIEW`).
- **Timeout & retry overlap**: M5's internal worst-case latency (`20s` × failover × repair = `80s`, up to ~`304s` with internal 429 retries) exceeds M2's default `60s` timeout and can multiply retries up to `9×`. M2 recommends disabling internal 429 retries in M5 and keeping worst-case HTTP latency under `45s`.
- **Idempotency & privacy**: M5 does not yet accept/deduplicate `Idempotency-Key`, and its in-memory `manual_review_queue` is non-persistent without company/address redaction. M2 remains the durable source of truth and keeps logs/alerts PII-free.
- Configure M2 via `HANDLER=http` and `LLM_SERVICE_URL=<url>` once Akil exposes the agreed endpoint.

## Important Caveats & Unverified Items

1. **Duplicate call after crash**: If the process crashes or is killed after Module 5 succeeds but before `mark_done` commits to SQLite, `recover_interrupted` re-queues the job and the call can repeat.
2. **Real Module 5 HTTP integration**: Pending Akil's HTTP adapter endpoint and team confirmation of the matching schema.
3. **Real Slack webhook**: Not tested (`ALERT_WEBHOOK_URL` was not set); verified only against fake local `axum` servers.
4. **`content_hash` case**: `contracts/contracts.json` specifies lowercase SHA-256 hex digest; M2 currently accepts uppercase or lowercase 64-char ASCII hex.
5. **Double Ctrl+C**: Verified automatically on Windows (see Verification below).

## Verification

- `cargo fmt --check` — passed
- `cargo clippy --all-targets -- -D warnings` — passed (`0` warnings, `0` errors)
- `cargo test` — **`89 passed; 0 failed; 0 ignored`** (`86` unit + `3` integration, including real child-process crash/restart, nullable `RawRecord`, and exact M1 `RunTelemetry` shape; no real external API or Slack calls)
- Static source audit — `0` `.unwrap(`, `.expect(`, `panic!`, `todo!`, `unimplemented!`, or `unreachable!` calls outside `#[cfg(test)]`; `0` payload/URL/PII leaks in production logs.
- Real Windows console `Ctrl+C` test (`HANDLER=mock`, `CREATE_NEW_CONSOLE` + `GenerateConsoleCtrlEvent(0, 0)`) — Worker 1 exited `0`, released waiting job `b` back to `pending`, kept `a` done; Worker 2 recovered `0` stuck jobs, completed `c` and `b` (`done: 3, failed: 0`), and exited `0` on `Ctrl+C`.
- Real Windows console double `Ctrl+C` test (`HANDLER=mock`, temp DB, unreachable local `ALERT_WEBHOOK_URL`) — stayed alive after the 1st `Ctrl+C`, logged `"second Ctrl+C received; exiting immediately"` on the 2nd, and exited `130`.
- Real Slack webhook test — skipped (`ALERT_WEBHOOK_URL` was not set in the environment).
