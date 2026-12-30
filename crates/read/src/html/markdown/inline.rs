//! Text within a line: spaces, emphasis, links and code.

use super::outline::{Kind, Outline, Step, Walk};
use super::values::flat;
use std::ops::Range;

/// A paragraph with its Markdown. `\n` marks the line breaks of the page.
#[derive(Default)]
pub struct Paragraph {
    pub text: String,
    /// Links, images and code, in order. No line may end inside them.
    pub solid: Vec<Range<usize>>,
    /// Characters outside links.
    pub prose: usize,
}

enum Wrap {
    /// The mark that the page has, and how it's written here.
    Mark(&'static str, &'static str),
    Link(String),
}

struct Open {
    wrap: Wrap,
    /// Where the text inside starts. Unset until there is some.
    start: Option<usize>,
}

/// The ends of elements since the last text. Pieces of text that meet at a label often look separate on the screen.
#[derive(Default)]
struct Edge {
    left: bool,
    entered: bool,
    label: bool,
}

impl Edge {
    /// Whether two pieces that meet here without white space are different words or numbers.
    fn separates(&self, last: char, next: &str) -> bool {
        // Scripts without spaces between words need none here.
        let joins = |c: char| c.is_alphanumeric() && c < '\u{2e80}';
        let mut letters = next.chars();
        let (Some(first), second) = (letters.next(), letters.next()) else { return false };
        let ended = last.is_lowercase() || matches!(last, '.' | '!' | '?' | ')' | ':');
        let capitalised = first.is_uppercase() && second.is_some_and(char::is_lowercase);
        let new_word = ended && (capitalised || matches!(next, "I" | "A"));
        let two_elements = self.left && self.entered;
        let number = last.is_numeric() || first.is_numeric();
        self.label && joins(first) && (new_word || joins(last) && (two_elements || number))
    }
}

#[derive(Default)]
pub struct Inline {
    line: Paragraph,
    /// White space that goes before the next text.
    space: bool,
    open: Vec<Open>,
    /// Where the last closed mark started and which one it is, if nothing follows it yet.
    closed: Option<(usize, &'static str)>,
    /// Marks inside others of their kind. They change nothing.
    repeated: Vec<&'static str>,
    in_code: usize,
    code_start: Option<usize>,
    last: Option<char>,
    edge: Edge,
}

impl Inline {
    pub fn so_far(&self) -> &str {
        &self.line.text
    }

    fn starts_line(&self) -> bool {
        self.line.text.is_empty() || self.line.text.ends_with('\n')
    }

    /// Collapses white space and drops marks that only say where a word may break.
    pub fn text(&mut self, text: &str) {
        let invisible = |c: char| matches!(c, '\u{ad}' | '\u{200b}' | '\u{2060}' | '\u{feff}');
        for (at, word) in text.split(char::is_whitespace).enumerate() {
            self.space |= at > 0;
            for piece in word.split(invisible).filter(|piece| !piece.is_empty()) {
                self.word(piece);
            }
        }
    }

    /// Drops the white space at the end of the text so far.
    pub fn attach(&mut self, text: &str) {
        self.space = false;
        self.text(text);
    }

    /// Finished Markdown that stays on one line.
    pub fn solid(&mut self, markdown: &str) {
        self.end_code();
        self.begin("");
        self.push_solid(markdown);
        self.last = None;
    }

    /// A line of code with its spaces.
    pub fn code_line(&mut self, line: &str) {
        if !line.trim().is_empty() {
            self.solid(&code(line.trim_end()));
        }
    }

    /// Text raised or lowered against the text before it.
    pub fn script(&mut self, text: &str, raised: bool) {
        let text = flat(text);
        if text.is_empty() {
            return;
        }
        let before = if self.space { None } else { self.last };
        let written = script(before, &text, raised);
        self.last = None;
        self.word(&written);
    }

    /// Enters something that looks separate from its neighbours.
    pub fn enter_label(&mut self) {
        (self.edge.entered, self.edge.label) = (true, true);
    }

    pub fn leave_label(&mut self) {
        (self.edge.left, self.edge.label) = (true, true);
    }

    pub fn open_mark(&mut self, mark: &'static str) {
        self.edge.entered = true;
        let is_open = |open: &Open| matches!(open.wrap, Wrap::Mark(kind, _) if kind == mark);
        if self.in_code > 0 {
            // Code has no marks inside.
        } else if self.open.iter().any(is_open) {
            self.repeated.push(mark);
        } else {
            self.open.push(Open { wrap: Wrap::Mark(mark, mark), start: None });
        }
    }

    pub fn close_mark(&mut self, mark: &'static str) {
        self.edge.left = true;
        if self.in_code == 0 && self.repeated.pop_if(|last| *last == mark).is_none() {
            self.close();
        }
    }

