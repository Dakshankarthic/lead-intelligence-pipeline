from __future__ import annotations

import hashlib
import re
import unicodedata
from dataclasses import dataclass

from .tokenization import count_tokens


@dataclass(frozen=True)
class TextChunk:
    index: int
    text: str
    token_count: int
    content_hash: str
    page: int | None = None


def normalize_text(text: str) -> str:
    text = unicodedata.normalize("NFKC", text or "")
    text = text.replace("\x00", " ").replace("\r\n", "\n").replace("\r", "\n")
    text = re.sub(r"[\t\f\v]+", " ", text)
    text = re.sub(r"[ ]{2,}", " ", text)
    text = re.sub(r"\n[ ]+", "\n", text)
    text = re.sub(r"\n{3,}", "\n\n", text)
    return text.strip()


def _split_long_piece(piece: str, max_chars: int) -> list[str]:
    words = piece.split()
    if not words:
        return []
    parts: list[str] = []
    current: list[str] = []
    size = 0
    for word in words:
        extra = len(word) + (1 if current else 0)
        if current and size + extra > max_chars:
            parts.append(" ".join(current))
            current, size = [], 0
        current.append(word)
        size += len(word) + (1 if len(current) > 1 else 0)
    if current:
        parts.append(" ".join(current))
    return parts


def chunk_text(text: str, chunk_size: int = 1100, overlap: int = 140, min_chars: int = 55) -> list[TextChunk]:
    clean = normalize_text(text)
    if not clean:
        return []
    # PDF loaders label pages as [Page N]. Keep page sections separate so evidence
    # metadata can retain page provenance rather than merging adjacent pages.
    paragraphs = [p.strip() for p in re.split(r"\n\s*\n", clean) if p.strip()]
    units: list[tuple[str, int | None]] = []
    for paragraph in paragraphs or [clean]:
        page_match = re.match(r"^\[Page\s+(\d+)\]\s*", paragraph, re.IGNORECASE)
        page = int(page_match.group(1)) if page_match else None
        if page_match:
            paragraph = paragraph[page_match.end():].strip()
        if not paragraph:
            continue
        pieces = [paragraph] if len(paragraph) <= chunk_size else re.split(r"(?<=[.!?])\s+", paragraph)
        for piece in pieces:
            if len(piece) <= chunk_size:
                units.append((piece, page))
            else:
                units.extend((part, page) for part in _split_long_piece(piece, chunk_size))

    packed: list[tuple[str, int | None]] = []
    current = ""
    current_page: int | None = None
    for unit, page in units:
        # Do not overlap across PDF page boundaries; page provenance must remain truthful.
        if current and page != current_page:
            packed.append((current, current_page))
            current = ""
        candidate = f"{current} {unit}".strip() if current else unit
        if current and len(candidate) > chunk_size:
            packed.append((current, current_page))
            tail = current[-overlap:] if overlap else ""
            if tail and " " in tail:
                tail = tail[tail.find(" ") + 1:]
            current = f"{tail} {unit}".strip() if tail else unit
            if len(current) > chunk_size:
                parts = _split_long_piece(current, chunk_size)
                packed.extend((part, page) for part in parts[:-1])
                current = parts[-1] if parts else ""
        else:
            current = candidate
        current_page = page
    if current:
        packed.append((current, current_page))

    result: list[TextChunk] = []
    seen: set[str] = set()
    for candidate, page in packed:
        candidate = normalize_text(candidate)
        if len(candidate) < min_chars:
            continue
        digest = hashlib.sha256(candidate.encode("utf-8")).hexdigest()
        if digest in seen:
            continue
        seen.add(digest)
        result.append(TextChunk(len(result), candidate, count_tokens(candidate), digest, page))
    return result
