# Module 3 release notes - 2 January 2027

## Changes

- Added configurable Cross-Encoder reranking for hybrid retrieval.
- Added raw-logit candidate rejection via `M3_CROSS_ENCODER_MIN_LOGIT`; it is explicitly not a calibrated confidence score.
- Changed hybrid reranker failure handling to abstain instead of silently substituting unrelated MMR results.
- Isolated benchmark and ablation queries to the idempotently seeded `synthetic_demo` source so M1 records cannot pollute relevance labels.
- Updated Search UI labels to describe scores as retrieval signals, not rank percentages or confidence.
- Added the M5 database-only answer policy without changing the M5 `ContextChunks` response contract.
- Replaced Windows setup/start/test scripts with ASCII-only PowerShell 5.1-compatible versions. The start script checks port 8787 before launching.

## Validation

- Automated tests are included in `tests/`; run `python -m pytest -q`.
- The synthetic benchmark is a development regression check only. It does not represent production accuracy.
- Production threshold selection requires a separate human-labelled validation set.
