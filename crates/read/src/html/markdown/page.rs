use super::inline::{self, Inline};
use super::outline::{Kind, MIN_RUNNING_CHARACTERS, Outline, Step, Walk};
use super::{sentences, table};
use std::borrow::Cow;

const DEEPEST_CONTEXT: usize = 16;
const SHORT_CELL_CHARACTERS: usize = 200;

#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Gap {
    #[default]
    NextLine,
    EmptyLineIfRunningText,
    EmptyLineExceptBetweenLinks,
    EmptyLine,
}

enum Context {
    Quote,
    Indent { unwritten_marker: Option<String>, width: usize },
}

struct BlockLink {
    address: String,
    on_heading: bool,
}

#[derive(Default)]
pub struct Page {
    pub text: String,
    line: Inline,
    contexts: Vec<Context>,
    unbroken_contexts: usize,
    gap: Gap,
    last_characters_outside_links: usize,
    after_heading: bool,
    definition_may_join: bool,
    joined_at: Option<usize>,
    unwritten_link: Option<BlockLink>,
}

impl Page {
    pub fn add(&mut self, outline: &Outline, nodes: std::ops::Range<usize>, leave_out: &[usize]) {
        let mut walk = Walk::new(outline, nodes);
        while let Some(step) = walk.next() {
            if let Step::Enter(node) = step
                && leave_out.binary_search(&node).is_ok()
            {
                self.end_line(Gap::EmptyLineExceptBetweenLinks);
                walk.skip_subtree();
            } else if !inline::write_if_inline(&mut self.line, outline, &mut walk, &step) {
                match step {
                    Step::Enter(node) => self.enter(outline, node, &mut walk),
                    Step::Leave(node) => self.leave(outline, node),
                }
            }
        }
        self.end_line(Gap::EmptyLineExceptBetweenLinks);
    }

    pub fn rule(&mut self) {
        self.end_line(Gap::EmptyLine);
        if !self.text.is_empty() && !self.text.ends_with("\n---\n") {
            self.put(["---"], 0);
            self.gap = Gap::EmptyLine;
        }
    }

    fn enter(&mut self, outline: &Outline, node: usize, walk: &mut Walk<'_>) {
        match &outline.nodes[node].kind {
            Kind::LineBreak if self.line.so_far().ends_with('\n') => self.end_line(Gap::EmptyLineExceptBetweenLinks),
            Kind::LineBreak => self.line.line_break(),
            Kind::Rule => self.rule(),
            Kind::Heading(level) => {
                self.end_line(Gap::EmptyLine);
                self.heading(*level, inline::one_line(outline, node, " "));
                walk.skip_subtree();
            }
            Kind::Preformatted { language, text, links } => {
                self.end_line(Gap::EmptyLine);
                self.preformatted(language, text, links);
                walk.skip_subtree();
            }
            Kind::Quote => {
                self.end_line(Gap::EmptyLine);
                self.push(Context::Quote);
            }
            Kind::List => self.end_line(Gap::EmptyLineExceptBetweenLinks),
            Kind::Item(marker) => {
                self.end_line(Gap::NextLine);
                self.push(Context::Indent { unwritten_marker: Some(marker.clone()), width: marker.len() });
            }
            Kind::Term => {
                self.end_line(Gap::NextLine);
                self.push(Context::Indent { unwritten_marker: Some("- ".to_owned()), width: 2 });
            }
            Kind::Definition if std::mem::take(&mut self.definition_may_join) => {
                let has_colon = self.line.so_far().trim_end_matches('*').ends_with([':', '：']);
                self.line.attach(if has_colon { " " } else { ": " });
                self.joined_at = Some(self.line.so_far().len());
            }
            Kind::Definition => {
                self.end_line(Gap::NextLine);
                self.push(Context::Indent { unwritten_marker: None, width: 2 });
            }
            Kind::Table { .. } if table::is_data(outline, node) => {
                for lines in table::titles_and_rows(outline, node) {
                    self.end_line(Gap::EmptyLine);
                    if !lines.is_empty() {
                        self.put(lines, 0);
                    }
                }
                self.gap = Gap::EmptyLine;
                walk.skip_subtree();
            }
            Kind::Table { .. } => self.end_line(Gap::EmptyLineExceptBetweenLinks),
            Kind::Row { .. } => {
                self.end_line(Gap::NextLine);
                if let Some(line) = short_row(outline, node) {
                    self.put([line], 0);
                    walk.skip_subtree();
                }
            }
            Kind::Paragraph => self.start_block(Gap::EmptyLineExceptBetweenLinks),
            Kind::LinkedBlocks(address) => {
                self.start_block(Gap::EmptyLineIfRunningText);
                self.unwritten_link =
                    Some(BlockLink { address: address.clone(), on_heading: outline.has_heading(node) });
            }
            _ => self.start_block(Gap::EmptyLineIfRunningText),
        }
    }

    fn leave(&mut self, outline: &Outline, node: usize) {
        match &outline.nodes[node].kind {
            Kind::LineBreak | Kind::Rule | Kind::Heading(_) | Kind::Preformatted { .. } => {}
            // The definition goes on in the line of the term, or else the end of that line ends the item.
            Kind::Term => {
                self.definition_may_join = !self.line.so_far().is_empty();
                if !self.definition_may_join {
                    self.pop();
                }
            }
            Kind::Quote => {
                self.end_line(Gap::EmptyLine);
                self.pop();
            }
            Kind::Item(_) | Kind::Definition => {
                self.end_line(Gap::NextLine);
                self.pop();
            }
            Kind::Row { .. } => self.end_line(Gap::NextLine),
            Kind::List | Kind::Table { .. } => self.end_line(Gap::EmptyLineExceptBetweenLinks),
            Kind::Paragraph => self.end_line_unless_marker(Gap::EmptyLineExceptBetweenLinks),
            Kind::LinkedBlocks(_) => {
                self.end_line(Gap::EmptyLineIfRunningText);
                if let Some(link) = self.unwritten_link.take() {
                    self.put([format!("<{}>", link.address)], 0);
                }
            }
            _ => self.end_line_unless_marker(Gap::EmptyLineIfRunningText),
        }
    }

