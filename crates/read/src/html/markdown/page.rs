//! Puts blocks on lines.

use super::inline::{self, Inline};
use super::outline::{Kind, Outline, RUNNING, Step, Walk};
use super::{sentences, table};
use std::borrow::Cow;

/// Lists and quotes nested deeper look like the last of these levels.
const DEEPEST: usize = 16;
/// Text that merged cells may repeat on a page, in bytes.
const REPEATS: usize = 1 << 20;
/// Cells up to this length share a line when their table is only layout.
const SHORT_CELL: usize = 200;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Gap {
    /// The next line.
    Line,
    /// The next line, or an empty line if one side is running text.
    Block,
    /// An empty line, except between two links.
    Paragraph,
    /// An empty line.
    Section,
}

enum Context {
    Quote,
    /// The marker is still unwritten if it's set. Later lines get spaces.
    Indent {
        marker: Option<String>,
        width: usize,
    },
}

/// A link around blocks goes on their heading, or on their first line if they have none.
struct BlockLink {
    address: String,
    on_heading: bool,
}

pub struct Page {
    text: String,
    line: Inline,
    contexts: Vec<Context>,
    /// Contexts deeper than `DEEPEST`.
    buried: usize,
    /// Contexts that have lasted since the last line.
    lasting: usize,
    gap: Gap,
    /// How much of the last lines was outside links.
    last_prose: usize,
    after_heading: bool,
    /// Text of a term that its definition may join.
    term: bool,
    /// Length of the line that the next block continues, after a term.
    joined: Option<usize>,
    link: Option<BlockLink>,
    repeats: usize,
}

