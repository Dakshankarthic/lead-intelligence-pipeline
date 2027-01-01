from dataclasses import replace
from pathlib import Path
import numpy as np

from app.config import Settings
from app.embeddings import HashingTestEmbedder
from app.engine import HybridRetrievalEngine
from app.manifest import ManifestStore
from app.schemas import RetrieveRequest


class FakeVectorStore:
    def __init__(self): self.items = {}
    def upsert(self, ids, documents, embeddings, metadatas):
        for i, doc, vec, meta in zip(ids, documents, embeddings, metadatas):
            self.items[i] = {"text": doc, "embedding": vec, "metadata": meta}
    def query(self, query_embedding, n_results, where=None):
        def allowed(meta):
            if not where: return True
            clauses = where.get("$and", [where])
            return all(meta.get(k) == next(iter(v.values())) for clause in clauses for k,v in clause.items())
        q=np.asarray(query_embedding, dtype=np.float32); rows=[]
        for cid, item in self.items.items():
            if not allowed(item["metadata"]): continue
            v=np.asarray(item["embedding"], dtype=np.float32); den=np.linalg.norm(q)*np.linalg.norm(v)
            sim=float(np.dot(q,v)/den) if den else 0.0
            rows.append({"chunk_id":cid,"text":item["text"],"metadata":item["metadata"],"distance":1-sim,"similarity":max(0,min(1,sim)),"embedding":item["embedding"]})
        return sorted(rows,key=lambda r:r['similarity'],reverse=True)[:n_results]
    def get_embeddings(self, ids): return {i:self.items[i]['embedding'] for i in ids if i in self.items}
    def delete(self, ids):
        for i in ids: self.items.pop(i,None)
    def all_ids(self): return set(self.items)
    def count(self): return len(self.items)


def make_engine(tmp_path: Path):
    settings=replace(Settings.from_env(), sqlite_path=tmp_path/'manifest.db', chroma_path=tmp_path/'chroma')
    return HybridRetrievalEngine(settings, embedder=HashingTestEmbedder(), manifest=ManifestStore(settings.sqlite_path), vector_store=FakeVectorStore())


def test_ingestion_is_incremental_and_business_scoped_retrieval(tmp_path):
    engine=make_engine(tmp_path)
    text_a=("NorthStar Logistics warehouse expansion includes loading dock upgrades, pallet racking and material handling equipment. "*4)
    text_b=("Bright Smile Dental clinic HVAC replacement and electrical upgrade for treatment rooms. "*4)
    first=engine.ingest_document({"document_id":"DOC-A","business_id":"BIZ-A","title":"Warehouse plan","text":text_a,"source":"test","document_type":"project_brief"})
    second=engine.ingest_document({"document_id":"DOC-B","business_id":"BIZ-B","title":"Clinic plan","text":text_b,"source":"test","document_type":"project_brief"})
    repeated=engine.ingest_document({"document_id":"DOC-A","business_id":"BIZ-A","title":"Warehouse plan","text":text_a,"source":"test","document_type":"project_brief"})
    assert first['status']=='inserted' and second['status']=='inserted'
    assert repeated['status']=='skipped'
    response=engine.retrieve(RetrieveRequest(query='warehouse loading dock logistics expansion',business_id='BIZ-A',top_k=5,max_tokens=256))
    assert response['chunks']
    assert all(c['metadata']['business_id']=='BIZ-A' for c in response['chunks'])
    assert response['total_tokens'] <= 256


def test_modified_document_replaces_previous_vectors(tmp_path):
    engine=make_engine(tmp_path)
    payload={"document_id":"DOC-A","business_id":"BIZ-A","title":"Plan","text":"A sufficiently detailed document about a new warehouse expansion, loading dock, pallet storage, and logistics operations. "*4,"source":"test"}
    one=engine.ingest_document(payload)
    count_before=engine.vector_store.count()
    payload['text'] += " The revised project also includes new safety equipment and dock levellers."
    two=engine.ingest_document(payload)
    assert one['status']=='inserted' and two['status']=='updated'
    assert engine.manifest.stats()['documents']==1
    assert engine.vector_store.count() >= 1
    assert engine.vector_store.count() == engine.manifest.stats()["chunks"]


def test_module1_rawrecord_then_module4_match_link(tmp_path):
    from datetime import datetime, timezone
    from app.schemas import RawRecord, Module4MatchLink
    engine=make_engine(tmp_path)
    raw=RawRecord(record_id="PRM-77",source="public_permits",raw_text=("A new warehouse facility permit includes loading dock construction, material handling improvements and racking. "*3),
                  company_hint="NorthStar Logistics",address="Example industrial district",content_hash="a"*64,
                  fetched_at=datetime.now(timezone.utc))
    ingested=engine.ingest_module1_records([raw])
    assert ingested['inserted']==1
    visible = engine.manifest.list_source_records()
    assert visible[0]["record_id"] == "PRM-77"
    assert visible[0]["company_hint"] == "NorthStar Logistics"
    assert "warehouse facility permit" in visible[0]["raw_text"]
    before=engine.retrieve(RetrieveRequest(query="warehouse loading dock construction",business_id="BIZ-77"))
    assert before['chunks']==[]  # No identity is guessed from company_hint.
    linked=engine.link_module4_match(Module4MatchLink(record_id="PRM-77",business_id="BIZ-77",match_confidence=.98,priority_score=82.0,reason_codes=["name_address_match"],
                                                      canonical_name="NorthStar Logistics LLC",aliases=["NorthStar"],industry="logistics"))
    assert linked['status']=='linked'
    after=engine.retrieve(RetrieveRequest(query="warehouse loading dock construction",business_id="BIZ-77"))
    assert after['chunks']
    assert after['chunks'][0]['metadata']['canonical_name']=="NorthStar Logistics LLC"


def test_reconcile_repairs_missing_vectors_and_removes_orphans(tmp_path):
    engine=make_engine(tmp_path)
    payload={"document_id":"DOC-R","business_id":"BIZ-R","title":"Repair test",
             "text":"A sufficiently detailed document about a warehouse expansion, dock levellers, pallet racking, safety equipment and logistics operations. "*4,"source":"test"}
    engine.ingest_document(payload)
    chunk_ids=engine.manifest.all_chunk_ids()
    missing=next(iter(chunk_ids))
    engine.vector_store.delete([missing])
    engine.vector_store.items["orphan-vector"]={"text":"orphan","embedding":[0.0]*384,"metadata":{}}
    report=engine.reconcile_index()
    assert report["orphan_vectors_removed"] == 1
    assert report["missing_vectors_rebuilt"] == 1
    assert engine.vector_store.all_ids() == chunk_ids


def test_module1_reimport_ignores_fetch_timestamp_change(tmp_path):
    from datetime import datetime, timezone, timedelta
    from app.schemas import RawRecord

    engine = make_engine(tmp_path)
    first = RawRecord(
        record_id="PRM-IDEMPOTENT",
        source="module1_sample_permits",
        raw_text="Warehouse loading dock construction permit",
        company_hint="NorthStar Logistics",
        address="880 Industrial Rd",
        content_hash="b" * 64,
        fetched_at=datetime(2027, 1, 1, tzinfo=timezone.utc),
    )
    second = first.model_copy(update={"fetched_at": first.fetched_at + timedelta(hours=1)})

    initial = engine.ingest_module1_records([first])
    repeated = engine.ingest_module1_records([second])

    assert initial["inserted"] == 1
    assert repeated["skipped"] == 1
