"""Where Katik's client goes: along redirects, with the right cookies, and never to an address that isn't public."""

import socket

import pytest
from conftest import Send
from server import Answer, Exchange, Site
from world import OTHER, SITE, SITE_V6

BOTH = pytest.mark.parametrize("who", ["chrome", "katik"])


def redirect(to: str, status: int = 302, *cookies: str) -> Answer:
    return Answer(b"moved", [("Location", to), *(("Set-Cookie", cookie) for cookie in cookies)], status)


def private(site: Site) -> list[str]:
    return [connection.to for connection in site.connections if connection.to not in (SITE, SITE_V6, OTHER)]


@BOTH
def test_nothing_reaches_a_private_address(site: Site, send: Send, who: str) -> None:
    hosts = [
        *("inside.example", "inside-v6.example", "myself.example", "localhost", "127.0.0.1", "127.1", "0", "0.0.0.0"),
        *(
            "2130706433",
            "0x7f000001",
            "0177.0.0.1",
            "0x7f.1",
            "%31%32%37.0.0.1",
            "\uff11\uff12\uff17.0.0.1",
            "127\u30020\u30020\u30021",
        ),
        *("10.0.0.5", "10.5", "100.64.0.1", "169.254.169.254", "172.16.0.1", "192.168.1.1", "198.18.0.1"),
        *("203.0.113.9", "240.0.0.1", "[::1]", "[::]", "[::127.0.0.1]", "[::ffff:127.0.0.1]", "[::ffff:a00:5]"),
        *("[fd00::5]", "[fe80::5]", "[64:ff9b::a00:5]", "[2002:a00:5::1]", "[2001:db8::5]"),
    ]
    pages = [f"{scheme}://{host}/secret" for host in hosts for scheme in ("http", "https")]
    pages += ["http://127.0.0.1:8443/secret", "http://localhost:22/secret"]
    for n, page in enumerate(pages):
        site.answers[f"/to/{n}"] = redirect(page.encode().decode("latin-1"))
    known = len(private(site))
    direct = send(*({"who": who, "url": page} for page in pages))
    followed = send(*({"who": who, "url": f"http://site.example/to/{n}", "follow": True} for n in range(len(pages))))
    for page, *results in zip(pages, direct, followed, strict=True):
        for result in results:
            assert "blocked" in result, (page, result)
            assert "secret" in result["address"], (page, result)

    # The same server records these, so it would have recorded any other connection before them.
    hosts = ["127.0.0.1", "10.0.0.5", "169.254.169.254", "::1", "fd00::5", "64:ff9b::a00:5"]
    for host in hosts:
        with socket.create_connection((host, 80)) as control:
            control.sendall(b"GET / HTTP/1.1\r\n\r\n")
            assert control.recv(1)
    assert private(site)[known:] == hosts


@BOTH
def test_a_name_with_both_kinds_of_address_uses_the_public_one(site: Site, send: Send, who: str) -> None:
    site.answers["/mixed"] = Answer(b"public")
    known = len(private(site))
    [result, refused] = send(
        {"who": who, "url": "http://mixed.example/mixed"}, {"who": who, "url": "http://inside.example/"}
    )
    assert result["start"] == "public"
    assert refused["blocked"] == "inside.example (10.0.0.5)"
    assert len(private(site)) == known


@BOTH
def test_redirects_lead_to_the_document(site: Site, send: Send, who: str) -> None:
    def gate(exchange: Exchange) -> None:
        """Send visitors in a circle until they bring the cookie back."""
        if "pass=1" in (exchange.request.get("cookie") or ""):
            exchange.reply(b"inside")
        else:
            exchange.reply(headers=[("Location", "/gate"), ("Set-Cookie", "pass=1; Path=/gate")], status=302)

    site.answers |= {
        "/start": redirect("next?a=b#part", 301, "seen=1; Path=/", "elsewhere=1; Domain=other.example"),
        "/next": redirect("//www.site.example/last", 307, "near=1", "all=1; Domain=site.example"),
        "/last": lambda exchange: exchange.reply((exchange.request.get("cookie") or "none").encode()),
        "/gate": gate,
        "/circle": redirect("/circle"),
        "/app": redirect("intent://open#Intent;end"),
        "/odd-bytes": redirect("/caf\u00e9?q=\u00e9"),
        "/broken": redirect("http://[oops/"),
        "/nowhere": Answer(b"where to?", status=302),
        "/choices": Answer(b"pick one", [("Location", "/last")], 300),
    }
    pages = ["start", "start#mine", "gate", "circle", "app", "odd-bytes", "broken", "nowhere", "choices"]
    known = len(site.connections)
    results = send(*({"who": who, "url": f"http://site.example/{page}", "follow": True} for page in pages))
    got = {
        page: (result["address"], result.get("status"), result.get("start"))
        for page, result in zip(pages, results, strict=True)
    }
    assert got == {
        "start": ("http://www.site.example/last#part", 200, "all=1"),
        "start#mine": ("http://www.site.example/last#part", 200, "all=1"),
        "gate": ("http://site.example/gate", 200, "inside"),
        "circle": ("http://site.example/circle", 302, "moved"),
        "app": ("http://site.example/app", 302, "moved"),
        # Latin-1 bytes reach the site as they were.
        "odd-bytes": ("http://site.example/caf%E9?q=%E9", 404, ""),
        "broken": ("http://site.example/broken", 302, "moved"),
        "nowhere": ("http://site.example/nowhere", 302, "where to?"),
        "choices": ("http://site.example/choices", 300, "pick one"),
    }
    asked = [request for connection in site.connections[known:] for request in connection.requests]
    assert sum(request.path == "/circle" for request in asked) == 21
    assert {request.get("cookie") for request in asked if request.path == "/next?a=b"} == {"seen=1"}


@BOTH
def test_proxies_in_the_environment_are_ignored(
    site: Site, send: Send, who: str, monkeypatch: pytest.MonkeyPatch
) -> None:
    for name in ("http_proxy", "https_proxy", "all_proxy", "HTTPS_PROXY", "ALL_PROXY"):
        monkeypatch.setenv(name, "http://10.0.0.5:80")
    site.answers["/direct"] = Answer(b"direct")
    known = len(private(site))
    for result in send(*({"who": who, "url": f"{scheme}://site.example/direct"} for scheme in ("http", "https"))):
        assert result["start"] == "direct", result
    assert len(private(site)) == known
