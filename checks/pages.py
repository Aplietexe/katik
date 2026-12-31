"""Opens saved public pages with the installed Katik, offline, and judges what a caller gets.

A collection is a folder outside Git with two files of JSON lines.

`pages.jsonl` has one visit per line: `url`, `final` after redirects, `status`, `headers` and the decoded `source`. A
made-up address that Katik would ask for next to `url`, and where the site sends it, are the two parts of `neighbor`.
`labels.jsonl` has what independent readers saw in some of the pages: `readable`, or else the `reason` and `cause` of
the failure, whether they are `sure` and `why`. A page that needs its scripts has the reason `scripts`. They aren't
saved, so it's enough that Katik runs them or finds the page empty. A label with `accepted` says why the owner lives
with a disagreement.
"""

import argparse
import json
import os
import sys
from collections import Counter
from collections.abc import Iterable
from concurrent.futures import Executor, ProcessPoolExecutor, ThreadPoolExecutor
from dataclasses import dataclass, field
from functools import partial
from hashlib import sha256
from pathlib import Path
from typing import Any
from urllib.parse import urldefrag, urlsplit

from client import Katik, fresh_session_without_keys
from markdown import Comparison, compare
from web import CUT, Answer, Inconclusive, Web, redirect

COLLECTION = Path("/work/katik-checks")
UNLABELED_SITES = 1500
CUT_WHEN_SAVED_FROM = 599_000
VISITS_AT_ONCE = 24
type Label = dict[str, Any]


@dataclass(frozen=True)
class Page:
    url: str
    final: str
    status: int
    headers: dict[str, str]
    source: str
    neighbor: tuple[str, str] | None = None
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
    reason: str | None = None
    cause: str = ""
    ran_scripts: bool = False
    comparison: Comparison | None = None
    inconclusive: str | None = None

    @property
    def called_readable(self) -> bool:
        return self.reason is None

    @property
    def agrees_with_label(self) -> bool:
        label = self.page.label
        needs_scripts = label.get("reason") == "scripts"
        return label["readable"] == self.called_readable or (needs_scripts and self.ran_scripts)


def read_collection(folder: Path) -> list[Page]:
    pages_file, labels_file = folder / "pages.jsonl", folder / "labels.jsonl"
    for file in (pages_file, labels_file):
        if not file.exists():
            sys.exit(f"{file} is missing. The private collection of saved pages belongs in {folder}, outside Git.")
    labels: dict[str, Label] = {label["url"]: label for label in map(json.loads, labels_file.open())}
    labelled, sites = [], dict[str, tuple[bytes, Page]]()
    for line in pages_file.open():
        found = json.loads(line)
        site_answered = "source" in found
        if not site_answered:
            continue
        url, source = found["url"], found["source"]
        headers, neighbor = dict(found["headers"]), found.get("neighbor")
        page = Page(url, found["final"], found["status"], headers, source, neighbor, labels.pop(url, {}))
        if page.label:
            labelled.append(page)
        elif page.status == 200 and page.kind == "text/html" and 0 < len(source) < CUT_WHEN_SAVED_FROM:
            draw = sha256(url.encode()).digest()
            sites[page.site] = min((draw, page), sites.get(page.site, (b"\xff" * 33, page)), key=lambda one: one[0])
    if labels:
        sys.exit(f"{len(labels)} labels have no page in {pages_file}, such as the one for {min(labels)}.")
    return labelled + [page for _, page in sorted(sites.values(), key=lambda one: one[0])[:UNLABELED_SITES]]


def as_requested(url: str) -> str:
    url = urldefrag(url).url
    return url if urlsplit(url).path else f"{url}/"


def serve(web: Web, page: Page) -> None:
    about_the_transfer = {"content-type", "content-encoding", "content-length", "date"}
    headers = {name: value for name, value in page.headers.items() if name not in about_the_transfer}
    if page.kind:
        headers["content-type"] = f"{page.kind}; charset=utf-8"
    web[as_requested(page.final)] = Answer((page.source.encode(),), page.status, tuple(headers.items()), None)
    if as_requested(page.url) != as_requested(page.final):
        web[as_requested(page.url)] = redirect(page.final)
    if page.neighbor:
        made_up, destination = page.neighbor
        web[made_up] = redirect(destination)


