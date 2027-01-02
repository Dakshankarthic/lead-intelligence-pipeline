# Module 5 Integration Analysis & Contract Alignment

Read-only analysis of Akil's Module 5 repository (`https://github.com/akilradheswar/m5-llm-orchestrator`), plus `contracts/contracts.json` and `m1_ingestion_rust/src/models.rs` in this repository.

## 1. Summary of Module 5 (`m5-llm-orchestrator`)

- **Stack**: Python 3.13, Pydantic v2, `openai`, `groq`, `google-genai`, `python-dotenv`, `pytest`, `httpx`.
- **Current entry point**: Python function `src.orchestrator.process_request(user_text, provider_function=None, repair_function=None)`.
- **Capabilities implemented**:
  - Deterministic keyword router (`src/router.py`) with prompt-injection regex detection and email/phone PII redaction.
  - Primary -> secondary LLM provider failover (`openai` -> `groq` by default; `gemini` also wired in `PROVIDERS`).
  - Internal HTTP 429 retry with `Retry-After` (seconds or HTTP-date) and exponential backoff (`MAX_RATE_LIMIT_RETRIES = 2`, capped at `8.0s`).
  - Strict Pydantic v2 validation (`ExtractionResult`) with exactly one repair retry (`MAX_REPAIR_ATTEMPTS = 1`).
  - In-memory `collections.deque` dead-letter queue (`manual_review_queue`).
  - Offline CI (`.github/workflows/ci.yml`): 10 pytest unit tests and `eval.py` offline deterministic baseline (50 golden cases, `49/50 = 98.0%` accuracy, `100%` schema validity, `0` live LLM calls).

## 2. Critical Integration Gaps Found

| Area | Module 2 / Team Contracts | Module 5 (`m5-llm-orchestrator`) | Impact & Recommendation |
|---|---|---|---|
| **Transport / HTTP server** | Calls `POST <LLM_SERVICE_URL>` with `Idempotency-Key: <job_id>` | **No HTTP server exists** (no FastAPI/Flask/Uvicorn in `requirements.txt`); `integration_contract.md` §10 explicitly defers wire protocol | Akil needs a thin HTTP wrapper exposing a `POST` endpoint (see §4 below). |
| **Domain & schema** | Entity-resolution matching (`job_id`, `incoming`, `candidate`, `fuzzy_score`) -> `{"decision": "MATCH\|NO_MATCH\|UNKNOWN\|MANUAL_REVIEW", "match_confidence": 0.0..=1.0, "reason_codes": [...]}` | Intent classification (`user_input`) -> `{"status": "success\|blocked\|manual_review", "result": {"intent", "status", "confidence", "summary", "category"}}` | **Major contract mismatch.** Team must confirm whether M5 will add a candidate-matching prompt/schema endpoint matching M2/M4's `MATCH`/`NO_MATCH`/`UNKNOWN` contract (recommended). |
| **Idempotency** | Sends `Idempotency-Key: <job_id>` (needed because a crash before `mark_done` can repeat a call) | `process_request(user_text)` does not accept `request_id` or deduplicate calls | Add bounded idempotency cache/store keyed by `Idempotency-Key` in M5's HTTP wrapper. |
| **Timeout budget** | Default `REQUEST_TIMEOUT_MS = 60000` (60s) | `REQUEST_TIMEOUT = 20s` per call × failover (2 providers) × repair (2 calls) = **80s** (up to ~**304s** if internal 429 retries sleep `8s` each) | M2 can time out while M5 is still running failover/repair. Disable internal retries in M5 (let M2 retry via HTTP `429`/`503`) or raise `REQUEST_TIMEOUT_MS` above M5's bounded worst case. |
| **Retry amplification** | `MAX_RETRIES = 2` (up to `3` HTTP attempts per job) | `MAX_RATE_LIMIT_RETRIES = 2` (up to `3` SDK calls per provider) | If M5 returns `429`/`503` after internal retries, total upstream calls multiply up to **9×** (or **18×** with failover). Keep retry ownership in **one** layer (M2). |
| **DLQ durability & privacy** | Durable SQLite `failed` jobs + short codes only (`last_error`, logs, alerts never contain payloads) | In-memory `manual_review_queue = deque()` storing `safe_text` (emails/phones redacted, **company names and street addresses not redacted**) and raw `str(error)` | Do not rely on M5's in-memory DLQ; return `MANUAL_REVIEW` (or `5xx`/`429`) to M2 so M2 persists state durably in SQLite and keeps logs PII-free. |
| **`blocked` status** | Expects `MATCH`, `NO_MATCH`, `UNKNOWN`, or `MANUAL_REVIEW` | Returns `{"status": "blocked", "reason": "prompt_injection_detected" \| "empty_input"}` | Agree whether `blocked` should map to `MANUAL_REVIEW` (with reason code `PROMPT_INJECTION_BLOCKED` / `EMPTY_INPUT`) or HTTP `422`. |

