import re
import unicodedata
from collections import Counter, defaultdict
from collections.abc import Iterator
from dataclasses import dataclass
from itertools import chain, pairwise, zip_longest

from selectolax.lexbor import LexborHTMLParser, LexborNode

TAGS_WITHOUT_TEXT = set(
    "audio canvas datalist desc head iframe input math metadata noframes object rp script select style "
    "svg template textarea title video".split()
)
TAGS_INSIDE_A_WORD = set("b big del em font i ins mark nobr rb rt ruby s small strike strong u wbr".split())
TAGS_THAT_MAY_SPLIT_WORDS = set(
    "a abbr acronym bdi bdo cite code data dfn kbd label q samp span sub sup time tt var".split()
)
# React replaces what follows such a template once the rest of the page has arrived.
NEVER_OR_BRIEFLY_SHOWN = re.compile(r'(?is)<noscript\b.*?</noscript>|<template id="B:[^>]*></template>.*?<!--/\$-->')
LINE_NUMBER_CLASS = re.compile(r"(?i)(?:^|[\s-])(?:ln|lnt|line-?nos?|line-?numbers?)(?:\s|$)")
MAY_SPLIT_HERE = "\0"
INVISIBLE_OR_SYNTAX = dict.fromkeys([*b"*~`", *range(0x80, 0xA0), 0xAD, *range(0x200B, 0x2010), 0x2060, 0xFEFF])
ADDRESS = r"\((?:[^()\s]|\((?:[^()\s]|\([^()\s]*\))*\))*\)"
PICTURE = re.compile(rf"!\[(?:[^\]\\]|\\.)*\]{ADDRESS}")
LINK = re.compile(rf"\]{ADDRESS}")

MIN_LOST_RUN = 8
TOLERATED_MISSING_WORDS, TOLERATED_MISSING_SHARE = 32, 0.08
MIN_GLUED_PAIRS = 3
TOLERATED_MOVED_VALUES, TOLERATED_MOVED_SHARE = 2, 0.05


@dataclass(frozen=True)
class Comparison:
    words: int
    missing: int
    problems: list[str]


def compare(source: str, markdown: str) -> Comparison:
    body = LexborHTMLParser(NEVER_OR_BRIEFLY_SHOWN.sub(" ", source)).body
    if body is None:
        return Comparison(0, 0, [])
    made = _words(_plain(markdown))
    known = set(made)
    page: list[str] = []
    for chunk in _words("".join(_visible_text(body))):
        whole = chunk.replace(MAY_SPLIT_HERE, "")
        page += [whole] if whole in known else filter(None, chunk.split(MAY_SPLIT_HERE))
    missing = Counter(page) - Counter(made)
    problems = [f"lost: {' '.join(run)}" for run in _lost_runs(page, made, missing) if len(run) >= MIN_LOST_RUN]
    if missing.total() > max(TOLERATED_MISSING_WORDS, TOLERATED_MISSING_SHARE * len(page)):
        some = ", ".join(word for word, _ in missing.most_common(8))
        problems.append(f"lost: {missing.total()} of {len(page)} words, such as {some}")
    glued = {a + b: f"{a} {b}" for a, b in pairwise(page) if {a, b} <= missing.keys() and len(a) > 2 and len(b) > 2}
    if len(found := glued.keys() & known - set(page)) >= MIN_GLUED_PAIRS:
        problems.append(f"glued: {', '.join(sorted(glued[word] for word in found))}")
    problems += _tables_with_moved_values(body, markdown)
    if lost := _lost_lines_of_code(body, markdown):
        problems.append(f"lost code: {len(lost)} lines, such as {lost[0]}")
    return Comparison(len(page), missing.total(), problems)


def _words(text: str) -> list[str]:
    # Some pages show Markdown as their text.
    text = LINK.sub("] ", text)
    text = unicodedata.normalize("NFKC", text.translate(INVISIBLE_OR_SYNTAX)).lower()
    return re.findall(rf"[^\W_]+(?:{MAY_SPLIT_HERE}+[^\W_]+)*", text)


