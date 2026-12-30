import contextlib
import json
import subprocess
from collections.abc import Callable, Generator
from pathlib import Path

import pytest
import trustme
from server import ADDRESSES_BY_NAME, NEVER_ANSWERS, Site

from web import set_up_network_and_etc

type Send = Callable[..., list[dict]]
type Render = Callable[..., list[dict]]

EXAMPLES = Path(__file__).parents[2] / "target/debug/examples"
BROWSER = "/usr/local/bin/lightpanda"


@pytest.fixture(scope="session")
def site() -> Site:
    authority = trustme.CA()
    set_up_network_and_etc(
        authority,
        "".join(f"{address} {name}\n" for name, addresses in ADDRESSES_BY_NAME.items() for address in addresses),
    )
    subprocess.run(["ip", "route", "add", NEVER_ANSWERS, "dev", "lo"], check=True)
    return Site(authority.issue_cert(*ADDRESSES_BY_NAME), trustme.CA().issue_cert("untrusted.example"))


@pytest.fixture(scope="session")
def send(site: Site) -> Send:
    assert site

    def send(*orders: dict) -> list[dict]:
        lines = "".join(json.dumps({"within": 5000} | order) + "\n" for order in orders)
        done = subprocess.run([EXAMPLES / "send"], input=lines, capture_output=True, text=True, timeout=40, check=True)
        return [json.loads(line) for line in done.stdout.splitlines()]

    return send


@pytest.fixture(scope="session")
def render(site: Site) -> Render:
    assert site

    def render(*orders: dict) -> list[dict]:
        with rendering(*orders) as program:
            out, _ = program.communicate(timeout=60)
        assert program.returncode == 0
        return [json.loads(line) for line in out.splitlines()]

    return render


@contextlib.contextmanager
def rendering(*orders: dict) -> Generator[subprocess.Popen[str]]:
    with subprocess.Popen(
        [EXAMPLES / "render"], env={"BROWSER": BROWSER}, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True
    ) as program:
        assert program.stdin
        program.stdin.write("".join(json.dumps(order) + "\n" for order in orders))
        program.stdin.close()
        program.stdin = None
        yield program
