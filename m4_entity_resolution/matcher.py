"""Blocked fuzzy matching of RawRecords against a master business directory.

Scorer: the higher of ``fuzz.ratio`` on the normalised names and on their
word-sorted forms (so word order does not matter). ``fuzz.WRatio`` is avoided
because its partial matching can score a short name such as "abc" high enough
against "abc traders" to auto-match.

Blocking: a record is compared only with masters that share its exact name, a
significant word, or the first 4 characters (optionally narrowed by PIN/city).
Smallest blocks are taken first, up to ``max_candidates``. A match that shares
none of these keys, or falls outside the cap, is missed.

Bands: score >= 0.90 auto-match; 0.60 <= score < 0.90 tie-break; else reject.
A top score >= 0.90 still goes to tie-break if two businesses are tied, the
PIN codes disagree, or ``exact_fast_path_requires_place`` is enabled without
place information on both sides.
"""

from __future__ import annotations

from collections import Counter
from collections.abc import Sequence
from dataclasses import dataclass
from typing import Literal

from rapidfuzz import fuzz, process

from normalize import (
    extract_city_or_pin,
    extract_city_or_pin_from_norm,
    extract_name_tokens,
    normalize_address,
    normalize_address_from_norm,
    normalize_company_name,
    normalize_text_cached,
)
from schemas import (
    CandidateSummary,
    IncomingSummary,
    RawRecord,
    TieBreakJob,
    compute_job_id,
)

AUTO_MATCH = 0.90
AUTO_REJECT = 0.60
SCHEMA_VERSION = "1.0"
ADDRESS_BOOST = 0.03
ADDRESS_SIMILARITY = 85.0

Status = Literal["auto_match", "needs_tiebreak", "auto_reject"]


@dataclass(frozen=True, slots=True)
class MasterBusiness:
    business_id: str
    business_name: str
    address: str | None = None


@dataclass(frozen=True, slots=True)
class MatchResult:
    """``business_id`` is None for rejects.

    A reject keeps its best score (0.0 if below the scoring cutoff) for
    diagnostics. Use confidence 0.0 when building its ``MatchedLead``.
    """

    record_id: str
    status: Status
    business_id: str | None = None
    score: float = 0.0
    job: TieBreakJob | None = None


@dataclass(frozen=True, slots=True)
class BatchResult:
    results: list[MatchResult]
    counts: dict[Status, int]

    @property
    def jobs(self) -> list[TieBreakJob]:
        return [r.job for r in self.results if r.job is not None]


def _sorted_words(name: str) -> str:
    parts = name.split()
    if len(parts) <= 1:
        return name
    parts.sort()
    return " ".join(parts)


def _block_keys(name: str, place: str) -> list[str]:
    compact = name.replace(" ", "")
    keys = [f"n:{name}", f"p:{compact[:4]}"]
    keys.extend(f"t:{token}" for token in extract_name_tokens(name))
    if place:
        keys.extend(f"{key}@{place}" for key in keys[1:])
    return keys


