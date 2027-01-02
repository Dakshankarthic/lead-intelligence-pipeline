from app.retrieval import bm25_rank, reciprocal_rank_fusion, mmr_rerank
from app.embeddings import HashingTestEmbedder


def sample_chunks():
    return [
        {"chunk_id": "a", "text": "warehouse loading dock logistics mezzanine", "document_id": "d1"},
        {"chunk_id": "b", "text": "dental clinic HVAC electrical upgrade", "document_id": "d2"},
        {"chunk_id": "c", "text": "bakery oven kitchen expansion equipment", "document_id": "d3"},
    ]


def test_bm25_returns_keyword_match_first():
    ranked = bm25_rank("warehouse loading dock", sample_chunks(), 3)
    assert ranked[0]["chunk_id"] == "a"


def test_rrf_fuses_rankings_without_duplicate_documents():
    a, b, c = sample_chunks()
    merged = reciprocal_rank_fusion([[{**a, "bm25_score": 2}], [{**b, "similarity": .9}, {**a, "similarity": .8}]])
    assert merged[0]["chunk_id"] == "a"
    assert len({x["chunk_id"] for x in merged}) == len(merged)


def test_mmr_returns_unique_top_k_candidates():
    embedder = HashingTestEmbedder()
    chunks = sample_chunks()
    vectors = dict(zip([x["chunk_id"] for x in chunks], embedder.encode([x["text"] for x in chunks])))
    query = embedder.encode(["warehouse loading dock"])[0]
    ranked = mmr_rerank(chunks, query, vectors, top_k=2, lambda_mult=.7)
    assert len(ranked) == 2
    assert len({x["chunk_id"] for x in ranked}) == 2


def test_mmr_keeps_candidates_when_some_vectors_are_missing():
    from app.retrieval import mmr_rerank
    candidates=[{"chunk_id":"a","rrf_score":0.02},{"chunk_id":"b","rrf_score":0.01}]
    result=mmr_rerank(candidates,[1.0,0.0],{"a":[1.0,0.0]},2)
    assert [row["chunk_id"] for row in result] == ["a","b"]
    assert result[1]["mmr_score"] == 0.0


def test_mmr_uses_fused_rrf_evidence_not_only_query_cosine():
    # Similar query similarity; stronger fused candidate should remain first.
    candidates = [
        {"chunk_id": "fused", "rrf_score": 0.04},
        {"chunk_id": "weak-fusion", "rrf_score": 0.02},
    ]
    vectors = {"fused": [1.0, 0.0], "weak-fusion": [1.0, 0.0]}
    ranked = mmr_rerank(candidates, [1.0, 0.0], vectors, top_k=2, lambda_mult=0.92)
    assert ranked[0]["chunk_id"] == "fused"
