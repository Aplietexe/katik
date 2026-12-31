import re
from dataclasses import dataclass, field
from pathlib import Path

from PIL import Image

REFERENCE = r"[ps]\d+-[a-z0-9]{4}"
PLACE = rf"{REFERENCE}(?::[Lpr]\d+)?"
NUMBERS = r"\d+(?:(?: to |-)\d+)?(?:, \d+(?:(?: to |-)\d+)?)*(?: and \d+(?:(?: to |-)\d+)?)?"
NOTES = (
    r"The site also shows a payment notice\.",
    r"Menus are at the end\.",
    r"This is only one (?:tab|sheet)\. All of them are at docs\.google\.com/[\w/?=]+\.",
    r"The slides with their pictures are at docs\.google\.com/[\w/]+\.",
    r"This is only the diff\. The commit messages are at api\.github\.com/[\w/]+, under [\w/.]+, [\w/]+ or [\w/.]+\.",
    rf"Pages? {NUMBERS} ha(?:s|ve) little text\. Open {PLACE} with format image to see (?:one|it)\.",
    r"Page \d+(?: of \d+)?\.",
    r"There is no text\.",
    r"There is no (?:line|page) \d+\. (?:The text|This PDF) has \d+\.",
    rf"The link names line \d+ of the file\. Open {PLACE} with format raw to see it\.",
    r"Only PDFs have pages\. Name a line instead, such as :L21\.",
    r"This isn't valid JSON, so here it is as sent\.",
    r"This file has no text to search\.",
    r"The download didn't finish, so the text stops there\.",
    r"Scripts may have changed this page in the browser\.(?: auto shows the result\.)?",
    r"Only the part that arrived was searched\.",
    r"Only the free preview was searched\.",
    r"This PDF needs a password\.",
    r"[\w .+/-]+, [\d,]+ bytes\.",
    r"[A-Za-z]+ image, \d+ x \d+(?:, shown at \d+ x \d+)?\.",
    r"(?:(?:Katik|Poppler) (?:couldn't|didn't|is missing)|An unexpected error|Time ran out while Katik)[\w ,.'()-]+\.",
)


class Unmarked(AssertionError):
    """A line that is neither marked nor Katik's."""


@dataclass
class Hit:
    number: int
    date: str
    lines: list[str]


@dataclass
class Passage:
    location: str
    lines: dict[int, str]


@dataclass
class Entry:
    item: tuple[int, int] = (1, 1)
    incomplete: bool = False
    reference: str = ""
    heading: list[str] = field(default_factory=list)
    status: int = 200
    age: str = ""
    notes: list[str] = field(default_factory=list)
    range: tuple[int, int, int] = (0, 0, 0)
    next: str = ""
    next_format: str = ""
    saved: Path | None = None
    rendered: Path | None = None
    lines: dict[int, str] = field(default_factory=dict)
    own_lines: dict[int, str] = field(default_factory=dict)
    left_out: dict[int, int] = field(default_factory=dict)
    preview_ends: bool = False
    failure: dict[str, str] = field(default_factory=dict)
    quote: list[str] = field(default_factory=list)
    blocked: str = ""
    error: str = ""
    provider_errors: dict[str, tuple[str, list[str]]] = field(default_factory=dict)
    hits: list[Hit] = field(default_factory=list)
    counts: dict[int, int] = field(default_factory=dict)
    selected: tuple[int, int] | None = None
    not_sent: str = ""
    model_error: str = ""
    passages: list[Passage] = field(default_factory=list)
    passages_shown: tuple[int, int] | None = None
    images: list[Image.Image] = field(default_factory=list)

    @property
    def text(self) -> str:
        return "\n".join(self.lines.values())

    @property
    def title(self) -> str:
        return self.heading[0] if len(self.heading) > 1 else ""

    @property
    def url(self) -> str:
        return self.heading[-1] if self.heading else ""

    @property
    def quoted(self) -> dict[int, str]:
        return {number: line for passage in self.passages for number, line in passage.lines.items()}


class _Lines:
    def __init__(self, text: str) -> None:
        self.rest = text.removesuffix("\n").split("\n")
        self.rest.reverse()
        for line in self.rest:
            if re.search("[\r\x85\u2028\u2029]", line):
                msg = f"A line break inside a line lets a site write its own lines: {line!r}"
                raise Unmarked(msg)

    def take_own_line(self, pattern: str) -> re.Match[str] | None:
        found = re.fullmatch(pattern, self.rest[-1]) if self.rest else None
        if found:
            line = self.rest.pop()
            if not re.match(r"\d+\|", line) and re.search(r"https?://|\.example\.org", line):
                msg = f"A site's address without a mark: {line!r}"
                raise Unmarked(msg)
        return found

    def take_marked_lines(self) -> list[str]:
        found = []
        while self.rest and self.rest[-1].startswith("|"):
            found.append(self.rest.pop()[1:])
        return found


def read(text: str) -> Entry:
    lines, entry = _Lines(text), Entry()
    if found := lines.take_own_line(r"(?:Source|Query) (\d) of (\d)"):
        entry.item = int(found[1]), int(found[2])
    if found := lines.take_own_line("Error: (.+)"):
        entry.error = found[1]
    elif found := lines.take_own_line(r"(Blocked: Katik connects only to public addresses\.)"):
        entry.blocked = "\n".join(lines.take_marked_lines())
    else:
        _page_or_search(lines, entry)
    if lines.rest:
        msg = f"Not a line of Katik's in this place: {lines.rest[-1]!r}\nThe whole reply:\n{text}"
        raise Unmarked(msg)
    return entry


