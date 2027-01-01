# Module 1 — Streaming Ingestion, Drift Detection & Idempotent Storage (`m1_ingestion_rust`)

**Lead:** Dakshan Karthic S

## Features
- **Pluggable `SourceAdapter` trait** (`JsonlFileAdapter`, `HttpJsonAdapter`, `HtmlPermitAdapter`) with bounded-memory line streaming.
- **Deterministic normalization & SHA-256 content hashing** matching `contracts/contracts.json` (`RawRecord`).
- **Transactional SQLite WAL upserts** (`INSERT OR IGNORE`) ensuring idempotent re-runs with zero duplicates.
- **Rolling 7-day silent drift detector** flagging `0`-record runs, `>50%` volume drops, and required-field null-rate spikes.
- **Structured JSON telemetry** emitted at the end of every run.

## Quickstart
```bash
# 1. Run full unit & integration test suite
cargo test

# 2. Run strict lint check (zero warnings)
cargo clippy --all-targets -- -D warnings

# 3. Run against the bundled synthetic JSONL fixture
cargo run -- --input fixtures/sample_permits.jsonl --db leads.db --source public_permits

# 4. Run a second time to verify idempotency (inserted=0, skipped_duplicates=6)
cargo run -- --input fixtures/sample_permits.jsonl --db leads.db --source public_permits
```
