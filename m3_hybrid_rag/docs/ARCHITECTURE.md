# Module 3 architecture

## Request/data flow

```text
M1 RawRecord JSONL / SQLite (read-only pull)
                 |
                 v
       M3 ingestion adapters
                 |
                 v
    Text extraction and normalization
                 |
                 v
       Chunking + content hashes
                 |
        +--------+---------+
        |                  |
        v                  v
 SQLite manifest     Embedding provider
 (metadata/state)      (local model or Ollama)
        |                  |
        |                  v
        |              ChromaDB
        |                  |
        +--------+---------+
                 |
                 v
          Retrieval request
                 |
       +---------+---------+
       |                   |
       v                   v
      BM25             Dense vectors
       |                   |
       +---------+---------+
                 |
                 v
     Reciprocal Rank Fusion (RRF)
                 |
                 v
             MMR rerank
                 |
                 v
       Metadata/business filters
       + token-budgeted context
                 |
                 v
        ContextChunks response
                 |
                 v
           M5 orchestrator
```

M4-confirmed `business_id` mappings enrich M1 records after import. M2 scheduling/queue integration is not a direct runtime dependency in the current local M3 service and requires an explicit team design decision.

## Storage responsibilities

- **SQLite manifest:** authoritative document/chunk metadata, content hashes and indexing state.
- **ChromaDB:** persistent dense vectors and their searchable metadata.
- **Embedding provider:** default local Sentence Transformers (`all-MiniLM-L6-v2`); optional local Ollama embedding endpoint.
- **BM25:** lexical ranking over the manifest-backed chunk snapshot.

Use the reconcile endpoint when the vector collection and manifest are out of sync. Do not manually delete runtime files while the application is running.

## Relevance and ranking semantics

- BM25 contributes exact/term-based evidence.
- Dense retrieval contributes semantic similarity evidence.
- RRF combines ranks from the two retrieval lists.
- MMR balances relevance against redundancy; the current default `mmr_lambda` is 0.92.
- The displayed normalized score is a relative ranking signal. It is not calibrated confidence.

## Persistence and idempotency

Documents are assigned stable IDs/content hashes. Re-ingesting unchanged content is skipped; changed content is updated through the manifest/vector reconciliation path. M1 sync uses the source `record_id` to maintain stable M1 document identity.

## Boundaries

- The default dashboard/API has no authentication and is local-only.
- M1 sync is manual, read-only pull.
- The default demo corpus is synthetic.
- Full external service hosting, M2 orchestration, M4 master-directory production matching and M5 end-to-end validation remain outside this module's current verified scope.
