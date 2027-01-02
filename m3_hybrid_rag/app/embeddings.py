from __future__ import annotations

from typing import Sequence
import hashlib
import json
from threading import RLock
from urllib.request import Request, urlopen
import numpy as np


class SentenceTransformerEmbedder:
    """Lazy local dense embedder. First use downloads the configured model if not cached."""
    def __init__(self, model_name: str):
        self.model_name = model_name
        self._model = None
        self._lock = RLock()

    def _load(self):
        if self._model is None:
            from sentence_transformers import SentenceTransformer
            self._model = SentenceTransformer(self.model_name, device="cpu")
        return self._model

    def encode(self, texts: Sequence[str]) -> list[list[float]]:
        if not texts:
            return []
        with self._lock:
            vectors = self._load().encode(list(texts), normalize_embeddings=True, convert_to_numpy=True, show_progress_bar=False)
        return np.asarray(vectors, dtype=np.float32).tolist()

    @property
    def dimension(self) -> int | None:
        if self._model is None:
            return None
        return int(self._model.get_sentence_embedding_dimension())


class OllamaEmbedder:
    """Local Ollama embedding adapter using Ollama's /api/embed endpoint."""
    def __init__(self, base_url: str, model_name: str):
        self.base_url = base_url
        self.model_name = model_name

    def encode(self, texts: Sequence[str]) -> list[list[float]]:
        if not texts:
            return []
        payload = json.dumps({"model": self.model_name, "input": list(texts)}).encode("utf-8")
        request = Request(self.base_url, data=payload, headers={"Content-Type": "application/json"}, method="POST")
        with urlopen(request, timeout=120) as response:
            data = json.loads(response.read().decode("utf-8"))
        vectors = data.get("embeddings")
        if not isinstance(vectors, list) or len(vectors) != len(texts):
            raise RuntimeError("Ollama returned an unexpected embedding response")
        return np.asarray(vectors, dtype=np.float32).tolist()


class HashingTestEmbedder:
    """Deterministic test double only; NOT semantic and never selected by production defaults."""
    def __init__(self, dimensions: int = 96):
        self.dimensions = dimensions

    def encode(self, texts: Sequence[str]) -> list[list[float]]:
        vectors = []
        for text in texts:
            vector = np.zeros(self.dimensions, dtype=np.float32)
            for token in text.lower().split():
                digest = hashlib.sha256(token.encode("utf-8")).digest()
                index = int.from_bytes(digest[:4], "big") % self.dimensions
                vector[index] += 1.0
            norm = np.linalg.norm(vector)
            if norm:
                vector /= norm
            vectors.append(vector.tolist())
        return vectors
