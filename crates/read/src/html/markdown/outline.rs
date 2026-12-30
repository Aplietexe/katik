//! A page reduced to what its reader sees: typed nodes in reading order.

use super::table;
use dom_query::NodeId;
use html5ever::tendril::StrTendril;

/// A block with this many characters outside links is running text rather than a label or a menu.
pub const RUNNING: usize = 80;

pub enum Kind {
    Text(StrTendril),
    /// Finished Markdown for one line, such as an image.
    Solid(String),
    LineBreak,
    /// Part of a line that looks separate from its neighbours, even without a space.
    Label,
    /// `**`, `*` or `~~`.
    Mark(&'static str),
    Code,
    Raised,
    Lowered,
    Link(String),
    /// A link around whole blocks.
    LinkedBlocks(String),
    /// Starts on a line of its own.
    Block,
    /// Has an empty line before and after it.
    Paragraph,
    Heading(usize),
    Preformatted {
        language: String,
        text: String,
        links: Vec<(String, String)>,
    },
    Quote,
    List,
    /// With its marker, such as `- ` or `3. `.
    Item(String),
    Term,
    Definition,
    Table {
        layout: bool,
    },
    Caption,
    Row {
        /// Merged cells don't reach into another group.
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
                | Self::Raised
                | Self::Lowered
                | Self::Link(_)
        )
    }
}

/// What a part of the page is for, as the page declares it.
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
    /// The first node after this one and everything in it.
    pub end: usize,
    pub region: Option<Region>,
    /// The page hides it until a script shows it.
    pub hidden: bool,
}

/// Counts of everything before each node, so that the count for any subtree is one subtraction.
#[derive(Default)]
struct Counts(Vec<usize>);

impl Counts {
    fn new(mut each: Vec<usize>) -> Self {
        let mut sum = 0;
        for count in &mut each {
            sum += std::mem::replace(count, sum);
        }
        each.push(sum);
        Self(each)
    }

    fn within(&self, from: usize, to: usize) -> usize {
        self.0[to] - self.0[from]
    }
}

pub struct Outline {
    pub nodes: Vec<Node>,
    text: Counts,
    running: Counts,
    code: Counts,
    heavy: Counts,
    data: Counts,
    headings: Counts,
    titles: Counts,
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

    /// Characters a reader sees. An image counts as one.
    pub fn text(&self, node: usize) -> usize {
        self.text.within(node, self.nodes[node].end)
    }

    /// Characters of running text.
    pub fn running(&self, node: usize) -> usize {
        self.running.within(node, self.nodes[node].end)
    }

    /// Holds a table with data or a block of code.
    pub fn has_data(&self, node: usize) -> bool {
        let end = self.nodes[node].end;
        self.data.within(node, end) + self.code.within(node, end) > 0
    }

    /// Holds a heading with text.
    pub fn has_heading(&self, node: usize) -> bool {
        self.headings.within(node, self.nodes[node].end) > 0
    }

    /// Holds a first-level heading with text.
    pub fn has_title(&self, node: usize) -> bool {
        self.titles.within(node, self.nodes[node].end) > 0
    }

    /// Holds blocks that don't fit in a table cell.
    pub fn is_heavy(&self, node: usize) -> bool {
        self.heavy.within(node, self.nodes[node].end) > 0
    }

    pub fn is_data_table(&self, node: usize) -> bool {
        self.data.within(node, node + 1) > 0
    }

    /// The text of a node without any formatting inside.
    pub fn plain(&self, node: usize) -> Option<String> {
        const MOST_PIECES: usize = 64;
        let inside = &self.nodes[node + 1..self.nodes[node].end];
        if inside.len() > MOST_PIECES {
            return None;
        }
        let mut plain = String::new();
        for node in inside {
            match &node.kind {
                Kind::Text(text) => plain.push_str(text),
                Kind::Label => {}
                _ => return None,
            }
        }
        Some(plain)
    }