def _page_or_search(lines: _Lines, entry: Entry) -> None:
    entry.incomplete = bool(lines.take_own_line("Incomplete"))
    if found := lines.take_own_line(f"({REFERENCE})"):
        entry.reference = found[1]
    if entry.reference.startswith("s") or lines.rest[-1].startswith(("No results.", "OpenAI failed", "Brave failed")):
        _search(lines, entry)
        return
    entry.heading = lines.take_marked_lines()
    if lines.take_own_line(r"The title has \d+ more characters\."):
        entry.heading += lines.take_marked_lines()
    _failure(lines, entry)
    if found := lines.take_own_line(r"Status (\d{3})"):
        entry.status = int(found[1])
    if found := lines.take_own_line(r"Fetched (.+) ago\. Open it with refresh to fetch it again\."):
        entry.age = found[1]
    _notes(lines, entry)
    _range(lines, entry)
    _saved(lines, entry)
    _notes(lines, entry)
    _model(lines, entry)
    _passages(lines, entry)
    _numbered(lines, entry)
    entry.preview_ends = bool(lines.take_own_line(r"The free preview ends here\."))


def _notes(lines: _Lines, entry: Entry) -> None:
    while found := lines.take_own_line("|".join(NOTES)):
        entry.notes.append(found[0])


def _range(lines: _Lines, entry: Entry, what: str = "Lines") -> None:
    if found := lines.take_own_line(rf"{what} (\d+)-(\d+) of (\d+)\.(?: Next ({PLACE})(?: with format (raw))?)?"):
        entry.range = int(found[1]), int(found[2]), int(found[3])
        entry.next = found[4] or ""
        entry.next_format = found[5] or ""


def _saved(lines: _Lines, entry: Entry) -> None:
    if found := lines.take_own_line(r"Rendered (/.+)"):
        entry.rendered = Path(found[1])
    if found := lines.take_own_line(r"Saved ((?:/|\\\\).+)"):
        entry.saved = Path(found[1])


def _failure(lines: _Lines, entry: Entry) -> None:
    reasons = "check|refused|rate_limit|cut|timeout|empty|login|payment|country|site_error|unreachable|katik"
    if not (found := lines.take_own_line(f"reason: ({reasons})")):
        return
    entry.failure["reason"] = found[1]
    if found := lines.take_own_line("cause: (client|place|page|unclear)"):
        entry.failure["cause"] = found[1]
    if found := lines.take_own_line(r"evidence: (.+?)(?: \((connection|headers|redirect|document|rendered page)\))?"):
        entry.failure["evidence"] = found[1]
        entry.failure["stage"] = found[2] or ""
        entry.quote = lines.take_marked_lines()
    for name, value in (("by", ".+"), ("tier", "[12]"), ("status", r"\d{3}")):
        if found := lines.take_own_line(f"{name}: ({value})"):
            entry.failure[name] = found[1]
    for name in ("final_url", "retry_after", "open_from"):
        if lines.take_own_line(f"{name}:"):
            entry.failure[name] = "\n".join(lines.take_marked_lines())


def _numbered(lines: _Lines, entry: Entry) -> None:
    while True:
        if found := lines.take_own_line(r"(\d+)\|(.*)"):
            entry.lines[int(found[1])] = found[2]
        elif found := lines.take_own_line(r"(\d+) (Page \d+|Result \d+\. .+|\d+ outputs?, only in raw)"):
            entry.own_lines[int(found[1])] = found[2]
        elif found := lines.take_own_line(r"Line (\d+) has (\d+) more characters in the saved file\."):
            entry.left_out[int(found[1])] = int(found[2])
        elif found := lines.take_own_line(
            r"Line (\d+) has (\d+) characters before this and (\d+) after it in the saved file\."
        ):
            entry.left_out[int(found[1])] = int(found[2]) + int(found[3])
        else:
            return


def _search(lines: _Lines, entry: Entry) -> None:
    if not lines.take_own_line(r"No results\."):
        _range(lines, entry, "Results")
    while found := lines.take_own_line(r"(OpenAI|Brave) failed: (.+)"):
        entry.provider_errors[found[1]] = found[2], lines.take_marked_lines()
    _range(lines, entry)
    _saved(lines, entry)
    _model(lines, entry)
    _passages(lines, entry)
    _numbered(lines, entry)
    while found := lines.take_own_line(r"Result (\d+)\. (.+)"):
        entry.hits.append(Hit(int(found[1]), found[2], lines.take_marked_lines()))


def _model(lines: _Lines, entry: Entry) -> None:
    if found := lines.take_own_line(r"The model selected (\d+) of (\d+) lines\."):
        entry.selected = int(found[1]), int(found[2])
    elif found := lines.take_own_line(r"The model selected none of the (\d+) lines\. The answer may still be there\."):
        entry.selected = 0, int(found[1])
    elif found := lines.take_own_line(r"The model didn't answer: (.+)"):
        entry.model_error = found[1]
        entry.quote = lines.take_marked_lines()
    if found := lines.take_own_line(rf"Lines? ({NUMBERS}) didn't fit in the model's input\."):
        entry.not_sent = found[1]


def _passages(lines: _Lines, entry: Entry) -> None:
    count = r"Pattern \d+: \d+ match(?:es)?(?:, but \d+ without marks)?\.(?: Only the first is shown\.)?"
    if found := lines.take_own_line(rf"{count}(?: {count})*"):
        entry.counts = {int(n): int(total) for n, total in re.findall(r"Pattern (\d+): (\d+)", found[0])}
    if found := lines.take_own_line(r"Showing (\d+) of (\d+) passages\."):
        entry.passages_shown = int(found[1]), int(found[2])
    while found := lines.take_own_line(rf"({REFERENCE}:[Lp]\d+)"):
        part = Entry()
        _numbered(lines, part)
        entry.passages.append(Passage(found[1], part.lines))
