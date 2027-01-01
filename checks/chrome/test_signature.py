import base64
import hashlib
import os
import struct
import subprocess
import threading
import time
from collections import defaultdict
from collections.abc import Callable
from enum import StrEnum

import pytest
from server import PREFACE, Answer, Connection, Exchange, Headers, Request, Site

from conftest import Render

VISITS = 3
BASES = {"h2": "https://site.example", "h1": "https://site.example:8443", "plain": "http://site.example"}
SIBLING, OTHER = "https://www.site.example", "https://other.example"
COOKIES = ["a=1", "b=2"]

type View = dict[str, object]

pytestmark = pytest.mark.xdist_group("signature")

ASKED_FOR_BY_THE_CALLER = "start"
REDIRECTED_TO = "page"
ASKED_FOR_BY_THE_PAGE = [
    *("script.js", "cross.js", "sibling.js", "fetch", "cross-fetch", "sibling-fetch", "xhr", "cross-xhr"),
    *("post", "cross-post", "put", "delete", "worker.js", "next"),
]
LAST = "elsewhere"
NAMES = [ASKED_FOR_BY_THE_CALLER, REDIRECTED_TO, *ASKED_FOR_BY_THE_PAGE, LAST]
END = "The end"

# Chrome picks one of these at random when a site doesn't say how to encrypt the hello.
USUAL_ENCRYPTED_HELLO_BYTES = (144, 176, 208, 240)
HEADERS_FRAME, SETTINGS_FRAME = 1, 4
END_STREAM_FLAG, ACK_FLAG = 1, 1


class Extension(StrEnum):
    SERVER_NAME = "0"
    SUPPORTED_GROUPS = "10"
    SIGNATURE_ALGORITHMS = "13"
    PRE_SHARED_KEY = "41"
    SUPPORTED_VERSIONS = "43"
    KEY_SHARE = "51"
    ENCRYPTED_CLIENT_HELLO = "65037"


PAGE = """<!doctype html><title>A page</title><p>Text</p>
<script src="script.js"></script><script src="OTHER/cross.js"></script><script src="SIBLING/sibling.js"></script>
<script>(async () => {
  const xhr = (url) => new Promise((done) => {
    const request = new XMLHttpRequest();
    request.open("GET", url);
    request.onloadend = done;
    request.send();
  });
  await Promise.all([xhr("xhr"), fetch("fetch")]);
  await xhr("OTHER/cross-xhr");
  await fetch("OTHER/cross-fetch");
  await fetch("SIBLING/sibling-fetch");
  // Katik's browser forgets capital letters in names that aren't well known.
  const headers = { "Content-Type": "application/json", "x-custom": "1" };
  await fetch("post", { method: "POST", headers, body: "{}" });
  await fetch("OTHER/cross-post", { method: "POST", body: "a=1" });
  await fetch("put", { method: "PUT" });
  await fetch("delete", { method: "DELETE" });
  await new Promise((done) => { new Worker("worker.js").onmessage = done; });
  location.href = "next";
})();</script>"""


class Visits:
    def __init__(self, connections: list[Connection]) -> None:
        self.connections = connections
        self.requests: dict[tuple[str, str], list[View]] = defaultdict(list)
        for connection in connections:
            for request in connection.requests:
                _, visit, base, name = [*request.path.split("/"), "", "", ""][:4]
                if name in NAMES:
                    self.requests[base, name].append(view(request, f"/{visit}/"))

    def hellos(self, *, resumed: bool) -> list[View]:
        views = [hello(connection.hello) for connection in self.connections if connection.hello]
        return [view for view in views if (f"extension {Extension.PRE_SHARED_KEY}" in view) == resumed]

    def starts(self) -> list[View]:
        # Chrome also opens connections that it then doesn't need.
        used = [connection for connection in self.connections if connection.protocol == "h2" and connection.requests]
        return [http2_start(connection.raw) for connection in used]


