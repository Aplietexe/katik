"""Several callers, cancelled calls, deadlines and sessions that end badly."""

from collections.abc import Callable
from itertools import count
from stat import S_IMODE

import pytest

from client import Katik, ended
from providers import Hit, Providers
from samples import PROSE, article
from test_visits import SHELL, learns
from web import Gate, Inconclusive, Web, answer

GAUGE = "https://river.example.org/gauge"


def test_a_cancelled_caller_beside_a_live_one(web: Web, katik: Katik) -> None:
    gate, numbers = Gate(), count(1)
    web[GAUGE] = lambda _: answer(article("Gauge", f"Reading number {next(numbers)}."), before=gate)
    first = katik.begin("web_open", sources=[GAUGE])
    gate.reached()
    second = katik.begin("web_find", sources=[GAUGE], patterns=["reading number"])
    assert katik.open("p99-none").error, "By now the program has read the second call."
    katik.cancel(first)
    left = gate.abandoned(1)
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
        web["https://river.example.org/api"] = answer("{}", kind="application/json", before=gate)
    else:
        web[GAUGE] = answer(article("Gauge", "Reading number 1."), before=gate)
    call = katik.begin("web_open", sources=[GAUGE])
    gate.reached()
    katik.cancel(call)
    assert gate.abandoned(5), "The visit goes on although nobody waits for it."
    web[GAUGE] = answer(article("Gauge", "Reading number 2."))
    assert "Reading number 2." in katik.open(GAUGE).text


def test_a_late_result_changes_nothing(web: Web, katik: Katik) -> None:
    gate = Gate()
    web[GAUGE] = answer(article("Gauge", "Reading number 1."), before=gate)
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
        web[url] = answer(article("Town", "Four towns."), before=gate)
    call = katik.begin("web_open", sources=list(elsewhere))
    for gate in elsewhere.values():
        gate.reached()
    for gate in elsewhere.values():
        gate.release()
    assert all("Four towns." in page.text for page in call.entries())

    pages = {f"https://river.example.org/{n}": Gate() for n in range(6)}
    for url, gate in pages.items():
        web[url] = answer(article("River", f"This is {url}."), before=gate)
    urls = list(pages)
    calls = [katik.begin("web_open", sources=urls[:4]), katik.begin("web_open", sources=urls[4:])]
    done: set[str] = set()
    while len(done) < len(pages):
        web.wait_until(lambda: len({r.url for r in web.requests} & pages.keys()) > len(done), "the next visit")
        calls[-1].waits(0.3)
        waiting = {r.url for r in web.requests} & pages.keys() - done
        assert len(waiting) <= 2, "One host gets at most two visits at once."
        url = waiting.pop()
        pages[url].release()
        done.add(url)
    assert all("This is https://river" in page.text for call in calls for page in call.entries())


def halves(page: str, gate: Gate) -> list[bytes | Gate]:
    """The site sends all but the last bytes and then hangs."""
    return [page[:-20].encode(), gate, page[-20:].encode()]


def test_deadlines(web: Web, providers: Providers, katik: Katik) -> None:
    held = [Gate() for _ in range(4)]
    web["https://slow.example.org/"] = answer(article("Slow", "Too late."), before=held[0])
    web["https://half.example.org/"] = answer([*halves(article("Half", *PROSE), held[1])])
    web["https://fast.example.org/"] = answer(article("Fast", "The ferry leaves at nine."))
    providers.openai["ferry"] = [Hit("https://ferry.example.org/", "The ferry", "It leaves at nine.")]
    providers.brave["ferry"] = answer("{}", before=held[2])
    providers.model = answer("{}", before=held[3])
    opened = katik.begin(
        "web_open", sources=["https://slow.example.org/", "https://half.example.org/", "https://fast.example.org/"]
    )
    searched = katik.begin("web_search", queries=["ferry"])
    asked = katik.begin("web_find", sources=["https://fast.example.org/"], question="When does the ferry leave?")
    for gate in held:
        gate.reached()

    result = searched.entry()
    assert searched.seconds <= 15
    assert result.hits
    assert "Brave" in result.provider_errors
    slow, half, fast = opened.entries()
    assert opened.seconds <= 25
    assert slow.failure["reason"] == "timeout"
    assert half.incomplete
    assert PROSE[-1] in half.text
    assert "The ferry leaves at nine." in fast.text
    answered = asked.entry()
    assert asked.seconds <= 50
    assert answered.model_error
    assert answered.reference == fast.reference
    assert answered.saved


def test_a_killed_session(web: Web, start: Callable[[], Katik]) -> None:
    held = Gate()
    web[GAUGE] = answer(article("Gauge", "Reading number 1."))
    web["https://spa.example.org/"] = answer(SHELL)
    web["https://spa.example.org/app.js"] = answer("fetch('/api')", kind="text/javascript")
    web["https://spa.example.org/api"] = answer("{}", kind="application/json", before=held)
    victim, survivor = start(), start()
    lost, kept = victim.open(GAUGE), survivor.open(GAUGE)
    victim.begin("web_open", sources=["https://spa.example.org/"])
    held.reached()
    browser = victim.children()
    victim.kill()
    assert held.abandoned(5)
    assert victim.directory.exists()

    newcomer = start()
    assert ended(browser, 5), "The browser of a killed session is still running."
    assert not victim.directory.exists()
    assert newcomer.open(lost.reference).error
    assert kept.saved
    assert kept.saved.exists()
    assert "Reading number 1." in survivor.open(kept.reference).text
    assert "Reading number 1." in newcomer.open(GAUGE).text


def test_a_client_that_leaves(web: Web, katik: Katik) -> None:
    page, data = Gate(), Gate()
    web[GAUGE] = answer(article("Gauge", "Reading number 1."), before=page)
    web["https://spa.example.org/"] = answer(SHELL)
    web["https://spa.example.org/app.js"] = answer("fetch('/api')", kind="text/javascript")
    web["https://spa.example.org/api"] = answer("{}", kind="application/json", before=data)
    katik.begin("web_open", sources=[GAUGE, "https://spa.example.org/"])
    page.reached()
    data.reached()
    browser = katik.children()
    assert katik.leave() < 2
    assert page.abandoned(2)
    assert data.abandoned(2)
    assert ended(browser, 2), "The browser outlives its session."


def test_files_are_private(web: Web, katik: Katik) -> None:
    web[GAUGE] = answer(article("Gauge", "Reading number 1."))
    katik.open(GAUGE)
    assert S_IMODE(katik.directory.parent.stat().st_mode) == 0o700
    assert S_IMODE(katik.directory.stat().st_mode) == 0o700


def test_no_browsing_history(web: Web, providers: Providers, start: Callable[[], Katik]) -> None:
    web[GAUGE] = answer(article("Gauge", "Reading number 1."))
    web["https://river.example.org/closed"] = answer("<title>Access denied</title><h1>Access denied</h1>", 403)
    web["https://river.example.org/login"] = answer("Log in")
    katik = start()
    katik.open_all(GAUGE, "https://river.example.org/closed")
    katik.search("lock keeper")
    assert providers.asked
    assert learns(web, katik, "https://shop.example.org", "Katik"), "Without this, there's nothing to remember."
    katik.leave()
    for file in katik.home.rglob("*"):
        if file.is_file() and not file.is_symlink():
            for private in (b"river.example", b"example.org", b"lock keeper", b"Reading number"):
                assert private not in file.read_bytes(), f"{file} remembers {private.decode()}."
