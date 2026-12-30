"""An MCP client over standard input and output, and the installed program it starts."""

import base64
import io
import json
import logging
import os
import select
import signal
import subprocess
import tempfile
import threading
import time
from collections.abc import Generator
from concurrent.futures import Future, wait
from contextlib import contextmanager
from functools import cached_property
from itertools import count
from pathlib import Path
from typing import Any, Self

from PIL import Image

import reply
from reply import Entry
from web import Inconclusive

type Json = dict[str, Any]

OPENAI_KEY = "sk-openai-7f3b1c"
BRAVE_KEY = "BSA-brave-91d2e4"
SESSIONS = Path(f"/tmp/katik-{os.getuid()}")
# No tool may take longer than 50 seconds. After this long the program hangs.
PATIENCE = 60

_log = logging.getLogger("katik")


class Rejected(Exception):
    """The program refused the whole call."""


class Call:
    """A tool call in progress."""

    def __init__(self, number: int) -> None:
        self.number = number
        self.reply: Future[Json] = Future()
        self.started = time.monotonic()
        self.seconds = 0.0

    def arrived(self, message: Json) -> None:
        self.seconds = time.monotonic() - self.started
        self.reply.set_result(message)

    def waits(self, seconds: float) -> bool:
        """Whether the program still hasn't replied after this long."""
        return not wait([self.reply], seconds).done

    def entries(self) -> list[Entry]:
        """What the program returned for each source or query."""
        try:
            message = self.reply.result(PATIENCE)
        except TimeoutError:
            msg = f"No reply to call {self.number} after {PATIENCE} seconds."
            raise AssertionError(msg) from None
        if "error" in message:
            raise Rejected(json.dumps(message["error"]))
        result = message["result"]
        assert set(result) <= {"content", "isError"}, "Only text and images go to the caller."
        entries: list[Entry] = []
        for block in result["content"]:
            if block["type"] == "image":
                data = base64.b64decode(block["data"])
                assert len(data) <= 3 << 20
                picture = Image.open(io.BytesIO(data))
                assert picture.get_format_mimetype() == block["mimeType"]
                entries[-1].images.append(picture)
            elif result.get("isError"):
                raise Rejected(block["text"])
            else:
                # Pytest shows it when the scenario fails.
                _log.info("call %d, %.1f s\n%s", self.number, self.seconds, block["text"][:3000])
                entries.append(reply.read(block["text"]))
        size = sum(len(block["text"].encode()) for block in result["content"] if block["type"] == "text")
        assert size <= 32 * 1024, f"A reply holds up to 32 KiB of text, not {size} bytes."
        assert [e.item for e in entries] == [(n, len(entries)) for n in range(1, len(entries) + 1)]
        return entries

    def entry(self) -> Entry:
        (entry,) = self.entries()
        return entry


