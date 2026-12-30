"""What a site sees when Katik sends requests as Chrome, compared with the real Chrome on this machine.

Several visits with Chrome show what stays the same from one to the next. All of that has to be the same for Katik.
"""

import base64
import hashlib
import os
import struct
import subprocess
import threading
import time
from collections import defaultdict
from collections.abc import Callable

import pytest
from server import PREFACE, Answer, Connection, Exchange, Headers, Request, Site

from conftest import Render

VISITS = 3
# HTTP/2 and HTTP/1.1 over TLS, and HTTP/1.1 without it.
BASES = {"h2": "https://site.example", "h1": "https://site.example:8443", "plain": "http://site.example"}
SIBLING, OTHER = "https://www.site.example", "https://other.example"
COOKIES = ["a=1", "b=2"]

type View = dict[str, object]

# Chrome visits once for all of these.
pytestmark = pytest.mark.xdist_group("signature")

# The first is what the caller asks for, and it redirects to the second. That one asks for the others.
NAMES = [
    *("start", "page", "script.js", "cross.js", "sibling.js", "fetch", "cross-fetch", "sibling-fetch", "xhr"),
    *("cross-xhr", "post", "cross-post", "put", "delete", "worker.js", "next", "elsewhere"),
]
END = "The end"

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
    """Everything the site saw from one client."""

    def __init__(self, connections: list[Connection]) -> None:
        self.connections = connections
        # By base and name, one per visit.
        self.requests: dict[tuple[str, str], list[View]] = defaultdict(list)
        for connection in connections:
            for request in connection.requests:
                _, visit, base, name = [*request.path.split("/"), "", "", ""][:4]
                if name in NAMES:
                    self.requests[base, name].append(view(request, f"/{visit}/"))

    def hellos(self, *, resumed: bool) -> list[View]:
        views = [hello(connection.hello) for connection in self.connections if connection.hello]
        return [view for view in views if ("extension 41" in view) == resumed]

    def starts(self) -> list[View]:
        # Chrome also opens connections that it then doesn't need.
        used = [connection for connection in self.connections if connection.protocol == "h2" and connection.requests]
        return [http2_start(connection.raw) for connection in used]


@pytest.fixture(scope="module")
def chrome(site: Site, tmp_path_factory: pytest.TempPathFactory) -> Visits:
    """Visit the pages with new profiles of Chrome, side by side on a screen that nobody sees."""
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
    try:
        running += [
            subprocess.Popen(
                ["google-chrome-stable", *options, f"--user-data-dir={profiles / visit}", *publish(site, visit)],
                env=os.environ | {"DISPLAY": display},
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            for visit in visits
        ]
        last = {f"/{visit}/{base}/{NAMES[-1]}" for visit in visits for base in BASES}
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
    results = render(*({"url": start, "need": END} for start in publish(site, "katik")))
    assert all(END in result["html"] for result in results), results
    return Visits(site.connections[known:])


def publish(site: Site, visit: str) -> list[str]:
    """Put a visitor's own copy of the pages on the site and return where they start."""
    for base, address in BASES.items():
        folder = f"/{visit}/{base}"
        shared = [("Access-Control-Allow-Origin", address)]
        pages = {
            "page": PAGE.replace("OTHER", OTHER + folder).replace("SIBLING", SIBLING + folder),
            "next": f"<script>location.href = '{OTHER}{folder}/elsewhere'</script>",
            "elsewhere": f"<p>{END}",
        }
        for name in NAMES:
            kind = "text/javascript" if name.endswith(".js") else "text/html"
            site.answers[f"{folder}/{name}"] = Answer(pages.get(name, "").encode(), [("Content-Type", kind), *shared])
        cookies = [("Set-Cookie", f"{cookie}; Path=/") for cookie in COOKIES]
        site.answers[f"{folder}/start"] = Answer(b"", [("Location", f"{folder}/page"), *cookies], 302)
        site.answers[f"{folder}/worker.js"] = Answer(b"postMessage(1)", [("Content-Type", "text/javascript")])
        if base != "h2":
            # Without HTTP/2, two at once need another connection.
            site.answers |= dict.fromkeys((f"{folder}/xhr", f"{folder}/fetch"), together(threading.Barrier(2)))
    return [f"{address}/{visit}/{base}/start" for base, address in BASES.items()]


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
    compare(chrome.hellos(resumed=resumed), katik.hellos(resumed=resumed))


def test_http2_starts_the_same(chrome: Visits, katik: Visits) -> None:
    compare(chrome.starts(), katik.starts())


def compare(chrome: list[View], katik: list[View]) -> None:
    """Expect everything that was the same in all of Chrome's connections."""
    assert len(chrome) >= VISITS
    assert katik
    same = {key: value for key, value in chrome[0].items() if all(view.get(key) == value for view in chrome)}
    print("Chrome varies in", sorted({key for view in chrome for key in view} - same.keys()))
    for view in katik:
        assert {key: view.get(key) for key in same} == same
        assert any(view.keys() == other.keys() for other in chrome)


def view(request: Request, visit: str) -> View:
    """The parts of a request, with the visitor's own folder left out."""
    headers: Headers = [(name, value.replace(visit, "/")) for name, value in request.headers]
    return {"method": request.method, "headers": headers, "body": request.body, "weight": request.weight}


def http2_start(raw: bytes) -> View:
    """What a client sends on a new HTTP/2 connection up to its first request."""
    assert raw.startswith(PREFACE)
    at, frames = len(PREFACE), []
    while True:
        length, kind, flags, stream = int.from_bytes(raw[at : at + 3]), *struct.unpack(">BBI", raw[at + 3 : at + 9])
        if kind == 1:
            # One flag tells that no body follows.
            return {"frames": frames, "first request": (flags & ~1, stream)}
        # The client confirms the server's settings before or after its first request, whichever comes first.
        if (kind, flags) != (4, 1):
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

    def block(self, size: int) -> Reader:
        """Read a part that starts with its own length."""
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
    message = reader.block(2)
    seen["message"] = message.number(1)
    message = message.block(3)
    seen |= {"version": message.take(2).hex(), "random": message.take(32), "session": len(message.block(1).data)}
    seen |= {"ciphers": message.block(2).codes(), "compression": message.block(1).data}
    extensions, order = message.block(2), []
    while extensions.data:
        [code], content = Reader(extensions.take(2)).codes(), extensions.block(2)
        kind = code if code == "meaningless" else str(int(code, 16))
        if kind in order:
            kind += " again"
        order.append(kind)
        seen |= {f"extension {kind}{part}": value for part, value in extension(kind, content).items()}
    return seen | {"order": order, "ends": (order[0], order[-1])}


def extension(kind: str, content: Reader) -> View:
    seen: View = {}
    match kind:
        case "0":
            # The name of the site, which depends on the request.
            seen[""] = len(content.data) > 0
        case "10" | "13":
            seen[""] = content.block(2).codes()
        case "43":
            seen[""] = content.block(1).codes()
        case "51":
            shares, found = content.block(2), []
            while shares.data:
                found.append((*Reader(shares.take(2)).codes(), len(shares.block(2).data)))
            seen[""] = found
        case "41":
            identities, binders = content.block(2), content.block(2)
            identities.block(2)
            identities.take(4)
            seen[""] = (len(identities.data), len(binders.block(1).data), len(binders.data))
        case "65037":
            seen[""] = (content.take(5).hex(), content.data[1:3].hex())
            seen |= {" number": content.number(1), " key": content.block(2).data}
            seen[" length"] = len(content.block(2).data)
        case _:
            seen[""] = content.data.hex()
    return seen
