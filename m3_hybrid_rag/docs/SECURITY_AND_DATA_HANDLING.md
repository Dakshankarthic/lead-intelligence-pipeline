# Security and data handling

## Never commit local secrets or state

The repository intentionally excludes:

- `.env` and `.env.*` files (except the safe, tracked `.env.example` template).
- `.venv`, virtual environments, Python bytecode and test caches.
- Local SQLite databases, WAL/SHM files, ChromaDB collections and uploads.
- Logs, local archives, IDE settings and model caches.

Before every commit, inspect `git status --short` and `git diff --stat`. Do not use `git add .` from a folder containing unreviewed data. Stage only the intended source, documentation, tests and safe templates.

## Credential policy

- Never hard-code API keys, access tokens, passwords, private keys, connection strings or personal credentials.
- Do not paste secrets into GitHub issues, PR descriptions, screenshots or logs.
- If a credential is accidentally committed, removing it in a later commit is not enough. Revoke/rotate it immediately, then follow the repository's secret-removal process.
- `.env.example` must contain placeholders/blank values only. Real credentials belong in a local `.env` or approved secret manager and must not be uploaded.
- The default local Sentence Transformers setup downloads a public model. It does not need a Hugging Face token.

## Data minimization

- Index only information the project is permitted to process.
- Preserve source identifiers, source URLs and timestamps where available.
- Keep unverified `company_hint` values separate from M4-confirmed `business_id` values.
- Do not commit real company datasets, permit exports, customer data or personally identifying records unless the project owner has explicitly approved the data and its licence/handling rules.
- Use the synthetic demo corpus for screenshots and development demonstrations.

## Network exposure

The development server has no authentication or authorization. The default launcher binds to `127.0.0.1` and is intended for local use. Do not bind it to `0.0.0.0`, deploy it to a public host, or expose it through a tunnel until authentication, authorization, TLS, rate limiting, upload controls, logging policy and security review are implemented.

## Pre-push checklist

- [ ] `.env` is not staged.
- [ ] `.venv/` and `__pycache__/` are not staged.
- [ ] No `.db`, `.sqlite`, Chroma files, uploads, logs or model cache is staged.
- [ ] No access tokens, API keys or passwords occur in changed files.
- [ ] Only intended source code, tests, docs, workflow and `.env.example` are included.
- [ ] Any real data shown in documentation is synthetic or approved for publication.
