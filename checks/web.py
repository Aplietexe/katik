import asyncio
import ssl
import subprocess
import threading
import time
from collections.abc import Callable, Sequence
from concurrent.futures import Future
from dataclasses import dataclass, field, replace
from ipaddress import ip_address
from itertools import count
from pathlib import Path
from typing import Self, override
from urllib.parse import urlsplit

import h2.config
import h2.connection
import h2.errors
import h2.events
import h2.exceptions
import trustme

NAME_SERVER = "127.0.0.53"
SITES = ("151.101.0.0/16", "2a04:4e42::/32")
RESERVED = (
    *("100.64.0.1", "169.254.169.254", "172.16.0.9", "192.168.1.20", "198.18.0.1", "203.0.113.9", "240.0.0.1"),
    *("64:ff9b::a00:5", "2001:db8::5", "2002:a00:5::1"),
)
ROUTED_HERE = (*SITES, *RESERVED)
OWN_PRIVATE = ("10.0.0.5", "fd00::5")
OWN_PUBLIC = ("190.210.3.4", "2800:810::5")
OWN = (*OWN_PRIVATE, *OWN_PUBLIC)


class Inconclusive(Exception):
    """The check didn't get to see what it needs to judge."""


class Gate:
    def __init__(self) -> None:
        self._reached = threading.Event()
        self._abandoned = threading.Event()
        self._released: Future[None] = Future()

    def reached(self, seconds: float = 15) -> None:
        if not self._reached.wait(seconds):
            msg = "No visitor got to the point where the site holds its response."
            raise Inconclusive(msg)

    def abandoned_within(self, seconds: float) -> bool:
        return self._abandoned.wait(seconds)

    def release(self) -> None:
        self._released.set_result(None)

    async def hold(self) -> None:
        self._reached.set()
        try:
            await asyncio.shield(asyncio.wrap_future(self._released))
        except asyncio.CancelledError:
            self._abandoned.set()
            raise


class Cut:
    """Ends the connection on the spot."""


CUT = Cut()
type Part = bytes | Gate | Cut


@dataclass(frozen=True)
class Answer:
    body: tuple[Part, ...]
    status: int
    headers: tuple[tuple[str, str], ...]
    before_status: Gate | Cut | None


def answer(
    body: str | bytes | Sequence[Part] = b"",
    status: int = 200,
    kind: str = "text/html; charset=utf-8",
    before_status: Gate | Cut | None = None,
    **headers: str,
) -> Answer:
    if isinstance(body, str):
        body = body.encode()
    parts = (body,) if isinstance(body, bytes) else tuple(body)
    fields = {"content-type": kind} | {name.replace("_", "-"): value for name, value in headers.items()}
    return Answer(parts, status, tuple((name, value) for name, value in fields.items() if value), before_status)


def redirect(url: str, set_cookie: str = "") -> Answer:
    return answer(status=302, location=url, set_cookie=set_cookie)


@dataclass
class Request:
    method: str
    url: str
    headers: dict[str, str]
    body: bytes
    protocol: str
    at: float = field(default_factory=time.monotonic)

    @property
    def agent(self) -> str:
        name = self.headers.get("user-agent", "")
        return "Katik" if name.startswith("Katik/") else "Chrome" if " Chrome/" in name else name


@dataclass(frozen=True)
class Connection:
    to: str
    port: int

    @property
    def private(self) -> bool:
        return self.to in (*OWN, *RESERVED) or not ip_address(self.to).is_global


