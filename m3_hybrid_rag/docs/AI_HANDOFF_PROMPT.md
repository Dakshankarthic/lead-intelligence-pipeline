# AI handoff guide for Module 3 — Lead Engine Hybrid RAG

Use this guide when a teammate opens the repository in ChatGPT, GitHub Copilot, Cursor, Claude Code or another repository-aware assistant. The assistant must have access to the repository files (for example, open the repository workspace or attach the relevant files). This document does not grant an AI access to private local files or runtime state.

## Ready-to-paste prompt

```text
You are assisting with Module 3 — Lead Engine: Hybrid Retrieval and Context Engine
of the Automated B2B Lead Intelligence Pipeline. First inspect the repository files;
do not answer from assumptions. Read, in order:

1. AGENTS.md
2. README.md (repository root)
3. contracts/contracts.json
4. m3_hybrid_rag/README.md
5. m3_hybrid_rag/docs/ARCHITECTURE.md
6. m3_hybrid_rag/docs/TEAM_HANDOFF.md
7. m3_hybrid_rag/docs/API_REFERENCE.md
8. m3_hybrid_rag/docs/WINDOWS_D_DRIVE_SETUP.md
9. m3_hybrid_rag/docs/SECURITY_AND_DATA_HANDLING.md
10. m3_hybrid_rag/docs/benchmark_protocol.md
11. m3_hybrid_rag/docs/TROUBLESHOOTING.md and RELEASE_NOTES.md as needed.

Then give me a concise but complete project briefing covering: Module 3's purpose;
architecture and data flow; folder structure; prerequisites and clean installation;
Windows/D-drive start, stop and test commands; dashboard sections; supported file
types; ingestion and indexing behavior; BM25, dense vectors, RRF and MMR; metadata
filters and context-token budgeting; M1 input paths; M4 confirmed identity mapping;
M5 ContextChunks request/response contract; M2 coordination boundary; API endpoints;
benchmark metrics and correct interpretation; security rules; known limitations;
troubleshooting; and the exact tasks that remain for team acceptance.

Rules:
- Cite repository file paths and headings for important claims.
- Separate implemented/tested behavior from proposed or not-yet-integrated work.
- Never claim M1-M5 is fully connected. M1 SQLite is a manual read-only pull; M2
  has no direct runtime dependency in the current M3 path; M4 mappings must be
  confirmed; M5 needs joint end-to-end validation.
- The result score is a relative retrieval/ranking signal, not a calibrated
  confidence percentage. Synthetic benchmark data is not real-world accuracy.
- Treat contracts/contracts.json as authoritative. Do not change shared fields
  without agreement from affected module owners.
- Never inspect or expose .env, .venv, databases, Chroma data, uploads, logs,
  model caches, credentials or private data. Use .env.example only.
- For code changes, explain the proposed files, make focused edits, add tests,
  run `python -m pytest -q` from m3_hybrid_rag, and update documentation.
- If repository evidence does not answer a question, say exactly what is missing
  and identify the person/module that needs to confirm it; do not invent an answer.

My question/task is: [INSERT QUESTION HERE]
```

## What a teammate should ask the assistant

- **Understand the module:** “Explain the M3 data flow from a RawRecord to the ContextChunks returned to M5. Cite the source files.”
- **Set it up:** “Guide me through a clean Windows installation on D: using the setup guide. Do not assume a local `.env` or database already exists.”
- **Integrate M1:** “Show the exact M1 JSONL fields and read-only SQLite setup. Explain how to verify sync without changing M1 data.”
- **Integrate M4:** “Validate this proposed mapping payload against the shared MatchedLead contract and M3 endpoint. Do not treat unconfirmed matches as canonical.”
- **Integrate M5:** “Build a client request for `/api/v1/retrieve` and validate the returned ContextChunks envelope against the shared contract.”
- **Coordinate M2:** “Identify where an M2 job scheduler could call M1/M3 and what retry/idempotency decisions the team must agree on. Do not claim a queue client already exists in M3.”
- **Debug:** “Read the relevant source and test files, explain the likely cause, then give the smallest safe PowerShell or code fix.”
- **Evaluate:** “Explain the benchmark result, check whether the expected labels exist in the indexed corpus, and propose a held-out evaluation plan.”

## Important access limitation

An AI assistant can only inspect files and runtime information made available to it by the user or its connected repository/workspace tools. It cannot automatically read a teammate's `.env`, local SQLite database, Chroma index, uncommitted changes or machine state. Never paste secrets to make those files accessible.
