import numpy as np

from app.retrieval import cross_encoder_rerank


class FakeCrossEncoder:
    def __init__(self, scores):
        self.scores = np.asarray(scores, dtype=float)
        self.pairs = None

    def predict(self, pairs, show_progress_bar=False):
        self.pairs = pairs
        return self.scores


def test_cross_encoder_reranks_and_rejects_below_threshold():
    candidates = [
        {"chunk_id": "irrelevant", "text": "Restaurant patio permit"},
        {"chunk_id": "relevant", "text": "High operating temperature in an electric motor"},
    ]
    model = FakeCrossEncoder([-1.2, 2.4])
    results = cross_encoder_rerank(
        "motor overheating problem", candidates, top_k=5, min_logit=0.0, model=model
    )
    assert [row["chunk_id"] for row in results] == ["relevant"]
    assert results[0]["cross_encoder_score"] == 2.4
    assert model.pairs[1][0] == "motor overheating problem"


def test_cross_encoder_returns_empty_when_all_candidates_are_below_threshold():
    candidates = [{"chunk_id": "x", "text": "Dental clinic HVAC replacement"}]
    results = cross_encoder_rerank(
        "motor overheating problem", candidates, top_k=5, min_logit=0.0,
        model=FakeCrossEncoder([-2.0])
    )
    assert results == []


def test_cross_encoder_empty_candidate_list_does_not_load_a_model():
    assert cross_encoder_rerank("anything", [], top_k=5, model=FakeCrossEncoder([])) == []
