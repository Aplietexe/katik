use super::table;
use dom_query::NodeId;
use html5ever::tendril::StrTendril;

pub const RUNNING: usize = 80;

pub enum Kind {
    Text(StrTendril),
    Solid(String),
    LineBreak,
    Label,
    Mark(&'static str),
    Code,
    Script {
        raised: bool,
    },
    Link(String),
    LinkedBlocks(String),
    Block,
    Paragraph,
    Heading(usize),
    Preformatted {
        language: String,
        text: String,
        links: Vec<(String, String)>,
    },
    Quote,
    List,
    Item(String),
    Term,
    Definition,
    Table {
        layout: bool,
    },
    Caption,
    Row {
        group: Option<NodeId>,
        header: bool,
    },
    Cell {
        header: bool,
        columns: usize,
        rows: usize,
    },
    Rule,
}

impl Kind {
    fn is_inline(&self) -> bool {
        matches!(
            self,
            Self::Text(_)
                | Self::Solid(_)
                | Self::LineBreak
                | Self::Label
                | Self::Mark(_)
                | Self::Code
                | Self::Script { .. }
                | Self::Link(_)
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Region {
    Main,
    Article,
    Navigation,
    Header,
    Footer,
    Aside,
}

pub struct Node {
    pub kind: Kind,
    pub end: usize,
    pub region: Option<Region>,
    pub hidden: bool,
}

pub struct Outline {
    pub nodes: Vec<Node>,
    text: Vec<usize>,
    running: Vec<usize>,
}

impl Outline {
    pub fn new(mut nodes: Vec<Node>) -> Self {
        separate_blocks(&mut nodes);
        let outline = Self::count(nodes);
        if outline.nodes.iter().any(|node| node.hidden) {
            Self::count(outline.without_hidden_scraps())
        } else {
            outline
        }
    }

    pub fn text(&self, node: usize) -> usize {
        self.text[self.nodes[node].end] - self.text[node]
    }

    pub fn running(&self, node: usize) -> usize {
        self.running[self.nodes[node].end] - self.running[node]
    }

    pub fn has_data(&self, node: usize) -> bool {
        (node..self.nodes[node].end)
            .any(|at| matches!(self.nodes[at].kind, Kind::Preformatted { .. }) || table::is_data(self, at))
    }

    pub fn headings(&self, node: usize) -> impl Iterator<Item = usize> {
        (node..self.nodes[node].end).filter_map(|at| match self.nodes[at].kind {
            Kind::Heading(level) if self.text(at) > 0 => Some(level),
            _ => None,
        })
    }

    pub fn is_heavy(&self, node: usize) -> bool {
        self.nodes[node..self.nodes[node].end].iter().any(|node| {
            matches!(node.kind, Kind::Preformatted { .. } | Kind::Table { .. } | Kind::Quote | Kind::Heading(1 | 2))
        })
    }

    pub fn find(&self, node: usize, wanted: fn(&Kind) -> bool) -> impl Iterator<Item = usize> {
        let mut next = node + 1;
        (next..self.nodes[node].end).filter(move |at| {
            let found = *at >= next && wanted(&self.nodes[*at].kind);
            if found {
                next = self.nodes[*at].end;
            }
            found
        })
    }

    pub fn plain(&self, node: usize) -> Option<String> {
        let mut plain = String::new();
        for node in &self.nodes[node + 1..self.nodes[node].end] {
            match &node.kind {
                Kind::Text(text) => plain.push_str(text),
                Kind::Label => {}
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
            while blocks.pop_if(|block| nodes[*block].end <= at).is_some() {}
            match &node.kind {
                Kind::Text(piece) => {
                    text[at] = length(piece);
                    if at >= link_end
                        && let Some(block) = blocks.last()
                    {
                        running[*block] += text[at];
                    }
                }
                Kind::Solid(_) => text[at] = 1,
                Kind::Preformatted { text: lines, .. } => text[at] = length(lines),
                Kind::Link(_) | Kind::LinkedBlocks(_) => link_end = link_end.max(node.end),
                _ => {}
            }
            if !node.kind.is_inline() {
                blocks.push(at);
            }
        }
        for own in running.iter_mut().filter(|own| **own < RUNNING) {
            *own = 0;
        }
        Self { nodes, text: sums(text), running: sums(running) }
    }

    fn without_hidden_scraps(self) -> Vec<Node> {
        let mut dropped = vec![0; self.nodes.len()];
        let mut at = 0;
        while at < self.nodes.len() {
            let node = &self.nodes[at];
            if node.hidden && self.running(at) == 0 && !self.has_data(at) {
                dropped[at..node.end].fill(1);
                at = node.end;
            } else {
                at += 1;
            }
        }
        let dropped = sums(dropped);
        let kept = self.nodes.into_iter().enumerate().filter(|(at, _)| dropped[*at] == dropped[at + 1]);
        kept.map(|(_, node)| Node { end: node.end - dropped[node.end], ..node }).collect()
    }
}

fn sums(mut counts: Vec<usize>) -> Vec<usize> {
    let mut sum = 0;
    for count in &mut counts {
        sum += std::mem::replace(count, sum);
    }
    counts.push(sum);
    counts
}

fn separate_blocks(nodes: &mut [Node]) {
    let mut open: Vec<usize> = Vec::new();
    let mut done = 0;
    for at in 0..nodes.len() {
        while open.pop_if(|above| nodes[*above].end <= at).is_some() {}
        done = done.min(open.len());
        if !nodes[at].kind.is_inline() {
            for above in open[done..].iter().rev() {
                let kind = &mut nodes[*above].kind;
                match kind {
                    Kind::Link(address) => *kind = Kind::LinkedBlocks(std::mem::take(address)),
                    Kind::Label | Kind::Code | Kind::Script { .. } => *kind = Kind::Block,
                    Kind::Mark(_) => {}
                    _ => break,
                }
            }
            done = open.len();
        }
        open.push(at);
    }
}

fn length(text: &str) -> usize {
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

    pub fn pass(&mut self) {
        if let Some(node) = self.open.pop() {
            self.next = self.nodes[node].end;
        }
    }
}

impl Iterator for Walk<'_> {
    type Item = Step;

    fn next(&mut self) -> Option<Step> {
        if let Some(node) = self.open.pop_if(|node| self.nodes[*node].end <= self.next) {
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
