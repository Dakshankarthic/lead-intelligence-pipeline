"""Behaviour and speed tests on synthetic data (offline)."""

import random
import time
from datetime import datetime, timezone

import pytest

from matcher import EntityMatcher, MasterBusiness
from normalize import extract_city_or_pin, normalize_company_name, normalize_text
from schemas import RawRecord

NOW = datetime(2027, 1, 1, tzinfo=timezone.utc)


def record(rid, name, address=None):
    return RawRecord(record_id=rid, source="s", raw_text="", company_hint=name,
                     address=address, content_hash="h", fetched_at=NOW)


def test_normalize():
    assert normalize_text(None) == normalize_text("  ") == ""
    assert normalize_text("Café-Crème & Co.") == "cafe creme and co"
    assert normalize_text("தமிழ் நிறுவனம்") == "தமிழ் நிறுவனம்"
    assert normalize_company_name("M/s. A.B.C. Tech Soln Pvt. Ltd.") == "abc technologies solutions"
    assert normalize_company_name("Ravi & Co") == "ravi"
    assert extract_city_or_pin("12 Mount Rd, Chennai - 600 002") == "600002"


@pytest.mark.parametrize("name", [None, "", "  ", "!!!", "Zzyzx Qwv"])
def test_no_match(name):
    matcher = EntityMatcher([MasterBusiness("b1", "Lotus Mills")])
    result = matcher.match(record("r", name))
    assert (result.status, result.business_id, result.job) == ("auto_reject", None, None)


def test_bands_ties_and_pins():
    matcher = EntityMatcher([
        MasterBusiness("b1", "Lotus Mills Pvt Ltd"),
        MasterBusiness("b2", "Kumar Stores"),
        MasterBusiness("b3", "Kumar Stores"),
        MasterBusiness("b4", "Ocean Foods", "Madurai 625001"),
    ])
    assert matcher.match(record("1", "LOTUS MILLS LIMITED")).status == "auto_match"
    for rec in (record("2", "Kumar Stores"), record("3", "Ocean Foods", "Chennai 600002"),
                record("4", "Lotus Mill Works")):
        result = matcher.match(rec)
        assert result.status == "needs_tiebreak"
        assert 0.60 <= result.job.fuzzy_score <= 0.90
    batch = matcher.match_batch([record("5", "Lotus Mills"), record("6", None)])
    assert batch.counts == {"auto_match": 1, "needs_tiebreak": 0, "auto_reject": 1}


def synthetic():
    rng = random.Random(7)
    word = lambda: "".join(rng.choice("bcdfgklmnprstv") + rng.choice("aeiou")
                           for _ in range(rng.randint(2, 4)))
    surnames = [word() for _ in range(8000)]
    trades = ["traders", "textiles", "foods", "mills", "agencies", "motors",
              "solutions", "technologies", "constructions", "stores"]
    cities = ["Chennai", "Madurai", "Coimbatore", "Salem", "Erode"]
    master = [MasterBusiness(f"b{i}",
                             f"{rng.choice(surnames)} {rng.choice(surnames)} {rng.choice(trades)} Pvt Ltd",
                             f"{rng.randint(1, 300)} Main Rd, {rng.choice(cities)}")
              for i in range(50_000)]
    records, truth = [], []
    for n in range(10_000):
        business = rng.choice(master)
        name = business.business_name
        noise = n % 4
        if noise == 1:
            name = name.upper().replace("PVT LTD", "Private Limited")
        elif noise == 2:  # one typo
            at = rng.randrange(0, len(name) - 8)
            name = name[:at] + name[at + 1:]
        elif noise == 3:  # unrelated business
            name = f"{word()} {word()} {rng.choice(trades)}"
        records.append(record(f"r{n}", name, business.address))
        truth.append(None if noise == 3 else business.business_id)
    return master, records, truth


def test_speed_and_accuracy():
    master, records, truth = synthetic()
    start = time.perf_counter()
    matcher = EntityMatcher(master)
    built = time.perf_counter()
    batch = matcher.match_batch(records)
    done = time.perf_counter()

    real = [(r, t) for r, t in zip(batch.results, truth) if t]
    found = sum(r.business_id == t for r, t in real) / len(real)
    wrong = sum(r.status == "auto_match" and r.business_id != t
                for r, t in zip(batch.results, truth))
    print(f"\nbuild={built - start:.2f}s match={done - built:.2f}s "
          f"found={found:.3f} wrong_auto={wrong} {batch.counts}")
    assert done - built < 3.0
    assert found > 0.95

from datetime import datetime, timezone
from matcher import EntityMatcher, MasterBusiness
from schemas import RawRecord


def _make_record(record_id: str, company_hint: str | None, address: str | None) -> RawRecord:
    return RawRecord(
        record_id=record_id,
        source="public_permits",
        raw_text="sample",
        company_hint=company_hint,
        address=address,
        content_hash="a" * 64,
        fetched_at=datetime(2027, 1, 1, 10, 0, 0, tzinfo=timezone.utc),
    )


def test_null_company_hint_auto_rejects():
    matcher = EntityMatcher([MasterBusiness("BIZ-1", "Joe's Bakery Ltd.", "120 King St W")])
    res = matcher.match(_make_record("PRM-NULL", None, "120 King St W"))
    assert res.status == "auto_reject"
    assert res.business_id is None
    assert res.score == 0.0


def test_exact_fast_path_requires_place():
    masters = [MasterBusiness("BIZ-1", "Acme Tech Solutions", "42 Anna Salai, Chennai 600002")]
    rec = _make_record("PRM-NO-PIN", "Acme Tech Solutions", None)

    m_loose = EntityMatcher(masters, exact_fast_path_requires_place=False)
    m_strict = EntityMatcher(masters, exact_fast_path_requires_place=True)

    res_loose = m_loose.match(rec)
    res_strict = m_strict.match(rec)

    assert res_loose.status == "auto_match"
    assert res_strict.status != "auto_match" or res_strict.score < 1.0