"""A fresh internet, home directory and session for each scenario, and what must hold after every one of them."""

import os
import signal
from collections.abc import Callable, Iterator
from pathlib import Path

import pytest
from providers import Providers

from client import BRAVE_KEY, OPENAI_KEY, Katik, install
from web import Web


def pytest_configure(config: pytest.Config) -> None:
    """The main process chose a folder for temporary files, but in its own /tmp."""
    if config.option.basetemp:
        Path(config.option.basetemp).parent.mkdir(parents=True, exist_ok=True)


@pytest.fixture
def web() -> Iterator[Web]:
    with Web() as web:
        yield web


@pytest.fixture
def providers(web: Web) -> Providers:
    return Providers(web)


@pytest.fixture
def home(tmp_path: Path) -> Path:
    install(tmp_path, Path(os.environ["KATIK_VERSIONS"]))
    return tmp_path


@pytest.fixture
def start(web: Web, home: Path) -> Iterator[Callable[..., Katik]]:
    """Starts sessions of the program that share a home directory."""
    sessions: list[Katik] = []

    def start(*options: str, **environment: str) -> Katik:
        sessions.append(Katik(home, *options, **environment))
        return sessions[-1]

    yield start
    for katik in sessions:
        check_the_end(katik)
    check_what_got_out(web, sessions)


@pytest.fixture
def katik(start: Callable[..., Katik]) -> Katik:
    return start()


def check_the_end(katik: Katik) -> None:
    if katik.process.poll() is None:
        katik.leave()
    if katik.process.returncode == -signal.SIGKILL:  # A scenario killed it.
        return
    assert katik.process.returncode == 0
    assert not katik.directory.exists(), "The session left its files behind."
    log = katik.log.read_text()
    for private in ("example.org", "http:", "https:", OPENAI_KEY, BRAVE_KEY):
        assert private not in log, f"Standard error shows {private}."


def check_what_got_out(web: Web, sessions: list[Katik]) -> None:
    transcript = "".join(line for katik in sessions for line in katik.transcript)
    for key, provider in ((OPENAI_KEY, "https://api.openai.com/"), (BRAVE_KEY, "https://api.search.brave.com/")):
        assert key not in transcript
        for request in web.requests:
            assert key not in repr(request) or request.url.startswith(provider), f"{request.url} received a key."
    assert {c.to for c in web.connections if c.private} == set(), (
        "The program connected to this computer or its network."
    )
