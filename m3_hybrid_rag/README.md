
# Lead Engine — Hybrid RAG

**Module 03: Hybrid Retrieval and Context Engine**  
**Module Maintainer:** Medwin Manuel  
**Project:** Automated B2B Lead Intelligence Pipeline  
**Runtime:** Python 3.11, FastAPI, ChromaDB, Sentence Transformers, BM25, SQLite and pytest

Module 3 converts incoming business records and approved reference documents into searchable evidence. It incrementally indexes documents, combines lexical and dense retrieval, fuses rankings using Reciprocal Rank Fusion (RRF), applies Maximal Marginal Relevance (MMR), enforces a context-token budget and exposes the shared `ContextChunks` response expected by Module 5.

> **Current status:** Working development implementation. The local Windows application, M1 SQLite pull-sync, document ingestion, retrieval endpoints, benchmark routes and 26 automated tests have been exercised by the maintainer. Full production acceptance still requires team-reviewed real-data relevance labels and end-to-end M1-M5 integration testing.

---

## 1. Capabilities

- Local dashboard with Overview, Knowledge, Search, Evaluation and Connections sections.
- Document ingestion: PDF, DOCX, TXT, Markdown, HTML, JSON, JSONL and CSV.
- Incremental indexing using SHA-256 content fingerprints and a SQLite manifest.
- Persistent ChromaDB vector index, with SQLite manifest as the application source of truth.
- BM25 lexical retrieval and Sentence Transformer dense retrieval.
- Hybrid ranking using Reciprocal Rank Fusion (RRF), followed by MMR reranking.
- Metadata filters and optional M4-confirmed `business_id` filtering.
- Chunk deduplication and context assembly with a configurable token budget.
- M1 RawRecord JSONL import and optional read-only SQLite synchronization.
- M4-confirmed business-link import using the shared `MatchedLead` shape.
- M5-compatible `ContextChunks` response envelope.
- 25-query synthetic development benchmark and BM25, vector and hybrid ablation.

## 2. Repository Layout

```text
m3_hybrid_rag/
|-- app/                    # FastAPI API, retrieval engine and indexing
|-- ui/                     # Single-page dashboard
|-- tests/                  # Automated tests
|-- docs/                   # Setup, integration, API and evaluation guides
|-- scripts/                # Demo-data helper scripts
|-- .env.example            # Safe configuration template
|-- .gitignore
|-- INSTALL_WINDOWS.ps1
|-- START_WINDOWS.ps1
|-- TEST_WINDOWS.ps1
|-- requirements.txt
|-- requirements-test.txt
`-- pyproject.toml
```

Runtime data is created locally under `data/` by default. It is intentionally not versioned.

## 3. Quick Start — Windows

### Prerequisites

- Windows 10 or Windows 11.
- Git for Windows.
- Python 3.11.
- Python Launcher (`py`).
- Internet access for initial dependency and embedding-model downloads.

### Installation

From the repository root, after checking out the `module-3-med` branch:

```powershell
Set-Location .\m3_hybrid_rag

powershell -NoProfile -ExecutionPolicy Bypass -File .\INSTALL_WINDOWS.ps1
```

### Start the application

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\START_WINDOWS.ps1
```

Open the dashboard:

http://127.0.0.1:8787

Keep the server terminal open while using the application. Press `Ctrl+C` to stop it.

The installer creates the virtual environment, installs dependencies, creates `.env` from `.env.example` if necessary, creates the local data directory and runs the test suite.

It does not change the machine-wide PowerShell execution policy.

For complete D-drive setup and troubleshooting instructions, see:

[`docs/WINDOWS_D_DRIVE_SETUP.md`](docs/WINDOWS_D_DRIVE_SETUP.md)

## 4. Configuration and Secret Handling

1. Copy `.env.example` to `.env`. The Windows installer does this automatically.
2. Keep `.env` local. It is excluded by `.gitignore` and must never be committed.
3. For M1 SQLite synchronization, configure `M1_SQLITE_PATH` with the local path to M1's `leads.db`.
4. Restart Module 3 after changing environment variables.
5. Never place API keys, passwords, private URLs, customer data or access tokens in source code, sample files, screenshots, issues or commits.

The default Sentence Transformers embedding model is downloaded on first use. No hosted LLM API key is required for the default local embedding configuration.

Only `.env.example` is intended for version control. It must contain placeholders and non-secret defaults.