## 3. Alignment with `contracts/contracts.json` & Module 1 (`m1_ingestion_rust`)

Verified directly against `contracts/contracts.json` and `m1_ingestion_rust/src/models.rs`:

- **`RawRecord` (fixed in M2)**: `contracts/contracts.json` defines `company_hint` and `address` as `["string", "null"]` (`Option<String>` in M1). Updated M2's `IncomingData` in `src/api.rs` so both keys are required and accept either a string or `null` (verified with unit test `post_jobs_accepts_nullable_incoming_fields_per_raw_record_contract`).
- **`content_hash` case**: `contracts/contracts.json` describes `content_hash` as *"Lowercase SHA-256 hex digest"*. M2 currently accepts 64 ASCII hex characters (uppercase or lowercase) per earlier M2 requirements; tighten to lowercase only if the team wants strict case enforcement.
- **`RunTelemetry` (verified with test)**: `m1_ingestion_rust::models::RunTelemetry` emits `run_id`, `source`, `pulled`, `inserted`, `skipped_duplicates`, `malformed`, `null_rate` (`f64`), `drift_alerts` (`zero_records` / `volume_drop` / `null_rate_spike`), and `duration_ms` (`u128`). M2's `POST /telemetry` accepts this exact shape with `202` and logs/alerts only `run_id`, `source`, and `alert_count` (verified with `post_telemetry_accepts_exact_m1_run_telemetry_shape`).
- **`MatchedLead`**: `contracts/contracts.json` includes `priority_score` (`0.0..=100.0`). M2 intentionally returns only the match decision/confidence/reason codes; `priority_score` belongs downstream (e.g., Module 4).

## 4. Recommended HTTP Adapter Contract for Module 5 (Akil)

To plug Module 5 directly into Module 2 with zero further M2 changes:

- **Endpoint**: `POST /match` (configured in M2 via `HANDLER=http` and `LLM_SERVICE_URL=http://<host>:<port>/match`).
- **Headers sent by M2**:
  - `Content-Type: application/json`
  - `Idempotency-Key: <job_id>` (64-char hex digest)
- **Request body sent by M2**:
  ```json
  {
    "job_id": "<64-char hex>",
    "schema_version": "1.0",
    "record_id": "rec_10492",
    "business_id": "biz_44821",
    "content_hash": "<64-char hex>",
    "fuzzy_score": 0.78,
    "incoming": { "company_hint": "Acme Corp", "address": "1 Main St", "source": "public_permits" },
    "candidate": { "business_name": "Acme Corporation", "address": "1 Main Street" }
  }
  ```
- **Expected `200 OK` response body**:
  ```json
  {
    "decision": "MATCH",
    "match_confidence": 0.94,
    "reason_codes": ["EXACT_NAME", "ADDRESS_MATCH"]
  }
  ```
  - `decision`: `"MATCH"`, `"NO_MATCH"`, `"UNKNOWN"`, or `"MANUAL_REVIEW"` (M2 maps `"MANUAL_REVIEW"` -> `"UNKNOWN"`).
  - `match_confidence`: `0.0..=1.0` (required for `MATCH`/`NO_MATCH`; optional for `UNKNOWN`/`MANUAL_REVIEW`, defaulting to `0.0`).
  - `reason_codes`: array of short non-PII string codes (e.g. `["PROMPT_INJECTION_BLOCKED"]`, `["BOTH_PROVIDERS_FAILED"]`).
- **HTTP status codes**:
  - `429 Too Many Requests` (+ optional `Retry-After` header) -> M2 retries and honors `Retry-After`.
  - `5xx` -> M2 retries with exponential backoff + jitter.
  - Other `4xx` -> M2 marks job `failed` immediately (no retry).
  - Do **not** return `3xx` redirects (M2 does not follow redirects).
- **Ownership split**:
  - **M2 owns**: durable queue, concurrency cap, global rate limit, backoff retries, failure alerting, graceful shutdown.
  - **M5 owns**: prompt/safety checks, PII redaction (add company/address redaction if logging), provider failover, schema validation + single repair retry, and idempotent caching by `Idempotency-Key`.
- **Latency recommendation**: Keep M5's worst-case single-request wall time under `45s` (for M2's default `60s` `REQUEST_TIMEOUT_MS`) and surface `429` immediately instead of sleeping internally.
