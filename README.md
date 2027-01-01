# Automated B2B Lead Intelligence Pipeline

This branch contributes **Module 3 — Hybrid Retrieval and Context Engine** to the shared project.

## Module ownership and handoffs

| Module | Responsibility | Main handoff |
|---|---|---|
| M1 — Ingestion | Source ingestion and `RawRecord` normalization | `RawRecord` |
| M2 — Worker Gateway | Queueing, retries, rate limiting and workflow execution | Operational job/event contracts |
| M3 — Hybrid RAG | Document indexing, hybrid evidence retrieval and context budgeting | `ContextChunks` to M5 |
| M4 — Entity Resolution | Canonical business identity and priority signals | `MatchedLead` |
| M5 — LLM Orchestrator | Evidence-grounded extraction and structured actions | `ExtractedAction` |

The shared data contracts are maintained in [`contracts/contracts.json`](contracts/contracts.json). Module 3 implementation, setup and handoff documentation are in [`m3_hybrid_rag/`](m3_hybrid_rag/).

## Start Module 3

Use the `module-3-med` branch, then follow [`m3_hybrid_rag/README.md`](m3_hybrid_rag/README.md) and [`m3_hybrid_rag/docs/WINDOWS_D_DRIVE_SETUP.md`](m3_hybrid_rag/docs/WINDOWS_D_DRIVE_SETUP.md).

## Branch scope

This branch adds the M3 implementation and documentation while retaining the existing M1 source and shared contracts from `main`. It does not merge or overwrite other module branches. See the M3 README for verified capabilities, test scope and production limitations.

For AI coding assistants, read [`AGENTS.md`](AGENTS.md) before answering project questions or modifying code.
