from fastapi.testclient import TestClient
from app.api import create_app


class FakeManifest:
    def recent_events(self, limit=10): return []
    def list_documents(self, limit=100): return []
    def list_source_records(self, limit=100): return []
    def log_event(self, *args, **kwargs): pass

class FakeEngine:
    def __init__(self): self.manifest = FakeManifest()
    def overview(self): return {"documents": 0, "chunks": 0}
    def retrieve(self, request): return {"query_id": request.query_id or "test-q", "chunks": [], "total_tokens": 0}
    def seed_demo(self): return {"processed": 0, "inserted": 0, "updated": 0, "skipped": 0, "results": []}
    def delete_document(self, document_id): return False
    def reconcile_index(self): return {"status": "reconciled", "orphan_vectors_removed": 0, "missing_vectors_rebuilt": 0}
    def ingest_module1_records(self, records):
        return {"processed": len(records), "inserted": len(records), "updated": 0, "skipped": 0, "results": []}


def test_health_and_contract_response():
    client = TestClient(create_app(FakeEngine()))
    assert client.get("/api/v1/health").status_code == 200
    dashboard = client.get("/")
    assert dashboard.status_code == 200
    assert "Lead Engine" in dashboard.text and "Hybrid RAG" in dashboard.text
    response = client.post("/api/v1/retrieve", json={"query":"Find supplier evidence", "business_id":"B1"})
    assert response.status_code == 200
    assert set(response.json()) == {"query_id", "chunks", "total_tokens"}
    assert response.json()["chunks"] == []


def test_retrieve_rejects_unsupported_filters():
    client = TestClient(create_app(FakeEngine()))
    response = client.post("/api/v1/retrieve", json={"query":"test query", "filters":{"sql":"drop table"}})
    assert response.status_code == 422


def test_reconcile_endpoint():
    client = TestClient(create_app(FakeEngine()))
    response = client.post("/api/v1/index/reconcile")
    assert response.status_code == 200
    assert response.json()["status"] == "reconciled"


def test_module1_jsonl_fixture_import_enriches_short_rawrecord_shape():
    client = TestClient(create_app(FakeEngine()))
    fixture = b'{"record_id":"PRM-1","raw_text":"Warehouse expansion","company_hint":"NorthStar Logistics","address":"880 Industrial Rd"}\n'
    response = client.post(
        "/api/v1/integrations/module1/raw-records/import-jsonl",
        files={"file": ("sample_permits.jsonl", fixture, "application/jsonl")},
    )
    assert response.status_code == 200
    body = response.json()
    assert body["processed"] == 1
    assert body["inserted"] == 1
    assert body["rejected_count"] == 0
    assert "live Module 1 feed" in body["note"]


def test_module1_jsonl_fixture_import_rejects_non_jsonl_extension():
    client = TestClient(create_app(FakeEngine()))
    response = client.post(
        "/api/v1/integrations/module1/raw-records/import-jsonl",
        files={"file": ("records.txt", b'{"record_id":"PRM-1"}', "text/plain")},
    )
    assert response.status_code == 415


def test_module1_source_records_endpoint():
    client = TestClient(create_app(FakeEngine()))
    response = client.get("/api/v1/integrations/module1/records")
    assert response.status_code == 200
    assert response.json() == {"records": []}


def test_module1_sqlite_status_is_explicit_when_unconfigured(monkeypatch):
    monkeypatch.setenv("M1_SQLITE_PATH", "")
    client = TestClient(create_app(FakeEngine()))
    response = client.get("/api/v1/integrations/module1/sqlite/status")
    assert response.status_code == 200
    assert response.json()["configured"] is False
    assert response.json()["available"] is False


def test_module1_sqlite_sync_requires_path(monkeypatch):
    monkeypatch.setenv("M1_SQLITE_PATH", "")
    client = TestClient(create_app(FakeEngine()))
    response = client.post("/api/v1/integrations/module1/sqlite/sync")
    assert response.status_code == 409
