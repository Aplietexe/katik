"""Opens public pages with the installed Katik and records what a caller gets.

Given another version to compare with, both visit each page one after the other and take turns going first. The other
version then visits once more, which shows how much the sites vary on their own. Every visit starts a new session with
nothing remembered, and no site has two visits at the same time.
"""

import argparse
import json
import os
import statistics
import sys
import tempfile
import threading
import time
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor
from dataclasses import asdict, dataclass
from hashlib import sha256
from pathlib import Path
from urllib.parse import urlsplit

from client import Katik, install

INSTALLED = Path(__file__).parent.parent / "target/installed/versions"
PAGES = Path("/work/katik-checks/reach.txt")
# Shows the address that a site sees.
TRACE = "https://www.cloudflare.com/cdn-cgi/trace"

# A client finds the directory of its session by what's new in the folder of all sessions.
_starting = threading.Lock()


@dataclass
class Visit:
    url: str
    version: str
    # `readable`, `incomplete`, the reason of a failed visit, `blocked`, `error`, or `surprise` if the reply is wrong.
    outcome: str
    seconds: float = 0
    cause: str = ""
    browser: bool = False
    status: int = 0
    final_url: str = ""
    title: str = ""
    text: str = ""

    @property
    def opened(self) -> bool:
        return self.outcome == "readable"


def visit(versions: Path, version: str, url: str) -> Visit:
    with tempfile.TemporaryDirectory() as folder:
        home = Path(folder)
        install(home, versions, openai="", brave="")
        with _starting:
            katik = Katik(home)
        try:
            with katik:
                return ask(katik, version, url)
        except AssertionError as surprise:
            return Visit(url, version, "surprise", text=str(surprise))


def ask(katik: Katik, version: str, url: str) -> Visit:
    call = katik.begin("web_open", sources=[url])
    page = call.entry()
    failure = page.failure
    if failure:
        outcome = failure["reason"]
    elif page.blocked or page.error:
        outcome = "blocked" if page.blocked else "error"
    else:
        outcome = "incomplete" if page.incomplete else "readable"
    raw = katik.open(page.reference, format="raw", max_lines=1).notes if page.reference else []
    return Visit(
        url,
        version,
        outcome,
        seconds=call.seconds,
        cause=failure.get("cause", ""),
        browser=failure.get("tier") == "2" or any(note.startswith("Scripts changed") for note in raw),
        status=int(failure.get("status", page.status)),
        final_url=failure.get("final_url", page.url),
        title=page.title,
        text="\n".join(katik.whole(page.reference).values()) if page.lines else "",
    )


def summarize(version: str, visits: list[Visit]) -> None:
    print(f"{version}: {sum(v.opened for v in visits)} of {len(visits)} readable")
    for label, some in (
        ("readable over HTTP", [v for v in visits if v.opened and not v.browser]),
        ("readable in the browser", [v for v in visits if v.opened and v.browser]),
        ("not readable", [v for v in visits if not v.opened]),
    ):
        if len(some) > 1:
            seconds = [v.seconds for v in some]
            late = statistics.quantiles(seconds, n=20)[-1]
            print(f"  {label}: {len(some)}, median {statistics.median(seconds):.1f} s, 95th percentile {late:.1f} s")
    outcomes = Counter(v.outcome for v in visits)
    print("  " + ", ".join(f"{outcome} {count}" for outcome, count in outcomes.most_common()))
    for v in visits:
        if v.outcome == "surprise":
            print(f"  surprise at {v.url}: {v.text[:300]}")


def compare(before: list[Visit], after: list[Visit]) -> tuple[list[str], list[str]]:
    """The addresses that only the second opened, and those that only the first did."""
    pairs = list(zip(before, after, strict=True))
    gained = [new.url for old, new in pairs if new.opened and not old.opened]
    lost = [new.url for old, new in pairs if old.opened and not new.opened]
    return gained, lost


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--against", type=Path, help="a folder with one other version in it")
    parser.add_argument("--pages", type=Path, default=PAGES, help="a file with one address per line")
    parser.add_argument("--sample", type=int, help="visit only this many addresses, drawn at random")
    parser.add_argument("--seed", type=int, default=0)
    parser.add_argument("--at-once", type=int, default=12)
    arguments = parser.parse_args()

    pages = arguments.pages.read_text().split()
    pages.sort(key=lambda page: sha256(f"{arguments.seed} {page}".encode()).digest())
    sites: dict[str, list[tuple[int, str]]] = defaultdict(list)
    for number, page in enumerate(pages[: arguments.sample]):
        sites[urlsplit(page).hostname or ""].append((number, page))

    route = visit(INSTALLED, "new", TRACE)
    address = next((line[3:] for line in route.text.splitlines() if line.startswith("ip=")), "")
    if not address:
        sys.exit(f"Nothing can be concluded, because {TRACE} doesn't open: {route}. Is the tunnel up?")
    print(f"Sites see this computer as {address}.", flush=True)

    out = Path(tempfile.gettempdir()) / f"reach-{time.strftime('%Y%m%d-%H%M%S')}-{os.getpid()}.jsonl"
    writing = threading.Lock()
    visits: dict[str, dict[str, Visit]] = defaultdict(dict)

    def go(site: list[tuple[int, str]]) -> None:
        for number, page in site:
            turns = [("new", INSTALLED)]
            if arguments.against:
                turns.append(("old", arguments.against))
                turns.sort(reverse=number % 2 == 1)
                turns.append(("old again", arguments.against))
            for version, versions in turns:
                each = visit(versions, version, page)
                with writing, out.open("a") as file:
                    file.write(json.dumps(asdict(each)) + "\n")
                    visits[version][page] = each

    with ThreadPoolExecutor(arguments.at_once) as pool:
        for finished in [pool.submit(go, site) for site in sites.values()]:
            finished.result()
    for version, opened in visits.items():
        summarize(version, list(opened.values()))
    if arguments.against:
        new, old, again = ([visits[version][page] for page in visits["new"]] for version in ("new", "old", "old again"))
        gained, lost = compare(old, new)
        varied = compare(old, again)
        print(f"Only new opens {len(gained)}, only old opens {len(lost)}.")
        print(f"The second visit of old opens {len(varied[0])} more and {len(varied[1])} fewer than its first.")
        for label, urls in (("gained", gained), ("lost", lost)):
            for url in urls:
                print(f"  {label} {url}")
    print(f"Every visit with its text: {out}")


if __name__ == "__main__":
    main()
