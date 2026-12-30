"""Opens saved public pages with the installed Katik, offline, and judges what a caller gets.

A collection is a folder outside Git with two files of JSON lines.

`pages.jsonl` has one visit per line: `url`, `final` after redirects, `status`, `headers` and the decoded `source`.
`labels.jsonl` has what independent readers saw in some of the pages: `readable`, or else the `reason` and `cause` of
the failure, whether they are `sure` and `why`. Scripts aren't saved, so a page that needs them has the reason
`scripts` and Katik can only find it empty. A label with `accepted` says why the owner lives with a disagreement.
"""

import argparse
import json
import os
import sys
from collections import Counter
from collections.abc import Iterable
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass, field
from functools import partial
from hashlib import sha256
from pathlib import Path
from typing import Any
from urllib.parse import urldefrag, urlsplit

from client import Katik, stranger
from markdown import Comparison, compare
from web import CUT, Answer, Inconclusive, Web, redirect

COLLECTION = Path("/work/katik-checks")
# How many pages without a label are opened, one per site.
SAMPLE = 1500
# Longer sources were cut when they were saved.
WHOLE = 599_000
# Most of the time goes to pages that wait for their scripts, so more run at once than there are processors.
AT_ONCE = 24
type Label = dict[str, Any]


@dataclass(frozen=True)
class Page:
    url: str
    final: str
    status: int
    headers: dict[str, str]
    source: str
    label: Label = field(default_factory=dict)

    @property
    def kind(self) -> str:
        return self.headers.get("content-type", "").partition(";")[0].strip().lower()

    @property
    def site(self) -> str:
        return ".".join((urlsplit(self.final).hostname or "").split(".")[-2:])


@dataclass(frozen=True)
class Visit:
    page: Page
    # Empty if Katik calls the page readable.
    reason: str = ""
    cause: str = ""
    # The Markdown beside the page, unless scripts changed it.
    text: Comparison | None = None
    # Why this visit proves nothing.
    inconclusive: str = ""


def read_collection(folder: Path) -> list[Page]:
    """All pages with a label, and a sample of the others that stays the same."""
    pages_file, labels_file = folder / "pages.jsonl", folder / "labels.jsonl"
    for file in (pages_file, labels_file):
        if not file.exists():
            sys.exit(f"{file} is missing. The private collection of saved pages belongs in {folder}, outside Git.")
    labels: dict[str, Label] = {label["url"]: label for label in map(json.loads, labels_file.open())}
    labelled, sites = [], dict[str, tuple[bytes, Page]]()
    for line in pages_file.open():
        found = json.loads(line)
        if "source" not in found:  # The site didn't answer.
            continue
        url, source = found["url"], found["source"]
        page = Page(url, found["final"], found["status"], dict(found["headers"]), source, labels.pop(url, {}))
        if page.label:
            labelled.append(page)
        elif page.status == 200 and page.kind == "text/html" and 0 < len(source) < WHOLE:
            draw = sha256(url.encode()).digest()
            sites[page.site] = min((draw, page), sites.get(page.site, (b"\xff" * 33, page)), key=lambda one: one[0])
    if labels:
        sys.exit(f"{len(labels)} labels have no page in {pages_file}, such as the one for {min(labels)}.")
    return labelled + [page for _, page in sorted(sites.values(), key=lambda one: one[0])[:SAMPLE]]


def address(url: str) -> str:
    """The URL as a request names it."""
    url = urldefrag(url).url
    return url if urlsplit(url).path else f"{url}/"


def serve(web: Web, page: Page) -> None:
    """The page at its own address. Its source was unpacked and decoded when it was saved."""
    about_the_transfer = {"content-type", "content-encoding", "content-length", "date"}
    headers = {name: value for name, value in page.headers.items() if name not in about_the_transfer}
    if page.kind:
        headers["content-type"] = f"{page.kind}; charset=utf-8"
    web[address(page.final)] = Answer((page.source.encode(),), page.status, tuple(headers.items()), None)
    if address(page.url) != address(page.final):
        web[address(page.url)] = redirect(page.final)


