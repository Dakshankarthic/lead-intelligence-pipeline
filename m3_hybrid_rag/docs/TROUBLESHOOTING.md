# Troubleshooting

## `py -3.11` is not recognized

Install Python 3.11 from python.org and enable the Python Launcher. Close and reopen PowerShell, then run `py -3.11 --version`.

## PowerShell says script execution is disabled

Use the documented process-scoped command:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\INSTALL_WINDOWS.ps1
```

This does not change the machine-wide execution policy.

## Dashboard cannot find `.venv`

Run the installer from the `m3_hybrid_rag` directory. Confirm the path exists:

```powershell
Test-Path .\.venv\Scripts\python.exe
```

Do not manually copy another machine's virtual environment. Recreate it with `INSTALL_WINDOWS.ps1` if necessary.

## `pytest` reports `unrecognized arguments: -\`

Do not type a trailing backslash after `-q`. Use exactly:

```powershell
.\.venv\Scripts\python.exe -m pytest -q
```

## SQLite status says M1 is not configured

Check the local `.env` value and use forward slashes or escaped Windows backslashes, for example:

```dotenv
M1_SQLITE_PATH=D:/LeadEngine/lead-intelligence-pipeline/m1_ingestion_rust/leads.db
```

Save `.env` and restart the server. Check that the path exists with `Test-Path`.

## SQLite sync returns HTTP 409

`M1_SQLITE_PATH` is empty or not loaded. Set it in `.env`, restart M3, and check `/api/v1/integrations/module1/sqlite/status`.

## SQLite sync returns HTTP 404

The configured path does not exist. Confirm the M1 command's `--db` output path and update `.env`.

## First search is slow or prints Hugging Face warnings

The first embedding operation may download the public `all-MiniLM-L6-v2` model. An unauthenticated public download warning is informational. On Windows, a symlink-cache warning means duplicate files may use more disk space; it does not normally prevent model caching. Later runs should use the local cache.

## `chromadb` collection reports a model mismatch

Do not mix embedding vectors from different embedding models in one collection. Set a new `M3_COLLECTION` name in `.env`, then re-index the intended documents into that new collection. Keep the old local data until the team confirms it can be retired.

## Search returns empty or unexpected results

1. Confirm Overview shows the expected document and chunk counts.
2. Check the document text on the Knowledge page.
3. Remove filters temporarily, then add them back one at a time.
4. Check that a `business_id` filter uses an M4-confirmed ID.
5. Compare BM25, vector and hybrid modes in Evaluation.
6. Inspect the retrieved document IDs and their provenance before changing ranking parameters.

## Evaluation shows low Hit Rate

The bundled labels apply only to the bundled synthetic workspace. Load the sample workspace before running its development benchmark. Do not compare labels from the synthetic corpus against unrelated real M1 records. For project reporting, create a reviewed relevance set for the actual data.

## Two SQLite-related tests fail after `.env` is configured

Tests that need an unconfigured environment must explicitly set `M1_SQLITE_PATH` to an empty value during the test. Do not delete or overwrite the real local `.env` just to satisfy the tests. See `tests/test_api.py` for the isolated test setup.

## Stop and restart

Press `Ctrl+C` in the terminal running Uvicorn, then launch again with:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\START_WINDOWS.ps1
```
