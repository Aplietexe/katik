"""A server that answers as a test tells it to and writes down everything a client shows it."""

import socket
import ssl
import struct
import threading
from collections.abc import Callable
from dataclasses import dataclass, field

import h2.config
import h2.connection
import h2.events
import trustme

SITE, SITE_V6, OTHER = "151.101.0.1", "2a04:4e42::1", "151.101.0.2"
# Packets to this address leave and nobody answers.
SILENT = "198.41.0.4"
NAMES = {
    "site.example": [SITE],
    "www.site.example": [SITE],
    "both.example": [SITE, SITE_V6],
    "other.example": [OTHER],
    "silent.example": [SILENT],
    "closed.example": [OTHER],
    "untrusted.example": [SITE],
}
PLAIN, SECURE, SECURE_HTTP1 = 80, 443, 8443
PREFACE = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n"

Headers = list[tuple[str, str]]


@dataclass
class Request:
    method: str
    path: str
    headers: Headers
    body: bytes = b""
    weight: int | None = None
    """How urgent the client called it, in HTTP/2's first way of saying that."""

    def get(self, name: str) -> str | None:
        return next((value for key, value in self.headers if key.lower() == name), None)


@dataclass
class Connection:
    """One client as the server saw it."""

    to: str
    port: int
    hello: bytes = b""
    protocol: str | None = None
    raw: bytes = b""
    requests: list[Request] = field(default_factory=list)
    dropped: list[str] = field(default_factory=list)
    """The paths whose answers the client no longer wanted, over HTTP/2."""


@dataclass
class Exchange:
    """A request over HTTP/1.1 and the socket to answer it with."""

    request: Request
    connection: Connection
    socket: socket.socket

    def send(self, data: bytes) -> None:
        self.socket.sendall(data)

    def reply(self, body: bytes = b"", status: int = 200, headers: Headers | None = None) -> None:
        self.send(head(status, [*(headers or []), ("Content-Length", str(len(body)))]))
        self.send(b"" if self.request.method == "HEAD" else body)


def head(status: int, headers: Headers) -> bytes:
    lines = [f"HTTP/1.1 {status} Whatever", *(f"{name}: {value}" for name, value in headers)]
    return ("\r\n".join(lines) + "\r\n\r\n").encode("latin-1")


@dataclass
class Answer:
    """An answer that works over HTTP/1.1 and HTTP/2."""

    body: bytes = b""
    headers: Headers = field(default_factory=list)
    status: int = 200
    until: str | None = None
    """Over HTTP/2, hold back the end of the body until the client asks for this path."""


