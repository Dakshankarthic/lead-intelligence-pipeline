# Module 3 — team handoff

This guide is for teammates integrating with or reviewing **Lead Engine — Hybrid RAG**. It describes the current implementation and the exact handoff boundaries; it does not claim that every module is already connected end-to-end.

## 1. Module 3 responsibility

M3 owns document/context indexing and hybrid evidence retrieval. It accepts source records and reference documents, maintains the local searchable index, and returns token-budgeted evidence as the shared `ContextChunks` response for M5.

M3 does not own source acquisition, canonical business identity decisions, LLM action extraction, or worker-queue orchestration.

## 2. Who needs what

| Teammate / module | M3 expects | M3 provides / coordination |
|---|---|---|
| Dakshan — M1 ingestion | `RawRecord` records or a local M1 SQLite database containing `raw_records` | M3 imports JSONL/JSON or performs a read-only SQLite pull. It does not modify M1's database. |
| Vishagan — M2 worker gateway | Agreed retry, rate-limit, job and event conventions only if M2 is responsible for scheduling upstream ingestion/sync | The current M3 retrieval path does not directly depend on M2. Coordinate whether M2 calls M1, M3 or the downstream workflow; do not add a second queue inside M3. |
| M4 entity-resolution team (the inspected implementation branch includes Sanjay's work; confirm the current approver with the team) | Approved mapping from M1 `record_id` to canonical `business_id`, in the shared `MatchedLead` shape | M3 attaches confirmed IDs to indexed M1 context. M3 must not infer or invent canonical IDs. |
| Akil — M5 LLM orchestrator | Query parameters and the exact `ContextChunks` envelope | M3 exposes `POST /api/v1/retrieve`; M5 should preserve each chunk's source/provenance metadata and enforce its own downstream safety/grounding rules. |
| Medwin — M3 | Source contracts, reviewer feedback, real relevance labels, integration test cases | Maintains indexing, retrieval, context limits, API and dashboard. |

Confirm current module ownership and endpoint hosting with the team before production integration; names in this document identify the working handoff contacts supplied for this project.

## 3. M1 → M3: RawRecord input

The authoritative schema is `contracts/contracts.json` → `definitions.RawRecord`.

Required fields:

| Field | Type | Notes |
|---|---|---|
| `record_id` | string | Stable upstream record identifier |
| `source` | string | Source/feed name |
| `raw_text` | string | Evidence text to index |
| `company_hint` | string or null | Unverified source hint; not a canonical identity |
| `address` | string or null | Address as reported by the source |
| `content_hash` | string | Lowercase SHA-256 digest |
| `fetched_at` | date-time string | Source-fetch timestamp |

Supported ways to send records:

1. Knowledge page → Import JSONL/NDJSON fixture/export.
2. `POST /api/v1/integrations/module1/raw-records` with a JSON array (maximum 500 per batch).
3. Configure `M1_SQLITE_PATH` and call `POST /api/v1/integrations/module1/sqlite/sync`.

The SQLite path is a manual, read-only pull. It is not a webhook, queue subscription, or live stream. The short repository fixture may omit some contract fields; M3 enriches it for development import. Real integrations should send all seven fields.

## 4. M4 → M3: confirmed business mapping

The shared `MatchedLead` contract requires:

```json
{
  "record_id": "PRM-2027-003",
  "business_id": "BIZ-001",
  "match_confidence": 0.96,
  "priority_score": 72.0,
  "reason_codes": ["NAME_MATCH", "ADDRESS_MATCH"]
}
```

M3's mapping endpoint also accepts optional `canonical_name`, `aliases`, `website`, `industry`, and `address` fields.

Send only approved/confirmed M4 matches. The matcher implementation may use its own intermediate result format; convert those results into the shared `MatchedLead` structure before posting them. Import the corresponding M1 record into M3 first, then apply the mapping. Unknown or unresolved business IDs stay blank/unassigned.

Endpoint: `POST /api/v1/integrations/module4/matches` (maximum 1,000 mappings per batch).

## 5. M3 → M5: ContextChunks output

Endpoint: `POST /api/v1/retrieve`.

Example request:

```json
{
  "query": "warehouse expansion loading dock permit",
  "query_id": "optional-correlation-id",
  "business_id": "BIZ-001",
  "retrieval_mode": "hybrid",
  "top_k": 5,
  "max_tokens": 4000,
  "candidate_k": 40,
  "rrf_k": 60,
  "mmr_lambda": 0.92,
  "filters": {"document_type": "source_record"}
}
```

The `business_id` field is optional; use it only when M4 has supplied a confirmed identity. Supported filter keys are `source`, `document_type`, `industry`, `country`, and `city`.

Exact response envelope:

```json
{
  "query_id": "q-...",
  "chunks": [
    {
      "text": "Evidence passage...",
      "source": "public_permits",
      "score": 0.91,
      "metadata": {
        "document_id": "m1-PRM-2027-003",
        "chunk_id": "...",
        "business_id": "BIZ-001",
        "title": "Source title",
        "document_type": "source_record"
      }
    }
  ],
  "total_tokens": 350
}
```

Top-level fields must remain exactly `query_id`, `chunks`, and `total_tokens`, as defined by the shared contract. Each chunk includes `text`, `source`, `score`, and `metadata`. Preserve provenance when passing the evidence into M5.

**Score semantics:** the current numeric score is a relative retrieval/ranking signal. It is not a calibrated probability or a claim that a passage is “91% relevant.” M5 should not interpret it as model confidence. A true confidence estimate requires a calibrated reranker and reviewed relevance labels.

## 6. M2 coordination

The current M3 service performs local indexing and retrieval. It does not publish to or consume from an M2 queue. If the team decides M2 should schedule recurring M1 syncs or downstream workflows, agree on job IDs, retry/idempotency rules, rate limits, timeout budgets and failure reporting before adding an integration. Keep retrieval synchronous and bounded unless the team approves a different API contract.

## 7. Integration acceptance checklist

- [ ] M1 confirms its `RawRecord` export/database path and stable `record_id` semantics.
- [ ] Repeating an unchanged M1 sync does not create duplicate documents/chunks.
- [ ] M4 sends only confirmed identity mappings using `MatchedLead` fields.
- [ ] M3 returns exactly the shared `ContextChunks` top-level contract.
- [ ] M5 confirms token-budget and metadata/provenance handling.
- [ ] M2 ownership is explicit for any scheduled sync or workflow triggers.
- [ ] Team-reviewed real queries and relevant document IDs are added to the evaluation set.
- [ ] End-to-end tests exercise the agreed module boundaries.

## 8. Local integration test route

Open `http://127.0.0.1:8787/docs` while M3 is running. Use the interactive OpenAPI page to inspect request models and exercise endpoints. Do not use real production records in screenshots or example payloads shared outside the team.
