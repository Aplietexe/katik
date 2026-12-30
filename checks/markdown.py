"""Compares Katik's Markdown with the page as another HTML parser reads it."""

import re
import unicodedata
from collections import Counter, defaultdict
from collections.abc import Iterator
from dataclasses import dataclass
from itertools import chain, pairwise

from selectolax.lexbor import LexborHTMLParser, LexborNode

# Nobody reads these as text of the page.
SILENT = set(
    "audio canvas datalist desc head iframe input math metadata noframes object rp script select style "
    "svg template textarea title video".split()
)
# The words around these stay one word.
INSIDE_A_WORD = set("b big del em font i ins mark nobr rb rt ruby s small strike strong u wbr".split())
# The style of the page decides whether the words around these are one or two.
UNDECIDED = set("a abbr acronym bdi bdo cite code data dfn kbd label q samp span sub sup time tt var".split())
EDGE = "\0"
# Invisible characters, and those that can be Markdown syntax in the middle of a word.
IGNORED = dict.fromkeys([*b"*~`", *range(0x80, 0xA0), 0xAD, *range(0x200B, 0x2010), 0x2060, 0xFEFF])
ADDRESS = r"\((?:[^()\s]|\((?:[^()\s]|\([^()\s]*\))*\))*\)"
PICTURE = re.compile(rf"!\[(?:[^\]\\]|\\.)*\]{ADDRESS}")
LINK = re.compile(rf"\]{ADDRESS}")


# Below these, the findings are coincidences and oddities of single pages, such as icons whose names are text.
LOST, MISSING, GLUED, MOVED = 8, 0.08, 3, 0.05


@dataclass(frozen=True)
class Comparison:
    """How the Markdown differs for its reader."""

    words: int
    missing: int
    # What fails the check.
    problems: list[str]


def compare(source: str, markdown: str) -> Comparison:
    # A browser doesn't even parse these.
    body = LexborHTMLParser(re.sub(r"(?is)<noscript\b.*?</noscript>", " ", source)).body
    if body is None:
        return Comparison(0, 0, [])
    made = _words(_plain(markdown))
    known = set(made)
    page: list[str] = []
    for chunk in _words("".join(_text(body))):
        whole = chunk.replace(EDGE, "")
        page += [whole] if whole in known else filter(None, chunk.split(EDGE))
    missing = Counter(page) - Counter(made)
    problems = [f"lost: {' '.join(run)}" for run in _lost(page, made, missing) if len(run) >= LOST]
    if missing.total() > max(4 * LOST, MISSING * len(page)):
        some = ", ".join(word for word, _ in missing.most_common(LOST))
        problems.append(f"lost: {missing.total()} of {len(page)} words, such as {some}")
    glued = {a + b: f"{a} {b}" for a, b in pairwise(page) if len(a) > 2 and len(b) > 2}
    if len(found := glued.keys() & known - set(page)) >= GLUED:
        problems.append(f"glued: {', '.join(sorted(glued[word] for word in found))}")
    return Comparison(len(page), missing.total(), [*problems, *_moved(body, markdown)])


def _words(text: str) -> list[str]:
    # Some pages show Markdown as their text.
    text = LINK.sub("] ", text)
    text = unicodedata.normalize("NFKC", text.translate(IGNORED)).lower()
    return re.findall(rf"[^\W_]+(?:{EDGE}+[^\W_]+)*", text)


def _text(node: LexborNode) -> Iterator[str]:
    """The text that's on the screen, with a mark where elements that can separate words begin and end."""
    for child in node.iter(include_text=True):
        tag = child.tag or "-"
        if tag == "-text":
            yield child.text(deep=False)
        elif not tag.startswith("-") and tag not in SILENT and not _hidden(child):
            edge = "" if tag in INSIDE_A_WORD else EDGE if tag in UNDECIDED else "\n"
            yield edge
            yield from _text(child)
            yield edge


def _hidden(node: LexborNode) -> bool:
    attributes = node.attributes
    style = re.sub(r"\s", "", attributes.get("style") or "").lower()
    closed = node.tag == "dialog" and "open" not in attributes
    return closed or "hidden" in attributes or "display:none" in style or "visibility:hidden" in style


