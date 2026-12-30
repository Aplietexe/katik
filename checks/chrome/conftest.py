"""The world and Katik's client in it."""

import json
import os
import subprocess
from collections.abc import Callable
from pathlib import Path

import pytest
from server import Site
from world import OTHER, PRIVATE, SILENT, SITE, SITE_V6

type Send = Callable[..., list[dict]]


@pytest.fixture(scope="session")
def site() -> Site:
    """Give this network its addresses and start the server."""
    for address in PRIVATE:
        subprocess.run(["ip", "address", "add", address, "dev", "lo"], check=True)
    # Packets to these arrive here too, but they aren't addresses of this computer.
    for address in [SITE, SITE_V6, OTHER]:
        subprocess.run(["ip", "route", "add", "local", address, "dev", "lo"], check=True)
    # Packets to this address leave and nobody answers.
    subprocess.run(["ip", "route", "add", SILENT, "dev", "lo"], check=True)
    return Site(Path(os.environ["WORLD"]))


@pytest.fixture(scope="session")
def send(site: Site) -> Send:
    """Send requests with one new client of Katik's, all at once. The results come in the same order."""
    assert site

    def send(*orders: dict) -> list[dict]:
        lines = "".join(json.dumps({"within": 5000} | order) + "\n" for order in orders)
        done = subprocess.run([os.environ["SEND"]], input=lines, capture_output=True, text=True, timeout=40, check=True)
        return [json.loads(line) for line in done.stdout.splitlines()]

    return send
