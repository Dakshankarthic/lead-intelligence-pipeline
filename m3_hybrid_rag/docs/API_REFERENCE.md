# Module 3 API reference

Base URL for local development: `http://127.0.0.1:8787`
Interactive Swagger UI: `/docs`
OpenAPI schema: `/openapi.json`

All endpoints are local development endpoints unless the team separately deploys and secures the service. Keep the server bound to `127.0.0.1` during development.

## Health and read APIs

| Method | Path | Purpose |
|---|---|---|
| GET | `/api/v1/health` | Process-level health response |
| GET | `/api/v1/overview` | Document/chunk/vector totals and recent events |
| GET | `/api/v1/documents?limit=100` | List indexed documents |
| GET | `/api/v1/events?limit=30` | Recent manifest events |
| GET | `/api/v1/integrations` | Module integration expectations/status |
| GET | `/api/v1/integrations/module1/records?limit=100` | List imported M1 source records |
| GET | `/api/v1/integrations/module1/sqlite/status` | Check optional M1 database configuration/availability |

## Ingestion and index maintenance

| Method | Path | Purpose / limit |
|---|---|---|
| POST | `/api/v1/documents` | Ingest a JSON document payload |
| POST | `/api/v1/ingest/files` | Multipart upload; maximum 25 files, 20 MB per file |
| POST | `/api/v1/index/reconcile` | Reconcile manifest and vector index |
| POST | `/api/v1/demo/seed` | Insert the synthetic demonstration corpus |
| DELETE | `/api/v1/documents/{document_id}` | Delete one document and its indexed vectors |

Supported upload extensions include PDF, DOCX, TXT, Markdown, HTML, JSON, JSONL/NDJSON and CSV. Extraction support depends on the selected file parser; always inspect an ingestion result for per-file failures.

## Module integration endpoints

| Method | Path | Purpose / limit |
|---|---|---|
| POST | `/api/v1/integrations/module1/raw-records/import-jsonl` | Upload one `.jsonl`/`.ndjson` file (5 MB maximum) |
| POST | `/api/v1/integrations/module1/raw-records` | Import a JSON list of up to 500 `RawRecord` objects |
| POST | `/api/v1/integrations/module1/sqlite/sync` | Read-only pull from configured M1 SQLite; `max_records` 1–50,000 |
| POST | `/api/v1/integrations/module4/matches` | Apply up to 1,000 confirmed M4 mappings |

## Retrieval and evaluation

| Method | Path | Purpose |
|---|---|---|
| POST | `/api/v1/retrieve` | Hybrid/BM25/vector retrieval returning `ContextChunks` |
| POST | `/api/v1/benchmarks/run` | Run the 25-query synthetic development benchmark |
| POST | `/api/v1/benchmarks/ablation` | Compare BM25, vector and hybrid retrieval modes |

### Retrieval request

```json
{
  "query": "warehouse expansion loading dock permit",
  "retrieval_mode": "hybrid",
  "business_id": null,
  "top_k": 5,
  "max_tokens": 4000,
  "candidate_k": 40,
  "rrf_k": 60,
  "mmr_lambda": 0.92,
  "filters": {"document_type": "source_record"}
}
```

Allowed `retrieval_mode` values: `hybrid`, `bm25`, `vector`. `top_k` range: 1–30. `max_tokens` range: 64–32,000. `candidate_k` range: 5–200. `rrf_k` range: 1–200. `mmr_lambda` range: 0.0–1.0. Supported scalar metadata filters: `source`, `document_type`, `industry`, `country`, `city`.

### ContextChunks response

The response must retain the shared `ContextChunks` envelope: `query_id`, `chunks`, `total_tokens`. Each chunk contains `text`, `source`, `score`, and `metadata`. See `contracts/contracts.json` at the repository root for the schema.

The displayed/UI `score` is a relative retrieval ranking value, not calibrated confidence. Consumers must not display it as a probability.

## PowerShell example

With M3 running:

```powershell
$body = @{
  query = "warehouse expansion loading dock permit"
  retrieval_mode = "hybrid"
  top_k = 5
  max_tokens = 4000
  filters = @{ document_type = "source_record" }
} | ConvertTo-Json -Depth 8

Invoke-RestMethod -Uri "http://127.0.0.1:8787/api/v1/retrieve" `
  -Method Post -ContentType "application/json" -Body $body
```

For the full request/response schemas, open `/docs` against the running local server.


### Retrieval relevance gate

Hybrid mode can apply the Cross-Encoder configured by `M3_CROSS_ENCODER_MODEL`. Candidate logits below `M3_CROSS_ENCODER_MIN_LOGIT` are rejected. The default is `0.0`; tune it using a separate human-labelled validation set. A raw logit or sigmoid-transformed display signal is not a calibrated probability. If the configured model cannot load, hybrid retrieval abstains rather than silently returning unrelated MMR fallback passages.

### Benchmark isolation

The 25-query benchmark and retrieval ablation idempotently seed the bundled demonstration corpus and retrieve only records whose `source` is `synthetic_demo`. Imported M1 records therefore cannot pollute benchmark relevance judgments. Benchmark results remain synthetic development measurements, not production accuracy claims.
