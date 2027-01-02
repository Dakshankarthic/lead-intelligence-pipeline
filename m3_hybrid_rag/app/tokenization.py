from __future__ import annotations

import re
from functools import lru_cache

_TOKEN_RE = re.compile(r"[\w]+(?:['’][\w]+)?|[^\w\s]", re.UNICODE)


@lru_cache(maxsize=4)
def _tiktoken_encoder(model_name: str = "cl100k_base"):
    try:
        import tiktoken
        return tiktoken.get_encoding(model_name)
    except Exception:
        return None


def count_tokens(text: str) -> int:
    encoder = _tiktoken_encoder()
    if encoder is not None:
        return len(encoder.encode(text))
    # Conservative approximation; response records whether the estimate is exact.
    words = _TOKEN_RE.findall(text)
    return max(1, int(len(words) * 1.22)) if text.strip() else 0


def tokenizer_mode() -> str:
    return "tiktoken/cl100k_base" if _tiktoken_encoder() is not None else "conservative-regex-estimate"


def tokenize(text: str) -> list[str]:
    return [token.lower() for token in _TOKEN_RE.findall(text) if token.strip()]