def visit(web: Web, versions: Path, page: Page) -> Visit:
    try:
        with stranger(versions) as katik:
            return judge(web, katik, page)
    except AssertionError as surprise:
        return Visit(page, reason=f"a reply that breaks the format: {surprise}")


def judge(web: Web, katik: Katik, page: Page) -> Visit:
    reply = katik.open(page.url)
    if not web.seen(address(page.final)):
        return Visit(page, inconclusive="Katik never asked for the saved page.")
    if reply.failure:
        late = "Time ran out." if reply.failure["reason"] == "timeout" else ""
        return Visit(page, reply.failure["reason"], reply.failure.get("cause", ""), inconclusive=late)
    if reply.error or reply.blocked:
        return Visit(page, reply.error or "blocked")
    is_markdown = reply.saved is not None and reply.saved.suffix == ".md" and not katik.ran_scripts(reply)
    return Visit(page, text=compare(page.source, reply.saved.read_text()) if reply.saved and is_markdown else None)


def outcomes(visits: list[Visit]) -> list[str]:
    """Compares each outcome with its label. Returns what fails the check."""
    judged = [visit for visit in visits if "readable" in visit.page.label]
    problems, accepted = [], 0
    for visit in judged:
        label = visit.page.label
        if label["readable"] != bool(visit.reason):
            continue
        truth = "readable" if label["readable"] else label["reason"]
        said = f"{visit.page.url} is {truth}, not {visit.reason or 'readable'}"
        if "accepted" in label:
            accepted += 1
        elif label["sure"]:
            problems.append(f"{said}: {label['why']}")
        else:
            print(f"  perhaps {said}")
    print(f"{len(judged)} pages with a label: {len(problems)} surely wrong, {accepted} accepted.")
    failures = [visit for visit in judged if visit.reason and not visit.page.label["readable"]]
    for name in ("reason", "cause"):
        pairs = [(visit.page.label[name], getattr(visit, name)) for visit in failures]
        wrong = Counter(pair for pair in pairs if pair[0] != pair[1] and pair != ("scripts", "empty"))
        listed = ", ".join(f"{label} as {said or 'none'} {times}" for (label, said), times in wrong.most_common())
        print(f"Wrong {name}: {wrong.total()} of {len(pairs)}. {listed}")
    return problems


def texts(visits: list[Visit]) -> list[str]:
    compared = [(visit.page, visit.text) for visit in visits if visit.text and "accepted" not in visit.page.label]
    if not compared:
        msg = "No page could be compared with its Markdown."
        raise Inconclusive(msg)
    words, missing = (sum(getattr(text, name) for _, text in compared) for name in ("words", "missing"))
    print(f"The text of {len(compared)} pages: {missing} of {words} words missing, {missing / words:.3%}.")
    return [f"{page.url} {problem}" for page, text in compared for problem in text.problems]


def show(title: str, lines: Iterable[str]) -> None:
    for number, line in enumerate(lines):
        if not number:
            print(f"\n{title}")
        print(f"  {line[:400]}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("collection", type=Path, nargs="?", default=COLLECTION)
    pages = read_collection(parser.parse_args().collection)
    with Web() as web, ThreadPoolExecutor(AT_ONCE) as pool:
        # Whatever a page asks for wasn't saved.
        web.missing = CUT
        for page in pages:
            serve(web, page)
        visits = list(pool.map(partial(visit, web, Path(os.environ["KATIK_VERSIONS"])), pages))
    open_questions = [f"{visit.page.url} {visit.inconclusive}" for visit in visits if visit.inconclusive]
    visits = [visit for visit in visits if not visit.inconclusive]
    wrong, damaged = outcomes(visits), texts(visits)
    others = Counter(visit.reason or "readable" for visit in visits if not visit.page.label)
    print(f"Pages without a label: {', '.join(f'{reason} {times}' for reason, times in others.most_common())}.")
    show("Outcomes that are surely wrong", wrong)
    show("Text that callers miss or misread", damaged)
    show("Inconclusive", open_questions)
    if wrong or damaged or open_questions:
        sys.exit(1)


if __name__ == "__main__":
    main()
