# Module 3 release package

Package: `module-3-med-release-v2-UPDATED.zip` (updated replacement package)
Release date: 2 January 2027

## Included

- Complete Module 3 FastAPI application, dashboard, documentation, setup scripts and tests.
- Shared root contracts used by M1, M3, M4 and M5.
- Hybrid retrieval with an optional/configurable Cross-Encoder reranker and raw-logit rejection threshold.
- A synthetic benchmark that auto-seeds its test corpus and isolates evaluation to `source=synthetic_demo`.
- The database-only answer policy for the M5 consumer.
- Windows PowerShell 5.1-compatible ASCII-only install, start and test scripts.

## Validation performed while assembling this package

- `python -m pytest -q`: 31 tests passed.
- 25-query synthetic benchmark using the deterministic test embedder/vector store: Hit Rate@5 100%, MRR 0.757.
- Synthetic BM25/vector/hybrid ablation using the deterministic test embedder/vector store: Hit Rate@5 100% for each mode.
- ZIP integrity and required path checks passed after extraction.

These benchmark measurements are local deterministic development checks, not production accuracy claims. The real Cross-Encoder weights were not downloaded or evaluated during package assembly. Validate `M3_CROSS_ENCODER_MIN_LOGIT` against human-labelled queries on the target machine before claiming relevance accuracy.

## Excluded on purpose

- `.env` and secrets
- `.venv` and Python caches
- SQLite databases and WAL/SHM files
- ChromaDB indexes and uploaded runtime data
- Git metadata and temporary patch/backup scripts

When replacing an existing local checkout, back up its `.env` and `data` folder first, then merge the extracted source files into the repository root. Do not replace the repository `.git` folder.
