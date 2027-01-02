import sqlite3
from datetime import datetime, timezone

import pytest

from app.m1_sqlite import iter_m1_sqlite_records


def create_m1_db(path):
    conn = sqlite3.connect(path)
    conn.execute("PRAGMA journal_mode=WAL")
    conn.execute("""
        CREATE TABLE raw_records (
            record_id TEXT PRIMARY KEY,
            source TEXT NOT NULL,
            raw_text TEXT NOT NULL,
            company_hint TEXT,
            address TEXT,
            content_hash TEXT NOT NULL UNIQUE,
            fetched_at TEXT NOT NULL
        )
    """)
    conn.executemany(
        "INSERT INTO raw_records VALUES (?, ?, ?, ?, ?, ?, ?)",
        [
            ("R1", "permits", "Warehouse expansion", "NorthStar Logistics", "Madurai", "a" * 64, "2027-01-01T10:00:01.123456789Z"),
            ("R2", "tenders", "Road resurfacing", None, "Coimbatore", "b" * 64, "2027-01-01T10:00:02+00:00"),
            ("R3", "permits", "Clinic electrical upgrade", "Bright Dental", "Chennai", "c" * 64, "2027-01-01T10:00:03Z"),
        ],
    )
    conn.commit()
    conn.close()


def test_reads_module1_database_read_only_and_in_batches(tmp_path):
    db = tmp_path / "M1 database with spaces.db"
    create_m1_db(db)
    pages = list(iter_m1_sqlite_records(db, source="permits", batch_size=1, max_records=10))
    records = [record for page in pages for record in page]
    assert [record.record_id for record in records] == ["R1", "R3"]
    assert records[0].fetched_at.tzinfo == timezone.utc
    assert records[0].fetched_at.microsecond == 123456
    # Verify the bridge did not mutate the upstream table.
    with sqlite3.connect(db) as conn:
        assert conn.execute("SELECT COUNT(*) FROM raw_records").fetchone()[0] == 3


def test_missing_database_is_clear(tmp_path):
    with pytest.raises(FileNotFoundError, match="database not found"):
        list(iter_m1_sqlite_records(tmp_path / "missing.db"))


def test_wrong_schema_is_clear(tmp_path):
    db = tmp_path / "wrong.db"
    with sqlite3.connect(db) as conn:
        conn.execute("CREATE TABLE raw_records (record_id TEXT)")
    with pytest.raises(ValueError, match="missing columns"):
        list(iter_m1_sqlite_records(db))
