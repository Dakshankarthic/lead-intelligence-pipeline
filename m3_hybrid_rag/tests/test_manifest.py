from pathlib import Path
from app.manifest import ManifestStore
from app.chunking import chunk_text


def test_manifest_skips_unchanged_and_replaces_modified_document(tmp_path: Path):
    store = ManifestStore(tmp_path / "manifest.db")
    text = "This is a sufficiently long document about industrial automation equipment and factory systems." * 3
    chunks = chunk_text(text, chunk_size=400, overlap=30, min_chars=30)
    rows = [(f"c{i}", c, {"business_id": "B1"}) for i, c in enumerate(chunks)]
    doc = {"document_id":"D1", "business_id":"B1", "title":"Doc", "source":"test", "source_url":None,
           "document_type":"report", "content_hash":"hash1", "text":text, "metadata":{}}
    status, old = store.upsert_document(doc, rows, "2027-01-01T00:00:00+00:00")
    assert status == "inserted" and not old
    assert store.upsert_document(doc, rows, "2027-01-01T00:00:00+00:00")[0] == "skipped"
    changed = {**doc, "content_hash":"hash2", "text":text + " Updated production line."}
    new_chunks = chunk_text(changed["text"], chunk_size=400, overlap=30, min_chars=30)
    new_rows = [(f"n{i}", c, {"business_id":"B1"}) for i,c in enumerate(new_chunks)]
    status, old = store.upsert_document(changed, new_rows, "2027-01-02T00:00:00+00:00")
    assert status == "updated" and old
    assert store.stats()["documents"] == 1
    assert store.stats()["chunks"] == len(new_rows)
    store.close()