    fn start_block(&mut self, gap: Gap) {
        if self.joined_at != Some(self.line.so_far().len()) {
            self.end_line_unless_marker(gap);
        }
    }

    fn end_line_unless_marker(&mut self, gap: Gap) {
        let text = self.line.so_far();
        if !is_marker(text) {
            self.end_line(gap);
            return;
        }
        let marker_of_item = self.contexts.iter().rev().find_map(|context| match context {
            Context::Indent { unwritten_marker, .. } => unwritten_marker.as_deref(),
            Context::Quote => None,
        });
        if marker_of_item.is_some_and(|marker| marker.trim_end() == text || marker == "- " && is_bullet(text)) {
            self.line.take();
        } else {
            self.line.text(" ");
        }
    }

    fn end_line(&mut self, gap: Gap) {
        self.joined_at = None;
        let ends_term = std::mem::take(&mut self.definition_may_join);
        if let Some(paragraph) = self.line.take() {
            let mut lines: Vec<Cow<'_, str>> = sentences::lines(&paragraph).into_iter().map(Cow::Borrowed).collect();
            if let Some(link) = self.unwritten_link.take_if(|link| !link.on_heading) {
                lines[0] = inline::link(&lines[0], &link.address).into();
            }
            for line in lines.iter_mut().filter(|line| reads_as_heading_or_fence(line)) {
                line.to_mut().insert(0, '\\');
            }
            self.put(&lines, paragraph.characters_outside_links);
        }
        if ends_term {
            self.pop();
        }
        self.gap = self.gap.max(gap);
    }

    fn heading(&mut self, level: usize, text: String) {
        if text.is_empty() {
            return;
        }
        let text = match self.unwritten_link.take() {
            Some(link) => inline::link(&text, &link.address),
            None => text,
        };
        self.put([format!("{} {text}", "#".repeat(level))], 0);
        self.after_heading = true;
    }

    fn preformatted(&mut self, language: &str, text: &str, links: &[(String, String)]) {
        let fence = crate::fence(text, 3);
        self.put([format!("{fence}{language}").as_str()].into_iter().chain(text.lines()).chain([fence.as_str()]), 0);
        for (text, address) in links {
            self.put([format!("- {}", inline::link(text, address))], 0);
        }
        self.gap = Gap::EmptyLine;
    }

    fn put(&mut self, lines: impl IntoIterator<Item = impl AsRef<str>>, characters_outside_links: usize) {
        let starts_item =
            self.contexts.iter().any(|context| matches!(context, Context::Indent { unwritten_marker: Some(_), .. }));
        let most_characters_outside_links = characters_outside_links.max(self.last_characters_outside_links);
        let needs_empty_line = match self.gap {
            Gap::NextLine => false,
            Gap::EmptyLineIfRunningText => most_characters_outside_links >= MIN_RUNNING_CHARACTERS,
            Gap::EmptyLineExceptBetweenLinks => most_characters_outside_links > 0,
            Gap::EmptyLine => true,
        };
        if needs_empty_line && !starts_item && !self.after_heading && !self.text.is_empty() {
            let end = self.text.len();
            for context in &self.contexts[..self.unbroken_contexts] {
                context.indent(&mut self.text);
            }
            self.text.truncate(end + self.text[end..].trim_end().len());
            self.text.push('\n');
        }
        for line in lines {
            for context in &mut self.contexts {
                match context {
                    Context::Indent { unwritten_marker, .. } if unwritten_marker.is_some() => {
                        self.text.push_str(&unwritten_marker.take().unwrap_or_default());
                    }
                    context => context.indent(&mut self.text),
                }
            }
            self.text.push_str(line.as_ref());
            self.text.push('\n');
        }
        self.gap = Gap::NextLine;
        self.last_characters_outside_links = characters_outside_links;
        self.after_heading = false;
        self.unbroken_contexts = self.contexts.len();
    }

    fn push(&mut self, context: Context) {
        let too_deep = self.contexts.len() >= DEEPEST_CONTEXT;
        self.contexts.push(if too_deep { Context::Indent { unwritten_marker: None, width: 0 } } else { context });
    }

    fn pop(&mut self) {
        self.contexts.pop();
        self.unbroken_contexts = self.unbroken_contexts.min(self.contexts.len());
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

fn reads_as_heading_or_fence(line: &str) -> bool {
    let is_heading = line.starts_with('#') && line.trim_start_matches('#').starts_with(' ');
    is_heading || line.starts_with("```") || line.starts_with("~~~")
}

fn short_row(outline: &Outline, row: usize) -> Option<String> {
    let cells: Vec<usize> = outline.outermost(row, |kind| matches!(kind, Kind::Cell { .. })).collect();
    if cells.iter().any(|cell| outline.overflows_a_cell(*cell) || outline.characters(*cell) > SHORT_CELL_CHARACTERS) {
        return None;
    }
    let cells = cells.into_iter().filter(|cell| outline.characters(*cell) > 0);
    let texts = cells.map(|cell| inline::one_line(outline, cell, " "));
    let texts: Vec<String> = texts.filter(|text| !text.is_empty()).collect();
    (texts.len() > 1).then(|| texts.join(" | "))
}