def set_up_network_and_etc(authority: trustme.CA, hosts: str = "") -> None:
    etc = Path("/etc")
    if not etc.is_mount():
        msg = "This would overwrite the computer's own /etc. Run it through checks/inside."
        raise RuntimeError(msg)
    (etc / "ssl/certs").mkdir(parents=True, exist_ok=True)
    (etc / "hosts").write_text(f"127.0.0.1 localhost\n::1 localhost\n{hosts}")
    (etc / "resolv.conf").write_text(f"nameserver {NAME_SERVER}\nsearch .\n")
    (etc / "nsswitch.conf").write_text("passwd: files\nhosts: files dns\n")
    (etc / "passwd").write_text("root:x:0:0:root:/tmp:/bin/sh\n")
    (etc / "ssl/certs/ca-certificates.crt").write_bytes(authority.cert_pem.bytes())
    for place in ROUTED_HERE:
        subprocess.run(["ip", "route", "replace", "local", place, "dev", "lo"], check=True)
    # Some tunnels have an address without a mask, like the last one. Public sites have to stay within reach.
    for address in (*OWN, "10.8.0.2/0"):
        subprocess.run(["ip", "address", "replace", address, "dev", "lo"], check=True)


type Responder = Answer | Cut | Callable[[Request], Answer | Cut]


