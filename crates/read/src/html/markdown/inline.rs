use super::outline::{Kind, Mark, Outline, Step, Walk};
use super::values::flat;
use katik_core::matching::{FIRST_UNSPACED, is_invisible};
use std::ops::Range;

#[derive(Default)]
pub struct Paragraph {
    pub text: String,
    pub unbreakable: Vec<Range<usize>>,
    pub characters_outside_links: usize,
}

enum Wrap {
    Mark { mark: Mark, written: &'static str },
    Link(String),
}

struct Open {
    wrap: Wrap,
    text_start: Option<usize>,
}

#[derive(Clone, Copy)]
struct ClosedMark {
    text_start: usize,
    written: &'static str,
}

struct EndedCode {
    range: Range<usize>,
    text: String,
}

#[derive(Default)]
struct Edge {
    left_element: bool,
    entered_element: bool,
    looks_separate: bool,
}

impl Edge {
    fn separates(&self, last: char, next: &str) -> bool {
        let joins = |c: char| c.is_alphanumeric() && c < FIRST_UNSPACED;
        let mut letters = next.chars();
        let (Some(first), second) = (letters.next(), letters.next()) else { return false };
        let ended = last.is_lowercase() || matches!(last, '.' | '!' | '?' | ')' | ':');
        let capitalised = first.is_uppercase() && second.is_some_and(char::is_lowercase);
        let new_word = ended && (capitalised || matches!(next, "I" | "A"));
        let two_elements = self.left_element && self.entered_element;
        let number = last.is_numeric() || first.is_numeric();
        self.looks_separate && joins(first) && (new_word || joins(last) && (two_elements || number))
    }
}

#[derive(Default)]
pub struct Inline {
    line: Paragraph,
    space_due: bool,
    open: Vec<Open>,
    just_closed: Option<ClosedMark>,
    repeated_marks: Vec<Mark>,
    code_depth: usize,
    code_start: Option<usize>,
    ended_code: Option<EndedCode>,
    last_character: Option<char>,
    edge: Edge,
}

impl Inline {
    pub fn so_far(&self) -> &str {
        &self.line.text
    }

    fn starts_line(&self) -> bool {
        self.line.text.is_empty() || self.line.text.ends_with('\n')
    }

    pub fn text(&mut self, text: &str) {
        for (at, word) in text.split(char::is_whitespace).enumerate() {
            self.space_due |= at > 0;
            for piece in word.split(is_invisible).filter(|piece| !piece.is_empty()) {
                self.word(piece);
            }
        }
        let no_sentence_ended = starts_name(text) || self.code_depth > 0 && text.ends_with('.');
        if no_sentence_ended {
            self.last_character = None;
        }
    }

    pub fn attach(&mut self, text: &str) {
        self.space_due = false;
        self.text(text);
    }

    fn finished_markdown(&mut self, markdown: &str) {
        self.end_code();
        self.begin("");
        self.push_unbreakable(markdown);
        self.last_character = None;
    }

    fn script(&mut self, text: &str, raised: bool) {
        let word = flat(text);
        if word.is_empty() {
            return;
        }
        let before = if self.space_due { None } else { self.last_character };
        let written = script(before, &word, raised);
        self.last_character = None;
        self.word(&written);
        self.space_due = text.ends_with(char::is_whitespace);
    }

    fn enter_separate(&mut self) {
        (self.edge.entered_element, self.edge.looks_separate) = (true, true);
    }

    fn leave_separate(&mut self) {
        (self.edge.left_element, self.edge.looks_separate) = (true, true);
    }

    fn open_mark(&mut self, mark: Mark) {
        self.edge.entered_element = true;
        let is_open = |open: &Open| matches!(open.wrap, Wrap::Mark { mark: other, .. } if other == mark);
        if self.code_depth > 0 {
            // Code has no marks inside.
        } else if self.open.iter().any(is_open) {
            self.repeated_marks.push(mark);
        } else {
            self.open.push(Open { wrap: Wrap::Mark { mark, written: mark.markdown() }, text_start: None });
        }
    }

    fn close_mark(&mut self, mark: Mark) {
        self.edge.left_element = true;
        if self.code_depth == 0 && self.repeated_marks.pop_if(|last| *last == mark).is_none() {
            self.close();
        }
    }

    fn open_link(&mut self, address: &str) {
        self.end_code();
        self.open.push(Open { wrap: Wrap::Link(address.to_owned()), text_start: None });
    }

    fn close_link(&mut self) {
        self.end_code();
        self.close();
    }

    fn close(&mut self) {
        if let Some(mut open) = self.open.pop() {
            self.finish(&mut open);
        }
    }

    pub fn line_break(&mut self) {
        let in_link = self.open.iter().any(|open| matches!(open.wrap, Wrap::Link(_)) && open.text_start.is_some());
        if in_link || self.starts_line() {
            self.space_due = true;
            return;
        }
        self.end_code();
        self.line.text.push('\n');
        self.space_due = false;
        self.just_closed = None;
        self.last_character = None;
    }

