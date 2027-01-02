# Module 2: Async Worker Queue, Rate Limiter, and Alerting Gateway

## Summary

Implements the standalone `worker` crate (`E:\ai-test-module`) covering persistent SQLite queuing, rate limiting, retry/backoff rules, bounded-concurrency worker execution, `axum` HTTP API, Module 5 HTTP client, per-run limits and alerting, graceful shutdown on Windows, and failure/recovery tests.

Repository integration into `lead-intelligence-pipeline` (Stage 0 items 2–6) and pushing were intentionally excluded from this run.

## Key Changes

- **SQLite store (`src/store.rs`)**: WAL mode, `synchronous=FULL`, 5s `busy_timeout`, idempotent `enqueue`, atomic `claim_next` / `claim_next_from` (`json_each`), `release_unstarted`, `recover_interrupted` returning `failed_job_ids`, `counts`, `get_job`, and automatic `result` column upgrade for legacy DBs.
- **Rate limiter & retry policy (`src/rate_limit.rs`, `src/retry.rs`)**: GCRA token bucket (no lock held while sleeping), overflow-safe exponential backoff with floored `0–25%` jitter, cap, and `Retry-After` respected even above the cap.
- **Worker pool (`src/worker.rs`)**: `Semaphore` permit acquired before claiming, rate limit + timeout per attempt, panic isolation (`handler_panicked`), `max_records_per_run` leaving unstarted jobs `pending` while still retrying started jobs, drain/service modes, and `CancellationToken` shutdown.
- **HTTP API (`src/api.rs`)**: `POST /jobs`, `GET /jobs/{job_id}`, `POST /telemetry`, and `GET /health` with `deny_unknown_fields`, raw-`Bytes` parsing (no body echoing), `202`/`200` duplicate handling, exact 8-field job responses, and bounded HTTP shutdown.
- **Module 5 client (`src/http_handler.rs`)**: `reqwest` (`native-tls`/Schannel), no redirects, `.no_proxy()`, `Idempotency-Key`, `Retry-After` seconds & HTTP-date parsing, strict confidence checks (`MATCH`/`NO_MATCH` in `0.0..=1.0`, `UNKNOWN` optional -> `0.0`), and retryable connection error codes without leaking URLs.
- **Limits & alerts (`src/alerts.rs`)**: log-first, non-blocking `try_send` queue, background sender (`5s` timeout, `3` tries, no redirects), `slack` and `json` formats, 5-failure individual cap + idle summary only when `failed > 5`, `> 20%` failure-rate alert after `20` finished jobs, startup recovery failure alerts, drift alerts, and `worker_stopped` flush before exit.
- **Config & startup (`src/config.rs`, `src/main.rs`)**: all 14 settings table env vars supported with validation, URL redaction in `Debug`, explicit `HANDLER=mock` (no automatic fallback), worker supervision, and double Ctrl+C (`0` graceful / `130` immediate).
- **Failure tests & docs (`tests/failure_scenarios.rs`, `README.md`, `NOTES.md`)**: burst of 429s, mixed batch with webhook down (counts add up), real OS child-process crash/restart test, PowerShell usage, and documented assumptions.

## Important Caveats & Unverified Items

1. **Duplicate call after crash**: If the process crashes or is killed after Module 5 succeeds but before `mark_done` commits to SQLite, `recover_interrupted` re-queues the job and the call can repeat.
2. **Module 5 contract is unconfirmed**: Module 5 source code was unavailable here; the contract follows `MODULE2_PLAN.md` (`"MANUAL_REVIEW"` is not yet mapped to `UNKNOWN`).
3. **Slack was never tested for real**: Webhook delivery (`slack` and `json`) was verified only against fake local `axum` servers.
4. **`contracts.json` was unavailable**: `/telemetry` field types follow the documented assumptions in `NOTES.md`.
5. **Repo integration postponed**: Built standalone in `E:\ai-test-module` on branch `master`; not pushed and not added to `lead-intelligence-pipeline`.
6. **Interactive Ctrl+C**: Verified via `CancellationToken` tests and code review; manual terminal verification steps are documented in `README.md`.

## Verification

- `cargo fmt`
- `cargo clippy --all-targets -- -D warnings`
- `cargo test` (unit + integration, including real child-process crash/restart test; no real external API or Slack calls)
- Mock smoke test against `HANDLER=mock` with PowerShell `POST /jobs`, `GET /jobs/{job_id}`, and `GET /health`
