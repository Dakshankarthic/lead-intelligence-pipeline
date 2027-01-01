"""Strict Pydantic v2 data contracts for Module 4 (entity resolution).

No silent type coercion: wrong types raise ``ValidationError``.

- Parse wire data (queue, file, HTTP) with ``Model.model_validate_json(text)``.
  In strict mode, ``model_validate(dict)`` requires real Enum members, so the
  string ``"done"`` is rejected there but accepted from JSON.
- Score fields require real floats: ``1.0`` is accepted, ``1`` is rejected.
"""

from __future__ import annotations

import hashlib
import re
import sqlite3
from collections.abc import Iterator
from datetime import datetime
from enum import Enum
from pathlib import Path
from typing import Annotated, Any

from pydantic import (
    BaseModel,
    BeforeValidator,
    ConfigDict,
    Field,
    ValidationInfo,
    field_validator,
    model_validator,
)

__all__ = [
    "MatchDecision",
    "TieBreakStatus",
    "RawRecord",
    "MatchedLead",
    "IncomingSummary",
    "CandidateSummary",
    "TieBreakJob",
    "TieBreakResult",
    "compute_job_id",
    "iter_raw_records_sqlite",
]

_SHA256_RE = re.compile(r"\A[0-9a-f]{64}\Z")
_RFC3339_RE = re.compile(
    r"(\d{4}-\d{2}-\d{2}[Tt ]\d{2}:\d{2}:\d{2})(\.\d+)?([Zz]|[+-]\d{2}:\d{2})"
)


def _require_float(value: Any) -> float:
    # Strict mode alone would still accept an int for a float field.
    if type(value) is not float:
        raise ValueError(f"expected float, got {type(value).__name__}")
    return value


NonEmptyStr = Annotated[str, Field(pattern=r"\S")]
"""A string with at least one non-whitespace character (not stripped)."""

StrictScore = Annotated[float, BeforeValidator(_require_float), Field(allow_inf_nan=False)]
"""A finite float; ints, bools and strings are rejected."""

Confidence = Annotated[StrictScore, Field(ge=0.0, le=1.0)]
"""Match confidence in [0.0, 1.0]."""

PriorityScore = Annotated[StrictScore, Field(ge=0.0, le=100.0)]
"""Lead priority in [0.0, 100.0]."""

FuzzyScore = Annotated[StrictScore, Field(ge=0.60, le=0.90)]
"""Ambiguous middle-band score, inclusive. rapidfuzz returns 0-100: divide by 100."""


class MatchDecision(str, Enum):
    MATCH = "MATCH"
    NO_MATCH = "NO_MATCH"
    UNKNOWN = "UNKNOWN"


class TieBreakStatus(str, Enum):
    PENDING = "pending"
    PROCESSING = "processing"
    DONE = "done"
    FAILED = "failed"


class _StrictModel(BaseModel):
    model_config = ConfigDict(strict=True, extra="forbid")


class RawRecord(_StrictModel):
    """Mirror of the Module 1 Rust ``RawRecord``.

    The SHA-256 format check on ``content_hash`` is opt-in:
    ``RawRecord.model_validate_json(text, context={"require_sha256": True})``
    """

    record_id: NonEmptyStr
    source: NonEmptyStr
    raw_text: str
    company_hint: str | None = None
    address: str | None = None
    content_hash: NonEmptyStr
    fetched_at: datetime

    @field_validator("fetched_at", mode="before")
    @classmethod
    def _parse_fetched_at(cls, value: Any) -> datetime:
        if isinstance(value, str):
            match = _RFC3339_RE.fullmatch(value)
            if match is None:
                raise ValueError("expected an RFC-3339 datetime with 'Z' or an offset")
            base, fraction, offset = match.groups()
            # Rust chrono can emit nanoseconds; Python keeps microseconds.
            fraction = f".{fraction[1:7]:0<6}" if fraction else ""
            offset = "+00:00" if offset in ("Z", "z") else offset
            value = datetime.fromisoformat(f"{base}{fraction}{offset}")
        if not isinstance(value, datetime):
            raise ValueError(f"expected datetime or string, got {type(value).__name__}")
        if value.utcoffset() is None:
            raise ValueError("naive datetime is not allowed")
        return value

    @field_validator("content_hash")
    @classmethod
    def _check_sha256(cls, value: str, info: ValidationInfo) -> str:
        if info.context and info.context.get("require_sha256"):
            if not _SHA256_RE.fullmatch(value):
                raise ValueError("content_hash must be 64 lowercase hex characters")
        return value


class MatchedLead(_StrictModel):
    """Output contract to Module 5."""

    record_id: NonEmptyStr
    business_id: NonEmptyStr | None = None
    match_confidence: Confidence
    priority_score: PriorityScore
    reason_codes: list[str] = Field(default_factory=list)

    @model_validator(mode="after")
    def _no_confidence_without_business(self) -> MatchedLead:
        if self.business_id is None and self.match_confidence > 0.0:
            raise ValueError("match_confidence must be 0.0 when business_id is None")
        return self


