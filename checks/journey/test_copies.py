import os
import subprocess
from collections.abc import Callable
from itertools import count
from pathlib import Path

from samples import PROSE, article
from test_visits import agents, eventually_starts_with, only_for

from client import Katik
from web import CUT, Answer, Web, answer

GAUGE = "https://river.example.org/gauge"


def reading(number: int) -> str:
    return article("Gauge", f"Reading number {number} of the gauge.")


def refusal() -> Answer:
    return answer("<!doctype html><title>Access denied</title><h1>Access denied</h1>", 403)


def test_every_version_keeps_its_reference(web: Web, katik: Katik) -> None:
    numbers = count(1)
    web[GAUGE] = lambda _: answer(reading(next(numbers)))
    first = katik.open(GAUGE)
    assert first.age == ""
    again = katik.open(GAUGE)
    assert (again.reference, again.text) == (first.reference, first.text)
    assert again.age
    (place,) = katik.find(first.reference, "reading number 1").passages
    second = katik.open(GAUGE, refresh=True)
    assert "Reading number 2" in second.text
    assert second.age == ""
    assert len(web.seen(GAUGE)) == 2

    web[GAUGE] = answer([reading(3).partition(PROSE[3])[0].encode(), CUT])
    third = katik.open(GAUGE, refresh=True)
    assert third.incomplete
    assert "Reading number 3" in third.text
    part = katik.open(third.reference, format="raw")
    assert "The download didn't finish, so the text stops there." in part.notes
    assert reading(3).startswith(part.text)
    web[GAUGE] = CUT
    assert katik.open(GAUGE, refresh=True).failure["reason"] == "cut"
    web[GAUGE] = refusal()
    refused = katik.open(GAUGE, refresh=True)
    assert refused.failure["reason"] == "refused"

    visits = len(web.requests)
    assert katik.open(GAUGE).reference == second.reference
    assert len({first.reference, second.reference, third.reference, refused.reference}) == 4
    for page, number in ((first, 1), (second, 2), (third, 3)):
        assert f"Reading number {number} of" in katik.open(page.reference).text
        assert page.saved
        assert f"Reading number {number} of" in page.saved.read_text()
    assert "Reading number 1 of" in katik.open(place.location).text
    assert katik.open(third.reference).incomplete
    assert katik.open(refused.reference).failure == refused.failure
    assert len(web.requests) == visits, "References and reused copies need no visit."


def test_failed_and_cut_visits_by_url(web: Web, katik: Katik) -> None:
    web[GAUGE] = refusal()
    refused = katik.open(GAUGE)
    visits = len(web.requests)
    again = katik.open(GAUGE)
    assert again.reference == refused.reference
    assert again.failure == refused.failure
    assert len(web.requests) == visits
    newer = katik.open(GAUGE, refresh=True)
    assert newer.reference != refused.reference
    assert katik.open(GAUGE).reference == newer.reference

    # HTTP/1.1 and HTTP/2 tell the end of a transfer in different ways.
    for url in ("http://river.example.org/cut", "https://river.example.org/cut"):
        web[url] = answer([reading(1).partition(PROSE[3])[0].encode(), CUT])
        assert katik.open(url).incomplete
        web[url] = answer(reading(2))
        whole = katik.open(url)
        assert not whole.incomplete
        assert "Reading number 2" in whole.text


def test_references_that_open_nothing(web: Web, start: Callable[[], Katik]) -> None:
    web[GAUGE] = answer(reading(1))
    mine, other = start(), start()
    page = mine.open(GAUGE)
    suffix = page.reference.partition("-")[2]
    entries = other.open_all(page.reference, f"s9-{suffix}", "p4", GAUGE)
    assert all(entry.error for entry in entries[:3])
    assert "Reading number 1" in entries[3].text
    assert mine.open(f"p99-{suffix}").error


class Clock:
    def __init__(self, folder: Path) -> None:
        library = folder / "clock.so"
        source = Path(__file__).with_name("clock.c")
        subprocess.run(["gcc", "-shared", "-fPIC", "-o", library, source], check=True)
        self.seconds = 0
        self.file = os.open(folder / "ahead", os.O_RDWR | os.O_CREAT)
        os.pwrite(self.file, bytes(8), 0)
        self.environment = {"LD_PRELOAD": str(library), "CLOCK_AHEAD": str(folder / "ahead")}

    def pass_minutes(self, minutes: int) -> None:
        self.pass_seconds(minutes * 60)

    def pass_seconds(self, seconds: int) -> None:
        self.seconds += seconds
        os.pwrite(self.file, self.seconds.to_bytes(8, "little"), 0)


def test_time_passes(web: Web, start: Callable[..., Katik], tmp_path: Path) -> None:
    clock = Clock(tmp_path)
    katik = start(**clock.environment)
    numbers = count(1)
    web[GAUGE] = lambda _: answer(reading(next(numbers)))
    first = katik.open(GAUGE)
    clock.pass_minutes(10)
    assert "10 minutes" in katik.open(GAUGE).age
    clock.pass_minutes(14)
    assert "24 minutes" in katik.open(GAUGE).age, "Every open by URL starts the 15 minutes again."
    clock.pass_minutes(8)
    assert "Reading number 1" in katik.open(first.reference).text
    web[GAUGE] = refusal()
    assert katik.open(GAUGE, refresh=True).failure
    clock.pass_minutes(8)
    assert katik.open(GAUGE).reference != first.reference
    web[GAUGE] = answer(reading(2))
    clock.pass_minutes(16)
    assert "Reading number 2" in katik.open(GAUGE).text
    assert "Reading number 1" in katik.open(first.reference).text


def test_a_preference_lasts_30_days(web: Web, start: Callable[..., Katik], tmp_path: Path) -> None:
    clock = Clock(tmp_path)
    katik = start(**clock.environment)
    shop = "https://shop.example.org"
    assert eventually_starts_with(web, katik, shop, "Katik")
    katik.leave()
    clock.pass_minutes(31 * 24 * 60)
    web[f"{shop}/1"] = only_for("Katik")
    start(**clock.environment).open(f"{shop}/1")
    assert agents(web, f"{shop}/1") == ["Chrome", "Katik"]


def test_the_oldest_copies_make_room(web: Web, katik: Katik) -> None:
    urls = [f"http://files.example.org/{number}.bin" for number in range(4)]
    for number, url in enumerate(urls):
        web[url] = answer(bytes([number, 0xFF]) * (35 << 20), kind="application/octet-stream")
    pages = katik.open_all(*urls)
    assert all(page.saved and page.saved.exists() for page in pages), "A call gets every file it asks for."
    for number in (2, 3, 0):
        assert not katik.open(pages[number].reference).error
    web[GAUGE] = answer(reading(1))
    new, oldest = katik.open_all(GAUGE, pages[1].reference)
    assert "Reading number 1" in new.text
    assert not oldest.error, "A call gets the copies that it names."
    assert sum(file.stat().st_size for file in katik.files()) <= 256 << 20
    for number, page in enumerate(pages):
        assert page.saved
        kept = number != 2
        assert page.saved.exists() == kept, "The least recently used of the other copies goes, with its file."
        assert bool(katik.open(page.reference).error) != kept
        if kept:
            assert page.saved.read_bytes()[:2] == bytes([number, 0xFF])
