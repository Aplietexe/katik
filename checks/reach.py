"""Opens public pages with the installed Katik and records what a caller gets.

Every visit starts a new session with nothing remembered, and no site has two visits at the same time.
"""

import argparse
import json
import os
import random
import statistics
import tempfile
import threading
import time
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Literal
from urllib.parse import urlsplit

from client import fresh_session_without_keys

INSTALLED = Path(__file__).parent.parent / "target/installed/versions"
PAGES = Path.home() / ".local/share/katik-checks/reach.txt"

type Outcome = Literal["content", "incomplete", "blocked", "nothing", "surprise"]


@dataclass
class Visit:
    url: str
    outcome: Outcome
    seconds: float = 0
    browser: bool = False
    status: int = 0
    text: str = ""


def visit(url: str) -> Visit:
    try:
        with fresh_session_without_keys(INSTALLED) as katik:
            call = katik.begin("web_open", sources=[url])
            page = call.entry()
            if page.error:
                return Visit(url, "nothing", call.seconds, text=page.error)
            outcome: Outcome = "blocked" if page.blocked else "incomplete" if page.incomplete else "content"
            text = "\n".join(katik.all_lines(page.reference).values()) if page.lines else ""
            return Visit(url, outcome, call.seconds, katik.ran_scripts(page), page.status, text)
    except AssertionError as surprise:
        return Visit(url, "surprise", text=str(surprise))


def summarize(visits: list[Visit]) -> None:
    for outcome in ("content", "incomplete", "blocked", "nothing", "surprise"):
        some = [v for v in visits if v.outcome == outcome]
        print(f"{outcome}: {len(some)} of {len(visits)}")
        for v in some if outcome != "content" else []:
            print(f"  {v.url} {v.status or v.text[:300]}")
    for label, browser in (("without the browser", False), ("in the browser", True)):
        seconds = [v.seconds for v in visits if v.outcome == "content" and v.browser == browser]
        if len(seconds) > 1:
            late = statistics.quantiles(seconds, n=20)[-1]
            print(
                f"Content {label}: {len(seconds)}, median {statistics.median(seconds):.1f} s, 95% within {late:.1f} s"
            )


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--pages", type=Path, default=PAGES, help="a file with one address per line")
    parser.add_argument("--sample", type=int, help="visit only this many addresses, drawn at random")
    parser.add_argument("--at-once", type=int, default=12)
    arguments = parser.parse_args()

    pages = arguments.pages.read_text().split()
    sites: dict[str, list[str]] = defaultdict(list)
    for page in random.sample(pages, min(arguments.sample or len(pages), len(pages))):
        sites[urlsplit(page).hostname or ""].append(page)

    out = Path(tempfile.gettempdir()) / f"reach-{time.strftime('%Y%m%d-%H%M%S')}-{os.getpid()}.jsonl"
    writing = threading.Lock()
    visits: list[Visit] = []

    def go(site: list[str]) -> None:
        for page in site:
            each = visit(page)
            with writing, out.open("a") as file:
                file.write(json.dumps(asdict(each)) + "\n")
                visits.append(each)

    with ThreadPoolExecutor(arguments.at_once) as pool:
        for finished in [pool.submit(go, site) for site in sites.values()]:
            finished.result()
    summarize(visits)
    print(f"Every visit with its text: {out}")


if __name__ == "__main__":
    main()