class Katik:
    """One session of the installed program."""

    def __init__(self, home: Path, *options: str, **environment: str) -> None:
        self.home = home
        self.log = home / f"stderr-{time.monotonic_ns()}"
        self.transcript: list[str] = []
        self._numbers = count(1)
        self._calls: dict[int, Call] = {}
        self._writing = threading.Lock()
        with self.log.open("w") as log:
            self.process = subprocess.Popen(
                [home / ".local/bin/katik", *options],
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=log,
                cwd="/",
                env={"HOME": str(home), "PATH": "/usr/local/bin:/usr/bin:/bin", "LANG": "C.UTF-8"} | environment,
                text=True,
                encoding="utf-8",
                bufsize=1,
            )
        self._reader = threading.Thread(target=self._read, daemon=True)
        self._reader.start()
        client = {"name": "journey", "version": "1"}
        self.hello = self.request(
            "initialize", protocolVersion="2025-06-18", capabilities={}, clientInfo=client
        ).reply.result(10)
        self.notify("notifications/initialized")
        self.tools = self.request("tools/list").reply.result(10)["result"]["tools"]

    def __enter__(self) -> Self:
        return self

    def __exit__(self, *_: object) -> None:
        if self.process.poll() is None:
            self.leave()

    # The wire

    def _read(self) -> None:
        assert self.process.stdout
        for line in self.process.stdout:
            self.transcript.append(line)
            message = json.loads(line)
            if call := self._calls.pop(message.get("id"), None):
                call.arrived(message)
        for call in self._calls.values():
            call.reply.set_exception(AssertionError(f"The program ended before call {call.number} got a reply."))

    def _send(self, message: Json) -> None:
        assert self.process.stdin
        with self._writing:
            self.process.stdin.write(json.dumps({"jsonrpc": "2.0"} | message) + "\n")
            self.process.stdin.flush()

    def request(self, method: str, **parameters: object) -> Call:
        call = Call(next(self._numbers))
        self._calls[call.number] = call
        self._send({"id": call.number, "method": method, "params": parameters})
        return call

    def notify(self, method: str, **parameters: object) -> None:
        self._send({"method": method, "params": parameters})

    def cancel(self, call: Call) -> None:
        self.notify("notifications/cancelled", requestId=call.number, reason="The user stopped it.")

    # The tools

    def begin(self, tool: str, **arguments: object) -> Call:
        return self.request("tools/call", name=tool, arguments=arguments)

    def open(self, source: str, **options: object) -> Entry:
        return self.begin("web_open", sources=[source], **options).entry()

    def whole(self, source: str) -> dict[int, str]:
        """All lines of the source, followed from one reply to the next."""
        lines: dict[int, str] = {}
        while source:
            page = self.open(source, max_lines=1000)
            assert not lines.keys() & page.lines.keys()
            lines |= page.lines
            source = page.next
        return lines

    def open_all(self, *sources: str, **options: object) -> list[Entry]:
        return self.begin("web_open", sources=sources, **options).entries()

    def search(self, query: str, **filters: object) -> Entry:
        return self.begin("web_search", queries=[query], **filters).entry()

    def find(self, source: str, *patterns: str) -> Entry:
        return self.begin("web_find", sources=[source], patterns=patterns).entry()

    def ask(self, source: str, question: str) -> Entry:
        return self.begin("web_find", sources=[source], question=question).entry()

    def ran_scripts(self, page: Entry) -> bool:
        notes = self.open(page.reference, format="raw", max_lines=1).notes if page.reference else []
        return "Scripts changed this page after it loaded. auto shows the result." in notes

    # The end

    def leave(self, seconds: float = 5) -> float:
        """Disconnects like a client that closed. Returns how long the program took to end."""
        assert self.process.stdin
        self.process.stdin.close()
        started = time.monotonic()
        try:
            self.process.wait(seconds)
        except subprocess.TimeoutExpired:
            self.kill()
            msg = f"The program still runs {seconds} seconds after its client left."
            raise AssertionError(msg) from None
        self._reader.join(5)
        return time.monotonic() - started

    def kill(self) -> None:
        self.process.send_signal(signal.SIGKILL)
        if self.process.wait(5) != -signal.SIGKILL:
            msg = "The program had already ended before the kill."
            raise Inconclusive(msg)

    def children(self) -> list[int]:
        """Handles for the processes that the program started."""
        tasks = Path(f"/proc/{self.process.pid}/task").glob("*/children")
        found = [os.pidfd_open(int(child)) for task in tasks for child in task.read_text().split()]
        if not found:
            msg = "The program has no browser running."
            raise Inconclusive(msg)
        return found

    @cached_property
    def directory(self) -> Path:
        """Where the session keeps its files. Only a running program tells, by the lock it holds, and only on Linux."""
        held = {file.readlink() for file in Path(f"/proc/{self.process.pid}/fd").iterdir()}
        (directory,) = [path for path in held if path.parent == SESSIONS]
        return directory

    def files(self) -> list[Path]:
        return sorted(self.directory.iterdir())


def ended(processes: list[int], seconds: float) -> bool:
    """Whether all of these end within the time."""
    return all(select.select([process], [], [], seconds)[0] for process in processes)


def install(home: Path, versions: Path, openai: str = OPENAI_KEY, brave: str = BRAVE_KEY) -> None:
    """Lays out a home directory the way `katik setup` leaves it."""
    (home / ".local/share/katik").mkdir(parents=True)
    (home / ".local/share/katik/versions").symlink_to(versions)
    (home / ".local/bin").mkdir()
    (version,) = versions.iterdir()
    (home / ".local/bin/katik").symlink_to(version / "katik")
    (home / ".config/katik").mkdir(parents=True)
    keys = {"OPENAI_API_KEY": openai, "BRAVE_API_KEY": brave}
    (home / ".config/katik/keys.env").write_text("".join(f"{name}={key}\n" for name, key in keys.items() if key))


@contextmanager
def stranger(versions: Path) -> Generator[Katik]:
    """A session that remembers nothing and has no keys."""
    with tempfile.TemporaryDirectory() as home:
        install(Path(home), versions, openai="", brave="")
        with Katik(Path(home)) as katik:
            yield katik