class IncomingSummary(_StrictModel):
    """The incoming record's side of a tie-break."""

    company_hint: str | None
    address: str | None
    source: str


class CandidateSummary(_StrictModel):
    """The master-directory side of a tie-break."""

    business_name: str
    address: str | None = None


class TieBreakJob(_StrictModel):
    """Module 4 -> Module 2 queue."""

    job_id: NonEmptyStr
    schema_version: NonEmptyStr
    record_id: NonEmptyStr
    business_id: NonEmptyStr
    content_hash: NonEmptyStr
    fuzzy_score: FuzzyScore
    incoming: IncomingSummary
    candidate: CandidateSummary


class TieBreakResult(_StrictModel):
    """Queue/worker -> Module 4."""

    job_id: NonEmptyStr
    record_id: NonEmptyStr
    business_id: NonEmptyStr
    status: TieBreakStatus
    decision: MatchDecision | None = None
    match_confidence: Confidence | None = None
    reason_codes: list[str] = Field(default_factory=list)
    error: str | None = None

    @model_validator(mode="after")
    def _check_status_fields(self) -> TieBreakResult:
        status = self.status.value
        if self.status is TieBreakStatus.DONE:
            if self.decision is None or self.match_confidence is None:
                raise ValueError("done requires decision and match_confidence")
            if self.error is not None:
                raise ValueError("done requires error to be None")
            return self

        if self.decision is not None or self.match_confidence is not None:
            raise ValueError(f"{status} requires decision and match_confidence to be None")
        if self.reason_codes:
            raise ValueError(f"{status} requires empty reason_codes")
        if self.status is TieBreakStatus.FAILED:
            if self.error is None or not self.error.strip():
                raise ValueError("failed requires a non-empty error")
        elif self.error is not None:
            raise ValueError(f"{status} requires error to be None")
        return self


def compute_job_id(
    record_id: str, business_id: str, content_hash: str, schema_version: str
) -> str:
    """SHA-256 hex of ``record_id|business_id|content_hash|schema_version``.

    Parts containing ``|`` are rejected, so two different inputs can never
    produce the same joined string.
    """
    parts = (record_id, business_id, content_hash, schema_version)
    for part in parts:
        if not isinstance(part, str):
            raise TypeError(f"job_id parts must be str, got {type(part).__name__}")
        if not part.strip() or "|" in part:
            raise ValueError("job_id parts must be non-empty and must not contain '|'")
    return hashlib.sha256("|".join(parts).encode("utf-8")).hexdigest()


def iter_raw_records_sqlite(
    db_path: str | Path,
    *,
    source: str | None = None,
    batch_size: int = 1000,
    after_rowid: int = 0,
    require_sha256: bool = False,
) -> Iterator[tuple[int, RawRecord]]:
    """Yield ``(rowid, RawRecord)`` pairs from M1's SQLite ``raw_records`` table."""
    if batch_size < 1:
        raise ValueError("batch_size must be at least 1")

    resolved = Path(db_path).resolve()
    conn = sqlite3.connect(f"file:{resolved.as_posix()}?mode=ro", uri=True)
    conn.row_factory = sqlite3.Row
    try:
        cursor = conn.cursor()
        last_rowid = after_rowid
        ctx = {"require_sha256": require_sha256}

        while True:
            if source is not None:
                rows = cursor.execute(
                    """
                    SELECT rowid, record_id, source, raw_text, company_hint,
                           address, content_hash, fetched_at
                    FROM raw_records
                    WHERE rowid > ? AND source = ?
                    ORDER BY rowid ASC
                    LIMIT ?
                    """,
                    (last_rowid, source, batch_size),
                ).fetchall()
            else:
                rows = cursor.execute(
                    """
                    SELECT rowid, record_id, source, raw_text, company_hint,
                           address, content_hash, fetched_at
                    FROM raw_records
                    WHERE rowid > ?
                    ORDER BY rowid ASC
                    LIMIT ?
                    """,
                    (last_rowid, batch_size),
                ).fetchall()

            if not rows:
                break

            for row in rows:
                last_rowid = int(row["rowid"])
                fetched_at = row["fetched_at"]
                if isinstance(fetched_at, str):
                    fetched_at = RawRecord._parse_fetched_at(fetched_at)
                payload = {
                    "record_id": row["record_id"],
                    "source": row["source"],
                    "raw_text": row["raw_text"],
                    "company_hint": row["company_hint"],
                    "address": row["address"],
                    "content_hash": row["content_hash"],
                    "fetched_at": fetched_at,
                }
                rec = RawRecord.model_validate(payload, context=ctx)
                yield last_rowid, rec
    finally:
        conn.close()