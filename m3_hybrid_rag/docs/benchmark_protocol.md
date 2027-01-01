# Module 3 retrieval evaluation protocol

## Purpose

The built-in benchmark is a deterministic development regression check. It evaluates the same 25 labelled synthetic queries for retrieval Hit Rate@5, Mean Reciprocal Rank (MRR), mean latency and p95 latency. Ablation compares BM25-only, vector-only and hybrid retrieval on the same demo corpus/labels.

## Important interpretation rules

- The built-in 25 queries and demo documents are synthetic.
- The benchmark is meaningful only when its expected document IDs exist in the corresponding sample corpus. Running it against a different corpus can produce misleading misses.
- A Hit means at least one labelled relevant document is returned in the top five. It does not assess factual correctness of generated answers.
- MRR rewards a relevant result appearing near the top of the ranked list.
- Mean and p95 latency are machine-, corpus-, cache- and model-state-dependent. Report cold-start model-download time separately from warm search latency.
- The Search page's normalized `/100` display is a relative rank signal, not a probability or calibrated relevance confidence.
- A top result score of 100 does not mean 100% correctness. Do not tune the UI to force a preferred score distribution.

## Development benchmark procedure

1. Start M3 and load the sample workspace.
2. Check that the expected demo documents are indexed.
3. Run the 25-query benchmark at `top_k=5`.
4. Run the retrieval ablation (BM25, vector, hybrid).
5. Save the benchmark ID, query set version, indexed document/chunk counts, embedding model, configuration, machine CPU/RAM, Python version and timestamp.
6. Inspect misses, retrieved IDs and source passages. Do not change ranking parameters without recording the before/after configuration.

## Production-quality evaluation plan

1. Build at least 25 representative queries from approved real business/domain records; more is preferable for stable evaluation.
2. Have two reviewers independently label relevant documents/passages and adjudicate disagreements.
3. Include exact-match, paraphrase, alias-heavy, multi-document, ambiguous, stale and no-evidence queries.
4. Hold out a query set from model/chunk/ranking tuning.
5. Compare BM25, vector, RRF hybrid, and RRF + MMR under the same corpus snapshot.
6. Report Hit Rate@K, Precision@K, Recall@K, MRR, NDCG@K when graded relevance is available, p50/p95 latency, token use and empty/no-evidence correctness.
7. Report warm and cold latency separately and state hardware/software/model versions.
8. Keep raw query IDs, judged document IDs, config and result JSON with the review/PR.

## Confidence score requirements

A ranking score is not a calibrated confidence probability. A separate score intended to represent confidence must be trained or calibrated against reviewed query-document relevance judgements, validated on held-out data, checked for calibration drift, and documented with its intended interpretation. Until that work exists, call the current field a ranking score.
