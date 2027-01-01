# Repository guidance for AI coding assistants

This repository is a multi-module Automated B2B Lead Intelligence Pipeline. Before answering project questions or changing code, inspect the relevant source files and the shared contract. Do not rely on assumptions from the module names alone.

## Required reading for Module 3 work

1. `README.md` at the repository root.
2. `contracts/contracts.json` for authoritative shared schemas.
3. `m3_hybrid_rag/README.md`.
4. `m3_hybrid_rag/docs/ARCHITECTURE.md`.
5. `m3_hybrid_rag/docs/TEAM_HANDOFF.md`.
6. `m3_hybrid_rag/docs/API_REFERENCE.md`.
7. `m3_hybrid_rag/docs/WINDOWS_D_DRIVE_SETUP.md`.
8. `m3_hybrid_rag/docs/SECURITY_AND_DATA_HANDLING.md`.
9. `m3_hybrid_rag/docs/benchmark_protocol.md`.
10. `m3_hybrid_rag/docs/TROUBLESHOOTING.md` and `docs/RELEASE_NOTES.md` when relevant.

For a ready-to-paste prompt, use `m3_hybrid_rag/docs/AI_HANDOFF_PROMPT.md`.

## Accuracy rules

- Clearly distinguish implemented behavior, tested behavior, planned work and external dependencies.
- Do not claim that the entire M1–M5 pipeline is live or production-ready. M1 SQLite synchronization is a manual read-only pull; M2 has no direct runtime dependency in the current M3 path; M4 mappings require confirmed input; M5 integration is defined by the `ContextChunks` contract and still needs joint end-to-end acceptance.
- Treat `contracts/contracts.json` as the shared source of truth. Do not silently change required fields or response envelopes. Coordinate breaking changes with affected module owners.
- The retrieval `score` is a relative ranking signal, not a calibrated confidence probability. Synthetic benchmark results are development-only and must not be presented as real-world accuracy.
- Keep synthetic demo data clearly labelled. Do not invent real businesses, matches, or external integrations.

## Security and local environment rules

- Never read, print, copy, summarize, or commit `.env`, `.venv`, database files, Chroma indexes, uploads, logs, model caches or local user data. Use `.env.example` for configuration guidance.
- Never expose credentials, tokens, private URLs or personal data in responses, code, logs or documentation. If a secret is suspected to be committed, recommend revoking/rotating it and following the repository's secret-removal process.
- Keep the development server bound to `127.0.0.1` unless an approved security design adds authentication, authorization and TLS.

## Change workflow

- Work inside `m3_hybrid_rag/` for M3-only changes unless a shared contract or workflow change is required.
- Add or update deterministic tests for behavior changes.
- Run from `m3_hybrid_rag/`: `python -m pytest -q`.
- Update the relevant docs whenever setup, endpoint, config, integration or retrieval semantics change.
- Before recommending a Git commit, inspect `git status --short` and `git diff --cached`; stage explicit paths only. Never recommend `git add .` without first reviewing all untracked/local files.