class EntityMatcher:
    def __init__(
        self,
        master_records: Sequence[MasterBusiness],
        max_candidates: int = 200,
        address_boost: float = ADDRESS_BOOST,
        exact_fast_path_requires_place: bool = False,
    ) -> None:
        if max_candidates < 1:
            raise ValueError("max_candidates must be at least 1")
        self._master = list(master_records)
        self._max_candidates = max_candidates
        self._boost = address_boost
        self._exact_fast_path_requires_place = exact_fast_path_requires_place
        self._names: list[str] = []
        self._sorted: list[str] = []
        self._addresses: list[str] = []
        self._places: list[str] = []
        self._index: dict[str, list[int]] = {}

        index = self._index
        for i, business in enumerate(self._master):
            name = normalize_company_name(business.business_name)
            place = extract_city_or_pin(business.address)
            self._names.append(name)
            self._sorted.append(_sorted_words(name))
            self._addresses.append(normalize_address(business.address))
            self._places.append(place)
            if name:
                for key in _block_keys(name, place):
                    bucket = index.get(key)
                    if bucket is None:
                        index[key] = [i]
                    else:
                        bucket.append(i)

    def candidates(self, name: str, place: str = "") -> list[int]:
        """Master positions sharing a block with an already normalised name."""
        if not name:
            return []
        keys = _block_keys(name, place)
        index = self._index
        blocks = [index[k] for k in keys if k in index]
        if not blocks:
            return []
        exact = index.get(keys[0])
        blocks.sort(key=lambda block: (block is not exact, len(block)))
        found: dict[int, None] = {}
        cap = self._max_candidates
        for block in blocks:
            room = cap - len(found)
            if room <= 0:
                break
            if len(block) <= room:
                found.update(dict.fromkeys(block))
            else:
                for i in block:
                    if i not in found:
                        found[i] = None
                        if len(found) >= cap:
                            break
        return list(found)

    def _score(self, name: str, address: str, ids: list[int]) -> dict[int, float]:
        cutoff = max(0.0, (AUTO_REJECT - self._boost) * 100.0)
        names = self._names
        choices = [names[i] for i in ids]
        scores: dict[int, float] = {}

        for _, score, pos in process.extract(
            name,
            choices,
            scorer=fuzz.ratio,
            processor=None,
            score_cutoff=cutoff,
            limit=None,
        ):
            idx = ids[pos]
            val = score / 100.0
            if val > scores.get(idx, 0.0):
                scores[idx] = val

        sorted_name = _sorted_words(name)
        if sorted_name != name:
            sorted_choices = [self._sorted[i] for i in ids]
            for _, score, pos in process.extract(
                sorted_name,
                sorted_choices,
                scorer=fuzz.ratio,
                processor=None,
                score_cutoff=cutoff,
                limit=None,
            ):
                idx = ids[pos]
                val = score / 100.0
                if val > scores.get(idx, 0.0):
                    scores[idx] = val

        boost = self._boost
        if address and boost and scores:
            addresses = self._addresses
            token_sort = fuzz.token_sort_ratio
            for idx, score in list(scores.items()):
                other_addr = addresses[idx]
                if other_addr and token_sort(
                    address, other_addr, score_cutoff=ADDRESS_SIMILARITY
                ):
                    scores[idx] = score + boost  # capped after ranking
        return scores

    def _place_ok(self, place: str, other: str) -> bool:
        return (not self._exact_fast_path_requires_place) or bool(place and other)

    def match(self, record: RawRecord) -> MatchResult:
        name = normalize_company_name(record.company_hint)
        if not name:
            return MatchResult(record.record_id, "auto_reject")

        norm_addr = normalize_text_cached(record.address)
        place = extract_city_or_pin_from_norm(norm_addr)

        # Fast path: single exact-name master hit with no PIN conflict.
        exact_ids = self._index.get(f"n:{name}")
        if exact_ids and len(exact_ids) == 1:
            best = exact_ids[0]
            other = self._places[best]
            pin_conflict = place.isdigit() and other.isdigit() and place != other
            if not pin_conflict and self._place_ok(place, other):
                business = self._master[best]
                return MatchResult(
                    record.record_id, "auto_match", business.business_id, 1.0
                )

        ids = self.candidates(name, place)
        if not ids:
            return MatchResult(record.record_id, "auto_reject")

        scores = self._score(name, normalize_address_from_norm(norm_addr), ids)
        if not scores:
            return MatchResult(record.record_id, "auto_reject")

        master = self._master
        best = min(scores, key=lambda i: (-scores[i], master[i].business_id))
        business = master[best]
        best_raw = scores[best]
        score = float(min(1.0, best_raw))
        if score < AUTO_REJECT:
            return MatchResult(record.record_id, "auto_reject", score=score)

        if score >= AUTO_MATCH:
            best_id = business.business_id
            tied = any(
                s == best_raw and master[i].business_id != best_id
                for i, s in scores.items()
            )
            other = self._places[best]
            pin_conflict = place.isdigit() and other.isdigit() and place != other
            if not tied and not pin_conflict and self._place_ok(place, other):
                return MatchResult(
                    record.record_id, "auto_match", best_id, score
                )
            score = AUTO_MATCH  # the job schema allows at most 0.90

        job = TieBreakJob(
            job_id=compute_job_id(
                record.record_id,
                business.business_id,
                record.content_hash,
                SCHEMA_VERSION,
            ),
            schema_version=SCHEMA_VERSION,
            record_id=record.record_id,
            business_id=business.business_id,
            content_hash=record.content_hash,
            fuzzy_score=score,
            incoming=IncomingSummary(
                company_hint=record.company_hint,
                address=record.address,
                source=record.source,
            ),
            candidate=CandidateSummary(
                business_name=business.business_name, address=business.address
            ),
        )
        return MatchResult(
            record.record_id, "needs_tiebreak", business.business_id, score, job
        )

    def match_batch(self, records: Sequence[RawRecord]) -> BatchResult:
        match_fn = self.match
        results = [match_fn(record) for record in records]
        tally = Counter(result.status for result in results)
        statuses: tuple[Status, ...] = ("auto_match", "needs_tiebreak", "auto_reject")
        return BatchResult(results, {s: tally[s] for s in statuses})