@pytest.fixture(scope="module")
def chrome(site: Site, tmp_path_factory: pytest.TempPathFactory) -> Visits:
    profiles = tmp_path_factory.mktemp("chrome")
    known = len(site.connections)
    visits = [f"chrome{n}" for n in range(VISITS)]
    screen = subprocess.Popen(["Xvfb", "-displayfd", "1"], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    assert screen.stdout
    display = f":{int(screen.stdout.readline())}"
    options = [
        *("--no-sandbox", "--no-first-run", "--no-default-browser-check", "--disable-features=HttpsUpgrades"),
        f"--ignore-certificate-errors-spki-list={fingerprint(site.certificate)}",
    ]
    running = [screen]
    starts = {visit: publish(site, visit) for visit in visits}
    try:
        # Soon after it starts, Chrome replaces its certificate checker. HTTPS pages that are loading then fail.
        for bases in (["plain"], ["h2", "h1"]):
            running += [
                subprocess.Popen(
                    [
                        *("google-chrome-stable", *options, f"--user-data-dir={profiles / visit}"),
                        *(starts[visit][base] for base in bases),
                    ],
                    env=os.environ | {"DISPLAY": display},
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                )
                for visit in visits
            ]
            last = {f"/{visit}/{base}/{LAST}" for visit in visits for base in bases}
            until = time.monotonic() + 30
            while last - {request.path for connection in site.connections[known:] for request in connection.requests}:
                assert time.monotonic() < until, "Chrome didn't get to the end of its visits."
                time.sleep(0.05)
    finally:
        for process in reversed(running):
            process.kill()
            process.wait()
    return Visits(site.connections[known:])


@pytest.fixture(scope="module")
def katik(site: Site, render: Render) -> Visits:
    known = len(site.connections)
    results = render(*({"url": start, "need": END} for start in publish(site, "katik").values()))
    assert all(END in result["html"] for result in results), results
    return Visits(site.connections[known:])


def publish(site: Site, visit: str) -> dict[str, str]:
    for base, address in BASES.items():
        folder = f"/{visit}/{base}"
        shared = [("Access-Control-Allow-Origin", address)]
        pages = {
            REDIRECTED_TO: PAGE.replace("OTHER", OTHER + folder).replace("SIBLING", SIBLING + folder),
            "next": f"<script>location.href = '{OTHER}{folder}/{LAST}'</script>",
            LAST: f"<p>{END}",
        }
        for name in NAMES:
            kind = "text/javascript" if name.endswith(".js") else "text/html"
            site.answers[f"{folder}/{name}"] = Answer(pages.get(name, "").encode(), [("Content-Type", kind), *shared])
        cookies = [("Set-Cookie", f"{cookie}; Path={folder}") for cookie in COOKIES]
        to_page = [("Location", f"{folder}/{REDIRECTED_TO}"), *cookies]
        site.answers[f"{folder}/{ASKED_FOR_BY_THE_CALLER}"] = Answer(b"", to_page, 302)
        site.answers[f"{folder}/worker.js"] = Answer(b"postMessage(1)", [("Content-Type", "text/javascript")])
        if base != "h2":
            # Without HTTP/2, two at once need another connection.
            site.answers |= dict.fromkeys((f"{folder}/xhr", f"{folder}/fetch"), together(threading.Barrier(2)))
    return {base: f"{address}/{visit}/{base}/{ASKED_FOR_BY_THE_CALLER}" for base, address in BASES.items()}


def together(both: threading.Barrier) -> Callable[[Exchange], None]:
    def answer(exchange: Exchange) -> None:
        both.wait(timeout=10)
        exchange.reply()

    return answer


def fingerprint(certificate: bytes) -> str:
    """Name the site's key in the form that Chrome takes, since it doesn't read the system's authorities."""
    make = "openssl x509 -pubkey -noout | openssl pkey -pubin -outform der"
    key = subprocess.run(["sh", "-c", make], input=certificate, check=True, capture_output=True).stdout
    return base64.b64encode(hashlib.sha256(key).digest()).decode()


@pytest.mark.parametrize("name", NAMES)
@pytest.mark.parametrize("base", BASES)
def test_requests_look_the_same(chrome: Visits, katik: Visits, base: str, name: str) -> None:
    seen = chrome.requests[base, name]
    assert len(seen) == VISITS
    assert all(view == seen[0] for view in seen), "Chrome itself varies here."
    assert katik.requests[base, name] == seen[:1]


@pytest.mark.parametrize("resumed", [False, True])
def test_tls_starts_the_same(chrome: Visits, katik: Visits, *, resumed: bool) -> None:
    expect_all_that_chrome_repeats(chrome.hellos(resumed=resumed), katik.hellos(resumed=resumed))


def test_http2_starts_the_same(chrome: Visits, katik: Visits) -> None:
    expect_all_that_chrome_repeats(chrome.starts(), katik.starts())


def expect_all_that_chrome_repeats(chrome: list[View], katik: list[View]) -> None:
    assert len(chrome) >= VISITS
    assert katik
    same = {key: value for key, value in chrome[0].items() if all(view.get(key) == value for view in chrome)}
    print("Chrome varies in", sorted({key for view in chrome for key in view} - same.keys()))
    for view in katik:
        assert {key: view.get(key) for key in same} == same
        assert any(view.keys() == other.keys() for other in chrome)


def view(request: Request, visit: str) -> View:
    headers: Headers = [(name, value.replace(visit, "/")) for name, value in request.headers]
    return {"method": request.method, "headers": headers, "body": request.body, "weight": request.http2_weight}


def http2_start(raw: bytes) -> View:
    assert raw.startswith(PREFACE)
    at, frames = len(PREFACE), []
    while True:
        length, kind, flags, stream = int.from_bytes(raw[at : at + 3]), *struct.unpack(">BBI", raw[at + 3 : at + 9])
        if kind == HEADERS_FRAME:
            return {"frames": frames, "first request": (flags & ~END_STREAM_FLAG, stream)}
        # The client confirms the server's settings before or after its first request, whichever comes first.
        if (kind, flags) != (SETTINGS_FRAME, ACK_FLAG):
            frames.append((kind, flags, stream, raw[at + 9 : at + 9 + length].hex()))
        at += 9 + length


class Reader:
    def __init__(self, data: bytes) -> None:
        self.data = data

    def take(self, length: int) -> bytes:
        assert len(self.data) >= length
        taken, self.data = self.data[:length], self.data[length:]
        return taken

    def number(self, size: int) -> int:
        return int.from_bytes(self.take(size))

    def length_prefixed(self, size: int) -> Reader:
        return Reader(self.take(self.number(size)))

    def codes(self) -> list[str]:
        """Read the rest as numbers of two bytes. Clients add meaningless ones that servers must ignore."""
        found = []
        while self.data:
            code = self.take(2)
            found.append("meaningless" if code[0] == code[1] and code[0] % 16 == 10 else code.hex())
        return found


def hello(record: bytes) -> View:
    """The parts of a TLS client hello. Each extension is a part of its own, because Chrome shuffles them."""
    reader = Reader(record)
    seen: View = {"record": reader.take(3).hex()}
    message = reader.length_prefixed(2)
    seen["message"] = message.number(1)
    message = message.length_prefixed(3)
    seen |= {
        "version": message.take(2).hex(),
        "random": message.take(32),
        "session": len(message.length_prefixed(1).data),
    }
    seen |= {"ciphers": message.length_prefixed(2).codes(), "compression": message.length_prefixed(1).data}
    extensions, order = message.length_prefixed(2), []
    while extensions.data:
        [code], content = Reader(extensions.take(2)).codes(), extensions.length_prefixed(2)
        kind = code if code == "meaningless" else str(int(code, 16))
        if kind in order:
            kind += " again"
        order.append(kind)
        seen |= {f"extension {kind}{part}": value for part, value in extension(kind, content).items()}
    return seen | {"order": order, "ends": (order[0], order[-1])}


def extension(kind: str, content: Reader) -> View:
    seen: View = {}
    match kind:
        case Extension.SERVER_NAME:
            seen[""] = len(content.data) > 0
        case Extension.SUPPORTED_GROUPS | Extension.SIGNATURE_ALGORITHMS:
            seen[""] = content.length_prefixed(2).codes()
        case Extension.SUPPORTED_VERSIONS:
            seen[""] = content.length_prefixed(1).codes()
        case Extension.KEY_SHARE:
            shares, found = content.length_prefixed(2), []
            while shares.data:
                found.append((*Reader(shares.take(2)).codes(), len(shares.length_prefixed(2).data)))
            seen[""] = found
        case Extension.PRE_SHARED_KEY:
            identities, binders = content.length_prefixed(2), content.length_prefixed(2)
            identities.length_prefixed(2)
            identities.take(4)
            seen[""] = (len(identities.data), len(binders.length_prefixed(1).data), len(binders.data))
        case Extension.ENCRYPTED_CLIENT_HELLO:
            seen[""] = (content.take(5).hex(), content.data[1:3].hex())
            seen |= {" number": content.number(1), " key": content.length_prefixed(2).data}
            seen[" length is usual"] = len(content.length_prefixed(2).data) in USUAL_ENCRYPTED_HELLO_BYTES
        case _:
            seen[""] = content.data.hex()
    return seen
