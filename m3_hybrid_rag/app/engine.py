from __future__ import annotations

import hashlib
import json
import time
import uuid
from collections import OrderedDict
from functools import wraps
from threading import RLock
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

from .chunking import chunk_text
from .config import Settings
from .embeddings import OllamaEmbedder, SentenceTransformerEmbedder
from .manifest import ManifestStore
from .retrieval import BM25Index, cross_encoder_rerank, mmr_rerank, reciprocal_rank_fusion
from .schemas import RetrieveRequest, utc_now
from .tokenization import count_tokens, tokenizer_mode
from .vector_store import ChromaVectorStore


def _write_locked(method):
    @wraps(method)
    def wrapper(self, *args, **kwargs):
        with self._write_lock:
            return method(self, *args, **kwargs)
    return wrapper


class HybridRetrievalEngine:
    def __init__(self, settings: Settings, embedder: Any | None = None, manifest: ManifestStore | None = None, vector_store: Any | None = None):
        self.settings = settings
        self.manifest = manifest or ManifestStore(settings.sqlite_path)
        if embedder is not None:
            self.embedder = embedder
        elif settings.embedding_provider == "ollama":
            self.embedder = OllamaEmbedder(settings.ollama_url, settings.ollama_model)
        else:
            self.embedder = SentenceTransformerEmbedder(settings.embedding_model)
        model_identity = settings.ollama_model if settings.embedding_provider == "ollama" else settings.embedding_model
        self.vector_store = vector_store or ChromaVectorStore(settings.chroma_path, settings.collection_name, model_identity)
        self._bm25_cache: OrderedDict[str, BM25Index] = OrderedDict()
        self._cache_lock = RLock()
        self._write_lock = RLock()
        self.last_retrieval_ms = 0.0

    @staticmethod
    def content_hash(text: str) -> str:
        return hashlib.sha256(text.encode("utf-8")).hexdigest()

    @_write_locked
    def ingest_document(self, payload: dict[str, Any]) -> dict[str, Any]:
        text = str(payload.get("text", "")).strip()
        if not text:
            raise ValueError("Document text cannot be empty")
        document_id = payload.get("document_id") or f"doc-{uuid.uuid4().hex[:12]}"
        metadata_input = dict(payload.get("metadata") or {})
        if payload.get("published_at"):
            metadata_input.setdefault("published_at", payload["published_at"])
        digest_metadata = dict(metadata_input)
        # M1 fetched_at describes when the source was polled, not the business-event content.
        # Excluding it keeps an unchanged fixture/feed record idempotent across repeated imports.
        if (payload.get("document_type") or "business_document") == "source_record":
            digest_metadata.pop("fetched_at", None)
        digest_payload = {"text": text, "business_id": payload.get("business_id"), "source": payload.get("source") or "manual_upload",
                          "source_url": payload.get("source_url"), "document_type": payload.get("document_type") or "business_document",
                          "metadata": digest_metadata}
        digest = self.content_hash(json.dumps(digest_payload, sort_keys=True, ensure_ascii=False, default=str))
        doc = {
            "document_id": document_id,
            "business_id": payload.get("business_id") or None,
            "title": payload.get("title") or document_id,
            "source": payload.get("source") or "manual_upload",
            "source_url": payload.get("source_url"),
            "document_type": payload.get("document_type") or "business_document",
            "content_hash": digest,
            "text": text,
            "metadata": metadata_input,
        }
        existing = self.manifest.get_document(document_id)
        if existing and existing["content_hash"] == digest:
            self.manifest.log_event(utc_now(), "info", "ingest_skipped", f"Skipped unchanged document: {doc['title']}", {"document_id": document_id})
            return {"document_id": document_id, "status": "skipped", "chunk_count": existing["chunk_count"], "content_hash": digest}

        text_chunks = chunk_text(text, self.settings.chunk_size, self.settings.chunk_overlap, self.settings.min_chunk_chars)
        if not text_chunks:
            raise ValueError("Document produced no indexable chunks; check extracted text and minimum chunk size")
        chunk_rows: list[tuple[str, Any, dict[str, Any]]] = []
        vectors_meta: list[dict[str, Any]] = []
        for item in text_chunks:
            chunk_id = hashlib.sha256(f"{document_id}:{item.index}:{item.content_hash}".encode()).hexdigest()
            metadata = {
                **doc["metadata"],
                "document_id": document_id,
                "chunk_id": chunk_id,
                "business_id": doc["business_id"] or "",
                "title": doc["title"],
                "document_type": doc["document_type"],
                "source": doc["source"],
                "source_url": doc["source_url"] or "",
                "content_hash": digest,
                "position": item.index,
            }
            if item.page is not None:
                metadata["page"] = item.page
            chunk_rows.append((chunk_id, item, metadata)); vectors_meta.append(metadata)

        embeddings = self.embedder.encode([item.text for item in text_chunks])
        if len(embeddings) != len(text_chunks):
            raise RuntimeError("Embedding provider returned a different number of vectors than input chunks")
        # Chroma upserts use stable chunk IDs. SQLite remains the source-of-truth manifest.
        self.vector_store.upsert([x[0] for x in chunk_rows], [x[1].text for x in chunk_rows], embeddings, vectors_meta)
        status, old_ids = self.manifest.upsert_document(doc, chunk_rows, utc_now())
        # A changed document can retain identical prefix chunks (same deterministic IDs).
        # Delete only stale IDs; deleting every old ID would also delete the just-upserted vectors.
        new_ids = {row[0] for row in chunk_rows}
        stale_ids = [chunk_id for chunk_id in old_ids if chunk_id not in new_ids]
        if stale_ids:
            self.vector_store.delete(stale_ids)
        self.manifest.log_event(utc_now(), "success", "document_indexed", f"Indexed {doc['title']}",
                                {"document_id": document_id, "chunks": len(chunk_rows), "status": status})
        return {"document_id": document_id, "status": status, "chunk_count": len(chunk_rows), "content_hash": digest}

    def ingest_many(self, documents: list[dict[str, Any]]) -> dict[str, Any]:
        results = [self.ingest_document(doc) for doc in documents]
        return {"processed": len(results), "inserted": sum(r["status"] == "inserted" for r in results),
                "updated": sum(r["status"] == "updated" for r in results),
                "skipped": sum(r["status"] == "skipped" for r in results), "results": results}

    @_write_locked
    def delete_document(self, document_id: str) -> bool:
        old_ids = self.manifest.delete_document(document_id)
        if not old_ids:
            return False
        self.vector_store.delete(old_ids)
        self.manifest.log_event(utc_now(), "warning", "document_deleted", f"Deleted document {document_id}", {"document_id": document_id})
        return True

    def ingest_module1_records(self, records: list[Any]) -> dict[str, Any]:
        """Bridge exact M1 RawRecord objects into the searchable event-context corpus."""
        documents = []
        for record in records:
            item = record.model_dump(mode="json") if hasattr(record, "model_dump") else dict(record)
            company = (item.get("company_hint") or "").strip()
            title = f"{company} · {item['record_id']}" if company else f"Source record · {item['record_id']}"
            documents.append({
                "document_id": f"m1-{item['record_id']}",
                "business_id": None,
                "title": title,
                "text": (item["raw_text"] + "\n\n" + " ".join(x for x in [
                    f"Company hint: {item.get('company_hint')}" if item.get("company_hint") else "",
                    f"Address: {item.get('address')}" if item.get("address") else "",
                    f"Source record ID: {item['record_id']}"
                ] if x)),
                "source": item["source"],
                "document_type": "source_record",
                "metadata": {"record_id": item["record_id"], "company_hint": item.get("company_hint"),
                             "address": item.get("address"), "raw_text": item["raw_text"],
                             "upstream_content_hash": item["content_hash"],
                             "fetched_at": str(item["fetched_at"]), "data_origin": "module1_raw_record"},
            })
        return self.ingest_many(documents)

    @_write_locked
    def link_module4_match(self, match: Any) -> dict[str, Any]:
        """Attach M4's confirmed business_id to a previously ingested M1 source record."""
        item = match.model_dump(exclude_none=True) if hasattr(match, "model_dump") else dict(match)
        document_id = f"m1-{item['record_id']}"
        identity = {key: item[key] for key in ("canonical_name", "aliases", "website", "industry", "address",
                                               "match_confidence", "priority_score", "reason_codes") if key in item}
        rows = self.manifest.attach_business_id(document_id, item["business_id"], identity)
        if rows is None:
            return {"record_id": item["record_id"], "business_id": item["business_id"], "status": "record_not_found"}
        ids = [row["chunk_id"] for row in rows]
        vectors = self.vector_store.get_embeddings(ids)
        missing = [row for row in rows if row["chunk_id"] not in vectors]
        if missing:
            generated = self.embedder.encode([row["text"] for row in missing])
            vectors.update({row["chunk_id"]: vector for row, vector in zip(missing, generated)})
        self.vector_store.upsert(ids, [row["text"] for row in rows], [vectors[row["chunk_id"]] for row in rows],
                                [row["metadata"] for row in rows])
        self.manifest.log_event(utc_now(), "success", "business_identity_linked",
                                f"Linked source record {item['record_id']} to {item['business_id']}",
                                {"record_id": item["record_id"], "business_id": item["business_id"]})
        return {"record_id": item["record_id"], "business_id": item["business_id"], "status": "linked", "chunks_updated": len(rows)}

    def retrieve(self, request: RetrieveRequest) -> dict[str, Any]:
        started = time.perf_counter()
        chunks = self.manifest.list_chunks(request.business_id, request.filters)
        if not chunks:
            self.last_retrieval_ms = (time.perf_counter() - started) * 1000
            return {"query_id": request.query_id or f"q-{uuid.uuid4().hex[:10]}", "chunks": [], "total_tokens": 0}
        chunk_by_id = {item["chunk_id"]: item for item in chunks}
        # Cache the lexical index by the exact filtered chunk-ID snapshot. Modified documents
        # receive new stable IDs, so changed content naturally invalidates the cache key.
        snapshot_key = hashlib.sha256("\n".join(item["chunk_id"] for item in chunks).encode("utf-8")).hexdigest()
        with self._cache_lock:
            bm25_index = self._bm25_cache.get(snapshot_key)
            if bm25_index is None:
                bm25_index = BM25Index(chunks)
                self._bm25_cache[snapshot_key] = bm25_index
                if len(self._bm25_cache) > 16:
                    self._bm25_cache.popitem(last=False)
            else:
                self._bm25_cache.move_to_end(snapshot_key)
        bm25_results = bm25_index.search(request.query, request.candidate_k)
        query_vector = self.embedder.encode([request.query])[0] if request.retrieval_mode != "bm25" else []
        where_clauses: list[dict[str, Any]] = []
        if request.business_id:
            where_clauses.append({"business_id": {"$eq": request.business_id}})
        for key, value in request.filters.items():
            where_clauses.append({key: {"$eq": value}})
        where = ({"$and": where_clauses} if len(where_clauses) > 1 else (where_clauses[0] if where_clauses else None))
        vector_results = [] if request.retrieval_mode == "bm25" else self.vector_store.query(query_vector, request.candidate_k, where)
        vector_ranked = []
        for rank, item in enumerate(vector_results, start=1):
            if item["chunk_id"] not in chunk_by_id:
                continue
            vector_ranked.append({**chunk_by_id[item["chunk_id"]], "similarity": item["similarity"], "vector_rank": rank})

        if request.retrieval_mode == "bm25":
            fused = [{**item, "rrf_score": 1.0 / max(1, item.get("bm25_rank", 1)), "retrieval_ranks": {"bm25": item.get("bm25_rank")}} for item in bm25_results]
            reranked = fused[:request.top_k]
        elif request.retrieval_mode == "vector":
            fused = [{**item, "rrf_score": max(0.0, item.get("similarity", 0.0)),
                      "retrieval_ranks": {"vector": item.get("vector_rank")}, "vector_similarity": item.get("similarity", 0.0)}
                     for item in vector_ranked]
            reranked = fused[:request.top_k]
        else:
            fused = reciprocal_rank_fusion([bm25_results, vector_ranked], request.rrf_k)
            fused = [item for item in fused if item["chunk_id"] in chunk_by_id]
            import os
            import logging
            cross_encoder_enabled = os.getenv("M3_CROSS_ENCODER_ENABLED", "true").strip().lower() in {"1", "true", "yes", "on"}
            if cross_encoder_enabled:
                try:
                    reranked = cross_encoder_rerank(
                        request.query,
                        fused[:request.candidate_k],
                        request.top_k,
                        os.getenv("M3_CROSS_ENCODER_MODEL", "cross-encoder/ms-marco-MiniLM-L-6-v2"),
                    )
                except Exception:
                    logging.getLogger("m3").exception(
                        "Cross-Encoder unavailable; abstaining instead of returning unverified fallback passages"
                    )
                    reranked = []
            else:
                candidate_ids = [item["chunk_id"] for item in fused]
                vectors = self.vector_store.get_embeddings(candidate_ids)
                reranked = mmr_rerank(fused, query_vector, vectors, request.top_k, request.mmr_lambda)
        max_rrf = max((item["rrf_score"] for item in fused), default=1.0) or 1.0
        selected: list[dict[str, Any]] = []
        total_tokens = 0
        for item in reranked:
            clean_text = item["text"].strip()
            token_count = count_tokens(clean_text)
            # Never truncate evidence silently: skip a chunk that cannot fit in remaining budget.
            if not clean_text or token_count <= 0 or total_tokens + token_count > request.max_tokens:
                continue
            if item.get("rerank_method") == "cross_encoder":
                logit = float(item["cross_encoder_score"])
                if logit >= 0:
                    score = 1.0 / (1.0 + __import__("math").exp(-min(logit, 80.0)))
                else:
                    exp_value = __import__("math").exp(max(logit, -80.0))
                    score = exp_value / (1.0 + exp_value)
            else:
                score = max(0.0, min(1.0, item["rrf_score"] / max_rrf))
            metadata = {
                **item["metadata"],
                "document_id": item["document_id"],
                "chunk_id": item["chunk_id"],
                "business_id": item["business_id"],
                "title": item["title"],
                "document_type": item["document_type"],
                "source_url": item["source_url"],
                "token_count": token_count,
                "retrieval_signals": {
                    "bm25_rank": item.get("retrieval_ranks", {}).get("bm25"),
                    "vector_rank": item.get("retrieval_ranks", {}).get("vector"),
                    "rrf_score": round(item["rrf_score"], 6),
                    "vector_similarity": round(item.get("vector_similarity", 0.0), 4),
                    "mmr_score": round(item.get("mmr_score", 0.0), 4),
                    "cross_encoder_logit": round(float(item.get("cross_encoder_score", 0.0)), 4),
                    "cross_encoder_signal": round(float(score), 6) if item.get("rerank_method") == "cross_encoder" else None,
                },
                "retrieval_mode": request.retrieval_mode,
                "retrieved_at": utc_now(),
            }
            selected.append({"text": clean_text, "source": item["source"], "score": round(score, 6), "metadata": metadata})
            total_tokens += token_count
        self.last_retrieval_ms = (time.perf_counter() - started) * 1000
        response = {"query_id": request.query_id or f"q-{uuid.uuid4().hex[:10]}", "chunks": selected, "total_tokens": total_tokens}
        self.manifest.log_event(utc_now(), "info", "retrieval", f"Retrieved {len(selected)} chunks", {
            "query_id": response["query_id"], "business_id": request.business_id, "latency_ms": round(self.last_retrieval_ms, 2),
            "returned_chunks": len(selected), "total_tokens": total_tokens,
        })
        return response

    @_write_locked
    def reconcile_index(self, batch_size: int = 128) -> dict[str, Any]:
        """Repair orphaned/missing vectors after interrupted SQLite↔Chroma writes.

        SQLite is authoritative. Orphan vectors are deleted; missing vectors are rebuilt
        from manifest text and metadata in bounded batches.
        """
        authoritative_ids = self.manifest.all_chunk_ids()
        vector_ids = self.vector_store.all_ids()
        orphan_ids = sorted(vector_ids - authoritative_ids)
        missing_ids = sorted(authoritative_ids - vector_ids)
        for start in range(0, len(orphan_ids), batch_size):
            self.vector_store.delete(orphan_ids[start:start + batch_size])
        repaired = 0
        for start in range(0, len(missing_ids), batch_size):
            rows = self.manifest.get_chunks_by_ids(missing_ids[start:start + batch_size])
            if not rows:
                continue
            vectors = self.embedder.encode([row["text"] for row in rows])
            self.vector_store.upsert([row["chunk_id"] for row in rows], [row["text"] for row in rows],
                                     vectors, [row["metadata"] for row in rows])
            repaired += len(rows)
        result = {"authoritative_chunks": len(authoritative_ids), "vectors_before": len(vector_ids),
                  "orphan_vectors_removed": len(orphan_ids), "missing_vectors_rebuilt": repaired,
                  "vectors_after": self.vector_store.count(), "status": "reconciled"}
        self.manifest.log_event(utc_now(), "success", "index_reconciled", "Reconciled SQLite manifest with vector index", result)
        return result

    def seed_demo(self) -> dict[str, Any]:
        from .demo_data import demo_documents
        result = self.ingest_many(demo_documents())
        self.manifest.log_event(utc_now(), "success", "demo_seeded", "Synthetic demonstration corpus loaded", result)
        return result

    def overview(self) -> dict[str, Any]:
        stats = self.manifest.stats()
        try:
            vector_count = self.vector_store.count()
        except Exception:
            vector_count = 0
        model_name = self.settings.ollama_model if self.settings.embedding_provider == "ollama" else self.settings.embedding_model
        provider_label = "Ollama local embeddings" if self.settings.embedding_provider == "ollama" else "Sentence Transformers (local)"
        return {**stats, "vector_count": vector_count, "embedding_model": model_name,
                "embedding_provider": provider_label, "tokenizer": tokenizer_mode(),
                "last_retrieval_ms": round(self.last_retrieval_ms, 2), "vector_coverage": 1.0 if stats["chunks"] == 0 else min(1.0, vector_count / stats["chunks"])}
