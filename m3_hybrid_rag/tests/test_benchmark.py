from app.benchmark import run_ablation, run_benchmark
from app.demo_data import benchmark_cases


class BenchmarkOnlyEngine:
    def __init__(self):
        self.seed_calls = 0
        self.requests = []

    def seed_demo(self):
        self.seed_calls += 1
        return {"status": "ok"}

    def retrieve(self, request):
        self.requests.append(request)
        assert request.filters == {"source": "synthetic_demo"}
        case = next(item for item in benchmark_cases() if item["query"] == request.query)
        return {
            "chunks": [{"metadata": {"document_id": case["relevant_document_ids"][0]}}],
            "total_tokens": 10,
        }


def test_benchmark_seeds_and_scopes_its_synthetic_corpus():
    engine = BenchmarkOnlyEngine()
    report = run_benchmark(engine, top_k=5)
    assert engine.seed_calls == 1
    assert len(engine.requests) == 25
    assert all(req.filters == {"source": "synthetic_demo"} for req in engine.requests)
    assert report["hit_rate_at_5"] == 1.0
    assert report["mean_reciprocal_rank"] == 1.0


def test_ablation_uses_the_same_synthetic_only_corpus_for_every_mode():
    engine = BenchmarkOnlyEngine()
    report = run_ablation(engine, top_k=5)
    assert engine.seed_calls == 1
    assert len(engine.requests) == 75
    assert all(req.filters == {"source": "synthetic_demo"} for req in engine.requests)
    assert set(report["modes"]) == {"bm25", "vector", "hybrid"}
    assert all(item["hit_rate_at_5"] == 1.0 for item in report["modes"].values())
