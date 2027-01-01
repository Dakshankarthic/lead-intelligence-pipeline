from __future__ import annotations

from datetime import datetime, timezone
from typing import Any, Literal
from pydantic import BaseModel, ConfigDict, Field, field_validator


class RawRecord(BaseModel):
    """Exact Module 1 contract; retained for a future adapter endpoint."""
    model_config = ConfigDict(extra="forbid")
    record_id: str
    source: str
    raw_text: str
    company_hint: str | None
    address: str | None
    content_hash: str
    fetched_at: datetime


class Module4MatchLink(BaseModel):
    """M4 enrichment for connecting an M1 event record to a canonical business."""
    model_config = ConfigDict(extra="forbid")
    record_id: str = Field(min_length=1)
    business_id: str = Field(min_length=1)
    match_confidence: float = Field(ge=0.0, le=1.0)
    priority_score: float = Field(ge=0.0, le=100.0)
    reason_codes: list[str]
    canonical_name: str | None = None
    aliases: list[str] = Field(default_factory=list)
    website: str | None = None
    industry: str | None = None
    address: str | None = None


class IngestDocumentRequest(BaseModel):
    model_config = ConfigDict(extra="forbid")
    document_id: str | None = None
    business_id: str | None = None
    title: str = Field(min_length=1, max_length=300)
    text: str = Field(min_length=1)
    source: str = Field(default="manual_upload", min_length=1, max_length=160)
    source_url: str | None = None
    document_type: str = "business_document"
    published_at: str | None = None
    metadata: dict[str, Any] = Field(default_factory=dict)


class RetrieveRequest(BaseModel):
    model_config = ConfigDict(extra="forbid")
    query: str = Field(min_length=2, max_length=4000)
    retrieval_mode: Literal["hybrid", "bm25", "vector"] = "hybrid"
    query_id: str | None = None
    business_id: str | None = None
    top_k: int = Field(default=5, ge=1, le=30)
    max_tokens: int = Field(default=4000, ge=64, le=32000)
    candidate_k: int = Field(default=40, ge=5, le=200)
    rrf_k: int = Field(default=60, ge=1, le=200)
    mmr_lambda: float = Field(default=0.92, ge=0.0, le=1.0)
    filters: dict[str, Any] = Field(default_factory=dict)

    @field_validator("filters")
    @classmethod
    def validate_filters(cls, value: dict[str, Any]) -> dict[str, Any]:
        allowed = {"source", "document_type", "industry", "country", "city"}
        unknown = set(value) - allowed
        if unknown:
            raise ValueError(f"Unsupported metadata filter(s): {', '.join(sorted(unknown))}")
        for key, item in value.items():
            if not isinstance(item, (str, int, float, bool)):
                raise ValueError(f"Filter '{key}' must be a scalar value")
        return value


class ContextChunk(BaseModel):
    # Exact field names required by contracts/contracts.json.
    text: str
    source: str
    score: float
    metadata: dict[str, Any]


class ContextChunksResponse(BaseModel):
    # Do not add required top-level fields without changing the shared contract.
    query_id: str
    chunks: list[ContextChunk]
    total_tokens: int


class BenchmarkQueryResult(BaseModel):
    query: str
    hit: bool
    latency_ms: float
    retrieved_document_ids: list[str]
    relevant_document_ids: list[str]


class BenchmarkResponse(BaseModel):
    benchmark_id: str
    dataset: str
    query_count: int
    hit_rate_at_5: float
    mean_latency_ms: float
    p95_latency_ms: float
    mean_reciprocal_rank: float
    results: list[BenchmarkQueryResult]
    note: str


def utc_now() -> str:
    return datetime.now(timezone.utc).isoformat()