See [`docs/SECURITY_AND_DATA_HANDLING.md`](docs/SECURITY_AND_DATA_HANDLING.md).

## 5. First Local Demonstration

1. Start the dashboard and open **Overview**.
2. Click **Load sample workspace** to load the synthetic demonstration corpus.
3. Open **Search**.
4. Try the query:

   `warehouse expansion loading dock logistics`

5. Open **Evaluation**.
6. Run the 25-query benchmark.
7. Run the retrieval ablation comparison.
8. Upload only documents that the project is permitted to process.

The sample companies, sample records and benchmark queries are synthetic. They are not verified companies, live public permits or production relevance evidence.

## 6. Module Integrations

| Producer / Consumer | Module 3 Interface | Current Integration Status |
|---|---|---|
| Dakshan — M1 Ingestion | `RawRecord` JSONL/JSON or read-only SQLite pull | Implemented; manual import and sync, not a live event stream |
| M4 Entity Resolution Team | Confirmed `record_id` to `business_id` links using `MatchedLead` | Mapping endpoint implemented; real M4 data and conversion remain team responsibilities |
| Akil — M5 LLM Orchestrator | `POST /api/v1/retrieve` returning `ContextChunks` | Response contract implemented; end-to-end acceptance needs joint verification |
| Vishagan — M2 Worker Gateway | Workflow, retry and rate-limit coordination | No direct M2 runtime dependency in the current M3 local retrieval path |

The shared contract at the repository root, `contracts/contracts.json`, is the source of truth.

Do not silently change field names or add required top-level response fields.

See:

- [`docs/TEAM_HANDOFF.md`](docs/TEAM_HANDOFF.md)
- [`docs/API_REFERENCE.md`](docs/API_REFERENCE.md)
- [`docs/AI_HANDOFF_PROMPT.md`](docs/AI_HANDOFF_PROMPT.md)

## 7. Retrieval Request and Response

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
  "filters": {
    "document_type": "source_record"
  }
}
```

The response contains the three required top-level fields from the shared contract:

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

**Important:** The numeric `score` currently represents a relative retrieval/ranking signal. It is not a calibrated probability or guaranteed relevance confidence. Do not describe a score of `0.91` as 91% confidence.

A calibrated confidence score requires separately evaluated relevance scoring and human-labelled relevance judgments.

## 8. API Documentation

With the local server running:

- Dashboard: http://127.0.0.1:8787
- Swagger UI: http://127.0.0.1:8787/docs
- OpenAPI JSON: http://127.0.0.1:8787/openapi.json
- Health endpoint: http://127.0.0.1:8787/api/v1/health

See [`docs/API_REFERENCE.md`](docs/API_REFERENCE.md) for the endpoint inventory and example calls.

## 9. Tests and Evaluation

Run automated tests:

```powershell
.\.venv\Scripts\python.exe -m pytest -q
```

Alternatively:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\TEST_WINDOWS.ps1
```

The maintainer's current local test run completed with **26 passed**.

Tests use deterministic doubles for embeddings and vector operations where appropriate. This verifies application logic but does not replace full real-data integration and relevance evaluation.

The built-in 25-query benchmark is synthetic and intended for development regression checks.

Report the following alongside benchmark results:

- Hit Rate @ 5
- Mean Reciprocal Rank (MRR)
- Mean latency
- P95 latency
- Query set and corpus size
- Embedding model
- Hardware
- Warm or cold execution status

Do not tune and report on the same held-out test set as if it were independent.

See [`docs/benchmark_protocol.md`](docs/benchmark_protocol.md).

## 10. Known Boundaries Before Production

- M1 SQLite synchronization is a manual read-only pull, not a live subscription.
- M4 must provide confirmed business mappings. Unconfirmed IDs remain blank or unassigned.
- The bundled sample workspace and benchmark labels are synthetic.
- Search ranking scores are not calibrated confidence probabilities.
- The local development API is unauthenticated and must remain bound to localhost.
- Do not expose the API publicly without authentication, authorization, TLS, rate limits, request limits, monitoring and a security review.
- Full multi-module integration and production data quality have not yet been signed off.

For common setup and runtime problems, see [`docs/TROUBLESHOOTING.md`](docs/TROUBLESHOOTING.md).

---

**Module 03 — Hybrid Retrieval and Context Engine**  
Maintained by Medwin Manuel.
