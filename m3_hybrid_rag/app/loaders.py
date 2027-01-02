from __future__ import annotations

import csv
import io
import json
from pathlib import Path
from typing import Any

from bs4 import BeautifulSoup


SUPPORTED_EXTENSIONS = {".txt", ".md", ".html", ".htm", ".pdf", ".docx", ".json", ".jsonl", ".csv"}


def extract_text(filename: str, raw: bytes) -> tuple[str, dict[str, Any]]:
    ext = Path(filename).suffix.lower()
    if ext not in SUPPORTED_EXTENSIONS:
        raise ValueError(f"Unsupported file type '{ext}'. Supported: {', '.join(sorted(SUPPORTED_EXTENSIONS))}")
    metadata: dict[str, Any] = {"original_filename": Path(filename).name, "file_extension": ext}
    if ext in {".txt", ".md"}:
        text = raw.decode("utf-8-sig", errors="replace")
    elif ext in {".html", ".htm"}:
        soup = BeautifulSoup(raw.decode("utf-8", errors="replace"), "html.parser")
        for node in soup(["script", "style", "noscript", "svg"]):
            node.decompose()
        title = soup.title.get_text(" ", strip=True) if soup.title else None
        if title:
            metadata["html_title"] = title
        text = soup.get_text("\n", strip=True)
    elif ext == ".pdf":
        import fitz
        doc = fitz.open(stream=raw, filetype="pdf")
        pages = []
        for page_no, page in enumerate(doc, start=1):
            page_text = page.get_text("text").strip()
            if page_text:
                pages.append(f"[Page {page_no}]\n{page_text}")
        metadata["page_count"] = len(doc)
        text = "\n\n".join(pages)
        doc.close()
    elif ext == ".docx":
        from docx import Document
        doc = Document(io.BytesIO(raw))
        paragraphs = [p.text.strip() for p in doc.paragraphs if p.text.strip()]
        tables = []
        for table in doc.tables:
            for row in table.rows:
                cells = [cell.text.strip() for cell in row.cells]
                if any(cells):
                    tables.append(" | ".join(cells))
        text = "\n\n".join(paragraphs + tables)
    elif ext == ".json":
        payload = json.loads(raw.decode("utf-8-sig"))
        text = json.dumps(payload, ensure_ascii=False, indent=2)
    elif ext == ".jsonl":
        rows = [json.loads(line) for line in raw.decode("utf-8-sig").splitlines() if line.strip()]
        text = "\n".join(json.dumps(row, ensure_ascii=False) for row in rows)
        metadata["record_count"] = len(rows)
    elif ext == ".csv":
        stream = io.StringIO(raw.decode("utf-8-sig", errors="replace"))
        rows = list(csv.DictReader(stream))
        text = "\n".join("; ".join(f"{k}: {v}" for k, v in row.items() if v) for row in rows)
        metadata["record_count"] = len(rows)
    else:  # pragma: no cover - guarded by allowlist
        raise ValueError("Unsupported file type")
    if not text.strip():
        raise ValueError(f"No extractable text found in {filename}")
    return text, metadata
