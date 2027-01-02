"""Read-only bridge for Module 1's SQLite RawRecord store.

The reader follows the schema written by m1_ingestion_rust/src/storage.rs.
It pages by SQLite rowid and never modifies the upstream database.
"""
from __future__ import annotations

import sqlite3
from collections.abc import Iterator
from pathlib import Path
from urllib.parse import quote

from .schemas import RawRecord

REQUIRED_COLUMNS = {
    "record_id", "source", "raw_text", "company_hint", "address", "content_hash", "fetched_at"
}


def iter_m1_sqlite_records(
    db_path: Path,
    *,
    source: str | None = None,
    batch_size: int = 250,
    max_records: int = 10_000,
) -> Iterator[list[RawRecord]]:
    """Yield validated RawRecord batches from M1's ``raw_records`` table.

    Opens SQLite in read-only mode. `max_records` is a safety cap; set it
    explicitly for large source stores and invoke sync again to fetch a later
    page only if a cursor workflow is added by the integration owners.
    """
    if batch_size < 1 or max_records < 1:
        raise ValueError("batch_size and max_records must be positive")
    resolved = db_path.expanduser().resolve()
    if not resolved.is_file():
        raise FileNotFoundError(f"Module 1 SQLite database not found: {resolved}")

    # URI quoting keeps spaces and # characters in Windows paths safe.
    uri_path = quote(resolved.as_posix(), safe="/:\\")
    conn = sqlite3.connect(f"file:{uri_path}?mode=ro", uri=True)
    conn.row_factory = sqlite3.Row
    try:
        columns = {row[1] for row in conn.execute("PRAGMA table_info(raw_records)")}
        if not columns:
            raise ValueError("The configured database has no raw_records table")
        missing = REQUIRED_COLUMNS - columns
        if missing:
            raise ValueError(f"M1 raw_records table is missing columns: {', '.join(sorted(missing))}")

        cursor = conn.cursor()
        after_rowid = 0
        emitted = 0
        while emitted < max_records:
            page_size = min(batch_size, max_records - emitted)
            if source:
                rows = cursor.execute(
                    """SELECT rowid, record_id, source, raw_text, company_hint,
                              address, content_hash, fetched_at
                       FROM raw_records WHERE rowid > ? AND source = ?
                       ORDER BY rowid ASC LIMIT ?""",
                    (after_rowid, source, page_size),
                ).fetchall()
            else:
                rows = cursor.execute(
                    """SELECT rowid, record_id, source, raw_text, company_hint,
                              address, content_hash, fetched_at
                       FROM raw_records WHERE rowid > ?
                       ORDER BY rowid ASC LIMIT ?""",
                    (after_rowid, page_size),
                ).fetchall()
            if not rows:
                break
            batch: list[RawRecord] = []
            for row in rows:
                after_rowid = int(row["rowid"])
                batch.append(RawRecord.model_validate({
                    "record_id": row["record_id"],
                    "source": row["source"],
                    "raw_text": row["raw_text"],
                    "company_hint": row["company_hint"],
                    "address": row["address"],
                    "content_hash": row["content_hash"],
                    "fetched_at": row["fetched_at"],
                }))
            emitted += len(batch)
            yield batch
    finally:
        conn.close()
