"""The world and Katik's client in it."""

import json
import subprocess
from collections.abc import Callable
from pathlib import Path

import pytest
import trustme
from server import NAMES, SILENT, Site

from web import furnish

type Send = Callable[..., list[dict]]

EXAMPLES = Path(__file__).parents[2] / "target/debug/examples"


@pytest.fixture(scope="session")
def site() -> Site:
    """Give this network its addresses and start the server."""
    authority = trustme.CA()
    furnish(authority, "".join(f"{address} {name}\n" for name, addresses in NAMES.items() for address in addresses))
    subprocess.run(["ip", "route", "add", SILENT, "dev", "lo"], check=True)
    return Site(authority.issue_cert(*NAMES), trustme.CA().issue_cert("untrusted.example"))


@pytest.fixture(scope="session")
def send(site: Site) -> Send:
    """Send requests with one new client of Katik's, all at once. The results come in the same order."""
    assert site

    def send(*orders: dict) -> list[dict]:
        lines = "".join(json.dumps({"within": 5000} | order) + "\n" for order in orders)
        done = subprocess.run([EXAMPLES / "send"], input=lines, capture_output=True, text=True, timeout=40, check=True)
        return [json.loads(line) for line in done.stdout.splitlines()]

    return send
