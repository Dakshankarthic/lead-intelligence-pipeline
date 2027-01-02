# Lead Engine — Hybrid RAG

**Module 03 · Hybrid Retrieval and Context Engine**
**Module maintainer:** Medwin Manuel
**Project:** Automated B2B Lead Intelligence Pipeline
**Runtime:** Python 3.11 · FastAPI · ChromaDB · Sentence Transformers · BM25 · SQLite · pytest

Module 3 turns incoming business records and approved reference documents into searchable evidence. It incrementally indexes documents, combines lexical and dense retrieval, fuses rankings with Reciprocal Rank Fusion (RRF), applies Maximal Marginal Relevance (MMR), enforces a context-token budget, and exposes the shared `ContextChunks` response expected by Module 5.

> **Current status:** Working development implementation. The local Windows application, M1 SQLite pull-sync, document ingestion, retrieval endpoints, benchmark routes and 26 automated tests have been exercised by the maintainer. Full production acceptance still requires team-reviewed real-data relevance labels and end-to-end M1–M5 integration testing.

## 1. Capabilities

- Local dashboard: **Overview**, **Knowledge**, **Search**, **Evaluation**, and **Connections**.
- Document ingestion: PDF, DOCX, TXT, Markdown, HTML, JSON, JSONL and CSV.
- Incremental indexing with SHA-256 content fingerprints and a SQLite manifest.
- Persistent ChromaDB vector index; SQLite manifest is the application source of truth.
- BM25 lexical retrieval and Sentence Transformer dense retrieval.
- Hybrid fusion with Reciprocal Rank Fusion (RRF), followed by MMR reranking.
- Metadata filters, optional M4-confirmed `business_id` filtering, and chunk de-duplication.
- Context assembly with a configurable maximum token budget.
- M1 RawRecord JSONL import and optional read-only M1 SQLite synchronization.
- M4-confirmed business-link import using the shared `MatchedLead` shape.
- M5-compatible `ContextChunks` response envelope.
- 25-query synthetic development benchmark and BM25/vector/hybrid ablation.

## 2. Repository layout

```text
m3_hybrid_rag/
├── app/                    # FastAPI API, retrieval engine, indexing, adapters
├── ui/                     # Single-page dashboard
├── tests/                  # Deterministic automated tests
├── docs/                   # Setup, integration, API, operations and evaluation guides
├── scripts/                # Demo-data helper scripts
├── .env.example            # Safe local configuration template; no credentials
├── .gitignore
├── INSTALL_WINDOWS.ps1
├── START_WINDOWS.ps1
├── TEST_WINDOWS.ps1
├── requirements.txt
├── requirements-test.txt
└── pyproject.toml
```

Runtime data is created locally under `data/` by default. It is intentionally not versioned.

## 3. Quick start — Windows

Prerequisites: Git for Windows and Python 3.11 with the Python Launcher (`py`).

From the repository root after checking out the `module-3-med` branch:

```powershell
Set-Location .\m3_hybrid_rag
powershell -NoProfile -ExecutionPolicy Bypass -File .\INSTALL_WINDOWS.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File .\START_WINDOWS.ps1
```

Open `http://127.0.0.1:8787`. Keep the server terminal open; press `Ctrl+C` to stop it.

The installer creates `.venv`, installs dependencies, creates `.env` from `.env.example` if it does not exist, creates the local `data/` directory, and runs the test suite. It does not change the machine-wide PowerShell execution policy.

For complete clone, D-drive placement, configuration and troubleshooting steps, see [`docs/WINDOWS_D_DRIVE_SETUP.md`](docs/WINDOWS_D_DRIVE_SETUP.md).

## 4. Configuration and secret handling

1. Copy `.env.example` to `.env` (the Windows installer does this automatically).
2. Keep `.env` local. It is excluded by `.gitignore` and must never be committed.
3. For M1 SQLite sync, set `M1_SQLITE_PATH` to the local path of M1's `leads.db` and restart M3.
4. Do not place API keys, passwords, private URLs, customer data, or tokens in source code, sample files, screenshots, issues or commits.
5. The default Sentence Transformers embedding model is public and downloaded on first use. No hosted LLM API key is required for the default local embedding configuration.

Only `.env.example` is intended for version control. It contains placeholders and non-secret defaults.

See [`docs/SECURITY_AND_DATA_HANDLING.md`](docs/SECURITY_AND_DATA_HANDLING.md).

## 5. First local demonstration

1. Start the dashboard and open **Overview**.
2. Click **Load sample workspace** to load the clearly labelled synthetic demonstration corpus.
3. Open **Search** and try `warehouse expansion loading dock logistics`.
4. Open **Evaluation** and run the 25-query benchmark and retrieval ablation.
5. Upload only documents that the project is permitted to process.

The sample companies, sample records and 25 benchmark queries are synthetic. They are not verified companies, live public permits, or production relevance evidence.

## 6. Module integrations

