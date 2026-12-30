import os
import time
from collections.abc import Callable
from itertools import count
from pathlib import Path

import pytest
from providers import Hit, Providers
from samples import PROSE, article, red_left_blue_right
from test_copies import Clock
from test_visits import APP, SHELL

from client import Call, Katik, all_end_within
from reply import Entry
from web import Gate, Inconclusive, Web, answer

GAUGE = "https://river.example.org/gauge"


def test_a_cancelled_caller_beside_a_live_one(web: Web, katik: Katik) -> None:
    gate, numbers = Gate(), count(1)
    web[GAUGE] = lambda _: answer(article("Gauge", f"Reading number {next(numbers)}."), before_status=gate)
    first = katik.begin("web_open", sources=[GAUGE])
    gate.reached()
    second = katik.begin("web_find", sources=[GAUGE], patterns=["reading number"])
    assert katik.open("p99-none").error, "By now the program has read the second call."
    katik.cancel(first)
    left = gate.abandoned_within(1)
    gate.release()
    found = second.entry()
    assert found.counts == {1: 1}
    if left or len(web.seen(GAUGE)) > 1:
        msg = "The first caller left before the second one joined its download."
        raise Inconclusive(msg)
    assert "Reading number 1." in found.quoted.values()


@pytest.mark.parametrize("scripts", [False, True])
def test_the_last_caller_leaves(web: Web, katik: Katik, *, scripts: bool) -> None:
    gate = Gate()
    if scripts:
        web[GAUGE] = answer(SHELL)
        web["https://river.example.org/app.js"] = answer("fetch('/api')", kind="text/javascript")
        web["https://river.example.org/api"] = answer("{}", kind="application/json", before_status=gate)
    else:
        web[GAUGE] = answer(article("Gauge", "Reading number 1."), before_status=gate)
    call = katik.begin("web_open", sources=[GAUGE])
    gate.reached()
    katik.cancel(call)
    assert gate.abandoned_within(5), "The visit goes on although nobody waits for it."
    web[GAUGE] = answer(article("Gauge", "Reading number 2."))
    assert "Reading number 2." in katik.open(GAUGE).text


def test_a_late_result_changes_nothing(web: Web, katik: Katik) -> None:
    gate = Gate()
    web[GAUGE] = answer(article("Gauge", "Reading number 1."), before_status=gate)
    slow = katik.begin("web_open", sources=[GAUGE])
    gate.reached()
    web[GAUGE] = answer(article("Gauge", "Reading number 2."))
    fresh = katik.begin("web_open", sources=[GAUGE], refresh=True)
    web.wait_for(GAUGE, 2)
    newer = fresh.entry()
    assert "Reading number 2." in newer.text
    gate.release()
    older = slow.entry()
    assert "Reading number 1." in older.text
    assert older.reference != newer.reference
    assert katik.open(GAUGE).reference == newer.reference
    assert "Reading number 1." in katik.open(older.reference).text


def test_visits_at_once(web: Web, katik: Katik) -> None:
    elsewhere = {f"https://town{n}.example.org/": Gate() for n in range(4)}
    for url, gate in elsewhere.items():
        web[url] = answer(article("Town", "Four towns."), before_status=gate)
    call = katik.begin("web_open", sources=list(elsewhere))
    for gate in elsewhere.values():
        gate.reached()
    for gate in elsewhere.values():
        gate.release()
    assert all("Four towns." in page.text for page in call.entries())

    pages = {f"https://river.example.org/{n}": Gate() for n in range(6)}
    for url, gate in pages.items():
        web[url] = answer(article("River", f"This is {url}."), before_status=gate)
    urls = list(pages)
    calls = [katik.begin("web_open", sources=urls[:4]), katik.begin("web_open", sources=urls[4:])]
    done: set[str] = set()
    while len(done) < len(pages):
        web.wait_until(lambda: len({r.url for r in web.requests} & pages.keys()) > len(done), "the next visit")
        calls[-1].still_waits_after(0.3)
        waiting = {r.url for r in web.requests} & pages.keys() - done
        assert len(waiting) <= 2, "One host gets at most two visits at once."
        url = waiting.pop()
        pages[url].release()
        done.add(url)
    assert all("This is https://river" in page.text for call in calls for page in call.entries())