    pub fn open_link(&mut self, address: &str) {
        self.end_code();
        self.open.push(Open { wrap: Wrap::Link(address.to_owned()), start: None });
    }

    pub fn close_link(&mut self) {
        self.end_code();
        self.close();
    }

    pub fn open_code(&mut self) {
        self.in_code += 1;
    }

    pub fn close_code(&mut self) {
        self.end_code();
        self.in_code -= 1;
    }

    fn close(&mut self) {
        if let Some(open) = self.open.pop() {
            self.finish(&open);
        }
    }

    pub fn line_break(&mut self) {
        let in_link = self.open.iter().any(|open| matches!(open.wrap, Wrap::Link(_)) && open.start.is_some());
        if in_link || self.starts_line() {
            self.space = true;
            return;
        }
        self.end_code();
        self.line.text.push('\n');
        self.space = false;
        self.closed = None;
        self.last = None;
    }

    /// The paragraph so far. Open marks and links go on in the next one.
    pub fn take(&mut self) -> Option<Paragraph> {
        self.end_code();
        let mut open = std::mem::take(&mut self.open);
        for open in open.iter_mut().rev() {
            self.finish(open);
            open.start = None;
        }
        let line = std::mem::take(&mut self.line);
        let repeated = std::mem::take(&mut self.repeated);
        *self = Self { open, repeated, in_code: self.in_code, ..Self::default() };
        (!line.text.trim().is_empty()).then_some(line)
    }

    fn word(&mut self, word: &str) {
        self.begin(word);
        if self.in_code > 0 && self.code_start.is_none() {
            if self.line.text.ends_with('`') {
                self.line.text.push(' ');
            }
            self.code_start = Some(self.line.text.len());
        }
        self.line.text.push_str(word);
        if !self.in_link() {
            self.line.prose += word.chars().count();
        }
        self.last = word.chars().next_back();
    }

    /// Writes the space and the opening marks that come before `next`.
    fn begin(&mut self, next: &str) {
        let edge = std::mem::take(&mut self.edge);
        self.space |= self.last.is_some_and(|last| edge.separates(last, next));
        if std::mem::take(&mut self.space) && !self.starts_line() {
            self.line.text.push(' ');
            self.line.prose += usize::from(!self.in_link());
            self.closed = None;
        }
        if self.code_start.is_some() {
            return;
        }
        for open in self.open.iter_mut().filter(|open| open.start.is_none()) {
            match &mut open.wrap {
                Wrap::Mark(_, mark) => {
                    match self.closed.take() {
                        // The same emphasis goes on.
                        Some((start, closed)) if closed == *mark => {
                            self.line.text.truncate(self.line.text.len() - mark.len());
                            open.start = Some(start);
                            continue;
                        }
                        Some((_, closed)) if closed.starts_with('*') && *mark == "*" => *mark = "_",
                        Some((_, closed)) if closed.starts_with('*') && *mark == "**" => *mark = "__",
                        _ => {}
                    }
                    self.line.text.push_str(mark);
                }
                Wrap::Link(_) => self.line.text.push('['),
            }
            open.start = Some(self.line.text.len());
        }
        self.closed = None;
    }

    fn finish(&mut self, open: &Open) {
        let Some(start) = open.start else { return };
        match &open.wrap {
            Wrap::Mark(_, mark) if self.starts_line() => {
                self.line.text.pop();
                self.line.text.extend([mark, "\n"]);
            }
            Wrap::Mark(_, mark) => {
                self.line.text.push_str(mark);
                self.closed = Some((start, mark));
            }
            Wrap::Link(address) => {
                let text = self.line.text.split_off(start);
                self.line.text.pop();
                let start = self.line.text.len();
                while self.line.solid.pop_if(|range| range.start > start).is_some() {}
                self.push_solid(&link(&text, address));
            }
        }
    }

    fn end_code(&mut self) {
        if let Some(start) = self.code_start.take() {
            let text = self.line.text.split_off(start);
            self.push_solid(&code(&text));
        }
    }

    fn push_solid(&mut self, markdown: &str) {
        let start = self.line.text.len();
        self.line.text.push_str(markdown);
        self.line.solid.push(start..self.line.text.len());
        self.closed = None;
    }

    fn in_link(&self) -> bool {
        self.open.iter().any(|open| matches!(open.wrap, Wrap::Link(_)))
    }
}

/// `[text](address)`, or `<address>` if the text is the same.
pub fn link(text: &str, address: &str) -> String {
    if text == address {
        return format!("<{address}>");
    }
    let mut depth = 0_i32;
    let balanced = text.chars().all(|c| {
        depth += i32::from(c == '[') - i32::from(c == ']');
        depth >= 0
    }) && depth == 0;
    if balanced {
        return format!("[{text}]({address})");
    }
    format!("[{}]({address})", text.replace('[', "\\[").replace(']', "\\]"))
}

/// Uses a longer row of backticks than any inside.
pub fn code(text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest + 1);
    let space = if text.starts_with('`') || text.ends_with('`') { " " } else { "" };
    format!("{fence}{space}{text}{space}{fence}")
}

