import re
import unicodedata
from collections import Counter, defaultdict
from collections.abc import Callable, Iterator
from dataclasses import dataclass
from itertools import chain, pairwise, zip_longest
from string import ascii_letters

from selectolax.lexbor import LexborHTMLParser, LexborNode

TAGS_WITHOUT_TEXT = set(
    "audio canvas datalist desc head iframe input math metadata noframes object rp script select style "
    "svg template textarea title video".split()
)
TAGS_INSIDE_A_WORD = set("b big del em font i ins mark nobr rb rt ruby s small strike strong u wbr".split())
TAGS_THAT_MAY_SPLIT_WORDS = set(
    "a abbr acronym bdi bdo cite code data dfn kbd label q samp span sub sup time tt var".split()
)
TAGS_ON_THEIR_OWN_LINE = set("br center details div h1 h2 h3 h4 h5 h6 li ol p pre section summary table tr ul".split())
# React replaces what follows such a template once the rest of the page has arrived.
NEVER_OR_BRIEFLY_SHOWN = re.compile(r'(?is)<noscript\b.*?</noscript>|<template id="B:[^>]*></template>.*?<!--/\$-->')
LINE_NUMBER_CLASS = re.compile(r"(?i)(?:^|[\s-])(?:ln|lnt|lines|line-?nos?|line-?numbers?)(?:\s|$)")
# Some open when the mouse is over a name in a sample. The others are closed menus and tips, the names of GitHub's files
# once more for small screens, and the file names that Google has in its samples.
BESIDE_THE_TEXT = (
    "pre .twoslash-popover[aria-hidden=true], pre [class=twoslash-hover] > .twoslash-popup-container, "
    "pre .v-popper__popper--hidden, pre [data-component=Tooltip], .fragment .ttc, "
    "details-menu, nav details:not([open]) > :not(summary), header details:not([open]) > :not(summary), "
    "details[class*=tooltip i]:not([open]) > :not(summary), details[class*=popover i]:not([open]) > :not(summary), "
    ".react-directory-row-name-cell-small-screen, pre div.nocode"
)
SHOWING_CLASSES = "block inline inline-block flex inline-flex grid table table-row table-cell contents".split()
# In names such as "token-line" and "CodeLines".
LINE_CLASS = re.compile(r"\s*\S*(?:(?<![a-zA-Z])l|L)ine")
MAY_SPLIT_HERE = "\0"
NAME_WITH_COLONS = re.compile(rf"\b\w++(?:{MAY_SPLIT_HERE}*::{MAY_SPLIT_HERE}*\w++)+")
INVISIBLE = dict.fromkeys([*range(0x80, 0xA0), 0xAD, *range(0x200B, 0x2010), 0x2060, 0xFEFF])
INVISIBLE_OR_SYNTAX = INVISIBLE | dict.fromkeys(b"*~`")
INVISIBLE_IN_CODE = INVISIBLE | dict.fromkeys([*range(9), *range(11, 32)]) | dict.fromkeys([0x0C, 0xA0], " ")
ADDRESS = r"\((?:[^()\s]|\((?:[^()\s]|\([^()\s]*\))*\))*\)"
PICTURE = re.compile(rf"!\[(?:[^\]\\]|\\.)*\]{ADDRESS}")
LINK = re.compile(rf"\]{ADDRESS}")
INLINE_CODE = re.compile(r"(?<!`)(`+)(?!`)(.*?)(?<!`)\1(?!`)")
# Such as `asyncio.Task`, which entries of a reference often have as their id.
DOTTED_NAME = re.compile(r"[A-Za-z_]\w*(?:\.\w+)+")
FENCED = re.compile(r"(?ms)^[ >]*(?:(?:[-+*]|\d+\.) +)*(`{3,})[^\n`]*\n(.*?)^([ >]*)\1$")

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
    for part in body.css(BESIDE_THE_TEXT):
        part.decompose()
    made = _words(_plain(markdown))
    known = set(made)
    page: list[str] = []
    text = "".join(_visible_text(body, _between_words))
    for chunk in _words(text):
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
    if split := _split_names(body, text, markdown):
        problems.append(f"split: {len(split)} names, such as {split[0]}")
    if lost := _lost_lines_of_code(body, markdown):
        problems.append(f"lost code: {len(lost)} lines, such as {lost[0]}")
    return Comparison(len(page), missing.total(), problems)


def _words(text: str) -> list[str]:
    # Some pages show Markdown as their text.
    text = LINK.sub("] ", text)
    text = unicodedata.normalize("NFKC", text.translate(INVISIBLE_OR_SYNTAX)).lower()
    return re.findall(rf"[^\W_]+(?:{MAY_SPLIT_HERE}+[^\W_]+)*", text)


def _visible_text(node: LexborNode, edge: Callable[[str], str]) -> Iterator[str]:
    for child in node.iter(include_text=True):
        tag = child.tag or "-"
        if tag == "-text":
            yield child.text(deep=False)
        elif not tag.startswith("-") and tag not in TAGS_WITHOUT_TEXT and not _hidden(child):
            yield edge(tag)
            yield from _visible_text(child, edge)
            yield edge(tag)


def _between_words(tag: str) -> str:
    return "" if tag in TAGS_INSIDE_A_WORD else MAY_SPLIT_HERE if tag in TAGS_THAT_MAY_SPLIT_WORDS else "\n"


def _between_lines(tag: str) -> str:
    return "\n" if tag in TAGS_ON_THEIR_OWN_LINE else ""


