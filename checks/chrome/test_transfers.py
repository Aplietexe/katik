"""What Katik's client makes of answers that are compressed, slow, cut or missing, as Chrome and under its own name."""

import gzip
import socket
import ssl
import struct
import threading
import time
import zlib
from collections.abc import Callable
from compression import zstd
from itertools import product

import brotli
import pytest
from conftest import Send
from server import PLAIN, SECURE, SECURE_HTTP1, Answer, Connection, Exchange, Site, head

BOTH = pytest.mark.parametrize("who", ["chrome", "katik"])
TEXT = "".join(f"Line {n}: the river station opened in March {1000 + n * 7919 % 1000}.\n" for n in range(60))
BODY = TEXT.encode()
# Long and varied enough that every compression sends it in several pieces.
LONG = b"".join(b"%x\n" % (n * 0x9E3779B97F4A7C15 % 2**64) for n in range(40_000))


def raw_deflate(data: bytes) -> bytes:
    packer = zlib.compressobj(wbits=-15)
    return packer.compress(data) + packer.flush()


PACKED: dict[str, Callable[[bytes], bytes]] = {
    "gzip": gzip.compress,
    "deflate": zlib.compress,
    "br": brotli.compress,
    "zstd": zstd.compress,
}


@BOTH
def test_bodies_arrive_unpacked(site: Site, send: Send, who: str) -> None:
    half = len(BODY) // 2
    bodies = {name: (name, pack(BODY)) for name, pack in PACKED.items()} | {
        "bare-deflate": ("deflate", raw_deflate(BODY)),
        "two-gzip-parts": ("gzip", gzip.compress(BODY[:half]) + gzip.compress(BODY[half:])),
        "two-zstd-parts": ("zstd", zstd.compress(BODY[:half]) + zstd.compress(BODY[half:])),
        "twice": ("gzip, br", brotli.compress(gzip.compress(BODY))),
        "padded": ("gzip", gzip.compress(BODY) + bytes(8)),
        "unknown": ("UTF-8", BODY),
    }
    for name, (encoding, body) in bodies.items():
        site.answers[f"/packed/{name}"] = Answer(body, [("Content-Encoding", encoding)])
    pages = [f"{scheme}://site.example/packed/{name}" for scheme, name in product(("http", "https"), bodies)]
    for page, result in zip(pages, send(*({"who": who, "url": page} for page in pages)), strict=True):
        assert (result["start"], result["length"], result["end"]) == (TEXT, len(BODY), "Complete"), page
        assert "content-encoding" not in dict(result["headers"]), page


