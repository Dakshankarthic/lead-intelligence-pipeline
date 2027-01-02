from __future__ import annotations

import math
from collections import defaultdict
from typing import Any
import numpy as np

from .tokenization import tokenize

try:
    from rank_bm25 import BM25Okapi
except ImportError:  # keeps core tests runnable; requirements.txt installs rank-bm25 for the app
    BM25Okapi = None


class _FallbackBM25:
    """Small Okapi-style fallback used only when rank_bm25 is unavailable."""
    def __init__(self, corpus: list[list[str]], k1: float = 1.5, b: float = 0.75):
        self.corpus = corpus; self.k1 = k1; self.b = b
        self.avgdl = sum(map(len, corpus)) / max(1, len(corpus))
        self.doc_freq: dict[str, int] = defaultdict(int)
        for doc in corpus:
            for term in set(doc): self.doc_freq[term] += 1

    def get_scores(self, query: list[str]) -> list[float]:
        n = len(self.corpus); scores=[]
        for doc in self.corpus:
            dl = len(doc); tf = defaultdict(int)
            for term in doc: tf[term] += 1
            score=0.0
            for term in query:
                f = tf[term]
                if not f: continue
                idf = math.log(1 + (n - self.doc_freq.get(term, 0) + 0.5) / (self.doc_freq.get(term, 0) + 0.5))
                score += idf * (f * (self.k1 + 1)) / (f + self.k1 * (1 - self.b + self.b * dl / max(self.avgdl, 1)))
            scores.append(score)
        return scores


class BM25Index:
    """Reusable BM25 index for one manifest/filter snapshot."""
    def __init__(self, chunks: list[dict[str, Any]]):
        self.chunks = chunks
        self.corpus = [tokenize(item["text"]) for item in chunks]
        self.model = (BM25Okapi(self.corpus) if BM25Okapi is not None else _FallbackBM25(self.corpus)) if chunks else None

    def search(self, query: str, limit: int) -> list[dict[str, Any]]:
        if not self.chunks or self.model is None:
            return []
        scores = self.model.get_scores(tokenize(query))
        ranked = sorted(zip(self.chunks, scores), key=lambda pair: pair[1], reverse=True)
        return [{**item, "bm25_score": float(score), "bm25_rank": rank}
                for rank, (item, score) in enumerate(ranked[:limit], start=1) if score > 0]


def bm25_rank(query: str, chunks: list[dict[str, Any]], limit: int) -> list[dict[str, Any]]:
    return BM25Index(chunks).search(query, limit)


def reciprocal_rank_fusion(rankings: list[list[dict[str, Any]]], rrf_k: int = 60) -> list[dict[str, Any]]:
    fused: dict[str, dict[str, Any]] = {}
    for ranking_name, ranking in enumerate(rankings):
        for rank, item in enumerate(ranking, start=1):
            chunk_id = item["chunk_id"]
            slot = fused.setdefault(chunk_id, {**item, "rrf_score": 0.0, "retrieval_ranks": {}})
            slot["rrf_score"] += 1.0 / (rrf_k + rank)
            slot["retrieval_ranks"]["bm25" if ranking_name == 0 else "vector"] = rank
            if "similarity" in item:
                slot["vector_similarity"] = item["similarity"]
            if "bm25_score" in item:
                slot["bm25_score"] = item["bm25_score"]
    return sorted(fused.values(), key=lambda item: item["rrf_score"], reverse=True)


# Optional Cross-Encoder reranking. Raw logits are relevance signals, not
# calibrated probabilities or confidence percentages.
_CROSS_ENCODER_MODEL = None
_CROSS_ENCODER_LOCK = __import__("threading").RLock()