def stopped_before_the_end(page: str, gate: Gate) -> list[bytes | Gate]:
    return [page[:-20].encode(), gate, page[-20:].encode()]


def test_deadlines(web: Web, providers: Providers, start: Callable[..., Katik], tmp_path: Path) -> None:
    clock = Clock(tmp_path)
    katik = start(**clock.environment)
    held = [Gate() for _ in range(5)]
    web["https://slow.example.org/"] = answer(article("Slow", "Too late."), before_status=held[0])
    web["https://half.example.org/"] = answer([*stopped_before_the_end(article("Half", *PROSE), held[1])])
    web["https://fast.example.org/"] = answer(article("Fast", "The ferry leaves at nine."))
    web["https://stalled.example.org/"] = answer(SHELL)
    web["https://stalled.example.org/app.js"] = answer(APP, kind="text/javascript")
    web["https://stalled.example.org/api/level"] = answer("{}", kind="application/json", before_status=held[4])
    web["https://tick.example.org/"] = answer("tick", kind="text/plain")
    providers.openai["ferry"] = [Hit("https://ferry.example.org/", "The ferry", "It leaves at nine.")]
    providers.brave["ferry"] = answer("{}", before_status=held[2])
    providers.selected_lines = answer("{}", before_status=held[3])
    opened = katik.begin(
        "web_open", sources=[f"https://{name}.example.org/" for name in ("slow", "half", "fast", "stalled")]
    )
    searched = katik.begin("web_search", queries=["ferry"])
    asked = katik.begin("web_find", sources=["https://fast.example.org/"], question="When does the ferry leave?")
    for gate in held:
        gate.reached()

    def wake_timers() -> None:
        katik.open("https://tick.example.org/", refresh=True)

    def entries_within(limit: int, call: Call) -> list[Entry]:
        start_of_real_time = limit - 2
        while call.still_waits_after(0.02) and clock.seconds + time.monotonic() - call.started < start_of_real_time:
            clock.pass_seconds(1)
            wake_timers()
        replied = call.entries()
        assert call.seconds + clock.seconds <= limit
        return replied

    (result,) = entries_within(15, searched)
    assert result.hits
    assert "Brave" in result.provider_errors
    slow, half, fast, stalled = entries_within(25, opened)
    assert slow.failure["reason"] == "timeout"
    assert stalled.failure["reason"] == "timeout", "The page was still waiting for its data."
    assert half.incomplete
    assert PROSE[-1] in half.text
    assert "The ferry leaves at nine." in fast.text
    (answered,) = entries_within(50, asked)
    assert answered.model_error
    assert answered.reference == fast.reference
    assert answered.saved


def test_a_page_that_gets_no_turn_in_the_browser(web: Web, start: Callable[..., Katik], tmp_path: Path) -> None:
    clock = Clock(tmp_path)
    katik = start(**clock.environment)
    document, data = Gate(), {f"https://busy{n}.example.org": Gate() for n in range(4)}
    web["https://late.example.org/"] = answer(SHELL, before_status=document)
    web["https://tick.example.org/"] = answer("tick", kind="text/plain")
    for site, gate in data.items():
        web[f"{site}/"] = answer(SHELL)
        web[f"{site}/app.js"] = answer("fetch('/api')", kind="text/javascript")
        web[f"{site}/api"] = answer("{}", kind="application/json", before_status=gate)
    late = katik.begin("web_open", sources=["https://late.example.org/"])
    document.reached()
    clock.pass_seconds(5)
    katik.begin("web_open", sources=[f"{site}/" for site in data])
    for gate in data.values():
        gate.reached()
    document.release()
    while late.still_waits_after(0.1) and clock.seconds < 25:
        clock.pass_seconds(1)
        katik.open("https://tick.example.org/", refresh=True)
    page = late.entry()
    assert page.failure["reason"] == "timeout"
    assert "browser" in page.failure["evidence"]
    assert page.failure["tier"] == "2"
    raw = katik.open(page.reference, format="raw")
    assert raw.text == SHELL
    assert not raw.notes, "No script has changed this page."
    web["https://late.example.org/"] = answer(article("Late", "The browser has time again."))
    assert "The browser has time again." in katik.open("https://late.example.org/").text


