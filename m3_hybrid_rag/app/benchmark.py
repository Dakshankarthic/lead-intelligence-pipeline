from __future__ import annotations

import time
import uuid
from .demo_data import benchmark_cases
from .schemas import RetrieveRequest


def percentile95(values: list[float]) -> float:
    if not values:
        return 0.0
    ordered = sorted(values)
    index = max(0, min(len(ordered) - 1, int(0.95 * len(ordered) + 0.999999) - 1))
    return float(ordered[index])


def _prepare_benchmark_corpus(engine) -> None:
    """Idempotently ensure the benchmark's own synthetic documents are indexed."""
    engine.seed_demo()


def _benchmark_request(case: dict, top_k: int, mode: str = "hybrid") -> RetrieveRequest:
    """Keep benchmark relevance judgments isolated from imported M1 records."""
    return RetrieveRequest(
        query=case["query"],
        top_k=top_k,
        max_tokens=8000,
        candidate_k=60,
        retrieval_mode=mode,
        filters={"source": "synthetic_demo"},
    )


def run_benchmark(engine, top_k: int = 5) -> dict:
    _prepare_benchmark_corpus(engine)
    results = []
    latencies = []
    reciprocal_ranks = []
    for case in benchmark_cases():
        started = time.perf_counter()
        response = engine.retrieve(_benchmark_request(case, top_k, "hybrid"))
        latency = (time.perf_counter() - started) * 1000
        latencies.append(latency)
        ranked_ids = []
        first_rank = None
        relevant = set(case["relevant_document_ids"])
        for rank, chunk in enumerate(response["chunks"], start=1):
            doc_id = chunk["metadata"].get("document_id")
            if doc_id and doc_id not in ranked_ids:
                ranked_ids.append(doc_id)
            if first_rank is None and doc_id in relevant:
                first_rank = rank
        hit = first_rank is not None
        reciprocal_ranks.append(1.0 / first_rank if first_rank else 0.0)
        results.append({"query": case["query"], "hit": hit, "latency_ms": round(latency, 2),
                        "retrieved_document_ids": ranked_ids, "relevant_document_ids": list(relevant)})
    n = len(results)
    return {
        "benchmark_id": f"bench-{uuid.uuid4().hex[:10]}", "dataset": "synthetic_module3_25_query_v1",
        "query_count": n, "hit_rate_at_5": sum(r["hit"] for r in results) / max(1, n),
        "mean_latency_ms": sum(latencies) / max(1, n), "p95_latency_ms": percentile95(latencies),
        "mean_reciprocal_rank": sum(reciprocal_ranks) / max(1, n), "results": results,
        "note": "Synthetic, hand-labelled development benchmark. The benchmark auto-seeds and filters to source=synthetic_demo so imported M1 records cannot pollute its relevance evaluation. Replace labels with team-approved real relevance judgments before production claims. Latency includes local embedding and retrieval on this machine.",
    }


def run_ablation(engine, top_k: int = 5) -> dict:
    """Compare candidate/ranking baselines on the same labelled synthetic query set."""
    _prepare_benchmark_corpus(engine)
    modes = ["bm25", "vector", "hybrid"]
    summary = {}
    for mode in modes:
        hits = 0; rr = []; latencies = []
        for case in benchmark_cases():
            started = time.perf_counter()
            response = engine.retrieve(_benchmark_request(case, top_k, mode))
            latency = (time.perf_counter() - started) * 1000
            latencies.append(latency)
            relevant = set(case["relevant_document_ids"])
            rank = None
            for i, chunk in enumerate(response["chunks"], start=1):
                if chunk["metadata"].get("document_id") in relevant:
                    rank = i; break
            if rank is not None:
                hits += 1; rr.append(1.0 / rank)
            else:
                rr.append(0.0)
        n = len(benchmark_cases())
        summary[mode] = {"hit_rate_at_5": hits / max(1, n), "mrr": sum(rr) / max(1, n),
                         "mean_latency_ms": sum(latencies) / max(1, n), "p95_latency_ms": percentile95(latencies)}
    return {"dataset": "synthetic_module3_25_query_v1", "query_count": len(benchmark_cases()), "modes": summary,
            "note": "Synthetic ablation only. Each mode uses the same labelled queries and same local corpus; replace with team-reviewed production labels before claims."}
