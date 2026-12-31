import json
import zlib
from dataclasses import dataclass, field

import pytest
from samples import PROSE, article

from client import Katik
from web import CUT, Answer, Request, Responder, Web, answer, redirect

URL = "https://site.example.org/story/17"


@dataclass(frozen=True)
class Case:
    responder: Responder
    reason: str
    fields: dict[str, str] = field(default_factory=dict)
    quote: str = ""


def short(title: str, text: str) -> str:
    return f"<!doctype html><title>{title}</title><h1>{title}</h1><p>{text}</p>"


SIGN_IN = short("Sign in", "") + '<form action="/login"><input name="email"><input type="password"></form>'
CASES = {
    "check": Case(
        answer(short("Just a moment...", "Checking your browser."), 403, cf_mitigated="challenge", server="cloudflare"),
        "blocked",
        {"by": "Cloudflare", "tier": "1", "status": "403", "stage": "headers", "final_url": URL},
        "cf-mitigated: challenge",
    ),
    "refusal": Case(
        answer(short("Access denied", "You don't have permission to view this page."), 403),
        "blocked",
        {"status": "403", "final_url": URL},
        "Access denied",
    ),
    "sign-in for bots": Case(answer(SIGN_IN, 403), "blocked", {"status": "403"}, "Sign in"),
    "too many requests": Case(
        answer(short("Too many requests", "You have sent too many requests. Slow down."), 429, retry_after="60"),
        "blocked",
        {"status": "429", "retry_after": "60"},
    ),
    "used-up quota": Case(
        answer(
            json.dumps(
                {"error": {"code": "rate_limit_exceeded", "message": "The daily quota of this API is used up."}}
            ),
            429,
            "application/json",
        ),
        "blocked",
        {"status": "429"},
        "The daily quota of this API is used up.",
    ),
    "text sent as JSON": Case(
        answer("Too many requests. Try again in a minute.", 429, "application/json"),
        "blocked",
        {"status": "429"},
        "Too many requests. Try again in a minute.",
    ),
    "country": Case(
        answer(short("Not available", "This video is not available in your country."), 451),
        "blocked",
        {"status": "451"},
        "not available in your country",
    ),
    "cut": Case(CUT, "cut", {"stage": "connection"}),
    "empty": Case(answer(short("Mill news", "").replace("<h1>Mill news</h1>", "")), "empty"),
}


@pytest.mark.parametrize("name", CASES)
def test_reason(web: Web, katik: Katik, name: str) -> None:
    case = CASES[name]
    web[URL] = case.responder
    page = katik.open(URL)
    assert page.failure["reason"] == case.reason
    assert page.failure["evidence"]
    assert page.failure["stage"]
    assert case.quote in "\n".join([page.title, *page.quote])
    for part, value in case.fields.items():
        assert value in page.failure.get(part, ""), part
    assert page.failure["tier"] in {"1", "2"}
    assert not page.lines
    assert not page.notes, "What is wrong with the file of an error page doesn't matter."
    if name == "cut":
        assert not page.reference
        return
    sent = sent_by(case.responder)
    raw = katik.open(page.reference, format="raw")
    assert raw.text == sent
    assert page.saved
    assert page.saved.read_text() == sent


def sent_by(responder: Responder) -> str:
    assert isinstance(responder, Answer)
    return b"".join(part for part in responder.body if isinstance(part, bytes)).decode()


def test_unreachable(web: Web, katik: Katik) -> None:
    web["https://mill.example.org/"] = answer(article("Mill", "Unreadable without a valid certificate."))
    web.distrusted.add("mill.example.org")
    web["https://closed.example.org/"] = answer(article("Closed", "Nobody listens on this port."))
    urls = ("https://nowhere.example.org/", "https://closed.example.org:8443/", "https://mill.example.org/")
    for page in katik.open_all(*urls):
        assert page.failure["reason"] == "unreachable"
        assert page.failure["evidence"]
        assert page.failure["stage"] == "connection"
        assert "status" not in page.failure
        assert not page.reference


def sign_in(request: Request) -> Answer:
    return answer(SIGN_IN) if "/login" in request.url else redirect("/login?next=/story/17")


EVERYBODY_GETS: dict[str, tuple[Responder, str, int, str]] = {
    "sign-in": (sign_in, "https://site.example.org/login?next=/story/17", 200, "Sign in"),
    "api key": (answer('{"error": "A key is required."}', 401, "application/json"), URL, 401, "A key is required."),
    "maintenance": (answer(short("Maintenance", "Back at noon."), 503), URL, 503, "Back at noon."),
}


@pytest.mark.parametrize("name", EVERYBODY_GETS)
def test_what_everybody_gets(web: Web, katik: Katik, name: str) -> None:
    """A person would get the same in a browser, so nothing failed."""
    responder, address, status, text = EVERYBODY_GETS[name]
    web[URL] = web["https://site.example.org/login"] = responder
    page = katik.open(URL)
    assert not page.failure
    assert (page.url, page.status) == (address, status)
    assert text in page.text


def test_a_paid_page(web: Web, katik: Katik) -> None:
    rest = {"@type": "WebPageElement", "isAccessibleForFree": "False", "cssSelector": ".paywall"}
    data = json.dumps({"@context": "https://schema.org", "@type": "Chapter", "hasPart": rest})
    preview = article("The mill", "The mill opened in 1894 and closed in 1961.", PROSE[0])
    web[URL] = answer(preview.replace("</head>", f'<script type="application/ld+json">{data}</script></head>'))
    for page in (katik.open(URL), katik.open(URL, format="raw")):
        assert not page.failure
        assert "The mill opened in 1894 and closed in 1961." in page.text
        assert page.notes == ["The site marks this page as paid. Some of it may be missing."]


def test_a_page_too_big_for_katik(web: Web, katik: Katik) -> None:
    packer = zlib.compressobj(wbits=31)
    megabyte = b"The river rises.\n" * 61_681
    bomb = b"".join(packer.compress(megabyte) for _ in range(300)) + packer.flush()
    web["https://files.example.org/log.txt"] = answer(bomb, kind="text/plain", content_encoding="gzip")
    web["https://files.example.org/small.txt"] = answer("The river rises.", kind="text/plain")
    page = katik.open("https://files.example.org/log.txt")
    assert page.failure["reason"] == "katik"
    assert "256 MiB" in page.failure["evidence"]
    assert katik.open("https://files.example.org/small.txt").text == "The river rises.", "The session goes on."