def cross_encoder_rerank(
    query: str,
    candidates: list[dict[str, Any]],
    top_k: int,
    model_name: str = "cross-encoder/ms-marco-MiniLM-L-6-v2",
    min_logit: float | None = None,
    model: Any | None = None,
) -> list[dict[str, Any]]:
    """Jointly score query/passage pairs and reject candidates below a raw-logit gate.

    The default threshold is configurable with M3_CROSS_ENCODER_MIN_LOGIT.
    It is an initial rejection heuristic, not a calibrated relevance probability.
    The optional model argument exists for deterministic unit testing.
    """
    global _CROSS_ENCODER_MODEL
    import os

    if not candidates or top_k <= 0:
        return []

    threshold = float(
        min_logit if min_logit is not None
        else os.getenv("M3_CROSS_ENCODER_MIN_LOGIT", "0.0")
    )

    scorer = model
    if scorer is None:
        with _CROSS_ENCODER_LOCK:
            if _CROSS_ENCODER_MODEL is None:
                from sentence_transformers import CrossEncoder
                _CROSS_ENCODER_MODEL = CrossEncoder(model_name, device="cpu")
            scorer = _CROSS_ENCODER_MODEL

    pairs = [(query, str(item.get("text", ""))) for item in candidates]
    scores = scorer.predict(pairs, show_progress_bar=False)
    ranked = sorted(zip(candidates, scores), key=lambda pair: float(pair[1]), reverse=True)
    accepted = [
        {**item, "cross_encoder_score": float(score), "rerank_method": "cross_encoder"}
        for item, score in ranked
        if float(score) >= threshold
    ]
    return accepted[:top_k]


def _cosine(a: np.ndarray, b: np.ndarray) -> float:
    denom = float(np.linalg.norm(a) * np.linalg.norm(b))
    return float(np.dot(a, b) / denom) if denom else 0.0


def mmr_rerank(candidates: list[dict[str, Any]], query_vector: list[float], vectors: dict[str, list[float]],
               top_k: int, lambda_mult: float = 0.92) -> list[dict[str, Any]]:
    if not candidates:
        return []
    q = np.asarray(query_vector, dtype=np.float32)
    usable = [item for item in candidates if item["chunk_id"] in vectors]
    if not usable:
        return [{**item, "mmr_score": 0.0} for item in candidates[:top_k]]
    selected: list[dict[str, Any]] = []
    remaining = usable.copy()
    matrix = {item["chunk_id"]: np.asarray(vectors[item["chunk_id"]], dtype=np.float32) for item in usable}
    # MMR must preserve the relevance established by BM25 + vector fusion.
    # The previous implementation used query cosine alone, which could discard a
    # strong RRF candidate while optimising diversity. Normalize the fused
    # score within this candidate set and combine it with query-vector relevance.
    max_rrf = max((float(item.get("rrf_score", 0.0)) for item in usable), default=0.0) or 1.0
    while remaining and len(selected) < top_k:
        best_item = None; best_score = -float("inf")
        for item in remaining:
            vec = matrix[item["chunk_id"]]
            query_relevance = max(0.0, min(1.0, _cosine(q, vec)))
            fusion_relevance = max(0.0, min(1.0, float(item.get("rrf_score", 0.0)) / max_rrf))
            # 65% semantic relevance + 35% fused BM25/vector rank evidence.
            relevance = 0.65 * query_relevance + 0.35 * fusion_relevance
            redundancy = max((max(0.0, _cosine(vec, matrix[s["chunk_id"]])) for s in selected), default=0.0)
            mmr = lambda_mult * relevance - (1 - lambda_mult) * redundancy
            if mmr > best_score:
                best_score, best_item = mmr, item
        if best_item is None:
            break
        selected.append({**best_item, "mmr_score": float(best_score)})
        remaining = [item for item in remaining if item["chunk_id"] != best_item["chunk_id"]]

    # Keep lexical candidates whose vectors are temporarily unavailable instead of
    # silently dropping valid BM25 evidence during a partial vector-index outage.
    selected_ids = {item["chunk_id"] for item in selected}
    missing_vectors = [item for item in candidates if item["chunk_id"] not in vectors and item["chunk_id"] not in selected_ids]
    for item in missing_vectors[: max(0, top_k - len(selected))]:
        selected.append({**item, "mmr_score": 0.0})
    return selected