def test_work_that_outlasts_the_call(web: Web, start: Callable[..., Katik], tmp_path: Path) -> None:
    clock = Clock(tmp_path)
    katik = start(**clock.environment)
    image = red_left_blue_right("png", 60, 40)
    map_url, log_url = "https://large.example.org/map.png", "https://large.example.org/log.txt"
    web[map_url] = answer(image, kind="image/png")
    web[log_url] = answer("a\n" * 8_000_000, kind="text/plain")
    web["https://fast.example.org/"] = answer(article("Fast", "A ferry leaves at nine."))
    web["https://tick.example.org/"] = answer("tick", kind="text/plain")
    picture, log = katik.open(map_url), katik.open(log_url, max_lines=1)
    fast = katik.open("https://fast.example.org/")
    assert picture.saved
    picture.saved.unlink()
    os.mkfifo(picture.saved)

    def replies_at_the_deadline(tool: str, *sources: Entry, **options: object) -> list[Entry]:
        call = katik.begin(tool, sources=[source.reference for source in sources], **options)
        assert call.still_waits_after(0.2), "By then, only the large source is left."
        clock.pass_seconds(25)
        katik.open("https://tick.example.org/", refresh=True)
        return call.entries()

    opened = replies_at_the_deadline("web_open", picture, fast)
    found = replies_at_the_deadline("web_find", log, fast, patterns=["a"] * 8)
    assert "A ferry" in opened[1].text
    assert "A ferry" in "\n".join(found[1].quoted.values())
    for late, source in ((opened[0], picture), (found[0], log)):
        assert (late.reference, late.saved) == (source.reference, source.saved)
        assert any(note.startswith("Time ran out") and source.reference in note for note in late.notes), late.notes
    picture.saved.write_bytes(image)
    picture.saved.unlink()
    picture.saved.write_bytes(image)
    assert katik.open(picture.reference).images
    assert len(web.seen(map_url)) == 1


def test_a_killed_session(web: Web, start: Callable[[], Katik]) -> None:
    held = Gate()
    web[GAUGE] = answer(article("Gauge", "Reading number 1."))
    web["https://spa.example.org/"] = answer(SHELL)
    web["https://spa.example.org/app.js"] = answer("fetch('/api')", kind="text/javascript")
    web["https://spa.example.org/api"] = answer("{}", kind="application/json", before_status=held)
    victim, survivor = start(), start()
    lost, kept = victim.open(GAUGE), survivor.open(GAUGE)
    victim.begin("web_open", sources=["https://spa.example.org/"])
    held.reached()
    browser = victim.child_pidfds()
    victim.kill()
    assert held.abandoned_within(5)
    assert victim.directory.exists()

    newcomer = start()
    assert all_end_within(browser, 5), "The browser of a killed session is still running."
    assert not victim.directory.exists()
    assert newcomer.open(lost.reference).error
    assert kept.saved
    assert kept.saved.exists()
    assert "Reading number 1." in survivor.open(kept.reference).text
    assert "Reading number 1." in newcomer.open(GAUGE).text


def test_a_client_that_leaves(web: Web, katik: Katik) -> None:
    page, data = Gate(), Gate()
    web[GAUGE] = answer(article("Gauge", "Reading number 1."), before_status=page)
    web["https://spa.example.org/"] = answer(SHELL)
    web["https://spa.example.org/app.js"] = answer("fetch('/api')", kind="text/javascript")
    web["https://spa.example.org/api"] = answer("{}", kind="application/json", before_status=data)
    katik.begin("web_open", sources=[GAUGE, "https://spa.example.org/"])
    page.reached()
    data.reached()
    browser = katik.child_pidfds()
    assert katik.seconds_to_leave() < 2
    assert page.abandoned_within(2)
    assert data.abandoned_within(2)
    assert all_end_within(browser, 2), "The browser outlives its session."
