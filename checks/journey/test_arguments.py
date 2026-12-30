import pytest
from providers import Providers
from samples import article

from client import Katik, Rejected
from web import Web, answer

URL = "https://river.example.org/"
WRONG = {
    "no sources": ("web_open", {"sources": []}),
    "five sources": ("web_open", {"sources": [URL] * 5}),
    "sources missing": ("web_open", {}),
    "source as text": ("web_open", {"sources": URL}),
    "zero lines": ("web_open", {"sources": [URL], "max_lines": 0}),
    "negative lines": ("web_open", {"sources": [URL], "max_lines": -5}),
    "unknown format": ("web_open", {"sources": [URL], "format": "pdf"}),
    "refresh as text": ("web_open", {"sources": [URL], "refresh": "yes"}),
    "no queries": ("web_search", {"queries": []}),
    "five queries": ("web_search", {"queries": ["a", "b", "c", "d", "e"]}),
    "both kinds of domains": ("web_search", {"queries": ["a"], "domains": ["a.org"], "exclude_domains": ["b.org"]}),
    **{
        f"{domain!r} as domain": ("web_search", {"queries": ["a"], "domains": [domain]})
        for domain in (
            *("https://a.org/path", "a.org/path", "a.org:8080", "a.org?b=c", "a.org#b", "user@a.org", ":secret@a.org"),
            *("10.0.0.1", ""),
        )
    },
    "zero days": ("web_search", {"queries": ["a"], "max_age_days": 0}),
    "neither patterns nor question": ("web_find", {"sources": [URL]}),
    "patterns and question": ("web_find", {"sources": [URL], "patterns": ["a"], "question": "b"}),
    "nine patterns": ("web_find", {"sources": [URL], "patterns": list("abcdefghi")}),
    "no patterns": ("web_find", {"sources": [URL], "patterns": []}),
    "a blank pattern": ("web_find", {"sources": [URL], "patterns": ["a", " "]}),
    "a number as pattern": ("web_find", {"sources": [URL], "patterns": [41, "metres"]}),
    "an empty question": ("web_find", {"sources": [URL], "question": "  "}),
}


def test_wrong_arguments(web: Web, providers: Providers, katik: Katik) -> None:
    web[URL] = answer(article("River", "The gauge read 41 metres."))
    calls = {name: katik.begin(tool, **arguments) for name, (tool, arguments) in WRONG.items()}
    for name, call in calls.items():
        with pytest.raises(Rejected) as refusal:
            pytest.fail(f"{name} was accepted: {call.entries()}")
        assert len(str(refusal.value)) > 10
    assert web.requests == []
    assert providers.asked == []


def test_nonsense(web: Web, katik: Katik) -> None:
    web[URL] = answer(article("River", "The gauge read 41 metres."))
    assert katik.process.stdin
    katik.process.stdin.write("this is not JSON\n{}\n[1, 2]\n")
    for wrong in (
        katik.request("tools/call", name="web_guess", arguments={}),
        katik.request("web_open", sources=[URL]),
    ):
        with pytest.raises(Rejected):
            wrong.entries()
    assert "The gauge read 41 metres." in katik.open(URL).text, "The session goes on."


BAD = [
    *("ftp://river.example.org/", "file:///etc/passwd", "river", "", "https://", "http://[::1"),
    *("https://user@river.example.org/", "https://user:pass@river.example.org/"),
]


def test_one_bad_source(web: Web, providers: Providers, katik: Katik) -> None:
    web[URL] = answer(article("River", "The gauge read 41 metres."))
    for bad in (*BAD, 42, None, {"url": URL}):
        wrong, good = katik.begin("web_open", sources=[bad, URL]).entries()
        assert wrong.error, bad
        assert "The gauge read 41 metres." in good.text
    empty, number, river = katik.begin("web_search", queries=["", 41, "river"]).entries()
    assert empty.error
    assert number.error
    assert not river.error
    assert {asked.query for asked in providers.asked} == {"river"}


def test_a_format_that_does_not_fit(web: Web, providers: Providers, katik: Katik) -> None:
    web[URL] = answer(article("River", "The gauge read 41 metres."))
    assert providers
    page, search = katik.open(URL), katik.search("river")
    assert katik.open(page.reference, format="image").error
    assert katik.open(search.reference, format="raw").error
    assert katik.open(search.reference, format="image").error
    assert katik.open(page.reference, refresh=True).error
    assert katik.open(search.reference, refresh=True).error


def test_what_the_client_sees_first(katik: Katik) -> None:
    listed = {tool["name"]: tool for tool in katik.tools}
    inputs = {name: set(tool["inputSchema"]["properties"]) for name, tool in listed.items()}
    assert inputs == {
        "web_search": {"queries", "domains", "exclude_domains", "max_age_days"},
        "web_open": {"sources", "max_lines", "format", "refresh"},
        "web_find": {"sources", "patterns", "question"},
    }
    required = {name: tool["inputSchema"]["required"] for name, tool in listed.items()}
    assert required == {"web_search": ["queries"], "web_open": ["sources"], "web_find": ["sources"]}
    for tool in listed.values():
        assert len(tool["description"]) > 100
        assert all(field["description"] for field in tool["inputSchema"]["properties"].values())