| Producer / consumer | Module 3 interface | Current integration mode |
|---|---|---|
| Dakshan — M1 ingestion | `RawRecord` JSONL/JSON or read-only SQLite pull | Implemented; manual import/sync, not a live event stream |
| Sanjay / M4 entity resolution team | Confirmed `record_id` → `business_id` links in `MatchedLead` form | Mapping endpoint implemented; M4 result conversion and real master data remain team-owned |
| Akil — M5 LLM orchestrator | `POST /api/v1/retrieve` → `ContextChunks` | Response contract implemented; end-to-end M5 acceptance must be jointly verified |
| Vishagan — M2 worker gateway | Operational retry/rate-limit/workflow conventions if M2 orchestrates upstream jobs | No direct M2 runtime dependency in the current M3 local retrieval path; agree ownership before coupling services |

The shared contract at repository root, `contracts/contracts.json`, is the source of truth. Do not silently change field names or add required top-level response fields.

See [`docs/TEAM_HANDOFF.md`](docs/TEAM_HANDOFF.md), [`docs/API_REFERENCE.md`](docs/API_REFERENCE.md), and [`docs/AI_HANDOFF_PROMPT.md`](docs/AI_HANDOFF_PROMPT.md) for repository-aware AI assistance.

## 7. Retrieval request and response

Example request to `POST /api/v1/retrieve`:

```json
{
  "query": "warehouse expansion loading dock permit",
  "retrieval_mode": "hybrid",
  "top_k": 5,
  "max_tokens": 4000,
  "candidate_k": 40,
  "rrf_k": 60,
  "mmr_lambda": 0.92,
  "filters": {"document_type": "source_record"}
}
```

The response contains exactly the three required top-level fields from the shared contract:

```json
{
  "query_id": "q-example",
  "chunks": [
    {
      "text": "Retrieved source evidence...",
      "source": "public_permits",
      "score": 0.91,
      "metadata": {
        "document_id": "m1-PRM-2027-003",
        "chunk_id": "...",
        "business_id": "",
        "title": "NorthStar Logistics LLC",
        "document_type": "source_record"
      }
    }
  ],
  "total_tokens": 42
}
```

The numeric `score` currently represents a relative retrieval/ranking signal, not a calibrated probability or guaranteed relevance confidence. Do not report it as “91% confidence.” A calibrated confidence score requires a separately trained/evaluated reranker and human-labelled relevance judgments.

## 8. API documentation

With the local server running:

- Swagger UI: `http://127.0.0.1:8787/docs`
- OpenAPI JSON: `http://127.0.0.1:8787/openapi.json`
- Health: `http://127.0.0.1:8787/api/v1/health`

See [`docs/API_REFERENCE.md`](docs/API_REFERENCE.md) for the endpoint inventory and example calls.

## 9. Tests and evaluation

Run tests:

```powershell
.\.venv\Scripts\python.exe -m pytest -q
```

or:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\TEST_WINDOWS.ps1
```

The maintainer's current local test run completed with **26 passed**. Tests use deterministic doubles for embeddings and vector operations where appropriate. This verifies application logic; it does not replace a full real-data integration and relevance evaluation.

The built-in 25-query corpus is synthetic and intended for development regression checks. Report Hit Rate@5, MRR, mean latency and p95 latency alongside the query set, corpus size, embedding model, hardware and warm/cold status. Never tune and report on the same held-out test set as if it were independent.

See [`docs/benchmark_protocol.md`](docs/benchmark_protocol.md).

## 10. Known boundaries before production

- M1 SQLite sync is a manual read-only pull, not a live subscription.
- M4 must provide confirmed business mappings; unconfirmed IDs remain blank/unassigned.
- The bundled sample workspace and benchmark labels are synthetic.
- Search ranking scores are not calibrated confidence probabilities.
- A local unauthenticated development API must remain bound to localhost. Do not expose it publicly without authentication, authorization, TLS, rate limits, request limits, monitoring and a security review.
- Full multi-module integration and production data quality have not yet been signed off.

See [`docs/TROUBLESHOOTING.md`](docs/TROUBLESHOOTING.md) for common setup/runtime issues.

## Relevance gate and database-only answering

Hybrid retrieval uses `cross-encoder/ms-marco-MiniLM-L-6-v2` by default. Configure `M3_CROSS_ENCODER_ENABLED`, `M3_CROSS_ENCODER_MODEL`, and `M3_CROSS_ENCODER_MIN_LOGIT` in `.env`. The default raw-logit threshold is an initial rejection gate and must be validated against human-labelled examples; it is not a confidence percentage. If the model fails to load, hybrid mode returns no evidence rather than substituting unverified MMR results.

M3 returns evidence chunks; it does not generate the final natural-language answer. For M5, follow [`docs/M5_DATABASE_ONLY_ANSWER_POLICY.md`](docs/M5_DATABASE_ONLY_ANSWER_POLICY.md) so unsupported questions receive an explicit no-information answer instead of an answer from pretrained knowledge.

The benchmark automatically seeds its synthetic fixtures and isolates queries to `source=synthetic_demo`, keeping imported M1 records out of synthetic relevance evaluation.