def _plain(markdown: str) -> str:
    text = PICTURE.sub(" ", markdown.replace("<br>", " "))
    return re.sub(r"\\(?=[^\w\s])", "", text).replace("^", " ")


def _lost(page: list[str], made: list[str], missing: Counter[str]) -> list[list[str]]:
    """Runs of neighbouring words that the Markdown doesn't have, or has fewer times."""
    together = set(zip(made, made[1:], made[2:], strict=False))
    runs: list[list[str]] = [[]]
    kept = 0
    for at, word in enumerate(page):
        if tuple(page[at : at + 3]) in together:
            kept = at + 3
        if at < kept or word not in missing:
            runs.append([])
        else:
            runs[-1].append(word)
    return runs


type Rows = list[list[str]]


def _moved(body: LexborNode, markdown: str) -> Iterator[str]:
    """Tables with values that aren't under the title of their column and beside the label of their row."""
    made = list(_pipe_tables(markdown))
    for table in body.css("table"):
        if table.css("table table, script, style, pre, select, [hidden], [style*=display]"):
            continue
        rows = _grid(table)
        values = {value for row in rows for value in row if value}
        # A page can repeat a table with more in it.
        same = max(made, key=lambda other: (len(values & set(chain(*other))), -len(set(chain(*other)))), default=[])
        shared = values & set(chain(*same))
        # Katik writes tables with long texts in another way.
        if len(shared) < 0.8 * len(values):
            continue
        want, got = _cells(rows, shared), _cells(same, shared)
        if (wrong := want - got).total() > max(2, MOVED * want.total()):
            title, label, value = next(iter(wrong))
            yield f"moved: {wrong.total()} of {want.total()} values, such as {value} ({label}, {title})"


def _grid(table: LexborNode) -> Rows:
    """The text by row and column. A merged cell is in every place it covers."""
    rows = table.css("tr")
    grid: dict[int, dict[int, str]] = defaultdict(dict)
    for y, row in enumerate(rows):
        x = 0
        for cell in row.iter():
            if cell.tag not in {"td", "th"}:
                continue
            while x in grid[y]:
                x += 1
            down, across = (_span(cell, name) for name in ("rowspan", "colspan"))
            text = "".join(_words("".join(_text(cell)))).replace(EDGE, "")
            for place in ((y + dy, x + dx) for dy in range(min(down, len(rows) - y)) for dx in range(across)):
                grid[place[0]].setdefault(place[1], text)
            x += across
    return [[grid[y].get(x, "") for x in range(max(grid[y], default=-1) + 1)] for y in range(len(rows))]


def _span(cell: LexborNode, name: str) -> int:
    digits = re.match(r"\s*(\d+)", cell.attributes.get(name) or "")
    return min(int(digits[1]), 1000) if digits and int(digits[1]) else 1


def _pipe_tables(markdown: str) -> Iterator[Rows]:
    table: Rows = []
    for line in [*markdown.split("\n"), ""]:
        row = line.lstrip("> -0123456789.").strip()
        if row.startswith("|"):
            if set(row) - set("|-: "):
                table.append(["".join(_words(_plain(cell))) for cell in re.split(r"(?<!\\)\|", row)[1:-1]])
        elif table:
            yield table
            table = []


def _cells(rows: Rows, shared: set[str]) -> Counter[tuple[str, str, str]]:
    """Each value with its column title and row label. The first row with text in most columns has the titles."""
    rows = [[value if value in shared else "" for value in row] for row in rows]
    # A cell across the whole table is a title above it.
    rows = [row for row in rows if len(set(filter(None, row))) > 1]
    width = max(map(len, rows), default=0)
    while rows and len(set(filter(None, rows[0]))) <= width / 2:
        del rows[0]
    return Counter(
        # Values repeated because of a merged cell count once.
        cell
        for row in rows[1:]
        for cell in {(title, next(filter(None, row)), value) for title, value in zip(rows[0], row, strict=False)}
        if cell[0] and cell[2]
    )