def _hidden(node: LexborNode) -> bool:
    attributes = node.attributes
    style = re.sub(r"\s", "", attributes.get("style") or "").lower()
    closed = node.tag == "dialog" and "open" not in attributes
    if _is_line_number(node):
        return True
    # Laravel has its samples twice in a row, once for each theme.
    if "data-theme" in attributes and node.prev and node.prev.text() == node.text():
        return True
    by_attribute = "hidden" in attributes or "inert" in attributes
    return closed or by_attribute or "display:none" in style or "visibility:hidden" in style or _hidden_by_class(node)


def _hidden_by_class(node: LexborNode) -> bool:
    """On a wide screen, as by `hidden`, `d-none` and `md:hidden`, but not by `hidden md:block`."""
    classes = set(re.sub(r"\b(?:tw|gl)-", "", node.attributes.get("class") or "").split())
    hidden = False
    for width in ["", "sm", "md", "lg", "xl"]:
        tailwind, bootstrap = (f"{width}:", f"d-{width}-") if width else ("", "d-")
        if classes & {f"{tailwind}hidden", f"{bootstrap}none"}:
            hidden = True
        elif classes & {start + display for start in (tailwind, bootstrap) for display in SHOWING_CLASSES}:
            hidden = False
    return hidden


def _is_line_number(node: LexborNode) -> bool:
    if LINE_NUMBER_CLASS.search(node.attributes.get("class") or ""):
        return re.fullmatch(r"[\d\s]*", node.text()) is not None
    number = (node.attributes.get("id") or "").lstrip(ascii_letters)
    return number.isdecimal() and node.text().strip() == number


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


def _split_names(body: LexborNode, text: str, markdown: str) -> list[str]:
    entries = ((node.attributes.get("id") or "", node) for node in body.css("[id]"))
    names = {name for name, entry in entries if DOTTED_NAME.fullmatch(name) and name in entry.text()}
    names.update(name.replace(MAY_SPLIT_HERE, "") for name in NAME_WITH_COLONS.findall(text))
    made = _plain(LINK.sub("", markdown).replace("[", "")).translate(INVISIBLE_OR_SYNTAX)
    spaced = {name: re.sub(r"(\.|::)", r"\\\1\\s*", name) for name in names if name not in made}
    return [name for name, pattern in spaced.items() if re.search(pattern, made)]


def _lost_lines_of_code(body: LexborNode, markdown: str) -> list[str]:
    for button in body.css("pre button"):
        # Supabase has names in its samples as buttons. The others copy the sample.
        if button.css_matches("code button"):
            button.unwrap()
        else:
            button.decompose()
    # Vue has the names it explains in blocks.
    for name in body.css("pre .v-popper"):
        name.unwrap()
    # Some sites leave the breaks between lines to their style.
    for line in body.css("pre span + span"):
        if _is_line(line) and _is_line(line.prev):
            line.insert_before("\n")
    made = set(_lines_of_code(markdown))
    doxygen = (sample for sample in body.css(".fragment") if sample.css_first(".line"))
    samples = (sample for sample in chain(body.css("pre"), doxygen) if _is_shown(sample))
    texts = ("".join(_visible_text(sample, _between_lines)) for sample in samples)
    lines = [_line(line) for text in texts for line in text.split("\n") if "[email\xa0protected]" not in line]
    return [line for line in lines if line and line not in made]


def _is_line(node: LexborNode | None) -> bool:
    return node is not None and bool(LINE_CLASS.match(node.attributes.get("class") or ""))


def _lines_of_code(markdown: str) -> Iterator[str]:
    for _, code, indent in FENCED.findall(markdown):
        yield from (_line(line.removeprefix(indent)) for line in code.split("\n"))
    # As in the cells of a table.
    for _, code in INLINE_CODE.findall(markdown):
        is_padded = code.startswith(" `") or code.endswith("` ")
        yield _line((code[1:-1] if is_padded else code).replace("\\|", "|"))


def _line(text: str) -> str:
    return text.translate(INVISIBLE_IN_CODE).rstrip()


def _is_shown(node: LexborNode | None) -> bool:
    while node is not None:
        if _hidden(node):
            return False
        node = node.parent
    return True


type Rows = list[list[str]]
type Places = Counter[tuple[str, str, str]]


def _tables_with_moved_values(body: LexborNode, markdown: str) -> Iterator[str]:
    # Katik explains an abbreviation after its first mention.
    for name in body.css("abbr[title], acronym[title]"):
        markdown = markdown.replace(f" ({name.attributes['title']})", "", 1)
    made = [(rows, set(chain(*rows))) for rows in _pipe_tables(markdown)]
    for table in body.css("table"):
        if table.css("table table, script, style, pre, select, [style*=display]") or any(map(_hidden, table.css("*"))):
            continue
        rows = _grid(table)
        values = {value for row in rows for value in row if value}
        most = max((len(values & others) for _, others in made), default=0)
        is_written_as_a_table = values and most >= 0.8 * len(values)
        if not is_written_as_a_table:
            continue
        # Several tables of a page can have the same values.
        alike = ((other, values & others) for other, others in made if len(values & others) == most)
        want, wrong = min((_moved_values(rows, *pair) for pair in alike), key=lambda found: found[1].total())
        if wrong.total() > max(TOLERATED_MOVED_VALUES, TOLERATED_MOVED_SHARE * want.total()):
            title, label, value = next(iter(wrong))
            yield f"moved: {wrong.total()} of {want.total()} values, such as {value} ({label}, {title})"


def _moved_values(page: Rows, made: Rows, shared: set[str]) -> tuple[Places, Places]:
    want, got = (_values_with_titles_and_labels(rows, shared) for rows in (page, made))
    return want, want - got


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
            text = "".join(_words("".join(_visible_text(cell, _between_words)))).replace(MAY_SPLIT_HERE, "")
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


def _values_with_titles_and_labels(rows: Rows, shared: set[str]) -> Places:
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
