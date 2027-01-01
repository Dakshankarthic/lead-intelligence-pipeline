# Team repository audit — 2 January 2027

Audit scope: public repository `Dakshankarthic/lead-intelligence-pipeline`, default branch `main`, and all branches returned by GitHub at the time of inspection. This document records what was visible in GitHub; it does not claim to inspect uncommitted local work.

## Repository state observed

- Default branch: `main`
- `main` commit: `374f769386fa8a06aa37b00e5da475b616a21a45`
- Main commit message: `feat(m1): add verified Rust ingestion pipeline and shared contracts`
- Main commit author/date: Dakshan karthic, 2027-01-01 09:22 UTC
- Other branch: `m4_entity_resolution`, commit `29952d84318aeee5b8ee4ee94ef93576c3db5e29`
- `m4_entity_resolution` is one commit ahead of main and has no pull request in the observed PR list.
- No M2 or M5 implementation directory was present in either inspected branch.
- No real permit/tender dataset or actual master-business-directory file was committed in the inspected trees.

## Main branch contents

```text
README.md
contracts/contracts.json
m1_ingestion_rust/
  .gitignore
  Cargo.lock
  Cargo.toml
  README.md
  fixtures/sample_permits.jsonl
  src/adapters.rs
  src/drift.rs
  src/error.rs
  src/lib.rs
  src/main.rs
  src/models.rs
  src/normalize.rs
  src/pipeline.rs
  src/storage.rs
  tests/integration_tests.rs
```

The root README is only a project title. M1 has its own useful quickstart and feature summary.

## What M1 contains

- `adapters.rs`: `SourceAdapter` trait, JSONL file adapter, HTTP JSON array adapter, HTML selector parser adapter.
- `normalize.rs`: whitespace and optional-field normalization, SHA-256 fingerprinting, `RawRecord` construction.
- `models.rs`: `RawRecord`, `InboundPayload`, drift alert types and run telemetry.
- `storage.rs`: SQLite WAL, `raw_records` and `ingestion_runs`, transactional insert-or-ignore batches, seven-day run baseline, telemetry storage.
- `drift.rs`: zero-record, greater-than-50% volume drop and null-rate spike checks.
- `pipeline.rs`: fetch → normalize (inside the adapter) → batch storage → drift check → telemetry.
- `main.rs`: currently instantiates the JSONL file adapter from CLI flags; it does not expose a service/API or CLI adapter selection for HTTP/HTML.
- `tests/integration_tests.rs`: duplicate replay, HTML selector drift, volume drop and null-rate tests.

### M1 observations and engineering follow-ups

1. The HTTP adapter deserializes the full JSON response into `Vec<Value>`; the HTML adapter parses an HTML string passed to it. They demonstrate connector implementations but are not, by themselves, a configured live municipality source registry or end-to-end live feed.
2. JSONL is read one line at a time, but `FetchBatch` stores valid records in a vector before the pipeline writes them. The current full source-to-database path is therefore not strictly bounded-memory streaming for arbitrarily large feeds.
3. `main.rs` uses `JsonlFileAdapter` only. HTTP and HTML adapters are library components, not wired as CLI options in the current executable.
4. `storage.rs` uses `INSERT OR IGNORE`. It safely prevents duplicates, but a changed payload using an already-existing `record_id` is ignored rather than updating the row. The team should agree on whether record IDs are immutable or changed content requires update/version semantics.
5. The seven-day baseline averages ingestion runs over a rolling seven-day window. It is a run-level average; daily-volume semantics depend on the ingestion schedule.
6. A zero-result HTML selector test exists. There is no separate test named for a blank JSONL feed.
7. The README asks contributors to run `cargo test` and strict Clippy, but no CI workflow or committed command output was in the inspected tree. Passing status must be verified locally.
8. The six fixture rows are synthetic test records. Row PRM-2027-005 duplicates PRM-2027-001 by content; PRM-2027-006 has a null company hint.

These are scope/acceptance observations, not a dismissal of the implementation. The committed code is a substantive Module 1 foundation.

## Other branch: `m4_entity_resolution`

This branch adds:

```text
m4_entity_resolution/
  matcher.py
  normalize.py
  schemas.py
  tests/test_matcher.py
  tests/test_schemas.py
```

Observed capabilities:

- RapidFuzz company-name comparison.
- Candidate blocking by exact name, significant token and prefix, optionally narrowed by a detected city/PIN.
- Optional address similarity boost.
- Three decision bands: auto-match at or above 0.90, tie-break from 0.60 to below 0.90, reject below 0.60.
- Strict Pydantic v2 schemas for raw record, matched lead, tie-break job and result.
- A helper to stream batches of M1 `raw_records` from SQLite in read-only mode using a `rowid` cursor.
- Test code builds a synthetic 50,000-business master directory and 10,000 noisy records for a speed/accuracy exercise.

### M4 observations and integration gaps

1. No real master-business-directory data file was present in the branch.
2. `EntityMatcher.match_batch()` returns its own `MatchResult` objects. Those are not automatically the shared `MatchedLead` objects; an explicit conversion step is needed before downstream modules consume the shared contract.
3. The performance test computes a `wrong_auto` value but does not assert it. It asserts runtime below three seconds and found proportion above 0.95 on generated cases. Treat the speed/accuracy test as a synthetic development check, not a measured result on a real master directory.
4. No module-level README or dependency manifest was present in the M4 directory in the inspected branch.
5. The branch is separate from main and should be merged only via the team's agreed PR review process.

## Shared contracts visible in `contracts/contracts.json`

- `RawRecord`: record_id, source, raw_text, company_hint, address, content_hash, fetched_at.
- `MatchedLead`: record_id, business_id, match_confidence, priority_score, reason_codes.
- `ContextChunks`: query_id, chunks[{text, source, score, metadata}], total_tokens.
- `ExtractedAction`: record_id, category, structured_fields, draft_text, needs_human.

## What Module 3 must do in this architecture

The architecture report assigns M3 incremental domain-document indexing and hybrid retrieval, and defines M3 as the producer of `ContextChunks` consumed by M5. M1 `RawRecord` can be indexed as supplementary event context, but it is not a replacement for domain/company documents. M4's confirmed `business_id` should be used to associate event context with the canonical company identity.

The architecture specifies incremental manifest-backed indexing, a FastAPI `/retrieve` API with BM25 + vector MMR, metadata pre-filtering and chunk deduplication, token-budgeted context assembly, and a benchmark over at least 25 representative queries reporting Hit Rate@k and p95 latency.

## GitHub paths inspected

- [Repository](https://github.com/Dakshankarthic/lead-intelligence-pipeline)
- [Main branch](https://github.com/Dakshankarthic/lead-intelligence-pipeline/tree/main)
- [M1 source](https://github.com/Dakshankarthic/lead-intelligence-pipeline/tree/main/m1_ingestion_rust/src)
- [Shared contracts](https://github.com/Dakshankarthic/lead-intelligence-pipeline/blob/main/contracts/contracts.json)
- [M4 branch](https://github.com/Dakshankarthic/lead-intelligence-pipeline/tree/m4_entity_resolution/m4_entity_resolution)
- [M4 matcher](https://github.com/Dakshankarthic/lead-intelligence-pipeline/blob/m4_entity_resolution/m4_entity_resolution/matcher.py)
- [M4 schemas](https://github.com/Dakshankarthic/lead-intelligence-pipeline/blob/m4_entity_resolution/m4_entity_resolution/schemas.py)

Audit reflects the repository state observed on 2 January 2027; re-check before merging or final submission.