def _visible_text(node: LexborNode) -> Iterator[str]:
    for child in node.iter(include_text=True):
        tag = child.tag or "-"
        if tag == "-text":
            yield child.text(deep=False)
        elif not tag.startswith("-") and tag not in TAGS_WITHOUT_TEXT and not _hidden(child):
            edge = "" if tag in TAGS_INSIDE_A_WORD else MAY_SPLIT_HERE if tag in TAGS_THAT_MAY_SPLIT_WORDS else "\n"
            yield edge
            yield from _visible_text(child)
            yield edge


def _hidden(node: LexborNode) -> bool:
    attributes = node.attributes
    style = re.sub(r"\s", "", attributes.get("style") or "").lower()
    closed = node.tag == "dialog" and "open" not in attributes
    if LINE_NUMBER_CLASS.search(attributes.get("class") or "") and re.fullmatch(r"[\d\s]*", node.text()):
        return True
    # Laravel has its samples twice in a row, once for each theme.
    if "data-theme" in attributes and node.prev and node.prev.text() == node.text():
        return True
    return closed or "hidden" in attributes or "display:none" in style or "visibility:hidden" in style


def _plain(markdown: str) -> str:
    text = PICTURE.sub(" ", markdown.replace("<br>", " "))
    return re.sub(r"\\(?=[^\w\s])", "", text).replace("^", " ")


def _lost_runs(page: list[str], made: list[str], missing: Counter[str]) -> list[list[str]]:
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


def _lost_lines_of_code(body: LexborNode, markdown: str) -> list[str]:
    for button in body.css("pre button"):
        # Supabase has names in its samples as buttons. The others copy the sample.
        if button.css_matches("code button"):
            button.unwrap()
        else:
            button.decompose()
    made = _squeezed(markdown)
    samples = ("".join(_visible_text(sample)) for sample in body.css("pre") if _is_shown(sample))
    lines = [line for sample in samples for line in sample.split("\n") if "[email\xa0protected]" not in line]
    return [line for line in lines if _squeezed(line).lstrip("0123456789") not in made]


def _is_shown(node: LexborNode | None) -> bool:
    while node is not None:
        if _hidden(node):
            return False
        node = node.parent
    return True


def _squeezed(text: str) -> str:
    return re.sub(r"[\s\\\x00-\x1f]+", "", text.translate(INVISIBLE_OR_SYNTAX))


type Rows = list[list[str]]


def _tables_with_moved_values(body: LexborNode, markdown: str) -> Iterator[str]:
    made = list(_pipe_tables(markdown))
    for table in body.css("table"):
        if table.css("table table, script, style, pre, select, [hidden], [style*=display]"):
            continue
        rows = _grid(table)
        values = {value for row in rows for value in row if value}
        # A page can repeat a table with more in it.
        same = max(made, key=lambda other: (len(values & set(chain(*other))), -len(set(chain(*other)))), default=[])
        shared = values & set(chain(*same))
        is_written_as_a_table = len(shared) >= 0.8 * len(values)
        if not is_written_as_a_table:
            continue
        want, got = _values_with_titles_and_labels(rows, shared), _values_with_titles_and_labels(same, shared)
        if (wrong := want - got).total() > max(TOLERATED_MOVED_VALUES, TOLERATED_MOVED_SHARE * want.total()):
            title, label, value = next(iter(wrong))
            yield f"moved: {wrong.total()} of {want.total()} values, such as {value} ({label}, {title})"


def _grid(table: LexborNode) -> Rows:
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
            text = "".join(_words("".join(_visible_text(cell)))).replace(MAY_SPLIT_HERE, "")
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


def _values_with_titles_and_labels(rows: Rows, shared: set[str]) -> Counter[tuple[str, str, str]]:
    rows = [[value if value in shared else "" for value in row] for row in rows]
    rows = [row for row in rows if len(set(filter(None, row))) > 1]
    different_columns = {column for column in zip_longest(*rows, fillvalue="") if any(column)}
    while rows and len(set(filter(None, rows[0]))) <= len(different_columns) / 2:
        del rows[0]
    return Counter(
        cell
        for row in rows[1:]
        for cell in {(title, next(filter(None, row)), value) for title, value in zip(rows[0], row, strict=False)}
        if cell[0] and cell[2]
    )
