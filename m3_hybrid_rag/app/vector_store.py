from __future__ import annotations

from pathlib import Path
from typing import Any


class ChromaVectorStore:
    def __init__(self, persist_path: Path, collection_name: str, embedding_model: str):
        import chromadb
        Path(persist_path).mkdir(parents=True, exist_ok=True)
        self.client = chromadb.PersistentClient(path=str(persist_path))
        self.collection = self.client.get_or_create_collection(
            name=collection_name,
            metadata={"hnsw:space": "cosine", "embedding_model": embedding_model, "module": "m3_hybrid_rag"},
        )
        stored_model = (self.collection.metadata or {}).get("embedding_model")
        if stored_model and stored_model != embedding_model:
            raise ValueError(
                f"Collection '{collection_name}' was created with embedding model '{stored_model}', "
                f"but this run uses '{embedding_model}'. Set a new M3_COLLECTION and re-index; never mix embedding spaces."
            )

    @staticmethod
    def _safe_metadata(metadata: dict[str, Any]) -> dict[str, Any]:
        clean: dict[str, Any] = {}
        for key, value in metadata.items():
            if value is None:
                continue
            if isinstance(value, (str, int, float, bool)):
                clean[key] = value
            elif isinstance(value, (list, tuple, set)):
                clean[key] = ", ".join(str(v) for v in value)
            else:
                clean[key] = str(value)
        return clean

    def upsert(self, ids: list[str], documents: list[str], embeddings: list[list[float]], metadatas: list[dict[str, Any]]) -> None:
        if not ids:
            return
        self.collection.upsert(ids=ids, documents=documents, embeddings=embeddings,
                               metadatas=[self._safe_metadata(m) for m in metadatas])

    def query(self, query_embedding: list[float], n_results: int, where: dict[str, Any] | None = None) -> list[dict[str, Any]]:
        kwargs: dict[str, Any] = {"query_embeddings": [query_embedding], "n_results": max(1, n_results),
                                  "include": ["documents", "metadatas", "distances", "embeddings"]}
        if where:
            kwargs["where"] = where
        raw = self.collection.query(**kwargs)
        ids_raw = raw.get("ids")
        docs_raw = raw.get("documents")
        metas_raw = raw.get("metadatas")
        distances_raw = raw.get("distances")
        embeddings_raw = raw.get("embeddings")
        ids = ids_raw[0] if ids_raw else []
        docs = docs_raw[0] if docs_raw else []
        metas = metas_raw[0] if metas_raw else []
        distances = distances_raw[0] if distances_raw else []
        embeddings = embeddings_raw[0] if embeddings_raw is not None else []
        results = []
        for i, chunk_id in enumerate(ids):
            distance = float(distances[i]) if i < len(distances) and distances[i] is not None else 1.0
            results.append({"chunk_id": chunk_id, "text": docs[i] if i < len(docs) else "",
                            "metadata": metas[i] if i < len(metas) else {},
                            "distance": distance, "similarity": max(0.0, min(1.0, 1.0 - distance / 2.0)),
                            "embedding": embeddings[i].tolist() if i < len(embeddings) and hasattr(embeddings[i], "tolist") else (embeddings[i] if i < len(embeddings) else [])})
        return results

    def get_embeddings(self, ids: list[str]) -> dict[str, list[float]]:
        if not ids:
            return {}
        raw = self.collection.get(ids=ids, include=["embeddings"])
        vectors = raw.get("embeddings")
        if vectors is None:
            return {}
        return {chunk_id: (vector.tolist() if hasattr(vector, "tolist") else list(vector))
                for chunk_id, vector in zip(raw.get("ids", []), vectors)}

    def delete(self, ids: list[str]) -> None:
        if ids:
            self.collection.delete(ids=ids)

    def all_ids(self) -> set[str]:
        output: set[str] = set()
        offset = 0
        batch = 1000
        while True:
            result = self.collection.get(limit=batch, offset=offset, include=[])
            ids = result.get("ids", [])
            output.update(ids)
            if len(ids) < batch:
                break
            offset += batch
        return output

    def count(self) -> int:
        return int(self.collection.count())