impl Page {
    pub fn new() -> Self {
        Self {
            text: String::new(),
            line: Inline::default(),
            contexts: Vec::new(),
            buried: 0,
            lasting: 0,
            gap: Gap::Line,
            last_prose: 0,
            after_heading: false,
            term: false,
            joined: None,
            link: None,
            repeats: REPEATS,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn into_text(self) -> String {
        self.text
    }

    /// Adds nodes, except those in `leave_out`, which is in ascending order.
    pub fn add(&mut self, outline: &Outline, nodes: std::ops::Range<usize>, leave_out: &[usize]) {
        let mut walk = Walk::new(outline, nodes);
        while let Some(step) = walk.next() {
            if let Step::Enter(node) = step
                && leave_out.binary_search(&node).is_ok()
            {
                self.end_line(Gap::Paragraph);
                walk.pass();
            } else if !inline::write(&mut self.line, outline, &mut walk, &step) {
                match step {
                    Step::Enter(node) => self.enter(outline, node, &mut walk),
                    Step::Leave(node) => self.leave(outline, node),
                }
            }
        }
        self.end_line(Gap::Paragraph);
    }

    pub fn rule(&mut self) {
        const RULE: &str = "---";
        self.end_line(Gap::Section);
        if !self.is_empty() && self.text.lines().next_back() != Some(RULE) {
            self.put([RULE], 0);
            self.gap = Gap::Section;
        }
    }

    fn enter(&mut self, outline: &Outline, node: usize, walk: &mut Walk<'_>) {
        match &outline.nodes[node].kind {
            Kind::LineBreak if self.line.so_far().ends_with('\n') => self.end_line(Gap::Paragraph),
            Kind::LineBreak => self.line.line_break(),
            Kind::Rule => self.rule(),
            Kind::Heading(level) => {
                self.end_line(Gap::Section);
                self.heading(*level, inline::one_line(outline, node, " "));
                walk.pass();
            }
            Kind::Preformatted { language, text, links } => {
                self.end_line(Gap::Section);
                self.preformatted(language, text, links);
                walk.pass();
            }
            Kind::Quote => {
                self.end_line(Gap::Section);
                self.push(Context::Quote);
            }
            Kind::List => self.end_line(Gap::Paragraph),
            Kind::Item(marker) => {
                self.end_line(Gap::Line);
                self.push(Context::Indent { marker: Some(marker.clone()), width: marker.len() });
            }
            Kind::Term => self.end_line(Gap::Line),
            Kind::Definition => {
                if std::mem::take(&mut self.term) {
                    self.line.attach(if self.line.so_far().ends_with([':', '：']) { " " } else { ": " });
                    self.joined = Some(self.line.so_far().len());
                    self.push(Context::Indent { marker: Some(String::new()), width: 2 });
                } else {
                    self.end_line(Gap::Line);
                    self.push(Context::Indent { marker: None, width: 2 });
                }
            }
            Kind::Table { .. } => {
                self.end_line(if outline.is_data_table(node) { Gap::Section } else { Gap::Paragraph });
                if outline.is_data_table(node) {
                    self.table(outline, node);
                    walk.pass();
                }
            }
            Kind::Row { .. } => {
                self.end_line(Gap::Line);
                if let Some(line) = short_row(outline, node) {
                    self.put([line], 0);
                    walk.pass();
                }
            }
            Kind::Paragraph => self.start_block(Gap::Paragraph),
            Kind::LinkedBlocks(address) => {
                self.start_block(Gap::Block);
                self.link = Some(BlockLink { address: address.clone(), on_heading: outline.has_heading(node) });
            }
            _ => self.start_block(Gap::Block),
        }
    }

    fn leave(&mut self, outline: &Outline, node: usize) {
        match &outline.nodes[node].kind {
            Kind::LineBreak | Kind::Rule | Kind::Heading(_) | Kind::Preformatted { .. } => {}
            Kind::Term => self.term = !self.line.so_far().is_empty(),
            Kind::Quote => {
                self.end_line(Gap::Section);
                self.pop();
            }
            Kind::Item(_) | Kind::Definition => {
                self.end_line(Gap::Line);
                self.pop();
            }
            Kind::Row { .. } => self.end_line(Gap::Line),
            Kind::List | Kind::Table { .. } => self.end_line(Gap::Paragraph),
            Kind::Paragraph => self.end_block(Gap::Paragraph),
            Kind::LinkedBlocks(_) => {
                self.end_line(Gap::Block);
                if let Some(link) = self.link.take() {
                    self.put([format!("<{}>", link.address)], 0);
                }
            }
            _ => self.end_block(Gap::Block),
        }
    }

    /// Ends the line before a block, unless the block is the definition that the line waits for.
    fn start_block(&mut self, gap: Gap) {
        if self.joined != Some(self.line.so_far().len()) {
            self.end_block(gap);
        }
    }

    /// Ends the line, unless it's only a number or a bullet for the next block.
    fn end_block(&mut self, gap: Gap) {
        let text = self.line.so_far();
        if !is_marker(text) {
            self.end_line(gap);
            return;
        }
        let written = self.contexts.iter().rev().find_map(|context| match context {
            Context::Indent { marker, .. } => marker.as_deref(),
            Context::Quote => None,
        });
        if written.is_some_and(|marker| marker.trim_end() == text || marker == "- " && is_bullet(text)) {
            self.line.take();
        } else {
            self.line.text(" ");
        }
    }

    fn end_line(&mut self, gap: Gap) {
        (self.term, self.joined) = (false, None);
        if let Some(paragraph) = self.line.take() {
            let mut lines: Vec<Cow<'_, str>> = sentences::lines(&paragraph).into_iter().map(Cow::Borrowed).collect();
            if let Some(link) = self.link.take_if(|link| !link.on_heading) {
                lines[0] = inline::link(&lines[0], &link.address).into();
            }
            for line in lines.iter_mut().filter(|line| changes_meaning(line)) {
                line.to_mut().insert(0, '\\');
            }
            self.put(&lines, paragraph.prose);
        }
        self.gap = self.gap.max(gap);
    }

    fn heading(&mut self, level: usize, text: String) {
        if text.is_empty() {
            return;
        }
        let text = match self.link.take() {
            Some(link) => inline::link(&text, &link.address),
            None => text,
        };
        self.put([format!("{} {text}", "#".repeat(level))], 0);
        self.after_heading = true;
    }

    fn preformatted(&mut self, language: &str, text: &str, links: &[(String, String)]) {
        let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
        let fence = "`".repeat(longest.max(2) + 1);
        self.put([format!("{fence}{language}").as_str()].into_iter().chain(text.lines()).chain([fence.as_str()]), 0);
        for (text, address) in links {
            self.put([format!("- {}", inline::link(text, address))], 0);
        }
        self.gap = Gap::Section;
    }

    fn table(&mut self, outline: &Outline, table: usize) {
        for node in table + 1..outline.nodes[table].end {
            match outline.nodes[node].kind {
                Kind::Caption => {
                    let caption = inline::one_line(outline, node, " ");
                    if !caption.is_empty() {
                        self.put([caption], 0);
                    }
                }
                Kind::Row { .. } => break,
                _ => {}
            }
        }
        let lines = table::lines(outline, table, &mut self.repeats);
        if !lines.is_empty() {
            self.put(lines, 0);
        }
        self.gap = Gap::Section;
    }

    /// Adds lines after the gap that the blocks around them asked for. `prose` is how much of them is outside links.
    fn put(&mut self, lines: impl IntoIterator<Item = impl AsRef<str>>, prose: usize) {
        let starts_item = self
            .contexts
            .iter()
            .any(|context| matches!(context, Context::Indent { marker: Some(marker), .. } if !marker.is_empty()));
        let apart = match self.gap {
            Gap::Line => false,
            Gap::Block => prose.max(self.last_prose) >= RUNNING,
            Gap::Paragraph => prose.max(self.last_prose) > 0,
            Gap::Section => true,
        };
        if apart && !starts_item && !self.after_heading && !self.text.is_empty() {
            let end = self.text.len();
            for context in &self.contexts[..self.lasting] {
                context.indent(&mut self.text);
            }
            self.text.truncate(end + self.text[end..].trim_end().len());
            self.text.push('\n');
        }
        for line in lines {
            for context in &mut self.contexts {
                match context {
                    Context::Indent { marker, .. } if marker.is_some() => {
                        self.text.push_str(&marker.take().unwrap_or_default());
                    }
                    context => context.indent(&mut self.text),
                }
            }
            self.text.push_str(line.as_ref());
            self.text.push('\n');
        }
        self.gap = Gap::Line;
        self.last_prose = prose;
        self.after_heading = false;
        self.lasting = self.contexts.len();
    }

    fn push(&mut self, context: Context) {
        if self.contexts.len() < DEEPEST {
            self.contexts.push(context);
        } else {
            self.buried += 1;
        }
    }

    fn pop(&mut self) {
        if self.buried > 0 {
            self.buried -= 1;
        } else {
            self.contexts.pop();
            self.lasting = self.lasting.min(self.contexts.len());
        }
    }
}

impl Context {
    fn indent(&self, text: &mut String) {
        match self {
            Self::Quote => text.push_str("> "),
            Self::Indent { width, .. } => text.extend(std::iter::repeat_n(' ', *width)),
        }
    }
}

/// `•`, `1.`, `(a)`, `iv)` or `[3]`.
fn is_marker(text: &str) -> bool {
    const LONGEST: usize = 8;
    let inner = text.trim_start_matches(['(', '[']).trim_end_matches(['.', ')', ']']);
    let is_number = !inner.is_empty() && inner.chars().all(|c| c.is_ascii_digit() || c == '.');
    let is_letter = inner.len() == 1 && inner.chars().all(|c| c.is_ascii_alphabetic());
    let is_roman = !inner.is_empty() && inner.chars().all(|c| "ivxIVX".contains(c));
    text.len() <= LONGEST
        && (is_bullet(text) || text.ends_with(['.', ')', ']']) && (is_number || is_letter || is_roman))
}

fn is_bullet(text: &str) -> bool {
    matches!(text, "•" | "◦" | "▪" | "‣" | "·" | "●" | "○" | "■" | "–" | "-" | "*")
}

/// Text that would look like a heading or turn everything after it into code.
fn changes_meaning(line: &str) -> bool {
    line.starts_with('#') && line.trim_start_matches('#').starts_with(' ') || line.starts_with("```")
}

/// A row of a layout table stays on one line if its cells are short. It may be a label with its value.
fn short_row(outline: &Outline, row: usize) -> Option<String> {
    let mut cells = Vec::new();
    let mut at = row + 1;
    while at < outline.nodes[row].end {
        if matches!(outline.nodes[at].kind, Kind::Cell { .. }) {
            if outline.is_heavy(at) || outline.text(at) > SHORT_CELL {
                return None;
            }
            if outline.text(at) > 0 {
                cells.push(at);
            }
            at = outline.nodes[at].end;
        } else {
            at += 1;
        }
    }
    let texts: Vec<String> =
        cells.iter().map(|cell| inline::cell(outline, *cell)).filter(|text| !text.is_empty()).collect();
    (texts.len() > 1).then(|| texts.join(" | "))
}
