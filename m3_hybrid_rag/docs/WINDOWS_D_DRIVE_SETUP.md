# Windows setup guide — D drive

This is the supported local setup for a teammate cloning the repository. It assumes Python 3.11 and Git for Windows are installed.

## 1. Clone the project and check out Module 3

Open PowerShell:

```powershell
New-Item -ItemType Directory -Force D:\LeadEngine | Out-Null
Set-Location D:\LeadEngine
git clone https://github.com/Dakshankarthic/lead-intelligence-pipeline.git
Set-Location D:\LeadEngine\lead-intelligence-pipeline
git fetch origin
git switch --track -c module-3-med origin/module-3-med
```

If the repository is already cloned, skip `git clone` and run the remaining commands from its root. The branch name is `module-3-med` (Git refs cannot contain spaces); the contribution is titled **Module 3 — Med** in the documentation.

## 2. Verify the folder layout

```text
D:\LeadEngine\lead-intelligence-pipeline\
├── contracts\contracts.json
├── m1_ingestion_rust\
└── m3_hybrid_rag\
    ├── INSTALL_WINDOWS.ps1
    ├── app\
    ├── docs\
    └── ui\
```

There must be one `m3_hybrid_rag` folder, not a nested `m3_hybrid_rag\m3_hybrid_rag` folder.

## 3. Install dependencies and run the tests

```powershell
Set-Location D:\LeadEngine\lead-intelligence-pipeline\m3_hybrid_rag
py -3.11 --version
powershell -NoProfile -ExecutionPolicy Bypass -File .\INSTALL_WINDOWS.ps1
```

The script creates a local `.venv`, installs runtime and test dependencies, creates `.env` from `.env.example` when needed, creates `data\`, and runs pytest. It does not change the machine-wide execution policy.

If the only error is that `py -3.11` is not found, install Python 3.11 and enable the Python Launcher, then reopen PowerShell.

## 4. Configure M1 read-only sync (optional)

If M1 has produced `leads.db`, edit the local `.env` file in `m3_hybrid_rag` and set the actual local path. Example:

```dotenv
M1_SQLITE_PATH=D:/LeadEngine/lead-intelligence-pipeline/m1_ingestion_rust/leads.db
```

Save `.env` and restart M3. Open **Knowledge → Sync database**. M3 opens M1 SQLite in read-only mode; it does not write to M1. This is a manual pull operation, so run it again when new M1 records are available.

Never commit `.env` or the database file.

## 5. Start the dashboard

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\START_WINDOWS.ps1
```

Open `http://127.0.0.1:8787`. Keep the terminal open while using the dashboard. Press `Ctrl+C` in that terminal to stop it.

The first real embedding/indexing request may download `sentence-transformers/all-MiniLM-L6-v2`. The model is public and cached locally by Hugging Face. An unauthenticated-download warning is normally informational; no Hugging Face token is required for this public model. Windows may warn that symlink-based caching is unavailable; caching still works but can use more disk space.

## 6. Use the dashboard

- **Overview:** API status and index totals.
- **Knowledge:** upload documents, import M1 JSONL records, pull from M1 SQLite, review indexed documents.
- **Search:** run BM25/vector/hybrid retrieval; apply document-type or confirmed business filters; copy `ContextChunks`.
- **Evaluation:** run the 25-query synthetic development benchmark and compare retrieval modes.
- **Connections:** review the expected M1/M4/M5/M2 handoff information.

Use the synthetic workspace for a safe demonstration only. Do not label its data as real company intelligence.

## 7. Common commands

```powershell
# Run the test suite
.\.venv\Scripts\python.exe -m pytest -q

# Run the server directly
.\.venv\Scripts\python.exe -m uvicorn app.main:app --host 127.0.0.1 --port 8787

# Inspect API routes
Start-Process http://127.0.0.1:8787/docs
```

For errors, see [`TROUBLESHOOTING.md`](TROUBLESHOOTING.md).
