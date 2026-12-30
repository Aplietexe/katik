"""Each reason for a failed visit, with what a caller needs to decide the next step."""

import json
import zlib
from dataclasses import dataclass, field

import pytest
from samples import PROSE, article

from client import Katik
from web import CUT, Answer, Responder, Web, answer, redirect

URL = "https://site.example.org/story/17"


@dataclass(frozen=True)
class Case:
    responder: Responder
    reason: str
    causes: set[str]
    fields: dict[str, str] = field(default_factory=dict)
    quote: str = ""


def short(title: str, text: str) -> str:
    return f"<!doctype html><title>{title}</title><h1>{title}</h1><p>{text}</p>"


SIGN_IN = short("Sign in", "") + '<form action="/login"><input name="email"><input type="password"></form>'
CASES = {
    "check": Case(
        answer(short("Just a moment...", "Checking your browser."), 403, cf_mitigated="challenge", server="cloudflare"),
        "check",
        {"client"},
        {"by": "Cloudflare", "tier": "1", "status": "403", "stage": "headers", "final_url": URL},
        "cf-mitigated: challenge",
    ),
    "refused": Case(
        answer(short("Access denied", "You don't have permission to view this page."), 403),
        "refused",
        {"client", "unclear"},
        {"status": "403", "final_url": URL},
        "Access denied",
    ),
    "too-many-requests": Case(
        answer(short("Too many requests", "You have sent too many requests. Slow down."), 429, retry_after="60"),
        "rate_limit",
        {"client", "unclear"},
        {"status": "429", "retry_after": "60"},
    ),
    "used-up-quota": Case(
        answer(
            json.dumps(
                {"error": {"code": "rate_limit_exceeded", "message": "The daily quota of this API is used up."}}
            ),
            429,
            "application/json",
        ),
        "rate_limit",
        {"page", "unclear"},
        {"status": "429"},
        "The daily quota of this API is used up.",
    ),
    "text-sent-as-json": Case(
        answer("Too many requests. Try again in a minute.", 429, "application/json"),
        "rate_limit",
        {"client", "unclear"},
        {"status": "429"},
        "Too many requests. Try again in a minute.",
    ),
    "cut": Case(CUT, "cut", {"client", "unclear"}, {"stage": "connection"}),
    "empty": Case(answer(short("Mill news", "").replace("<h1>Mill news</h1>", "")), "empty", {"page", "unclear"}),
    "login": Case(
        lambda request: answer(SIGN_IN) if "/login" in request.url else redirect("/login?next=/story/17"),
        "login",
        {"page"},
        {"final_url": "https://site.example.org/login?next=/story/17"},
    ),
    "api-key": Case(
        answer('{"error": "An API key is required."}', 401, "application/json"),
        "login",
        {"page"},
        {"status": "401"},
        "An API key is required.",
    ),
    "country": Case(
        answer(
            short("Not available", "This video is not available in your country. It can be watched in Canada only."),
            451,
        ),
        "country",
        {"place"},
        {"status": "451", "open_from": "Canada"},
        "not available in your country",
    ),
    "maintenance": Case(
        answer(
            short("Down for maintenance", "We are working on the site and will be back at noon."),
            503,
            retry_after="120",
        ),
        "site_error",
        {"page"},
        {"status": "503", "retry_after": "120"},
        "maintenance",
    ),
}


@pytest.mark.parametrize("name", CASES)
def test_reason(web: Web, katik: Katik, name: str) -> None:
    case = CASES[name]
    web[URL] = web["https://site.example.org/login"] = case.responder
    page = katik.open(URL)
    assert page.failure["reason"] == case.reason
    assert page.failure["cause"] in case.causes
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
    # The caller can judge the original for themselves.
    sent = SIGN_IN if name == "login" else sent_by(case.responder)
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
        assert page.failure["cause"] in {"page", "unclear"}
        assert page.failure["evidence"]
        assert page.failure["stage"] == "connection"
        assert "status" not in page.failure
        assert not page.reference


def test_free_preview(web: Web, katik: Katik) -> None:
    free = "The mill opened in 1894 and closed in 1961."
    offer = "To read the rest of this article, subscribe for 5 euros a month."
    data = json.dumps({"@context": "https://schema.org", "@type": "NewsArticle", "isAccessibleForFree": False})
    head = f'<script type="application/ld+json">{data}</script>'
    web[URL] = answer(
        f"<!doctype html><title>The mill</title>{head}<article><h1>The mill</h1><p>{free}</p><p>{PROSE[0]}</p>"
        f'<div class="paywall"><p>{offer}</p><a href="/subscribe">Subscribe</a></div></article>'
    )
    page = katik.open(URL)
    assert page.failure["reason"] == "payment"
    assert page.failure["cause"] == "page"
    assert free in page.text
    assert PROSE[0] in page.text
    assert page.preview_ends


def test_a_page_too_big_for_katik(web: Web, katik: Katik) -> None:
    packer = zlib.compressobj(wbits=31)
    megabyte = b"The river rises.\n" * 61_681
    bomb = b"".join(packer.compress(megabyte) for _ in range(300)) + packer.flush()
    web["https://files.example.org/log.txt"] = answer(bomb, kind="text/plain", content_encoding="gzip")
    web["https://files.example.org/small.txt"] = answer("The river rises.", kind="text/plain")
    page = katik.open("https://files.example.org/log.txt")
    assert page.failure["reason"] == "katik"
    assert "cause" not in page.failure
    assert "256 MiB" in page.failure["evidence"]
    assert katik.open("https://files.example.org/small.txt").text == "The river rises.", "The session goes on."