    pub fn take(&mut self) -> Option<Paragraph> {
        self.end_code();
        let mut open = std::mem::take(&mut self.open);
        for open in open.iter_mut().rev() {
            self.finish(open);
        }
        let line = std::mem::take(&mut self.line);
        let repeated_marks = std::mem::take(&mut self.repeated_marks);
        *self = Self { open, repeated_marks, code_depth: self.code_depth, ..Self::default() };
        (!line.text.trim().is_empty()).then_some(line)
    }

    fn word(&mut self, word: &str) {
        self.begin(word);
        if self.code_depth > 0 && self.code_start.is_none() {
            self.start_code();
        }
        let in_mark = self.code_depth == 0 && self.open.iter().any(|open| matches!(open.wrap, Wrap::Mark { .. }));
        if in_mark {
            self.line.text.push_str(&word.replace('*', "\\*"));
        } else {
            self.line.text.push_str(word);
        }
        if !self.in_link() {
            self.line.characters_outside_links += word.chars().count();
        }
        self.last_character = word.chars().next_back();
    }

    /// Goes on with the code right before it, as in `<code>Type=</code><code>exec</code>`.
    fn start_code(&mut self) {
        let end = self.line.text.len();
        if let Some(before) = self.ended_code.take().filter(|before| before.range.end == end) {
            self.line.unbreakable.pop();
            self.line.text.replace_range(before.range.clone(), &before.text);
            self.code_start = Some(before.range.start);
            return;
        }
        if self.line.text.ends_with('`') {
            self.line.text.push(' ');
        }
        self.code_start = Some(self.line.text.len());
    }

    fn begin(&mut self, next: &str) {
        let edge = std::mem::take(&mut self.edge);
        self.space_due |= self.last_character.is_some_and(|last| edge.separates(last, next));
        if std::mem::take(&mut self.space_due) && !self.starts_line() {
            self.line.text.push(' ');
            self.line.characters_outside_links += usize::from(!self.in_link());
            self.just_closed = None;
        }
        if self.code_start.is_some() {
            return;
        }
        for open in self.open.iter_mut().filter(|open| open.text_start.is_none()) {
            let just_closed = self.just_closed.take();
            match &mut open.wrap {
                Wrap::Mark { mark, written } => {
                    if let Some(same_emphasis) = just_closed.filter(|closed| closed.written == *written) {
                        self.line.text.truncate(self.line.text.len() - written.len());
                        open.text_start = Some(same_emphasis.text_start);
                        continue;
                    }
                    if just_closed.is_some_and(|closed| closed.written.starts_with('*')) {
                        *written = mark.markdown_beside_asterisks();
                    }
                    self.line.text.push_str(written);
                }
                Wrap::Link(_) => self.line.text.push('['),
            }
            open.text_start = Some(self.line.text.len());
        }
        self.just_closed = None;
    }

    fn finish(&mut self, open: &mut Open) {
        let Some(text_start) = open.text_start.take() else { return };
        match &open.wrap {
            Wrap::Mark { written, .. } if self.starts_line() => {
                self.line.text.pop();
                self.line.text.extend([written, "\n"]);
            }
            Wrap::Mark { written, .. } => {
                self.line.text.push_str(written);
                self.just_closed = Some(ClosedMark { text_start, written });
            }
            Wrap::Link(address) => {
                let text = self.line.text.split_off(text_start);
                self.line.text.pop();
                let start = self.line.text.len();
                while self.line.unbreakable.pop_if(|range| range.start > start).is_some() {}
                self.push_unbreakable(&link(&text, address));
            }
        }
    }

    fn end_code(&mut self) {
        if let Some(start) = self.code_start.take() {
            let text = self.line.text.split_off(start);
            self.push_unbreakable(&code(&text));
            self.ended_code = Some(EndedCode { range: start..self.line.text.len(), text });
        }
    }

    fn push_unbreakable(&mut self, markdown: &str) {
        let start = self.line.text.len();
        self.line.text.push_str(markdown);
        self.line.unbreakable.push(start..self.line.text.len());
        self.just_closed = None;
    }