class Site:
    """Listens on every address of this network. `answers` holds one entry per path."""

    def __init__(self, certificate: trustme.LeafCert, untrusted: trustme.LeafCert) -> None:
        self.certificate = certificate.cert_chain_pems[0].bytes()
        self.connections: list[Connection] = []
        self.answers: dict[str, Answer | Callable[[Exchange], None]] = {}
        self.greet: Callable[[socket.socket, Connection], bool] = lambda _socket, _connection: False
        self.contexts = {port: self.context(certificate, untrusted, port) for port in (SECURE, SECURE_HTTP1)}
        for family, everywhere in ((socket.AF_INET, "0.0.0.0"), (socket.AF_INET6, "::")):
            for port in (PLAIN, SECURE, SECURE_HTTP1):
                listener = socket.socket(family)
                listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
                if family == socket.AF_INET6:
                    listener.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY, 1)
                listener.bind((everywhere, port))
                listener.listen(128)
                threading.Thread(target=self.accept, args=(listener, port), daemon=True).start()

    @staticmethod
    def context(certificate: trustme.LeafCert, untrusted: trustme.LeafCert, port: int) -> ssl.SSLContext:
        usual, other = (ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER) for _ in range(2))
        for context, shown in ((usual, certificate), (other, untrusted)):
            shown.configure_cert(context)
            context.set_alpn_protocols(["h2", "http/1.1"] if port == SECURE else ["http/1.1"])

        def choose(connection: ssl.SSLObject | ssl.SSLSocket, name: str | None, _: ssl.SSLContext) -> None:
            if name == "untrusted.example":
                connection.context = other

        usual.sni_callback = choose
        return usual

    def accept(self, listener: socket.socket, port: int) -> None:
        while True:
            client, _ = listener.accept()
            client.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
            connection = Connection(to=client.getsockname()[0], port=port)
            self.connections.append(connection)
            threading.Thread(target=self.serve, args=(client, connection), daemon=True).start()

    def serve(self, client: socket.socket, connection: Connection) -> None:
        try:
            if self.greet(client, connection):
                return
            if connection.port in self.contexts:
                connection.hello = peek_record(client)
                client = self.contexts[connection.port].wrap_socket(client, server_side=True)
                connection.protocol = client.selected_alpn_protocol()
            if connection.protocol == "h2":
                self.speak_http2(client, connection)
            else:
                self.speak_http1(client, connection)
        except OSError:
            pass
        finally:
            client.close()

    def speak_http1(self, client: socket.socket, connection: Connection) -> None:
        data = b""
        while True:
            while b"\r\n\r\n" not in data:
                more = client.recv(65536)
                if not more:
                    return
                data += more
                connection.raw += more
            start, _, data = data.partition(b"\r\n\r\n")
            first, *lines = start.decode("latin-1").split("\r\n")
            method, path, _ = first.split(" ")
            headers = [(name, value.strip()) for name, _, value in (line.partition(":") for line in lines)]
            request = Request(method, path, headers)
            length = int(request.get("content-length") or 0)
            while len(data) < length:
                data += client.recv(65536)
            request.body, data = data[:length], data[length:]
            connection.requests.append(request)
            answer = self.answers.get(path.partition("?")[0], Answer(status=404))
            exchange = Exchange(request, connection, client)
            if isinstance(answer, Answer):
                exchange.reply(answer.body, answer.status, answer.headers)
            else:
                answer(exchange)

    def speak_http2(self, client: socket.socket, connection: Connection) -> None:
        # Without this, h2 tidies the headers before anyone sees them.
        config = h2.config.H2Configuration(
            client_side=False, header_encoding="utf-8", validate_inbound_headers=False, normalize_inbound_headers=False
        )
        state = h2.connection.H2Connection(config)
        state.initiate_connection()
        client.sendall(state.data_to_send())
        open_requests: dict[int, Request] = {}
        held: dict[int, tuple[Request, Answer]] = {}
        while data := client.recv(65536):
            connection.raw += data
            for event in state.receive_data(data):
                if isinstance(event, h2.events.RequestReceived):
                    headers = [(str(name), str(value)) for name, value in event.headers]
                    named = dict(headers)
                    weight = event.priority_updated.weight if event.priority_updated else None
                    open_requests[event.stream_id] = Request(named[":method"], named[":path"], headers, weight=weight)
                elif isinstance(event, h2.events.DataReceived):
                    open_requests[event.stream_id].body += event.data
                    state.acknowledge_received_data(event.flow_controlled_length, event.stream_id)
                elif isinstance(event, h2.events.StreamReset) and event.stream_id in held:
                    connection.dropped.append(held.pop(event.stream_id)[0].path)
                elif isinstance(event, h2.events.StreamEnded):
                    request = open_requests.pop(event.stream_id)
                    connection.requests.append(request)
                    answer = self.answers.get(request.path.partition("?")[0], Answer(status=404))
                    if not isinstance(answer, Answer):
                        raise TypeError(request.path)
                    headers = [(name.lower(), value) for name, value in answer.headers]
                    state.send_headers(event.stream_id, [(":status", str(answer.status)), *headers])
                    if answer.until:
                        state.send_data(event.stream_id, answer.body[:1000])
                        held[event.stream_id] = (request, answer)
                    else:
                        self.finish(state, event.stream_id, answer.body)
                    for stream, (_, other) in list(held.items()):
                        if other.until == request.path:
                            del held[stream]
                            self.finish(state, stream, other.body[1000:])
            client.sendall(state.data_to_send())

    @staticmethod
    def finish(state: h2.connection.H2Connection, stream: int, body: bytes) -> None:
        for at in range(0, len(body), 16384):
            state.send_data(stream, body[at : at + 16384])
        state.end_stream(stream)


def peek_record(client: socket.socket) -> bytes:
    """Read the client's first TLS record and leave it for the TLS library."""
    length = 5
    while True:
        data = client.recv(length, socket.MSG_PEEK | socket.MSG_WAITALL)
        if len(data) < length:
            return data
        if length > 5:
            return data
        length = 5 + struct.unpack(">H", data[3:5])[0]