    fn count(nodes: Vec<Node>) -> Self {
        struct Open {
            node: usize,
            end: usize,
            own: usize,
        }
        let zeros = || vec![0; nodes.len()];
        let (mut text, mut running, mut code, mut heavy) = (zeros(), zeros(), zeros(), zeros());
        let mut open: Vec<Open> = Vec::new();
        let mut link_end = 0;
        let mut close = |block: Open| {
            if block.own >= RUNNING {
                running[block.node] = block.own;
            }
        };
        for (at, node) in nodes.iter().enumerate() {
            while let Some(block) = open.pop_if(|block| block.end <= at) {
                close(block);
            }
            match &node.kind {
                Kind::Text(piece) => {
                    text[at] = length(piece);
                    if at >= link_end
                        && let Some(block) = open.last_mut()
                    {
                        block.own += text[at];
                    }
                }
                Kind::Solid(_) => text[at] = 1,
                Kind::Link(_) | Kind::LinkedBlocks(_) => link_end = link_end.max(node.end),
                Kind::Preformatted { text: lines, .. } => {
                    text[at] = length(lines);
                    code[at] = 1;
                    heavy[at] = 1;
                }
                Kind::Table { .. } | Kind::Quote | Kind::Heading(1 | 2) => heavy[at] = 1,
                _ => {}
            }
            if !node.kind.is_inline() {
                open.push(Open { node: at, end: node.end, own: 0 });
            }
        }
        open.into_iter().for_each(close);
        let mut outline = Self {
            text: Counts::new(text),
            running: Counts::new(running),
            code: Counts::new(code),
            heavy: Counts::new(heavy),
            data: Counts::default(),
            headings: Counts::default(),
            titles: Counts::default(),
            nodes,
        };
        let count = |found: &dyn Fn(usize) -> bool| {
            Counts::new((0..outline.nodes.len()).map(|at| usize::from(found(at))).collect())
        };
        let level = |at: usize| match outline.nodes[at].kind {
            Kind::Heading(level) if outline.text(at) > 0 => Some(level),
            _ => None,
        };
        let data = count(&|at| table::is_data(&outline, at));
        let headings = count(&|at| level(at).is_some());
        let titles = count(&|at| level(at) == Some(1));
        (outline.data, outline.headings, outline.titles) = (data, headings, titles);
        outline
    }

    /// Hidden running text and tables can be the article itself. Shorter hidden text is about the page's own controls.
    fn without_hidden_scraps(self) -> Vec<Node> {
        let scraps: Vec<bool> = (0..self.nodes.len())
            .map(|at| self.nodes[at].hidden && self.running(at) == 0 && !self.has_data(at))
            .collect();
        let mut kept: Vec<Node> = Vec::with_capacity(self.nodes.len());
        let mut open: Vec<(usize, usize)> = Vec::new();
        let mut scrap_end = 0;
        for (at, node) in self.nodes.into_iter().enumerate() {
            while let Some((_, new)) = open.pop_if(|(old_end, _)| *old_end <= at) {
                kept[new].end = kept.len();
            }
            if at < scrap_end {
                continue;
            }
            if scraps[at] {
                scrap_end = node.end;
                continue;
            }
            open.push((node.end, kept.len()));
            kept.push(node);
        }
        for (_, new) in open {
            kept[new].end = kept.len();
        }
        kept
    }
}

/// Gives a line of its own to everything inline that holds a block.
fn separate_blocks(nodes: &mut [Node]) {
    let mut open: Vec<usize> = Vec::new();
    // How many of the open nodes are known to hold a block.
    let mut done = 0;
    for at in 0..nodes.len() {
        while open.pop_if(|above| nodes[*above].end <= at).is_some() {}
        done = done.min(open.len());
        if !nodes[at].kind.is_inline() {
            for above in open[done..].iter().rev() {
                let kind = &mut nodes[*above].kind;
                match kind {
                    Kind::Link(address) => *kind = Kind::LinkedBlocks(std::mem::take(address)),
                    Kind::Label | Kind::Code | Kind::Raised | Kind::Lowered => *kind = Kind::Block,
                    Kind::Mark(_) => {}
                    _ => break,
                }
            }
            done = open.len();
        }
        open.push(at);
    }
}

/// Counts a run of white space as one character.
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

/// Goes through nodes in reading order without recursion, however deep they are.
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

    /// Goes on after the node just entered, without leaving it.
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
