# Contributing to Module 3

## Before changing code

1. Read the module README, architecture guide and team handoff.
2. Keep `contracts/contracts.json` as the shared schema source of truth.
3. Confirm API or schema changes with the downstream owner before changing required fields.
4. Keep synthetic/demo records clearly labelled and never mix them with claims about real leads.

## Development workflow

```powershell
# from repository root
git switch module-3-med
git pull --ff-only
Set-Location .\m3_hybrid_rag
.\.venv\Scripts\python.exe -m pytest -q
```

Create a focused feature/fix branch from `module-3-med` for team-reviewed work. Do not force-push shared branches. Include test coverage and update docs when changing behavior, configuration, endpoints, contracts or setup.

## Pull request checklist

- [ ] Tests pass locally.
- [ ] API/contract changes are coordinated with affected module owners.
- [ ] New ingestion/indexing behavior is idempotent and has tests.
- [ ] Retrieval changes are measured with a labelled benchmark, with before/after results.
- [ ] Latency and memory impact are considered.
- [ ] Source provenance and business identity are preserved.
- [ ] Docs and examples match the implementation.
- [ ] No `.env`, virtualenv, DB, Chroma store, upload, log, model cache or secret is staged.
- [ ] Synthetic data is labelled; real datasets are approved before commit.
