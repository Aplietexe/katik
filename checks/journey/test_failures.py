import json
import zlib

import pytest
from samples import article

from client import Katik
from web import CUT, Answer, Request, Responder, Web, answer, redirect

URL = "https://site.example.org/story/17"


def short(title: str, text: str) -> str:
    return f"<!doctype html><title>{title}</title><h1>{title}</h1><p>{text}</p>"


SIGN_IN = short("Sign in", "") + '<form action="/login"><input name="email"><input type="password"></form>'
BLOCKS = {
    "check": (short("Just a moment...", "Checking your browser."), 403, "text/html"),
    "refusal": (short("Access denied", "You don't have permission to view this page."), 403, "text/html"),
    "sign-in for bots": (SIGN_IN, 403, "text/html"),
    "country": (short("Harbor films", "This video is not available in your country."), 200, "text/html"),
    "used-up quota": ('{"error": "The daily quota is used up."}', 429, "application/json"),
}


@pytest.mark.parametrize("name", BLOCKS)
def test_blocks(web: Web, katik: Katik, name: str) -> None:
    sent, status, kind = BLOCKS[name]
    web[URL] = answer(sent, status, kind)
    page = katik.open(URL)
    assert page.blocked
    assert (page.url, page.status) == (URL, status)
    assert page.text, "The caller gets what the site sent."
    assert katik.open(page.reference, format="raw").text == sent


def test_visits_that_bring_nothing(web: Web, katik: Katik) -> None:
    web["https://mill.example.org/"] = answer(article("Mill", "Unreadable without a valid certificate."))
    web.distrusted.add("mill.example.org")
    web["https://closed.example.org/"] = answer(article("Closed", "Nobody listens on this port."))
    web["https://cut.example.org/"] = CUT
    problems = {
        "https://nowhere.example.org/": "name",
        "https://closed.example.org:8443/": "accept",
        "https://mill.example.org/": "certificate",
        "https://cut.example.org/": "closed the connection",
    }
    for (url, problem), page in zip(problems.items(), katik.open_all(*problems), strict=True):
        assert problem in page.error
        assert page.error_about == [url]
        assert not page.reference


def sign_in(request: Request) -> Answer:
    return answer(SIGN_IN) if "/login" in request.url else redirect("/login?next=/story/17")


EVERYBODY_GETS: dict[str, tuple[Responder, str, int, str]] = {
    "sign-in": (sign_in, "https://site.example.org/login?next=/story/17", 200, "Sign in"),
    "missing page": (answer(short("Page not found", "This page is gone."), 404), URL, 404, "This page is gone."),
    "api key": (answer('{"error": "A key is required."}', 401, "application/json"), URL, 401, "A key is required."),
    "maintenance": (answer(short("Maintenance", "Back at noon."), 503), URL, 503, "Back at noon."),
    "hardly any text": (answer(short("Mill", "")), URL, 200, "# Mill"),
    "nothing": (answer(""), URL, 200, ""),
}


@pytest.mark.parametrize("name", EVERYBODY_GETS)
def test_what_everybody_gets(web: Web, katik: Katik, name: str) -> None:
    responder, address, status, text = EVERYBODY_GETS[name]
    web[URL] = web["https://site.example.org/login"] = responder
    page = katik.open(URL)
    assert not page.blocked and not page.incomplete
    assert (page.url, page.status) == (address, status)
    assert text in page.text


def test_an_article_behind_a_paywall(web: Web, katik: Katik) -> None:
    ending = "The swallows have had the gear room to themselves since then."
    whole = article("The mill", *[f"In {year}, the mill ground rye." for year in range(1894, 1961)], ending)
    data = json.dumps({"@type": "NewsArticle", "isAccessibleForFree": False, "articleBody": whole})
    preview = article("The mill", "Subscribe to keep reading.")
    web[URL] = answer(preview.replace("</head>", f'<script type="application/ld+json">{data}</script></head>'))
    assert ending in "\n".join(katik.all_lines(URL).values())


def test_a_page_too_big_for_katik(web: Web, katik: Katik) -> None:
    packer = zlib.compressobj(wbits=31)
    megabyte = b"The river rises.\n" * 61_681
    bomb = b"".join(packer.compress(megabyte) for _ in range(300)) + packer.flush()
    web["https://files.example.org/log.txt"] = answer(bomb, kind="text/plain", content_encoding="gzip")
    web["https://files.example.org/small.txt"] = answer("The river rises.", kind="text/plain")
    assert "256 MiB" in katik.open("https://files.example.org/log.txt").error
    assert katik.open("https://files.example.org/small.txt").text == "The river rises.", "The session goes on."
