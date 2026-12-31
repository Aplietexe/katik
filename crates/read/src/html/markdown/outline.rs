use super::table;
use dom_query::NodeId;
use html5ever::tendril::StrTendril;
use std::collections::HashSet;

pub const MIN_RUNNING_CHARACTERS: usize = 80;

pub enum Kind {
    Text(StrTendril),
    FinishedMarkdown(String),
    LineBreak,
    Separate,
    Mark(Mark),
    Code,
    Script { raised: bool },
    Link(String),
    LinkedBlocks(String),
    LinkedPicture(String),
    Block,
    Paragraph,
    Heading(usize),
    Preformatted { language: String, text: String, links: Vec<(String, String)> },
    Quote,
    List,
    Item(String),
    Term,
    Definition,
    Table { layout: bool },
    Caption,
    Row { group: Option<NodeId>, header: bool },
    Cell { header: bool, columns: usize, rows: usize },
    Rule,
}

impl Kind {
    fn is_inline(&self) -> bool {
        matches!(
            self,
            Self::Text(_)
                | Self::FinishedMarkdown(_)
                | Self::LineBreak
                | Self::Separate
                | Self::Mark(_)
                | Self::Code
                | Self::Script { .. }
                | Self::Link(_)
                | Self::LinkedPicture(_)
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Bold,
    Italic,
    Strikethrough,
}

impl Mark {
    pub fn markdown(self) -> &'static str {
        match self {
            Self::Bold => "**",
            Self::Italic => "*",
            Self::Strikethrough => "~~",
        }
    }

    pub fn markdown_beside_asterisks(self) -> &'static str {
        match self {
            Self::Bold => "__",
            Self::Italic => "_",
            Self::Strikethrough => "~~",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Region {
    Main,
    Article,
    Navigation,
    Dropdown,
    Header,
    Footer,
    Aside,
}

pub struct Node {
    pub kind: Kind,
    pub subtree_end: usize,
    pub region: Option<Region>,
    pub hidden: bool,
}

pub struct Outline {
    pub nodes: Vec<Node>,
    text_before: Vec<usize>,
    running_before: Vec<usize>,
}

impl Outline {
    pub fn new(mut nodes: Vec<Node>) -> Self {
        separate_blocks(&mut nodes);
        if nodes.iter().any(|node| node.hidden) {
            nodes = Self::count(nodes).without_hidden_scraps();
        }
        drop_known_links_of_pictures(&mut nodes);
        Self::count(nodes)
    }

    pub fn characters(&self, node: usize) -> usize {
        self.text_before[self.nodes[node].subtree_end] - self.text_before[node]
    }

    pub fn running_characters(&self, node: usize) -> usize {
        self.running_before[self.nodes[node].subtree_end] - self.running_before[node]
    }

    pub fn starts_before_running_text(&self, node: usize) -> bool {
        self.running_before[node] == 0
    }

    pub fn has_table_or_code(&self, node: usize) -> bool {
        (node..self.nodes[node].subtree_end)
            .any(|at| matches!(self.nodes[at].kind, Kind::Preformatted { .. }) || table::is_data(self, at))
    }

    pub fn has_heading(&self, node: usize) -> bool {
        (node..self.nodes[node].subtree_end)
            .any(|at| matches!(self.nodes[at].kind, Kind::Heading(_)) && self.characters(at) > 0)
    }

    pub fn overflows_a_cell(&self, node: usize) -> bool {
        self.nodes[node..self.nodes[node].subtree_end].iter().any(|node| {
            matches!(node.kind, Kind::Preformatted { .. } | Kind::Table { .. } | Kind::Quote | Kind::Heading(1 | 2))
        })
    }

    pub fn outermost(&self, node: usize, wanted: fn(&Kind) -> bool) -> impl Iterator<Item = usize> {
        let mut next = node + 1;
        (next..self.nodes[node].subtree_end).filter(move |at| {
            let found = *at >= next && wanted(&self.nodes[*at].kind);
            if found {
                next = self.nodes[*at].subtree_end;
            }
            found
        })
    }

    pub fn unformatted_text(&self, node: usize) -> Option<String> {
        let mut plain = String::new();
        for node in &self.nodes[node + 1..self.nodes[node].subtree_end] {
            match &node.kind {
                Kind::Text(text) => plain.push_str(text),
                Kind::Separate | Kind::Mark(_) | Kind::Code => {}
                _ => return None,
            }
        }
        Some(plain)
    }

    fn count(nodes: Vec<Node>) -> Self {
        let (mut text, mut running) = (vec![0; nodes.len()], vec![0; nodes.len()]);
        let mut blocks: Vec<usize> = Vec::new();
        let mut link_end = 0;
        for (at, node) in nodes.iter().enumerate() {
            while blocks.pop_if(|block| nodes[*block].subtree_end <= at).is_some() {}
            match &node.kind {
                Kind::Text(piece) => {
                    text[at] = visible_length(piece);
                    if at >= link_end
                        && let Some(block) = blocks.last()
                    {
                        running[*block] += text[at];
                    }
                }
                Kind::FinishedMarkdown(_) => text[at] = 1,
                Kind::Preformatted { text: lines, .. } => text[at] = visible_length(lines),
                Kind::Link(_) | Kind::LinkedBlocks(_) => link_end = link_end.max(node.subtree_end),
                _ => {}
            }
            // What is hidden counts by itself, even in the middle of a sentence.
            if !node.kind.is_inline() || node.hidden {
                blocks.push(at);
            }
        }
        for own in running.iter_mut().filter(|own| **own < MIN_RUNNING_CHARACTERS) {
            *own = 0;
        }
        Self { nodes, text_before: prefix_sums(text), running_before: prefix_sums(running) }
    }

    fn without_hidden_scraps(self) -> Vec<Node> {
        let mut dropped = vec![0; self.nodes.len()];
        let mut at = 0;
        let is_title = |at: &usize| matches!(self.nodes[*at].kind, Kind::Heading(1)) && self.characters(*at) > 0;
        let title = (0..self.nodes.len()).find(is_title).unwrap_or(0);
        let mut heading_end = 0;
        while at < self.nodes.len() {
            let node = &self.nodes[at];
            let is_scrap = || self.running_characters(at) == 0 && !self.has_table_or_code(at);
            if node.hidden && (node.subtree_end <= title || at < heading_end || is_scrap()) {
                dropped[at..node.subtree_end].fill(1);
                at = node.subtree_end;
            } else {
                if matches!(node.kind, Kind::Heading(_)) {
                    heading_end = node.subtree_end;
                }
                at += 1;
            }
        }
        let dropped_before = prefix_sums(dropped);
        let kept = self.nodes.into_iter().enumerate().filter(|(at, _)| dropped_before[*at] == dropped_before[at + 1]);
        kept.map(|(_, node)| Node { subtree_end: node.subtree_end - dropped_before[node.subtree_end], ..node })
            .collect()
    }
}

fn prefix_sums(mut counts: Vec<usize>) -> Vec<usize> {
    let mut sum = 0;
    for count in &mut counts {
        sum += std::mem::replace(count, sum);
    }
    counts.push(sum);
    counts
}

fn drop_known_links_of_pictures(nodes: &mut [Node]) {
    let link = |node: &Node| match &node.kind {
        Kind::Link(address) | Kind::LinkedBlocks(address) => Some(address.clone()),
        _ => None,
    };
    let mut known: HashSet<String> = nodes.iter().filter_map(link).collect();
    for node in nodes {
        if let Kind::LinkedPicture(address) = &node.kind
            && !known.insert(address.clone())
        {
            node.kind = Kind::Text(" ".into());
        }
    }
}

fn separate_blocks(nodes: &mut [Node]) {
    let mut open: Vec<usize> = Vec::new();
    let mut known_to_hold_a_block = 0;
    for at in 0..nodes.len() {
        while open.pop_if(|above| nodes[*above].subtree_end <= at).is_some() {}
        known_to_hold_a_block = known_to_hold_a_block.min(open.len());
        if !nodes[at].kind.is_inline() {
            for above in open[known_to_hold_a_block..].iter().rev() {
                let kind = &mut nodes[*above].kind;
                match kind {
                    Kind::Link(address) => *kind = Kind::LinkedBlocks(std::mem::take(address)),
                    Kind::Separate | Kind::Code | Kind::Script { .. } => *kind = Kind::Block,
                    Kind::Mark(_) => {}
                    _ => break,
                }
            }
            known_to_hold_a_block = open.len();
        }
        open.push(at);
    }
}

fn visible_length(text: &str) -> usize {
    let mut after_space = true;
    let mut length = 0;
    for c in text.chars() {
        let space = c.is_whitespace();
        length += usize::from(!(space && after_space));
        after_space = space;
    }
    length
}

pub enum Step {
    Enter(usize),
    Leave(usize),
}

pub struct Walk<'a> {
    nodes: &'a [Node],
    next: usize,
    end: usize,
    open: Vec<usize>,
}

impl<'a> Walk<'a> {
    pub fn new(outline: &'a Outline, nodes: std::ops::Range<usize>) -> Self {
        Self { nodes: &outline.nodes, next: nodes.start, end: nodes.end, open: Vec::new() }
    }

    pub fn skip_subtree(&mut self) {
        if let Some(node) = self.open.pop() {
            self.next = self.nodes[node].subtree_end;
        }
    }
}

impl Iterator for Walk<'_> {
    type Item = Step;

    fn next(&mut self) -> Option<Step> {
        if let Some(node) = self.open.pop_if(|node| self.nodes[*node].subtree_end <= self.next) {
            return Some(Step::Leave(node));
        }
        if self.next >= self.end {
            return None;
        }
        let node = self.next;
        self.open.push(node);
        self.next += 1;
        Some(Step::Enter(node))
    }
}
