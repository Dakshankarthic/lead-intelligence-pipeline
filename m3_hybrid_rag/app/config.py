from __future__ import annotations

import os
from dataclasses import dataclass
from dotenv import load_dotenv
from pathlib import Path


@dataclass(frozen=True)
class Settings:
    data_dir: Path
    sqlite_path: Path
    chroma_path: Path
    collection_name: str
    embedding_model: str
    embedding_provider: str
    ollama_url: str
    ollama_model: str
    chunk_size: int
    chunk_overlap: int
    min_chunk_chars: int
    default_top_k: int
    default_max_tokens: int
    cors_origins: tuple[str, ...]
    m1_sqlite_path: Path | None

    @classmethod
    def from_env(cls) -> "Settings":
        load_dotenv(override=False)
        data_dir = Path(os.getenv("M3_DATA_DIR", "./data")).resolve()
        sqlite_path = Path(os.getenv("M3_SQLITE_PATH", str(data_dir / "m3_manifest.db"))).resolve()
        chroma_path = Path(os.getenv("M3_CHROMA_PATH", str(data_dir / "chroma"))).resolve()
        m1_path_raw = os.getenv("M1_SQLITE_PATH", "").strip()
        m1_sqlite_path = Path(m1_path_raw).expanduser().resolve() if m1_path_raw else None
        origins = tuple(x.strip() for x in os.getenv(
            "M3_CORS_ORIGINS", "http://127.0.0.1:8787,http://localhost:8787"
        ).split(",") if x.strip())
        return cls(
            data_dir=data_dir,
            sqlite_path=sqlite_path,
            chroma_path=chroma_path,
            collection_name=os.getenv("M3_COLLECTION", "m3_business_chunks"),
            embedding_model=os.getenv("M3_EMBEDDING_MODEL", "sentence-transformers/all-MiniLM-L6-v2"),
            embedding_provider=os.getenv("M3_EMBEDDING_PROVIDER", "sentence-transformers").strip().lower(),
            ollama_url=os.getenv("M3_OLLAMA_URL", "http://127.0.0.1:11434/api/embed"),
            ollama_model=os.getenv("M3_OLLAMA_MODEL", "nomic-embed-text"),
            chunk_size=max(300, int(os.getenv("M3_CHUNK_SIZE", "1100"))),
            chunk_overlap=max(0, int(os.getenv("M3_CHUNK_OVERLAP", "140"))),
            min_chunk_chars=max(20, int(os.getenv("M3_MIN_CHUNK_CHARS", "55"))),
            default_top_k=max(1, int(os.getenv("M3_DEFAULT_TOP_K", "5"))),
            default_max_tokens=max(128, int(os.getenv("M3_DEFAULT_MAX_TOKENS", "4000"))),
            cors_origins=origins,
            m1_sqlite_path=m1_sqlite_path,
        )
