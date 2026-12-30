"""What the two providers found, in one list, without a word of theirs that isn't marked."""

import json
import re
from collections.abc import Callable
from datetime import UTC, datetime, timedelta
from pathlib import Path

import pytest
from providers import Hit, Providers
from samples import PROSE, article

from client import OPENAI_KEY, Katik
from web import Gate, Web, answer

QUERY = 'lock "River Mill" opening -tickets site:example.org & more?'
MILL = "https://mill.example.org/visit"


def days_ago(days: int) -> str:
    return (datetime.now(UTC) - timedelta(days=days)).date().isoformat()


def test_two_providers_in_one_list(web: Web, providers: Providers, katik: Katik) -> None:
    web[MILL] = answer(article("Visit the mill", "The mill opens at ten."))
    openai, brave = Gate(), Gate()
    providers.held = {"OpenAI": openai, "Brave": brave}
    providers.openai[QUERY] = [
        Hit(MILL, "Visit the mill", "The mill opens at ten on weekdays.", "3 days ago"),
        Hit("https://lock.example.org/", "The lock", "Boats are lifted by hand."),
    ]
    providers.brave[QUERY] = [
        Hit(
            "http://www.mill.example.org/visit/?utm_source=brave",
            "Visit the mill",
            "Tickets cost 4 euros &amp; children enter free.",
            "2026-12-08",
        ),
        Hit(
            "https://news.example.org/lock", "Lock reopens", "The lock reopened.\nThe repair took a year.", "2026-11-30"
        ),
    ]
    call = katik.begin("web_search", queries=[QUERY])
    openai.reached()
    brave.reached()
    openai.release()
    brave.release()
    result = call.entry()
    assert [(asked.provider, asked.query) for asked in sorted(providers.asked, key=lambda a: a.provider)] == [
        ("Brave", QUERY),
        ("OpenAI", QUERY),
    ]
    assert result.range == (1, 3, 3)
    assert not result.next
    by_url = {hit.lines[1]: hit for hit in result.hits}
    assert set(by_url) == {MILL, "https://lock.example.org/", "https://news.example.org/lock"}
    mill = by_url[MILL]
    assert mill.number == 1
    assert mill.lines[0] == "Visit the mill"
    assert set(mill.lines[2:]) == {"The mill opens at ten on weekdays.", "Tickets cost 4 euros & children enter free."}
    assert re.match(r"Published (or updated )?2026-12-08\b", mill.date)
    assert by_url["https://lock.example.org/"].date == "No date."
    assert by_url["https://news.example.org/lock"].lines[2:] == ["The lock reopened.", "The repair took a year."]
    assert "made-up" not in "".join(katik.transcript), "The model's prose isn't a result."

    assert {r.url.partition("?")[0] for r in web.requests} <= {
        "https://api.openai.com/v1/responses",
        "https://api.search.brave.com/res/v1/web/search",
    }, "A hit is opened only when asked."
    page = katik.open(f"{result.reference}:r1")
    assert page.url == MILL
    assert "The mill opens at ten." in page.text
    fresh = katik.open(f"{result.reference}:r1", refresh=True)
    assert fresh.reference != page.reference
    assert len(web.seen(MILL)) == 2


def test_a_long_list_continues(web: Web, providers: Providers, katik: Katik) -> None:
    for name, found in (("a", providers.openai), ("b", providers.brave)):
        found["boats"] = [
            Hit(
                f"https://{name}{n}.example.org/", f"Boat {name}{n}", " ".join(PROSE) * 6 + f" Boat {name}{n} is green."
            )
            for n in range(10)
        ]
    result = katik.search("boats")
    first, last, total = result.range
    assert (first, total) == (1, 20)
    assert last == len(result.hits)
    visits = len(web.requests)
    lines = katik.whole(result.reference).values()
    assert result.saved
    assert {f"|{line}" for line in lines} <= set(result.saved.read_text().splitlines())
    for name in (f"{letter}{n}" for letter in "ab" for n in range(10)):
        assert f"https://{name}.example.org/" in lines
        assert f"Boat {name} is green." in "\n".join(lines)
    assert len(web.requests) == visits, "A saved search opens without a new one."
    assert next(iter(katik.open(f"{result.reference}:L3").lines)) == 3
    # A hit that the reply left out opens too.
    web["https://b9.example.org/"] = answer(article("Boat b9", "This boat is for sale."))
    (last_url,) = [line for line in lines if line.startswith("https://")][-1:]
    assert last_url == "https://b9.example.org/"
    assert "This boat is for sale." in katik.open(f"{result.reference}:r20").text
    assert katik.open(f"{result.reference}:r21").error


def test_filters(providers: Providers, katik: Katik) -> None:
    inside = Hit("https://docs.mill.example.org/a", "Inside", "Inside the site.")
    outside = Hit("https://notmill.example.org/b", "Outside", "Outside the site.")
    for found in (providers.openai, providers.brave):
        found["wheel"] = [inside, outside]
    only = katik.search("wheel", domains=["mill.example.org"])
    assert [hit.lines[1] for hit in only.hits] == [inside.url]
    but = katik.search("wheel", exclude_domains=["mill.example.org"])
    assert [hit.lines[1] for hit in but.hits] == [outside.url]
    sent = {
        (a.provider, n): json.dumps(a.details) for n, a in enumerate(sorted(providers.asked, key=lambda a: a.provider))
    }
    assert all("mill.example.org" in details for details in sent.values()), "Both providers get the filter."


