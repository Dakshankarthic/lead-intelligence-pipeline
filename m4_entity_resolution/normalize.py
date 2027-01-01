"""Deterministic text normalisation for entity resolution."""

from __future__ import annotations

import re
import unicodedata
from collections.abc import Mapping
from functools import lru_cache

NAME_ALIASES: dict[str, str] = {
    "soln": "solutions", "solns": "solutions", "tech": "technologies",
}
"""Default token aliases for company names. Pass your own map to override."""

LEGAL_SUFFIXES = frozenset(
    "pvt private ltd limited inc llc llp corp corporation co".split()
)

ADDRESS_ALIASES = {
    "rd": "road", "st": "street", "ave": "avenue", "blvd": "boulevard",
    "ln": "lane", "nr": "near", "opp": "opposite", "tn": "tamil nadu",
}

KNOWN_CITIES = (
    "chennai", "coimbatore", "madurai", "tiruchirappalli", "trichy", "salem",
    "tirunelveli", "erode", "tiruppur", "vellore", "bengaluru", "bangalore",
    "hyderabad", "mumbai", "delhi", "pune", "kolkata", "kochi",
)

_NOISE_TOKENS = frozenset({"the", "and", "of", "a", "sri", "shri", "sree", "new"})
_APOSTROPHES = str.maketrans("", "", "'\u2019`")
_DOTTED = re.compile(r"\b(?:[a-z]\.){2,}")
_ASCII_PUNCT = re.compile(r"[^a-z0-9 ]+")
_PIN = re.compile(r"(?<!\d)[1-9]\d{2} ?\d{3}(?!\d)")


def _clean_unicode(text: str) -> str:
    """Strip accents from Latin letters and turn punctuation into spaces.

    Combining marks on other scripts (e.g. Tamil vowel signs) are kept,
    because removing them would change the word.
    """
    out: list[str] = []
    latin_base = False
    for char in unicodedata.normalize("NFD", text):
        kind = unicodedata.category(char)[0]
        if kind == "M":
            if not latin_base:
                out.append(char)
            continue
        latin_base = "a" <= char <= "z"
        out.append(char if kind in "LN" else " ")
    return unicodedata.normalize("NFC", "".join(out))


def normalize_text(value: str | None) -> str:
    """NFKC, lowercase, de-accent, unify punctuation and collapse spaces."""
    if not value:
        return ""
    text = unicodedata.normalize("NFKC", value).lower()
    text = text.translate(_APOSTROPHES).replace("&", " and ")
    text = _DOTTED.sub(lambda m: m.group().replace(".", ""), text)  # l.l.c. -> llc
    text = _ASCII_PUNCT.sub(" ", text) if text.isascii() else _clean_unicode(text)
    return " ".join(text.split())


@lru_cache(maxsize=65536)
def normalize_text_cached(value: str | None) -> str:
    """Cached wrapper around :func:`normalize_text` for repeated batch inputs."""
    return normalize_text(value)


def normalize_company_name(
    value: str | None, aliases: Mapping[str, str] = NAME_ALIASES
) -> str:
    """Normalise a name, apply aliases and strip trailing legal suffixes."""
    if not value:
        return ""
    text = normalize_text_cached(value)
    if not text:
        return ""
    if text.startswith("m s "):  # "M/s ABC"
        text = text[4:]
    tokens = [aliases.get(token, token) for token in text.split()]
    stripped = False
    while len(tokens) > 1 and tokens[-1] in LEGAL_SUFFIXES:
        tokens.pop()
        stripped = True
    if stripped and len(tokens) > 1 and tokens[-1] == "and":  # "X and Co"
        tokens.pop()
    return " ".join(tokens)


def extract_name_tokens(norm_name: str) -> list[str]:
    """Distinct tokens useful for blocking, in original order."""
    if not norm_name:
        return []
    tokens = list(dict.fromkeys(norm_name.split()))
    useful = [t for t in tokens if len(t) > 1 and t not in _NOISE_TOKENS]
    return useful or tokens


def normalize_address_from_norm(norm_text: str | None) -> str:
    """Expand common address abbreviations from already-normalised text."""
    if not norm_text:
        return ""
    return " ".join(ADDRESS_ALIASES.get(t, t) for t in norm_text.split())


def normalize_address(value: str | None) -> str:
    """Normalise an address and expand common abbreviations."""
    if not value:
        return ""
    return normalize_address_from_norm(normalize_text_cached(value))


def extract_city_or_pin_from_norm(norm_text: str | None) -> str:
    """Return a 6-digit PIN if present, else the last known city, else ''."""
    if not norm_text:
        return ""
    pins = _PIN.findall(norm_text)
    if pins:
        return pins[-1].replace(" ", "")
    for token in reversed(norm_text.split()):
        if token in KNOWN_CITIES:
            return token
    return ""


def extract_city_or_pin(value: str | None) -> str:
    """Return a 6-digit PIN if present, else the last known city, else ''."""
    if not value:
        return ""
    return extract_city_or_pin_from_norm(normalize_text_cached(value))