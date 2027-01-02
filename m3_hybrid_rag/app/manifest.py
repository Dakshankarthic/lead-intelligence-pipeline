from __future__ import annotations

import json
import sqlite3
from pathlib import Path
from functools import wraps
from threading import RLock
from typing import Any

from .chunking import TextChunk
from .tokenization import count_tokens


def _synchronized(method):
    @wraps(method)
    def wrapper(self, *args, **kwargs):
        with self._lock:
            return method(self, *args, **kwargs)
    return wrapper


class ManifestStore:
    """SQLite is the source of truth; the vector index is rebuildable from this manifest."""

    def __init__(self, path: Path):
        self._lock = RLock()
        self.path = Path(path)
        self.path.parent.mkdir(parents=True, exist_ok=True)
        self.conn = sqlite3.connect(self.path, check_same_thread=False, timeout=30)
        self.conn.row_factory = sqlite3.Row
        self.conn.execute("PRAGMA journal_mode=WAL")
        self.conn.execute("PRAGMA foreign_keys=ON")
        self.conn.execute("PRAGMA busy_timeout=30000")
        self._init_schema()

    @_synchronized
    def _init_schema(self) -> None:
        self.conn.executescript("""
        CREATE TABLE IF NOT EXISTS documents (
            document_id TEXT PRIMARY KEY,
            business_id TEXT,
            title TEXT NOT NULL,
            source TEXT NOT NULL,
            source_url TEXT,
            document_type TEXT NOT NULL,
            content_hash TEXT NOT NULL,
            full_text TEXT NOT NULL,
            metadata_json TEXT NOT NULL,
            indexed_at TEXT NOT NULL,
            chunk_count INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE IF NOT EXISTS chunks (
            chunk_id TEXT PRIMARY KEY,
            document_id TEXT NOT NULL,
            business_id TEXT,
            position INTEGER NOT NULL,
            text TEXT NOT NULL,
            token_count INTEGER NOT NULL,
            source TEXT NOT NULL,
            metadata_json TEXT NOT NULL,
            FOREIGN KEY(document_id) REFERENCES documents(document_id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS idx_chunks_business ON chunks(business_id);
        CREATE INDEX IF NOT EXISTS idx_chunks_source ON chunks(source);
        CREATE INDEX IF NOT EXISTS idx_chunks_document ON chunks(document_id);
        CREATE TABLE IF NOT EXISTS events (
            event_id INTEGER PRIMARY KEY AUTOINCREMENT,
            occurred_at TEXT NOT NULL,
            level TEXT NOT NULL,
            event_type TEXT NOT NULL,
            message TEXT NOT NULL,
            metadata_json TEXT NOT NULL
        );
        """)
        self.conn.commit()

    @_synchronized
    def upsert_document(self, doc: dict[str, Any], chunks: list[tuple[str, TextChunk, dict[str, Any]]], indexed_at: str) -> tuple[str, list[str]]:
        existing = self.conn.execute("SELECT content_hash FROM documents WHERE document_id=?", (doc["document_id"],)).fetchone()
        if existing and existing["content_hash"] == doc["content_hash"]:
            return "skipped", []
        old_rows = self.conn.execute("SELECT chunk_id FROM chunks WHERE document_id=?", (doc["document_id"],)).fetchall()
        old_ids = [row["chunk_id"] for row in old_rows]
        try:
            self.conn.execute("BEGIN IMMEDIATE")
            self.conn.execute("""INSERT INTO documents(document_id,business_id,title,source,source_url,document_type,content_hash,full_text,metadata_json,indexed_at,chunk_count)
                VALUES(?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(document_id) DO UPDATE SET
                business_id=excluded.business_id,title=excluded.title,source=excluded.source,source_url=excluded.source_url,
                document_type=excluded.document_type,content_hash=excluded.content_hash,full_text=excluded.full_text,
                metadata_json=excluded.metadata_json,indexed_at=excluded.indexed_at,chunk_count=excluded.chunk_count""",
                (doc["document_id"], doc.get("business_id"), doc["title"], doc["source"], doc.get("source_url"),
                 doc["document_type"], doc["content_hash"], doc["text"], json.dumps(doc.get("metadata", {}), ensure_ascii=False),
                 indexed_at, len(chunks)))
            self.conn.execute("DELETE FROM chunks WHERE document_id=?", (doc["document_id"],))
            self.conn.executemany("""INSERT INTO chunks(chunk_id,document_id,business_id,position,text,token_count,source,metadata_json)
                VALUES(?,?,?,?,?,?,?,?)""",
                [(cid, doc["document_id"], doc.get("business_id"), chunk.index, chunk.text, chunk.token_count,
                  doc["source"], json.dumps(metadata, ensure_ascii=False)) for cid, chunk, metadata in chunks])
            self.conn.commit()
        except Exception:
            self.conn.rollback()
            raise
        return ("updated" if existing else "inserted"), old_ids

    @_synchronized
    def list_chunks(self, business_id: str | None = None, filters: dict[str, Any] | None = None) -> list[dict[str, Any]]:
        filters = filters or {}
        sql = "SELECT c.*, d.title, d.source_url, d.document_type, d.metadata_json AS document_metadata FROM chunks c JOIN documents d ON d.document_id=c.document_id WHERE 1=1"
        params: list[Any] = []
        if business_id:
            sql += " AND c.business_id=?"; params.append(business_id)
        for key in ("source",):
            if key in filters:
                sql += f" AND c.{key}=?"; params.append(filters[key])
        if "document_type" in filters:
            sql += " AND d.document_type=?"; params.append(filters["document_type"])
        rows = self.conn.execute(sql, params).fetchall()
        output = []
        for row in rows:
            metadata = json.loads(row["metadata_json"])
            doc_meta = json.loads(row["document_metadata"])
            combined = {**doc_meta, **metadata}
            if any(str(combined.get(k, "")).casefold() != str(v).casefold() for k, v in filters.items() if k not in {"source", "document_type"}):
                continue
            output.append({
                "chunk_id": row["chunk_id"], "document_id": row["document_id"], "business_id": row["business_id"],
                "position": row["position"], "text": row["text"], "token_count": row["token_count"],
                "source": row["source"], "title": row["title"], "source_url": row["source_url"],
                "document_type": row["document_type"], "metadata": combined,
            })
        return output

    @_synchronized
    def attach_business_id(self, document_id: str, business_id: str, identity_metadata: dict[str, Any] | None = None) -> list[dict[str, Any]] | None:
        """Attach an M4-confirmed business identity to an existing M1 source-record document."""
        doc = self.conn.execute("SELECT metadata_json FROM documents WHERE document_id=?", (document_id,)).fetchone()
        if not doc:
            return None
        merged_identity = {k: v for k, v in (identity_metadata or {}).items() if v is not None}
        self.conn.execute("BEGIN IMMEDIATE")
        try:
            doc_meta = json.loads(doc["metadata_json"])
            doc_meta.update(merged_identity)
            self.conn.execute("UPDATE documents SET business_id=?, metadata_json=? WHERE document_id=?",
                              (business_id, json.dumps(doc_meta, ensure_ascii=False), document_id))
            rows = self.conn.execute("SELECT chunk_id,metadata_json FROM chunks WHERE document_id=?", (document_id,)).fetchall()
            for row in rows:
                meta = json.loads(row["metadata_json"])
                meta.update(merged_identity); meta["business_id"] = business_id
                self.conn.execute("UPDATE chunks SET business_id=?, metadata_json=? WHERE chunk_id=?",
                                  (business_id, json.dumps(meta, ensure_ascii=False), row["chunk_id"]))
            self.conn.commit()
        except Exception:
            self.conn.rollback()
            raise
        updated = []
        for row in rows:
            chunk = self.conn.execute("SELECT text,metadata_json FROM chunks WHERE chunk_id=?", (row["chunk_id"],)).fetchone()
            updated.append({"chunk_id": row["chunk_id"], "text": chunk["text"],
                            "metadata": json.loads(chunk["metadata_json"])})
        return updated

    @_synchronized
    def get_document(self, document_id: str) -> dict[str, Any] | None:
        row = self.conn.execute("SELECT * FROM documents WHERE document_id=?", (document_id,)).fetchone()
        if not row:
            return None
        item = dict(row); item["metadata"] = json.loads(item.pop("metadata_json")); item.pop("full_text", None)
        return item

    @_synchronized
    def list_documents(self, limit: int = 100) -> list[dict[str, Any]]:
        rows = self.conn.execute("SELECT document_id,business_id,title,source,source_url,document_type,content_hash,indexed_at,chunk_count FROM documents ORDER BY indexed_at DESC LIMIT ?", (limit,)).fetchall()
        return [dict(row) for row in rows]

    @_synchronized
    def list_source_records(self, limit: int = 100) -> list[dict[str, Any]]:
        rows = self.conn.execute(
            "SELECT document_id,business_id,source,metadata_json,indexed_at,chunk_count "
            "FROM documents WHERE document_type='source_record' ORDER BY indexed_at DESC LIMIT ?",
            (max(1, min(limit, 500)),),
        ).fetchall()
        records = []
        for row in rows:
            metadata = json.loads(row["metadata_json"])
            records.append({
                "document_id": row["document_id"],
                "record_id": metadata.get("record_id"),
                "company_hint": metadata.get("company_hint"),
                "address": metadata.get("address"),
                "raw_text": metadata.get("raw_text", ""),
                "source": row["source"],
                "business_id": row["business_id"],
                "fetched_at": metadata.get("fetched_at"),
                "indexed_at": row["indexed_at"],
                "chunk_count": row["chunk_count"],
            })
        return records

    @_synchronized
    def delete_document(self, document_id: str) -> list[str]:
        rows = self.conn.execute("SELECT chunk_id FROM chunks WHERE document_id=?", (document_id,)).fetchall()
        ids = [r["chunk_id"] for r in rows]
        self.conn.execute("DELETE FROM documents WHERE document_id=?", (document_id,)); self.conn.commit()
        return ids

    @_synchronized
    def get_chunks_by_ids(self, chunk_ids: list[str]) -> list[dict[str, Any]]:
        """Fetch authoritative chunk rows in bounded batches for index repair."""
        output: list[dict[str, Any]] = []
        for start in range(0, len(chunk_ids), 500):
            batch = chunk_ids[start:start + 500]
            if not batch:
                continue
            placeholders = ",".join("?" for _ in batch)
            rows = self.conn.execute(
                f"SELECT c.chunk_id,c.document_id,c.business_id,c.text,c.source,c.metadata_json,"
                f"d.title,d.source_url,d.document_type FROM chunks c JOIN documents d ON d.document_id=c.document_id "
                f"WHERE c.chunk_id IN ({placeholders})", batch
            ).fetchall()
            for row in rows:
                metadata = json.loads(row["metadata_json"])
                output.append({
                    "chunk_id": row["chunk_id"], "document_id": row["document_id"],
                    "business_id": row["business_id"] or "", "text": row["text"],
                    "source": row["source"], "title": row["title"],
                    "source_url": row["source_url"] or "",
                    "document_type": row["document_type"], "metadata": metadata,
                })
        return output

    @_synchronized
    def all_chunk_ids(self) -> set[str]:
        return {row[0] for row in self.conn.execute("SELECT chunk_id FROM chunks").fetchall()}

    @_synchronized
    def stats(self) -> dict[str, Any]:
        docs = self.conn.execute("SELECT COUNT(*) FROM documents").fetchone()[0]
        chunks = self.conn.execute("SELECT COUNT(*) FROM chunks").fetchone()[0]
        businesses = self.conn.execute("SELECT COUNT(DISTINCT business_id) FROM documents WHERE business_id IS NOT NULL AND business_id!=''").fetchone()[0]
        tokens = self.conn.execute("SELECT COALESCE(SUM(token_count),0) FROM chunks").fetchone()[0]
        return {"documents": docs, "chunks": chunks, "businesses": businesses, "indexed_tokens": tokens}

    @_synchronized
    def log_event(self, occurred_at: str, level: str, event_type: str, message: str, metadata: dict[str, Any] | None = None) -> None:
        self.conn.execute("INSERT INTO events(occurred_at,level,event_type,message,metadata_json) VALUES(?,?,?,?,?)",
                          (occurred_at, level, event_type, message, json.dumps(metadata or {}, ensure_ascii=False)))
        self.conn.commit()

    @_synchronized
    def recent_events(self, limit: int = 12) -> list[dict[str, Any]]:
        rows = self.conn.execute("SELECT * FROM events ORDER BY event_id DESC LIMIT ?", (limit,)).fetchall()
        output = []
        for row in rows:
            item = dict(row); item["metadata"] = json.loads(item.pop("metadata_json")); output.append(item)
        return output

    @_synchronized
    def close(self) -> None:
        self.conn.close()
