# Module 3 development release notes

## Branch: `module-3-med`

This branch publishes the current Module 3 development implementation and teammate handoff package.

### Included

- FastAPI application and local dashboard.
- SQLite manifest, chunking, local embeddings and ChromaDB vector storage.
- BM25 + dense retrieval, RRF fusion and MMR reranking.
- Metadata filters, token-budgeted `ContextChunks` API and M1/M4 adapters.
- Updated MMR calculation that considers fused BM25/vector relevance as well as query similarity; default lambda is 0.92.
- Search UI language clarifying that the `/100` value is a relative ranking signal, not calibrated confidence.
- Windows installation/start/test scripts, AI handoff prompt and teammate-oriented docs.
- Deterministic automated test suite; maintainer's local run: 26 passed.

### Not claimed as complete

- Calibrated confidence scoring or a cross-encoder relevance model.
- Real-world, independently reviewed benchmark accuracy.
- Live M1 streaming/event subscription.
- Full M2/M4/M5 production integration.
- Production security controls or public deployment readiness.

### Suggested review order

1. Read `README.md`.
2. Follow `docs/WINDOWS_D_DRIVE_SETUP.md`.
3. Read `docs/TEAM_HANDOFF.md` and `docs/API_REFERENCE.md`.
4. Run the automated tests.
5. Load synthetic demo data and execute the benchmark.
6. Review integration/production limitations before connecting live data.