@BOTH
def test_a_cut_body_keeps_what_arrived(site: Site, send: Send, who: str) -> None:
    def cut(length: Callable[[bytes], list[bytes]], body: bytes) -> Callable[[Exchange], None]:
        def answer(exchange: Exchange) -> None:
            for part in length(body):
                exchange.send(part)
            exchange.socket.shutdown(socket.SHUT_RDWR)

        return answer

    def counted(body: bytes) -> list[bytes]:
        return [head(200, [("Content-Length", "99999")]), body]

    def chunked(body: bytes) -> list[bytes]:
        return [head(200, [("Transfer-Encoding", "chunked")]), f"{len(body):x}\r\n".encode() + body + b"\r\n"]

    def packed(name: str) -> Callable[[bytes], list[bytes]]:
        def parts(body: bytes) -> list[bytes]:
            data = PACKED[name](body)
            return [head(200, [("Content-Length", str(len(data))), ("Content-Encoding", name)]), data[: len(data) // 2]]

        return parts

    site.answers["/cut/counted"] = cut(counted, BODY)
    site.answers["/cut/chunked"] = cut(chunked, BODY)
    for name in PACKED:
        site.answers[f"/cut/{name}"] = cut(packed(name), LONG)
    bases = ("http://site.example", "https://site.example:8443")
    for base in bases:
        for result in send(*({"who": who, "url": f"{base}/cut/{name}"} for name in ("counted", "chunked"))):
            assert (result["status"], result["end"], result["start"]) == (200, "Cut", TEXT), result["address"]
        for result in send(*({"who": who, "url": f"{base}/cut/{name}"} for name in PACKED)):
            assert (result["status"], result["end"]) == (200, "Cut"), result["address"]
            assert result["start"].encode() == LONG[:4096], result["address"]
            assert 0.3 < result["length"] / len(LONG) < 0.6, result["address"]


@BOTH
def test_a_body_can_end_with_the_connection(site: Site, send: Send, who: str) -> None:
    def close(exchange: Exchange) -> None:
        exchange.send(head(200, [("Connection", "close")]) + BODY)
        if isinstance(exchange.socket, ssl.SSLSocket):
            exchange.socket.unwrap()
        exchange.socket.close()

    def close_rudely(exchange: Exchange) -> None:
        exchange.send(head(200, [("Connection", "close")]) + BODY)
        # Ends the connection below TLS, without the farewell that TLS asks for.
        exchange.socket.shutdown(socket.SHUT_RDWR)

    site.answers |= {"/until-close": close, "/until-rude-close": close_rudely}
    pages = [f"{base}/{path}" for base in ("http://site.example", "https://site.example:8443")
             for path in ("until-close", "until-rude-close")]  # fmt: skip
    for result in send(*({"who": who, "url": page} for page in pages)):
        assert (result["start"], result["end"]) == (TEXT, "Complete"), result["address"]


@BOTH
def test_time_runs_out(site: Site, send: Send, who: str) -> None:
    release = threading.Event()

    def stall(start: bytes) -> Callable[[Exchange], None]:
        def answer(exchange: Exchange) -> None:
            exchange.send(start)
            release.wait(20)

        return answer

    packed = zlib.compressobj(wbits=31)
    started = packed.compress(BODY) + packed.flush(zlib.Z_SYNC_FLUSH)
    site.answers |= {
        "/stall/start": stall(b""),
        "/stall/headers": stall(b"HTTP/1.1 200 OK\r\nContent-"),
        "/stall/body": stall(head(200, [("Content-Length", "99999")]) + BODY),
        "/stall/packed": stall(head(200, [("Content-Length", "99999"), ("Content-Encoding", "gzip")]) + started),
    }
    base = "https://site.example:8443/stall"
    pages = [f"{base}/start", f"{base}/headers", f"{base}/body", f"{base}/packed", "http://silent.example/"]
    results = send(*({"who": who, "url": page, "within": 700} for page in pages))
    release.set()
    assert [result.get("silence") for result in results] == [
        "Timeout { connected: true }", "Timeout { connected: true }", None, None, "Timeout { connected: false }",
    ]  # fmt: skip
    for result in results[2:4]:
        assert (result["start"], result["end"]) == (TEXT, "Late"), result["address"]
    assert all(700 <= result["ms"] < 1100 for result in results), [result["ms"] for result in results]


@BOTH
def test_sites_that_do_not_answer(site: Site, send: Send, who: str) -> None:
    def greet(client: socket.socket, connection: Connection) -> bool:
        """Port 443 of one address hangs up in different ways, one after the other."""
        if connection.to != "151.101.1.140":
            return False
        if connection.port == SECURE:
            client.recv(1)
        elif connection.port == SECURE_HTTP1:
            client.recv(65536)
            client.sendall(bytes([21, 3, 3, 0, 2, 2, 40]))  # A TLS alert: no common parameters.
        else:
            client.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
        return True

    site.answers["/hangup"] = lambda exchange: exchange.socket.shutdown(socket.SHUT_RDWR)
    site.greet = greet
    pages = {
        "http://site.example/hangup": "silence",
        "https://site.example:8443/hangup": "silence",
        "http://other.example/": "silence",
        "https://other.example/": "silence",
        "https://other.example:8443/": "silence",
        "http://closed.example:81/": "unreachable",
        "https://untrusted.example/": "unreachable",
        "https://unknown.example/": "unreachable",
    }
    results = send(*({"who": who, "url": page} for page in pages))
    site.greet = lambda _client, _connection: False
    for (page, kind), result in zip(pages.items(), results, strict=True):
        assert kind in result, (page, result)
        assert kind != "silence" or result["silence"] == "Cut", (page, result)
    reasons = [result["unreachable"] for result in results if "unreachable" in result]
    assert "accept" in reasons[0], reasons
    assert "certificate" in reasons[1], reasons
    assert "name" in reasons[2], reasons


@BOTH
def test_methods_and_early_answers(site: Site, send: Send, who: str) -> None:
    def early(exchange: Exchange) -> None:
        exchange.send(b"HTTP/1.1 103 Early Hints\r\nLink: </a.css>\r\n\r\n")
        exchange.reply(BODY, headers=[("X-Final", "yes")])

    def echo(exchange: Exchange) -> None:
        exchange.reply(b"%s %s" % (exchange.request.method.encode(), exchange.request.body))

    def trailer(exchange: Exchange) -> None:
        exchange.send(head(200, [("Transfer-Encoding", "chunked")]) + b"2\r\nok\r\n0\r\nX-After: 1\r\n\r\n")

    site.answers |= {"/early": early, "/echo": echo, "/trailer": trailer}
    base = {"who": who, "purpose": "data", "page": "http://site.example/"}
    results = send(
        base | {"url": "http://site.example/early"},
        base | {"url": "http://site.example/echo", "method": "POST", "body": "a=1&b=2"},
        base | {"url": "http://site.example/echo", "method": "POST"},
        base | {"url": "http://site.example/echo", "method": "HEAD"},
        base | {"url": "http://site.example/echo", "method": "DELETE"},
        base | {"url": "http://site.example/trailer"},
    )
    assert results[0]["status"] == 200
    assert "link" not in dict(results[0]["headers"])
    assert dict(results[0]["headers"])["x-final"] == "yes"
    assert [result["start"] for result in results] == [TEXT, "POST a=1&b=2", "POST ", "", "DELETE ", "ok"]


@BOTH
def test_dropped_transfers_stop_and_the_rest_go_on(site: Site, send: Send, who: str) -> None:
    release = threading.Event()

    def slow(exchange: Exchange) -> None:
        exchange.send(head(200, [("Content-Length", str(len(BODY)))]) + BODY[:100])
        release.wait(20)
        exchange.send(BODY[100:])

    site.answers |= {f"/slow/{n}": slow for n in range(20)}
    known = len(site.connections)
    results: list[dict] = []
    orders = [{"who": who, "url": f"http://{'site' if n < 6 else 'other' if n < 12 else 'both'}.example/slow/{n}"}
              | ({"drop": 400} if n % 2 else {}) for n in range(18)]  # fmt: skip
    client = threading.Thread(target=lambda: results.extend(send(*orders)))
    client.start()
    until = time.monotonic() + 10

    def by_number() -> dict[int, Connection]:
        return {int(request.path.rpartition("/")[2]): connection
                for connection in site.connections[known:] for request in connection.requests}  # fmt: skip

    while len(by_number()) < 18:
        assert time.monotonic() < until, "The requests didn't overlap."
        time.sleep(0.01)
    connections = by_number()
    time.sleep(0.6)
    # The server learns of it by writing into connections that are gone.
    release.set()
    client.join()
    assert connections
    for n, result in enumerate(results):
        if n % 2:
            assert result.get("dropped"), n
        else:
            assert (result["start"], result["end"]) == (TEXT, "Complete"), n


@BOTH
def test_a_body_over_the_limit_is_an_error_of_katiks(site: Site, send: Send, who: str) -> None:
    packer = zlib.compressobj(level=9, wbits=31)
    bomb = b"".join(packer.compress(bytes(1 << 20)) for _ in range(257)) + packer.flush()
    site.answers["/bomb"] = Answer(bomb, [("Content-Encoding", "gzip")])
    [result] = send({"who": who, "url": "http://site.example/bomb"})
    assert "256 MiB" in result["katik"]
    assert PLAIN == 80