class Web:
    def __init__(self) -> None:
        self.requests: list[Request] = []
        self.connections: list[Connection] = []
        self.names: dict[str, Sequence[str] | Callable[[], Sequence[str]]] = {}
        self.distrusted: set[str] = set()
        self.missing: Responder = answer(
            "<title>Not found</title><h1>Not found</h1><p>There is no such page here.</p>", 404
        )
        self._pages: dict[str, Responder] = {}
        self._numbers = count(1)
        self._change = threading.Condition()
        self._authority = trustme.CA()
        self._contexts: dict[str, ssl.SSLContext] = {}
        self._loop = asyncio.new_event_loop()
        set_up_network_and_etc(self._authority)

    def __enter__(self) -> Self:
        self._thread = threading.Thread(target=self._loop.run_forever, daemon=True)
        self._thread.start()
        asyncio.run_coroutine_threadsafe(self._listen(), self._loop).result(10)
        return self

    def __exit__(self, *_: object) -> None:
        asyncio.run_coroutine_threadsafe(self._stop(), self._loop).result(10)
        self._loop.call_soon_threadsafe(self._loop.stop)
        self._thread.join()
        self._loop.close()

    def __setitem__(self, url: str, responder: Responder) -> None:
        host = urlsplit(url).hostname or ""
        if host not in self.names:
            number = next(self._numbers)
            self.names[host] = [f"151.101.{number >> 8}.{number & 255}"]
        self._pages[url] = responder

    def seen(self, url: str) -> list[Request]:
        return [r for r in self.requests if r.url == url]

    def wait_until(self, happened: Callable[[], bool], what: str, seconds: float = 15) -> None:
        with self._change:
            if not self._change.wait_for(happened, seconds):
                msg = f"The sites waited {seconds} seconds for {what}."
                raise Inconclusive(msg)

    def wait_for(self, url: str, times: int) -> None:
        self.wait_until(lambda: len(self.seen(url)) >= times, f"request {times} for {url}")

    async def _listen(self) -> None:
        secure = self._context("")
        self._servers = [
            await self._loop.create_server(self._protocol, host, port, ssl=context)
            for host in ("0.0.0.0", "::")
            for port, context in ((80, None), (443, secure))
        ]
        self._dns, _ = await self._loop.create_datagram_endpoint(
            lambda: _NameServer(self._resolve), local_addr=(NAME_SERVER, 53)
        )

    def _protocol(self) -> asyncio.StreamReaderProtocol:
        return asyncio.StreamReaderProtocol(_DepartureReader(), self._serve)

    async def _stop(self) -> None:
        self._dns.close()
        for server in self._servers:
            server.close()
            server.abort_clients()
        tasks = asyncio.all_tasks() - {asyncio.current_task()}
        for task in tasks:
            task.cancel()
        await asyncio.gather(*tasks, return_exceptions=True)

    def _resolve(self, name: str) -> Sequence[str] | None:
        known = self.names.get(name)
        return known if known is None or isinstance(known, Sequence) else known()

    def _context(self, host: str) -> ssl.SSLContext:
        if host not in self._contexts:
            context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            context.set_alpn_protocols(["h2", "http/1.1"])
            authority = trustme.CA() if host in self.distrusted else self._authority
            authority.issue_cert(host or "unnamed.example.org").configure_cert(context)
            context.sni_callback = self._choose_certificate
            self._contexts[host] = context
        return self._contexts[host]

    def _choose_certificate(self, tls: ssl.SSLObject | ssl.SSLSocket, host: str | None, _: ssl.SSLContext) -> None:
        tls.context = self._context(host or "")

    def _record(self, request: Request) -> Answer | Cut:
        with self._change:
            self.requests.append(request)
            self._change.notify_all()
        page = self._pages.get(request.url) or self._pages.get(request.url.partition("?")[0], self.missing)
        reply = page if isinstance(page, Answer | Cut) else page(request)
        return replace(reply, body=()) if request.method == "HEAD" and isinstance(reply, Answer) else reply

    async def _serve(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        assert isinstance(reader, _DepartureReader)
        to, port, *_ = writer.get_extra_info("sockname")
        self.connections.append(Connection(to, port))
        tls = writer.get_extra_info("ssl_object")
        scheme = "https" if tls else "http"
        try:
            if tls and tls.selected_alpn_protocol() == "h2":
                await _Http2(reader, writer, self._record).run()
            else:
                await _http1(reader, writer, self._record, scheme)
        except ConnectionError, asyncio.IncompleteReadError, asyncio.CancelledError, ssl.SSLError:
            pass
        finally:
            writer.transport.abort()


class _DepartureReader(asyncio.StreamReader):
    def __init__(self) -> None:
        super().__init__(limit=1 << 20)
        self.departed = asyncio.Event()

    @override
    def feed_eof(self) -> None:
        self.departed.set()
        super().feed_eof()

    @override
    def set_exception(self, exc: Exception) -> None:
        self.departed.set()
        super().set_exception(exc)


async def _http1(
    reader: _DepartureReader,
    writer: asyncio.StreamWriter,
    respond: Callable[[Request], Answer | Cut],
    scheme: str,
) -> None:
    while head := (await reader.readuntil(b"\r\n\r\n")).decode("latin-1"):
        first, *rest = head.strip().split("\r\n")
        method, path, protocol = first.split(" ")
        headers = {name.lower(): value.strip() for name, _, value in (line.partition(":") for line in rest)}
        body = await reader.readexactly(int(headers.get("content-length", 0)))
        reply = respond(Request(method, f"{scheme}://{headers['host']}{path}", headers, body, protocol))
        sending = asyncio.create_task(_send_http1(writer, reply))
        leaving = asyncio.create_task(reader.departed.wait())
        await asyncio.wait({sending, leaving}, return_when=asyncio.FIRST_COMPLETED)
        leaving.cancel()
        sending.cancel()
        connection_can_be_used_again = await sending
        if not connection_can_be_used_again:
            return


async def _send_http1(writer: asyncio.StreamWriter, reply: Answer | Cut) -> bool:
    if isinstance(reply, Cut) or isinstance(reply.before_status, Cut):
        return False
    if reply.before_status:
        await reply.before_status.hold()
    length = sum(len(part) for part in reply.body if isinstance(part, bytes)) + 1000 * (CUT in reply.body)
    lines = [f"HTTP/1.1 {reply.status} Status", *(f"{name}: {value}" for name, value in reply.headers)]
    writer.write("\r\n".join([*lines, f"content-length: {length}", "", ""]).encode())
    for part in reply.body:
        if isinstance(part, Cut):
            return False
        if isinstance(part, Gate):
            await part.hold()
        else:
            writer.write(part)
            await writer.drain()
    return True


class _Http2:
    def __init__(
        self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter, respond: Callable[[Request], Answer | Cut]
    ) -> None:
        self.reader, self.writer, self.respond = reader, writer, respond
        self.http = h2.connection.H2Connection(h2.config.H2Configuration(client_side=False, header_encoding="utf-8"))
        self.sending: dict[int, asyncio.Task[None]] = {}
        self.arriving: dict[int, tuple[dict[str, str], bytearray]] = {}
        self.window = asyncio.Event()

    async def run(self) -> None:
        self.http.initiate_connection()
        self.flush()
        try:
            while data := await self.reader.read(1 << 16):
                for event in self.http.receive_data(data):
                    self.handle(event)
                self.flush()
        finally:
            for task in self.sending.values():
                task.cancel()

    def flush(self) -> None:
        self.writer.write(self.http.data_to_send())

    def handle(self, event: h2.events.Event) -> None:
        match event:
            case h2.events.RequestReceived(stream_id=int(stream), headers=list(headers)):
                self.arriving[stream] = ({str(name): str(value) for name, value in headers}, bytearray())
            case h2.events.DataReceived(stream_id=int(stream), data=bytes(data), flow_controlled_length=int(length)):
                self.arriving[stream][1].extend(data)
                self.http.acknowledge_received_data(length, stream)
            case h2.events.StreamEnded(stream_id=int(stream)):
                headers, body = self.arriving.pop(stream)
                url = f"https://{headers[':authority']}{headers[':path']}"
                reply = self.respond(Request(headers[":method"], url, headers, bytes(body), "HTTP/2"))
                self.sending[stream] = asyncio.create_task(self.send(stream, reply))
            case h2.events.StreamReset(stream_id=int(stream)) if stream in self.sending:
                self.sending[stream].cancel()
            case h2.events.WindowUpdated() | h2.events.RemoteSettingsChanged():
                self.window.set()

    async def send(self, stream: int, reply: Answer | Cut) -> None:
        if isinstance(reply, Cut) or isinstance(reply.before_status, Cut):
            self.writer.transport.abort()
            return
        if reply.before_status:
            await reply.before_status.hold()
        self.http.send_headers(stream, [(":status", str(reply.status)), *reply.headers])
        for part in reply.body:
            if isinstance(part, Cut):
                self.http.reset_stream(stream, h2.errors.ErrorCodes.INTERNAL_ERROR)
                self.flush()
                return
            if isinstance(part, Gate):
                self.flush()
                await part.hold()
            else:
                await self.send_data(stream, part)
        self.http.end_stream(stream)
        self.flush()

    async def send_data(self, stream: int, data: bytes) -> None:
        sent = 0
        while sent < len(data):
            size = min(self.http.local_flow_control_window(stream), self.http.max_outbound_frame_size)
            if size:
                self.http.send_data(stream, data[sent : sent + size])
                sent += size
            self.flush()
            await self.writer.drain()
            if not size:
                self.window.clear()
                await self.window.wait()


A, AAAA = 1, 28
NAME_EXISTS, NO_SUCH_NAME = 0x8180, 0x8183


class _NameServer(asyncio.DatagramProtocol):
    def __init__(self, resolve: Callable[[str], Sequence[str] | None]) -> None:
        self.resolve = resolve

    @override
    def connection_made(self, transport: asyncio.DatagramTransport) -> None:
        self.transport = transport

    @override
    def datagram_received(self, data: bytes, addr: tuple[str, int]) -> None:
        labels, at = [], 12
        while size := data[at]:
            labels.append(data[at + 1 : at + 1 + size].decode())
            at += 1 + size
        question, kind = data[12 : at + 5], data[at + 2]
        version = {A: 4, AAAA: 6}.get(kind)
        addresses = self.resolve(".".join(labels).lower())
        found = [a for a in map(ip_address, addresses or ()) if a.version == version]
        flags = NAME_EXISTS if addresses is not None else NO_SUCH_NAME
        counts = (1, len(found), 0, 0)
        reply = data[:2] + b"".join(n.to_bytes(2) for n in (flags, *counts)) + question
        for address in found:
            size = len(address.packed)
            reply += b"\xc0\x0c" + kind.to_bytes(2) + b"\0\x01" + bytes(4) + size.to_bytes(2) + address.packed
        self.transport.sendto(reply, addr)