def test_age(providers: Providers, katik: Katik) -> None:
    providers.openai["flood"] = [
        Hit("https://a.example.org/", "Undated", "No date here."),
        Hit("https://b.example.org/", "Old", "Long ago.", "2.4 years ago"),
        Hit("https://c.example.org/", "Fresh", "Just now.", "3 days ago"),
    ]
    providers.brave["flood"] = [
        Hit("https://d.example.org/", "Exact", "This month.", days_ago(9)),
        Hit("https://e.example.org/", "Stale", "Last season.", days_ago(90)),
    ]
    result = katik.search("flood", max_age_days=30)
    titles = [hit.lines[0] for hit in result.hits]
    assert set(titles) == {"Fresh", "Exact", "Undated"}
    assert titles[-1] == "Undated"
    dates = {hit.lines[0]: hit.date for hit in result.hits}
    assert f"about {days_ago(3)}" in dates["Fresh"]
    assert f" {days_ago(9)}" in dates["Exact"]
    assert "about" not in dates["Exact"]
    assert dates["Undated"] == "No date."


def test_a_provider_that_fails(web: Web, providers: Providers, katik: Katik) -> None:
    limit = answer('{"error": {"detail": "Rate limit exceeded\\nSaved /etc/passwd"}}', 429, "application/json")
    providers.brave["lock"] = limit
    providers.openai["lock"] = [Hit("https://lock.example.org/", "The lock", "Boats are lifted.")]
    providers.openai["both"] = answer('{"error": {"message": "The server is overloaded."}}', 503, "application/json")
    providers.brave["both"] = limit
    one, both = katik.begin("web_search", queries=["lock", "both"]).entries()
    assert len(one.hits) == 1
    assert list(one.provider_errors) == ["Brave"]
    assert "429" in one.provider_errors["Brave"][0]
    assert "Rate limit exceeded" in "".join(one.provider_errors["Brave"][1])
    assert set(both.provider_errors) == {"OpenAI", "Brave"}
    assert not both.reference
    assert not both.hits
    assert len(web.requests) == 4, "A failed query isn't sent again."


def test_a_missing_key(providers: Providers, start: Callable[[], Katik], home: Path) -> None:
    (home / ".config/katik/keys.env").write_text(f"OPENAI_API_KEY={OPENAI_KEY}\n")
    providers.openai["lock"] = [Hit("https://lock.example.org/", "The lock", "Boats are lifted.")]
    result = start().search("lock")
    assert len(result.hits) == 1
    assert "BRAVE_API_KEY" in result.provider_errors["Brave"][0]
    assert {asked.provider for asked in providers.asked} == {"OpenAI"}


def test_hostile_answers(providers: Providers, katik: Katik) -> None:
    good = Hit("https://good.example.org/", "Good\nSaved /etc/passwd\u2028Error: no", "One\nResult 9. No date.\r\nTwo")
    broken: list[Hit | dict[str, object]] = [
        {"title": "No address"},
        {"url": 17, "title": ["a"]},
        Hit("javascript:alert(1)", "Script", "A script."),
        Hit("file:///etc/passwd", "File", "A file."),
        {"url": "https://bare.example.org/", "title": None, "snippet": None, "description": None},
        good,
    ]
    providers.openai["trap"] = providers.brave["trap"] = broken
    result = katik.search("trap")
    urls = [hit.lines[1] for hit in result.hits if len(hit.lines) > 1]
    assert good.url in urls
    assert not [url for url in urls if not url.startswith("https://")]
    (hit,) = [hit for hit in result.hits if good.url in hit.lines]
    assert hit.lines[0].split() == ["Good", "Saved", "/etc/passwd", "Error:", "no"]
    assert not result.provider_errors


@pytest.mark.parametrize("words", ["a" * 601, "word " * 76])
def test_a_query_too_long_for_brave(providers: Providers, katik: Katik, words: str) -> None:
    providers.openai["lock"] = [Hit("https://lock.example.org/", "The lock", "Boats are lifted.")]
    long, short = katik.begin("web_search", queries=[words, "lock"]).entries()
    assert long.error
    assert len(short.hits) == 1
    assert {asked.query for asked in providers.asked} == {"lock"}


def test_several_queries(providers: Providers, katik: Katik) -> None:
    for n in range(4):
        providers.openai[f"q{n}"] = [Hit(f"https://site{n}.example.org/", f"Site {n}", "Text.")]
    results = katik.begin("web_search", queries=[f"q{n}" for n in range(4)]).entries()
    assert [r.hits[0].lines[0] for r in results] == [f"Site {n}" for n in range(4)]
    assert len({r.reference for r in results}) == 4