def visit(web: Web, versions: Path, processes: Executor, page: Page) -> Visit:
    try:
        with fresh_session_without_keys(versions) as katik:
            return judge(web, katik, processes, page)
    except AssertionError as surprise:
        return Visit(page, inconclusive=f"The reply breaks the format. {surprise}")


def judge(web: Web, katik: Katik, processes: Executor, page: Page) -> Visit:
    reply = katik.open(page.url)
    if not web.seen(as_requested(page.final)):
        return Visit(page, inconclusive="Katik never asked for the saved page.")
    if reply.failure:
        late = "Time ran out." if reply.failure["reason"] == "timeout" else None
        return Visit(page, reply.failure["reason"], reply.failure.get("cause", ""), inconclusive=late)
    if reply.error or reply.blocked:
        return Visit(page, reply.error or "blocked")
    if katik.ran_scripts(reply):
        return Visit(page, ran_scripts=True)
    if reply.saved is None or reply.saved.suffix != ".md":
        return Visit(page)
    comparing = processes.submit(compare, page.source, reply.saved.read_text())
    return Visit(page, comparison=comparing.result())


def wrong_outcomes(visits: list[Visit]) -> list[str]:
    judged = [visit for visit in visits if "readable" in visit.page.label]
    problems, accepted = [], 0
    for visit in judged:
        label = visit.page.label
        if visit.agrees_with_label:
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
    failures = [visit for visit in judged if not (visit.called_readable or visit.page.label["readable"])]
    for name in ("reason", "cause"):
        pairs = [(visit.page.label[name], getattr(visit, name)) for visit in failures]
        wrong = Counter(pair for pair in pairs if pair[0] != pair[1] and pair != ("scripts", "empty"))
        listed = ", ".join(f"{label} as {said or 'none'} {times}" for (label, said), times in wrong.most_common())
        print(f"Wrong {name}: {wrong.total()} of {len(pairs)}. {listed}")
    return problems


def damaged_texts(visits: list[Visit]) -> list[str]:
    compared = [
        (visit.page, visit.comparison) for visit in visits if visit.comparison and "accepted" not in visit.page.label
    ]
    if not compared:
        msg = "No page could be compared with its Markdown."
        raise Inconclusive(msg)
    words, missing = (sum(getattr(comparison, name) for _, comparison in compared) for name in ("words", "missing"))
    print(f"The text of {len(compared)} pages: {missing} of {words} words missing, {missing / words:.3%}.")
    return [f"{page.url} {problem}" for page, comparison in compared for problem in comparison.problems]


def show(title: str, lines: Iterable[str]) -> None:
    for number, line in enumerate(lines):
        if not number:
            print(f"\n{title}")
        print(f"  {line[:400]}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("collection", type=Path, nargs="?", default=COLLECTION)
    pages = read_collection(parser.parse_args().collection)
    with Web() as web, ThreadPoolExecutor(VISITS_AT_ONCE) as pool, ProcessPoolExecutor() as processes:
        web.missing = CUT
        for page in pages:
            serve(web, page)
        visits = list(pool.map(partial(visit, web, Path(os.environ["KATIK_VERSIONS"]), processes), pages))
    open_questions = [f"{visit.page.url} {visit.inconclusive}" for visit in visits if visit.inconclusive]
    visits = [visit for visit in visits if not visit.inconclusive]
    wrong, damaged = wrong_outcomes(visits), damaged_texts(visits)
    others = Counter(visit.reason or "readable" for visit in visits if not visit.page.label)
    print(f"Pages without a label: {', '.join(f'{reason} {times}' for reason, times in others.most_common())}.")
    show("Outcomes that are surely wrong", wrong)
    show("Text that callers miss or misread", damaged)
    show("Inconclusive", open_questions)
    if wrong or damaged or open_questions:
        sys.exit(1)


if __name__ == "__main__":
    main()
