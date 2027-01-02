from __future__ import annotations

import hashlib
import json
import logging
import time
from threading import Lock
from pathlib import Path
from typing import Any
from fastapi import FastAPI, File, Form, HTTPException, UploadFile
from fastapi.middleware.cors import CORSMiddleware
from fastapi.responses import FileResponse
from fastapi.staticfiles import StaticFiles

from .benchmark import run_ablation, run_benchmark
from .config import Settings
from .engine import HybridRetrievalEngine
from .loaders import extract_text
from .m1_sqlite import iter_m1_sqlite_records
from .schemas import ContextChunksResponse, IngestDocumentRequest, Module4MatchLink, RawRecord, RetrieveRequest, utc_now

logger = logging.getLogger("m3")


def create_app(engine: HybridRetrievalEngine | None = None) -> FastAPI:
    settings = Settings.from_env()
    app = FastAPI(title="M3 · Hybrid Retrieval & Context Engine", version="0.1.0",
                  description="Company-aware hybrid retrieval service for the B2B lead intelligence pipeline.")
    app.add_middleware(CORSMiddleware, allow_origins=list(settings.cors_origins), allow_credentials=False,
                       allow_methods=["GET", "POST", "DELETE"], allow_headers=["*"])
    app.state.engine = engine
    engine_lock = Lock()

    def get_engine() -> HybridRetrievalEngine:
        if app.state.engine is None:
            with engine_lock:
                if app.state.engine is None:
                    try:
                        app.state.engine = HybridRetrievalEngine(settings)
                    except Exception as exc:
                        logger.exception("Unable to initialize Module 3 engine")
                        raise HTTPException(status_code=503, detail=f"Engine initialization failed: {exc}") from exc
        return app.state.engine

    @app.get("/api/v1/health")
    def health():
        return {"status": "ok", "module": "M3", "service": "hybrid-retrieval", "timestamp": time.time()}

    @app.get("/api/v1/overview")
    def overview():
        current = get_engine()
        return {**current.overview(), "recent_events": current.manifest.recent_events(10)}

    @app.get("/api/v1/documents")
    def documents(limit: int = 100):
        return {"documents": get_engine().manifest.list_documents(max(1, min(limit, 500)))}

    @app.get("/api/v1/integrations/module1/records")
    def module1_source_records(limit: int = 100):
        return {"records": get_engine().manifest.list_source_records(max(1, min(limit, 500)))}

    @app.get("/api/v1/integrations/module1/sqlite/status")
    def module1_sqlite_status():
        path = settings.m1_sqlite_path
        return {
            "configured": path is not None,
            "available": bool(path and path.is_file()),
            "database_name": path.name if path else None,
            "mode": "read_only_pull_sync",
            "note": "Reads Module 1's raw_records table without modifying its database. This is a manual sync, not a live event stream.",
        }

    @app.post("/api/v1/documents")
    def ingest_document(request: IngestDocumentRequest):
        try:
            return get_engine().ingest_document(request.model_dump())
        except ValueError as exc:
            raise HTTPException(status_code=422, detail=str(exc)) from exc
        except Exception as exc:
            logger.exception("Document ingestion failed")
            raise HTTPException(status_code=500, detail="Document ingestion failed; inspect server logs") from exc

    @app.post("/api/v1/ingest/files")
    async def ingest_files(files: list[UploadFile] = File(...), business_id: str | None = Form(default=None),
                           source: str = Form(default="manual_upload"), document_type: str = Form(default="business_document")):
        if not files:
            raise HTTPException(status_code=400, detail="Select at least one file")
        if len(files) > 25:
            raise HTTPException(status_code=413, detail="Maximum 25 files per upload batch")
        current = get_engine(); results=[]
        for upload in files:
            raw = await upload.read(20 * 1024 * 1024 + 1)
            if len(raw) > 20 * 1024 * 1024:
                raise HTTPException(status_code=413, detail=f"{upload.filename} exceeds the 20 MB per-file limit")
            try:
                text, loader_meta = extract_text(upload.filename or "upload.txt", raw)
                result = current.ingest_document({
                    "title": Path(upload.filename or "uploaded_document").stem,
                    "business_id": business_id, "text": text, "source": source,
                    "source_url": None, "document_type": document_type,
                    "metadata": {**loader_meta, "upload_filename": upload.filename or ""},
                })
                results.append({"filename": upload.filename, **result})
            except ValueError as exc:
                results.append({"filename": upload.filename, "status": "failed", "error": str(exc)})
            except Exception:
                logger.exception("Upload failed: %s", upload.filename)
                results.append({"filename": upload.filename, "status": "failed", "error": "Processing failed; inspect server logs"})
        return {"processed": len(results), "succeeded": sum(r.get("status") in {"inserted", "updated", "skipped"} for r in results), "results": results}

    @app.post("/api/v1/index/reconcile")
    def reconcile_index():
        try:
            return get_engine().reconcile_index()
        except Exception as exc:
            logger.exception("Index reconciliation failed")
            raise HTTPException(status_code=500, detail="Index reconciliation failed; inspect server logs") from exc

    @app.post("/api/v1/demo/seed")
    def seed_demo():
        try:
            return get_engine().seed_demo()
        except Exception as exc:
            logger.exception("Demo seed failed")
            raise HTTPException(status_code=500, detail="Demo seeding failed; inspect server logs") from exc

    @app.post("/api/v1/integrations/module1/raw-records/import-jsonl")
    async def import_module1_jsonl(file: UploadFile = File(...)):
        """Import Dakshan's JSONL fixture, enriching the short fixture shape to RawRecord.

        The team's fixture may omit source, content_hash and fetched_at. Those fields are
        completed here so the imported records still enter through the shared RawRecord model.
        This is a manual fixture import, not a live connection to Module 1.
        """
        filename = file.filename or "sample_permits.jsonl"
        if not filename.lower().endswith((".jsonl", ".ndjson")):
            raise HTTPException(status_code=415, detail="Choose a .jsonl or .ndjson file")
        raw = await file.read(5 * 1024 * 1024 + 1)
        if len(raw) > 5 * 1024 * 1024:
            raise HTTPException(status_code=413, detail="JSONL fixture exceeds the 5 MB limit")
        try:
            contents = raw.decode("utf-8-sig")
        except UnicodeDecodeError as exc:
            raise HTTPException(status_code=422, detail="JSONL file must be UTF-8 encoded") from exc

        records: list[RawRecord] = []
        rejected: list[dict[str, Any]] = []
        for line_no, line in enumerate(contents.splitlines(), start=1):
            if not line.strip():
                continue
            if len(records) + len(rejected) >= 500:
                raise HTTPException(status_code=413, detail="Maximum 500 JSONL records per import")
            try:
                item = json.loads(line)
                if not isinstance(item, dict):
                    raise ValueError("Each JSONL line must contain one JSON object")
                record_id = str(item.get("record_id") or "").strip()
                raw_text = str(item.get("raw_text") or "").strip()
                if not record_id or not raw_text:
                    raise ValueError("record_id and raw_text are required")
                company_hint = item.get("company_hint")
                address = item.get("address")
                company_hint = str(company_hint).strip() or None if company_hint is not None else None
                address = str(address).strip() or None if address is not None else None
                source = str(item.get("source") or "module1_sample_permits").strip()
                canonical = {
                    "record_id": record_id,
                    "source": source,
                    "raw_text": raw_text,
                    "company_hint": company_hint,
                    "address": address,
                }
                content_hash = str(item.get("content_hash") or "").strip().lower()
                if len(content_hash) != 64 or any(c not in "0123456789abcdef" for c in content_hash):
                    content_hash = hashlib.sha256(
                        json.dumps(canonical, ensure_ascii=False, sort_keys=True).encode("utf-8")
                    ).hexdigest()
                fetched_at = item.get("fetched_at") or utc_now()
                records.append(RawRecord(
                    record_id=record_id,
                    source=source,
                    raw_text=raw_text,
                    company_hint=company_hint,
                    address=address,
                    content_hash=content_hash,
                    fetched_at=fetched_at,
                ))
            except Exception as exc:
                rejected.append({"line": line_no, "error": str(exc)})

        if not records:
            raise HTTPException(status_code=422, detail={"message": "No valid RawRecord entries found", "rejected": rejected})
        try:
            summary = get_engine().ingest_module1_records(records)
            return {
                **summary,
                "filename": filename,
                "source": "module1_sample_permits",
                "rejected_count": len(rejected),
                "rejected": rejected,
                "note": "Fixture records were imported manually. This does not establish a live Module 1 feed.",
            }
        except Exception as exc:
            logger.exception("Module 1 JSONL fixture import failed")
            raise HTTPException(status_code=500, detail="Module 1 JSONL import failed; inspect server logs") from exc

    @app.post("/api/v1/integrations/module1/raw-records")
    def ingest_module1_records(records: list[RawRecord]):
        if not records:
            raise HTTPException(status_code=400, detail="Provide at least one RawRecord")
        if len(records) > 500:
            raise HTTPException(status_code=413, detail="Maximum 500 RawRecords per batch")
        try:
            return get_engine().ingest_module1_records(records)
        except Exception as exc:
            logger.exception("Module 1 RawRecord import failed")
            raise HTTPException(status_code=500, detail="Module 1 import failed; inspect server logs") from exc

    @app.post("/api/v1/integrations/module1/sqlite/sync")
    def sync_module1_sqlite(source: str | None = None, max_records: int = 10_000):
        """Pull M1 RawRecords from a configured SQLite DB in read-only batches."""
        path = settings.m1_sqlite_path
        if path is None:
            raise HTTPException(status_code=409, detail="M1_SQLITE_PATH is not configured. Set it in .env and restart Lead Engine.")
        if not path.is_file():
            raise HTTPException(status_code=404, detail=f"Configured Module 1 database does not exist: {path}")
        if max_records < 1 or max_records > 50_000:
            raise HTTPException(status_code=422, detail="max_records must be between 1 and 50000")
        totals = {"processed": 0, "inserted": 0, "updated": 0, "skipped": 0}
        try:
            for batch in iter_m1_sqlite_records(path, source=source, batch_size=250, max_records=max_records):
                summary = get_engine().ingest_module1_records(batch)
                for key in totals:
                    totals[key] += int(summary.get(key, 0))
            return {**totals, "database": path.name, "source_filter": source,
                    "mode": "read_only_pull_sync",
                    "note": "Imported from M1 SQLite in read-only mode. Re-run to pick up new rows; this is not a live stream."}
        except (ValueError, FileNotFoundError) as exc:
            raise HTTPException(status_code=422, detail=str(exc)) from exc
        except Exception as exc:
            logger.exception("Module 1 SQLite sync failed")
            raise HTTPException(status_code=500, detail="Module 1 SQLite sync failed; inspect server logs") from exc

    @app.post("/api/v1/integrations/module4/matches")
    def apply_module4_matches(matches: list[Module4MatchLink]):
        if not matches:
            raise HTTPException(status_code=400, detail="Provide at least one resolved match")
        if len(matches) > 1000:
            raise HTTPException(status_code=413, detail="Maximum 1000 match links per batch")
        results = [get_engine().link_module4_match(match) for match in matches]
        return {"processed": len(results), "linked": sum(row["status"] == "linked" for row in results), "results": results}

    @app.post("/api/v1/retrieve", response_model=ContextChunksResponse)
    def retrieve(request: RetrieveRequest):
        try:
            if "top_k" not in request.model_fields_set:
                request.top_k = settings.default_top_k
            if "max_tokens" not in request.model_fields_set:
                request.max_tokens = settings.default_max_tokens
            return get_engine().retrieve(request)
        except Exception as exc:
            logger.exception("Retrieval failed")
            raise HTTPException(status_code=500, detail="Retrieval failed; inspect server logs") from exc

    @app.delete("/api/v1/documents/{document_id}")
    def delete_document(document_id: str):
        deleted = get_engine().delete_document(document_id)
        if not deleted:
            raise HTTPException(status_code=404, detail="Document not found")
        return {"deleted": True, "document_id": document_id}

    @app.post("/api/v1/benchmarks/ablation")
    def benchmark_ablation():
        try:
            return run_ablation(get_engine(), top_k=5)
        except Exception as exc:
            logger.exception("Ablation benchmark failed")
            raise HTTPException(status_code=500, detail="Ablation benchmark failed; inspect server logs") from exc

    @app.get("/api/v1/integrations")
    def integrations():
        documents = get_engine().manifest.list_documents(500)
        m1_fixture_count = sum(1 for item in documents if item.get("document_type") == "source_record")
        sqlite_ready = bool(settings.m1_sqlite_path and settings.m1_sqlite_path.is_file())
        m1_status = "sample_loaded_live_pending" if m1_fixture_count else ("sqlite_ready" if sqlite_ready else "awaiting_data")
        return {"integrations": [
            {"id": "m1", "owner": "Dakshan", "module": "M1 · Streaming ingestion", "status": m1_status,
             "needed": ["RawRecord JSONL export or local M1 SQLite database", "record_id, source, raw_text, company_hint, address, content_hash, fetched_at", "Source/feed identifiers and source URLs where available"],
             "fixture_records": m1_fixture_count,
             "contract": "contracts/contracts.json → RawRecord · JSONL import or read-only SQLite sync"},
            {"id": "m4", "owner": "Sanjay / M4 branch", "module": "M4 · Entity resolution", "status": "branch_available_mapping_pending",
             "needed": ["m4_entity_resolution branch contains matcher, normalization, strict schemas and tests", "Provide the real master business directory and confirmed MatchedLead export", "record_id → business_id mapping; canonical name/domain/industry where available"],
             "contract": "contracts/contracts.json → MatchedLead · POST /api/v1/integrations/module4/matches",
             "note": "M4 code is on a separate branch; a real master directory is not committed there."},
            {"id": "m5", "owner": "Akil", "module": "M5 · LLM orchestrator", "status": "contract_review",
             "needed": ["Request: query, business_id, top_k, max_tokens and filters", "Response: query_id, chunks[text, source, score, metadata], total_tokens", "Agree timeout and tokenizer/token-budget expectations"],
             "contract": "ContextChunks exact top-level fields"},
            {"id": "m2", "owner": "Vishagan", "module": "M2 · Worker gateway", "status": "not_required_for_demo",
             "needed": ["Confirm whether external ingestion should route through the shared worker gateway", "Provide retry/rate-limit conventions if routed through M2"],
             "contract": "Operational integration to be agreed"}
        ]}

    @app.get("/api/v1/events")
    def events(limit: int = 30):
        return {"events": get_engine().manifest.recent_events(max(1, min(limit, 100)))}

    @app.post("/api/v1/benchmarks/run")
    def benchmark():
        try:
            report = run_benchmark(get_engine(), top_k=5)
            get_engine().manifest.log_event(utc_now(), "success", "benchmark_completed",
                                            f"Completed {report['query_count']} synthetic benchmark queries", {"hit_rate_at_5": report["hit_rate_at_5"], "p95_ms": report["p95_latency_ms"]})
            return report
        except Exception as exc:
            logger.exception("Benchmark failed")
            raise HTTPException(status_code=500, detail="Benchmark failed; inspect server logs") from exc

    ui_dir = Path(__file__).resolve().parent.parent / "ui"
    if ui_dir.exists():
        app.mount("/static", StaticFiles(directory=ui_dir), name="static")
        @app.get("/", include_in_schema=False)
        def dashboard():
            return FileResponse(ui_dir / "index.html")
    return app