/// `10⁶`, `x^n`, `H₂O`, `V_max`, `5th`.
fn script(before: Option<char>, text: &str, raised: bool) -> String {
    let small = |c: char| {
        let (up, down) = match c {
            '0' => ('⁰', '₀'),
            '1' => ('¹', '₁'),
            '2' => ('²', '₂'),
            '3' => ('³', '₃'),
            '4' => ('⁴', '₄'),
            '5' => ('⁵', '₅'),
            '6' => ('⁶', '₆'),
            '7' => ('⁷', '₇'),
            '8' => ('⁸', '₈'),
            '9' => ('⁹', '₉'),
            '+' => ('⁺', '₊'),
            '-' | '−' => ('⁻', '₋'),
            '=' => ('⁼', '₌'),
            _ => return None,
        };
        Some(if raised { up } else { down })
    };
    if !before.is_some_and(|c| c.is_alphanumeric() || matches!(c, ')' | ']' | '}')) {
        return text.to_owned();
    }
    if text.chars().any(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '−'))
        && let Some(text) = text.chars().map(small).collect()
    {
        return text;
    }
    // Endings such as the one of `5th` and notes such as `[1]` or `*`.
    let ending = before.is_some_and(|c| c.is_ascii_digit()) && text.chars().all(char::is_alphabetic);
    if ending && raised || !text.starts_with(char::is_alphanumeric) {
        return text.to_owned();
    }
    let sign = if raised { '^' } else { '_' };
    if text.chars().all(char::is_alphanumeric) { format!("{sign}{text}") } else { format!("{sign}({text})") }
}

/// Writes what can occur in the middle of a line. False if the node is a block.
pub fn write(line: &mut Inline, outline: &Outline, walk: &mut Walk<'_>, step: &Step) -> bool {
    match step {
        Step::Enter(node) => match &outline.nodes[*node].kind {
            Kind::Text(text) => line.text(text),
            Kind::Solid(markdown) => line.solid(markdown),
            Kind::Label => line.enter_label(),
            Kind::Mark(mark) => line.open_mark(mark),
            Kind::Link(address) => {
                line.enter_label();
                line.open_link(address);
            }
            Kind::Code => {
                line.enter_label();
                line.open_code();
            }
            kind @ (Kind::Raised | Kind::Lowered) => {
                if let Some(text) = outline.plain(*node) {
                    line.script(&text, matches!(kind, Kind::Raised));
                    walk.pass();
                }
            }
            _ => return false,
        },
        Step::Leave(node) => match &outline.nodes[*node].kind {
            Kind::Text(_) | Kind::Solid(_) | Kind::Raised | Kind::Lowered => {}
            Kind::Label => line.leave_label(),
            Kind::Mark(mark) => line.close_mark(mark),
            Kind::Link(_) => {
                line.close_link();
                line.leave_label();
            }
            Kind::Code => {
                line.close_code();
                line.leave_label();
            }
            _ => return false,
        },
    }
    true
}

/// Everything in a node as one line, with `join` where the page starts another.
pub fn one_line(outline: &Outline, node: usize, join: &str) -> String {
    let mut line = Inline::default();
    let mut walk = Walk::new(outline, node + 1..outline.nodes[node].end);
    while let Some(step) = walk.next() {
        if write(&mut line, outline, &mut walk, &step) {
            continue;
        }
        match step {
            Step::Enter(node) => match &outline.nodes[node].kind {
                Kind::LinkedBlocks(address) => line.open_link(address),
                Kind::Cell { .. } => {}
                Kind::Item(marker) => {
                    line.line_break();
                    if marker != "- " {
                        line.text(marker);
                    }
                }
                Kind::Preformatted { text, .. } => {
                    for code in text.lines() {
                        line.line_break();
                        line.code_line(code);
                    }
                }
                _ => line.line_break(),
            },
            Step::Leave(node) => match &outline.nodes[node].kind {
                Kind::LinkedBlocks(_) => line.close_link(),
                Kind::Cell { .. } => {
                    let next = outline.nodes.get(outline.nodes[node].end);
                    if next.is_some_and(|next| matches!(next.kind, Kind::Cell { .. })) {
                        line.text(" | ");
                    }
                }
                _ => line.line_break(),
            },
        }
    }
    let line = line.take().unwrap_or_default();
    line.text.split('\n').map(str::trim).filter(|part| !part.is_empty()).collect::<Vec<_>>().join(join)
}

/// The content of a table cell.
pub fn cell(outline: &Outline, node: usize) -> String {
    one_line(outline, node, "<br>").replace('|', "\\|")
}
