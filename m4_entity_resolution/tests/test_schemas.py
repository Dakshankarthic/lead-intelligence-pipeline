"""Score fields must reject int, bool and NaN from both JSON and Python input."""

import json

import pytest
from pydantic import ValidationError

from schemas import (
    MatchedLead,
    TieBreakJob,
    TieBreakResult,
    TieBreakStatus,
    MatchDecision,
)

LEAD = {"record_id": "r", "business_id": "b", "match_confidence": 0.8, "priority_score": 50.0}
JOB = {
    "job_id": "j", "schema_version": "1.0", "record_id": "r", "business_id": "b",
    "content_hash": "h", "fuzzy_score": 0.75,
    "incoming": {"company_hint": None, "address": None, "source": "s"},
    "candidate": {"business_name": "n"},
}
RESULT = {
    "job_id": "j", "record_id": "r", "business_id": "b", "status": "done",
    "decision": "MATCH", "match_confidence": 0.9,
}

CASES = [
    (MatchedLead, LEAD, "match_confidence"),
    (MatchedLead, LEAD, "priority_score"),
    (TieBreakJob, JOB, "fuzzy_score"),
    (TieBreakResult, RESULT, "match_confidence"),
]


def python_payload(model, payload):
    """Strict Python input needs real enum members."""
    if model is TieBreakResult:
        return {**payload, "status": TieBreakStatus.DONE, "decision": MatchDecision.MATCH}
    return dict(payload)


@pytest.mark.parametrize("model,payload,field", CASES)
def test_valid_baseline(model, payload, field):
    model.model_validate_json(json.dumps(payload))
    model.model_validate(python_payload(model, payload))


@pytest.mark.parametrize("bad", [1, True, float("nan")], ids=["int", "bool", "nan"])
@pytest.mark.parametrize("model,payload,field", CASES)
@pytest.mark.parametrize("mode", ["json", "python"])
def test_bad_score_rejected(mode, model, payload, field, bad):
    with pytest.raises(ValidationError) as exc:
        if mode == "json":
            model.model_validate_json(json.dumps({**payload, field: bad}))
        else:
            model.model_validate({**python_payload(model, payload), field: bad})
    # The failure must come from the field under test, not something else.
    assert [error["loc"] for error in exc.value.errors()] == [(field,)]

import sqlite3
from datetime import timezone
from schemas import iter_raw_records_sqlite


def test_iter_raw_records_sqlite_wal_and_cursor(tmp_path):
    db_path = tmp_path / "m1_test.db"
    conn = sqlite3.connect(db_path)
    conn.execute("PRAGMA journal_mode=WAL;")
    conn.execute(
        """
        CREATE TABLE raw_records (
            record_id TEXT NOT NULL,
            source TEXT NOT NULL,
            raw_text TEXT NOT NULL,
            company_hint TEXT,
            address TEXT,
            content_hash TEXT NOT NULL,
            fetched_at TEXT NOT NULL
        )
        """
    )
    conn.executemany(
        "INSERT INTO raw_records VALUES (?, ?, ?, ?, ?, ?, ?)",
        [
            ("R1", "public_permits", "txt1", "Acme Ltd", "120 King St", "a" * 64, "2027-01-01T10:00:01.123456789Z"),
            ("R2", "other_source", "txt2", "Beta Inc", "200 Bay St", "b" * 64, "2027-01-01T10:00:02.000000Z"),
            ("R3", "public_permits", "txt3", None, "305 Yonge St", "c" * 64, "2027-01-01T10:00:03.500000+00:00"),
        ],
    )
    conn.commit()
    conn.close()

    # Source filter + nanosecond Z parsing + None company_hint
    rows = list(iter_raw_records_sqlite(db_path, source="public_permits", batch_size=1, require_sha256=True))
    assert [r.record_id for _, r in rows] == ["R1", "R3"]
    assert rows[0][1].fetched_at.tzinfo == timezone.utc
    assert rows[0][1].fetched_at.microsecond == 123456
    assert rows[1][1].company_hint is None

    # after_rowid cursoring skips earlier rows
    resumed = list(iter_raw_records_sqlite(db_path, source="public_permits", after_rowid=rows[0][0]))
    assert [r.record_id for _, r in resumed] == ["R3"]