    fn in_link(&self) -> bool {
        self.open.iter().any(|open| matches!(open.wrap, Wrap::Link(_)))
    }
}

pub fn link(text: &str, address: &str) -> String {
    if text == address {
        format!("<{address}>")
    } else if is_balanced(text, '[', ']') {
        format!("[{text}]({address})")
    } else {
        format!("[{}]({address})", text.replace('[', "\\[").replace(']', "\\]"))
    }
}

pub fn is_balanced(text: &str, open: char, close: char) -> bool {
    let mut depth = 0;
    let closes_only_open_ones = text.chars().all(|c| {
        depth += i32::from(c == open) - i32::from(c == close);
        depth >= 0
    });
    closes_only_open_ones && depth == 0
}

/// Does the text end with the first part of a name, as in `asyncio.Task`, `java.util.Map` or `Self::Item`? A sentence
/// ends after several words, an initial or a number.
fn starts_name(text: &str) -> bool {
    let word = text.rsplit(char::is_whitespace).next().unwrap_or_default();
    let is_alone = word.len() == text.trim_start().len();
    let is_part = |part: &str| part.len() > 1 && part.starts_with(|c: char| c.is_ascii_lowercase());
    let is_name = |name: &str| (is_alone || name.contains('.')) && name.split('.').all(is_part);
    word.ends_with("::") || word.strip_suffix('.').is_some_and(is_name)
}

fn code(text: &str) -> String {
    let fence = crate::fence(text, 1);
    let space = if text.starts_with('`') || text.ends_with('`') { " " } else { "" };
    format!("{fence}{space}{text}{space}{fence}")
}

/// Without `o` and `a`, which after a number are mostly degrees and notes.
const ORDINAL_ENDINGS: [&str; 13] = ["st", "nd", "rd", "th", "ths", "e", "er", "re", "ère", "ere", "ème", "ste", "de"];

fn script(before: Option<char>, text: &str, raised: bool) -> String {
    const PLAIN: &str = "0123456789+-−";
    let (small, sign) = if raised {
        ("⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁻", '^')
    } else {
        ("₀₁₂₃₄₅₆₇₈₉₊₋₋", '_')
    };
    if !before.is_some_and(|c| c.is_alphanumeric() || matches!(c, ')' | ']' | '}')) {
        return text.to_owned();
    }
    let shrink = |c: char| PLAIN.chars().zip(small.chars()).find(|(plain, _)| *plain == c).map(|(_, small)| small);
    if let Some(text) = text.chars().map(shrink).collect() {
        return text;
    }
    let is_ordinal_ending =
        raised && before.is_some_and(|c| c.is_ascii_digit()) && ORDINAL_ENDINGS.contains(&text.to_lowercase().as_str());
    let is_note = !text.starts_with(char::is_alphanumeric);
    if is_ordinal_ending || is_note {
        return text.to_owned();
    }
    if text.chars().all(char::is_alphanumeric) { format!("{sign}{text}") } else { format!("{sign}({text})") }
}

pub fn write_if_inline(line: &mut Inline, outline: &Outline, walk: &mut Walk<'_>, step: &Step) -> bool {
    match step {
        Step::Enter(node) => match &outline.nodes[*node].kind {
            Kind::Text(text) => line.text(text),
            Kind::FinishedMarkdown(markdown) => line.finished_markdown(markdown),
            Kind::LinkedPicture(address) => {
                line.text(" ");
                line.finished_markdown(&link("", address));
                line.text(" ");
            }
            Kind::Separate => line.enter_separate(),
            Kind::Mark(mark) => line.open_mark(*mark),
            Kind::Link(address) => {
                line.enter_separate();
                line.open_link(address);
            }
            Kind::Code => {
                line.enter_separate();
                line.code_depth += 1;
            }
            Kind::Script { raised } => {
                if let Some(text) = outline.unformatted_text(*node) {
                    line.script(&text, *raised);
                    walk.skip_subtree();
                }
            }
            _ => return false,
        },
        Step::Leave(node) => match &outline.nodes[*node].kind {
            Kind::Text(_) | Kind::FinishedMarkdown(_) | Kind::LinkedPicture(_) | Kind::Script { .. } => {}
            Kind::Separate => line.leave_separate(),
            Kind::Mark(mark) => line.close_mark(*mark),
            Kind::Link(_) => {
                line.close_link();
                line.leave_separate();
            }
            Kind::Code => {
                line.code_depth -= 1;
                if line.code_depth == 0 {
                    line.end_code();
                }
                line.leave_separate();
            }
            _ => return false,
        },
    }
    true
}

pub fn one_line(outline: &Outline, node: usize, join: &str) -> String {
    let mut line = Inline::default();
    let mut walk = Walk::new(outline, node + 1..outline.nodes[node].subtree_end);
    while let Some(step) = walk.next() {
        if write_if_inline(&mut line, outline, &mut walk, &step) {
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
                    for text in text.lines().map(str::trim_end).filter(|text| !text.is_empty()) {
                        line.line_break();
                        line.finished_markdown(&code(text));
                    }
                }
                _ => line.line_break(),
            },
            Step::Leave(node) => match &outline.nodes[node].kind {
                Kind::LinkedBlocks(_) => line.close_link(),
                Kind::Cell { .. } => {
                    let next = outline.nodes.get(outline.nodes[node].subtree_end);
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

pub fn cell(outline: &Outline, node: usize) -> String {
    one_line(outline, node, "<br>").replace('|', "\\|")
}
