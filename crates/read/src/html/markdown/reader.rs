//! Reads the parsed document into an outline. Everything that depends on HTML's names is here.

use super::math;
use super::outline::{Kind, Node, Outline, Region};
use super::values;
use dom_query::{Element, NodeData, NodeRef};
use html5ever::tendril::StrTendril;
use std::borrow::Cow;
use std::collections::HashSet;
use url::{Position, Url};

/// Reads a node and everything in it. `address` is where the page came from, `base` what its links are relative to.
pub fn read(root: NodeRef<'_>, address: &Url, base: &Url) -> Outline {
    let mut reader = Reader {
        address,
        base,
        nodes: Vec::new(),
        steps: Vec::new(),
        lists: Vec::new(),
        in_code: 0,
        explained: HashSet::new(),
    };
    let page = reader.open(Kind::Paragraph, None);
    reader.steps.push(Step::Close(Close { node: Some(page), ..Close::at(page) }));
    reader.push_children(root);
    while let Some(step) = reader.steps.pop() {
        match step {
            Step::Visit(node) => reader.visit(node),
            Step::Say(text) => reader.say(&text),
            Step::Close(close) => reader.close(close),
        }
    }
    Outline::new(reader.nodes)
}

pub enum Step<'a> {
    Visit(NodeRef<'a>),
    /// Text that the page shows without having it as text.
    Say(Cow<'static, str>),
    Close(Close),
}

/// What to do at the end of an element.
#[derive(Default)]
pub struct Close {
    /// The element's node, if it has one.
    node: Option<usize>,
    /// How many nodes came before its content.
    start: usize,
    datetime: Option<String>,
    title: Option<String>,
    abbreviation: bool,
    /// Stands in for content that has no text.
    label: Option<String>,
    link: Option<Target>,
    list: bool,
    code: bool,
}

impl Close {
    fn at(start: usize) -> Self {
        Self { start, ..Self::default() }
    }
}

#[derive(PartialEq)]
enum Target {
    Page(String),
    /// Another place on the same page.
    Here,
    /// Nothing that can be opened.
    Nowhere,
}

struct List {
    style: String,
    next: i64,
    step: i64,
    numbered: bool,
}

struct Reader<'a> {
    address: &'a Url,
    base: &'a Url,
    nodes: Vec<Node>,
    steps: Vec<Step<'a>>,
    lists: Vec<List>,
    /// Elements around the current one that show code within a line.
    in_code: usize,
    /// Abbreviations explained so far.
    explained: HashSet<String>,
}

impl<'a> Reader<'a> {
    fn open(&mut self, kind: Kind, region: Option<Region>) -> usize {
        let at = self.nodes.len();
        self.nodes.push(Node { kind, end: at + 1, region, hidden: false });
        at
    }

    fn say(&mut self, text: &str) {
        self.open(Kind::Text(text.into()), None);
    }

    fn push_children(&mut self, node: NodeRef<'a>) {
        self.steps.extend(node.children_it(true).map(Step::Visit));
    }

    fn visit(&mut self, node: NodeRef<'a>) {
        if let Some(text) = node.query_or(None, |node| match &node.data {
            NodeData::Text { contents } => Some(contents.clone()),
            _ => None,
        }) {
            self.open(Kind::Text(text), None);
            return;
        }
        let Some(element) = node.element_ref() else { return };
        let name: &str = &element.name.local;
        if is_left_out(name, &element, node) {
            return;
        }
        let hidden = hides(name, &element, node);
        if hidden && is_popup(&element) {
            return;
        }
        let first = self.nodes.len();
        self.read_element(name, &element, node);
        if hidden && let Some(node) = self.nodes.get_mut(first) {
            node.hidden = true;
        }
    }

    fn read_element(&mut self, name: &str, element: &Element, node: NodeRef<'a>) {
        let attribute = |name: &str| element.attr(name).filter(|value| !value.trim().is_empty());
        if let Some(address) = attribute("data-cfemail").and_then(|code| values::protected_address(&code)) {
            self.say(&address);
            return;
        }
        let mut close = Close {
            datetime: attribute("datetime").filter(|_| !matches!(name, "ins" | "del")).map(|v| v.to_string()),
            title: attribute("title").filter(|_| !matches!(name, "iframe" | "svg")).map(|v| v.to_string()),
            abbreviation: matches!(name, "abbr" | "acronym"),
            label: attribute("aria-label")
                .filter(|_| element.attr("role").is_some_and(|role| &*role == "img"))
                .map(|v| v.to_string()),
            ..Close::at(self.nodes.len())
        };
        let (role, region) = role(name, element);
        let kind = match role {
            "math" => {
                math::read(node, element, &mut self.steps);
                return;
            }
            "script" => {
                self.steps.push(Step::Say(
                    math::in_dollars(&node.text(), attribute("type").is_some_and(|t| t.contains("display"))).into(),
                ));
                return;
            }
            "pre" | "xmp" | "listing" | "plaintext" => {
                self.preformatted(node, element);
                return;
            }
            "code" | "kbd" | "samp" | "tt" if self.in_code == 0 && has_lines(node) => {
                self.preformatted(node, element);
                return;
            }
            "code" | "kbd" | "samp" | "tt" => {
                close.code = true;
                self.in_code += 1;
                Some(Kind::Code)
            }
            "br" => Some(Kind::LineBreak),
            "hr" => Some(Kind::Rule),
            "b" | "strong" => Some(Kind::Mark("**")),
            "i" | "em" => Some(Kind::Mark("*")),
            "s" | "del" | "strike" => Some(Kind::Mark("~~")),
            "sup" => Some(Kind::Raised),
            "sub" => Some(Kind::Lowered),
            "u" | "ins" | "mark" | "big" | "font" | "wbr" | "nobr" | "ruby" | "rb" | "thead" | "tbody" | "tfoot"
            | "tspan" | "mrow" | "mstyle" | "semantics" | "mpadded" => None,
            "msup" | "msub" | "msubsup" | "mover" | "munder" | "munderover" | "mfrac" | "msqrt" | "mroot" | "mtr"
            | "mtd" => {
                math::parts(name, node, &mut self.steps);
                return;
            }
            // A label in a drawing.
            "text" => {
                self.say(" ");
                Some(Kind::Label)
            }
            "q" | "rt" => {
                let (before, after) = if name == "q" { ("“", "”") } else { ("(", ")") };
                self.steps.push(Step::Say(after.into()));
                self.push_children(node);
                self.say(before);
                return;
            }
            "a" => {
                let target = attribute("href").map_or(Target::Nowhere, |href| self.target(&href));
                close.label = attribute("aria-label")
                    .or_else(|| attribute("title"))
                    .map(|v| v.to_string())
                    .or_else(|| icon_name(node));
                let kind = match &target {
                    Target::Page(address) => Kind::Link(address.clone()),
                    Target::Here | Target::Nowhere => Kind::Label,
                };
                close.link = Some(target);
                Some(kind)
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "heading" => Some(Kind::Heading(level(name, element))),
            "p" | "figure" | "article" | "section" | "nav" | "header" | "footer" | "aside" | "main" | "form"
            | "fieldset" | "details" | "dialog" | "address" | "dl" => Some(Kind::Paragraph),
            "blockquote" => Some(Kind::Quote),
            "ul" | "ol" | "menu" | "dir" => {
                close.list = true;
                self.list(name, node, element)
            }
            "li" => Some(Kind::Item(self.marker(element))),
            "dt" => Some(Kind::Term),
            "dd" => Some(Kind::Definition),
            "table" => {
                let layout = element.attr("role").is_some_and(|role| matches!(&*role, "presentation" | "none"));
                Some(Kind::Table { layout })
            }
            "caption" => Some(Kind::Caption),
            "tr" => {
                let group = node.parent();
                Some(Kind::Row {
                    group: group.map(|group| group.id),
                    header: group.is_some_and(|group| group.has_name("thead")),
                })
            }
            "td" | "th" => {
                let span = |name: &str| attribute(name).and_then(|value| value.trim().parse().ok()).unwrap_or(1);
                let to_the_end = |rows: usize| if rows == 0 { usize::MAX } else { rows };
                Some(Kind::Cell {
                    header: name == "th",
                    columns: span("colspan").max(1),
                    rows: to_the_end(span("rowspan")),
                })
            }
            "body" | "html" | "div" | "center" | "summary" | "legend" | "figcaption" | "hgroup" | "search"
            | "optgroup" | "frameset" => Some(Kind::Block),
            "img" | "iframe" | "frame" | "embed" | "object" | "video" | "audio" | "input" | "select" | "textarea" => {
                self.replaced(name, node, element);
                return;
            }
            // Anything else, such as `span`, `button` and custom elements.
            _ => Some(Kind::Label),
        };
        close.node = kind.map(|kind| self.open(kind, region));
        close.start = self.nodes.len();
        self.steps.push(Step::Close(close));
        self.push_children(node);
    }

    fn close(&mut self, close: Close) {
        if close.list {
            self.lists.pop();
        }
        self.in_code -= usize::from(close.code);
        if close.link.is_some() || close.title.is_some() || close.datetime.is_some() || close.label.is_some() {
            self.complete(&close);
        }
        if let Some(node) = close.node
            && node < self.nodes.len()
        {
            self.nodes[node].end = self.nodes.len();
        }
    }

    /// Adds what an element's attributes say beyond its content.
    fn complete(&mut self, close: &Close) {
        // Longer text is neither relative nor cut, and an icon is alone.
        const LOOK_AT: usize = 40;
        if self.nodes.len() - close.start > LOOK_AT {
            return;
        }
        let (mut text, mut pictures) = (String::new(), false);
        for node in &self.nodes[close.start..] {
            match &node.kind {
                Kind::Text(piece) => text.push_str(piece),
                Kind::Solid(_) | Kind::Preformatted { .. } => pictures = true,
                _ => {}
            }
        }
        if close.link == Some(Target::Here) && !text.contains(char::is_alphanumeric) && !pictures {
            // A mark that links to its own heading.
            self.nodes.truncate(close.node.unwrap_or(close.start));
        } else if text.trim().is_empty() && !pictures {
            match (&close.label, &close.link) {
                (Some(label), None | Some(Target::Page(_))) => {
                    self.nodes.truncate(close.start);
                    self.say(label);
                }
                (_, Some(_)) => {
                    // Keeps the space between its neighbours.
                    self.nodes.truncate(close.node.unwrap_or(close.start));
                    self.say(" ");
                }
                _ => {}
            }
        } else {
            let added = match &close.title {
                Some(title) if close.abbreviation => {
                    let new = !text.contains(title.as_str()) && self.explained.insert(title.clone());
                    new.then(|| values::flat(title))
                }
                title => values::exact(&text, close.datetime.as_deref(), title.as_deref()),
            };
            if let Some(added) = added {
                self.say(&format!(" ({added})"));
            }
        }
    }

    fn list(&mut self, name: &str, node: NodeRef<'_>, element: &Element) -> Option<Kind> {
        let number = |name: &str| element.attr(name).and_then(|value| value.trim().parse::<i64>().ok());
        let numbered = name == "ol";
        let reversed = numbered && element.attr("reversed").is_some();
        let start = number("start").unwrap_or_else(|| {
            if reversed {
                node.children_it(false).filter(|child| child.has_name("li")).count().try_into().unwrap_or(1)
            } else {
                1
            }
        });
        self.lists.push(List {
            style: element.attr("type").map(|style| style.to_string()).unwrap_or_default(),
            next: start,
            step: if reversed { -1 } else { 1 },
            numbered,
        });
        // A list right inside a list looks like part of the item before it.
        let nested = node.parent().is_some_and(|parent| parent.has_name("ul") || parent.has_name("ol"));
        Some(if nested { Kind::Item("  ".to_owned()) } else { Kind::List })
    }

    fn marker(&mut self, element: &Element) -> String {
        let Some(list) = self.lists.last_mut().filter(|list| list.numbered) else { return "- ".to_owned() };
        let number = element.attr("value").and_then(|value| value.trim().parse().ok()).unwrap_or(list.next);
        list.next = number.saturating_add(list.step);
        values::marker(&list.style, number)
    }

    fn target(&self, href: &str) -> Target {
        // Pages that change with their fragment use one like `#/docs` or `#!docs`.
        let is_route = |fragment: &str| fragment.starts_with(['/', '!']);
        let href = href.trim();
        if href.strip_prefix('#').is_some_and(|fragment| !is_route(fragment)) {
            return Target::Here;
        }
        let Ok(url) = self.base.join(href) else { return Target::Nowhere };
        if matches!(url.scheme(), "javascript" | "vbscript" | "data" | "blob" | "about") {
            return Target::Nowhere;
        }
        if url[..Position::AfterQuery] == self.address[..Position::AfterQuery] && !url.fragment().is_some_and(is_route)
        {
            return Target::Here;
        }
        Target::Page(destination(&url))
    }

    fn address(&self, reference: &str) -> Option<String> {
        match self.target(reference) {
            Target::Page(address) => Some(address),
            Target::Here | Target::Nowhere => None,
        }
    }

    fn preformatted(&mut self, node: NodeRef<'_>, element: &Element) {
        let (mut text, links) = lines(node);
        let links = links.into_iter().filter_map(|(text, href)| Some((text, self.address(&href)?)));
        let mut seen = HashSet::new();
        let links = links.filter(|(text, address)| text != address && seen.insert(address.clone())).collect();
        text.truncate(text.trim_end().len());
        let blank = text.len() - text.trim_start_matches('\n').len();
        text.drain(..blank);
        if !text.trim().is_empty() {
            self.open(Kind::Preformatted { language: language(node, element), text, links }, None);
        }
    }

    /// Pictures, frames, players and form controls.
    fn replaced(&mut self, name: &str, node: NodeRef<'a>, element: &Element) {
        let attribute = |name: &str| element.attr(name).filter(|value| !value.trim().is_empty());
        match name {
            "img" => {
                let Some(alt) = attribute("alt") else { return };
                let shown_as_text = attribute("class").is_some_and(|class| class.starts_with("mwe-math-fallback"));
                if shown_as_text && node.prev_element_sibling().is_some() {
                    return;
                }
                if !alt.contains(char::is_alphanumeric) {
                    self.say(&alt);
                    return;
                }
                let address = picture_address(element).and_then(|source| self.address(&source));
                let alt = values::flat(&alt).replace('[', "\\[").replace(']', "\\]");
                self.open(Kind::Solid(address.map_or(format!("![{alt}]"), |url| format!("![{alt}]({url})"))), None);
            }
            "input" => self.input(node, element),
            "select" => {
                let options: Vec<NodeRef<'_>> = node.descendants_it().filter(|n| n.has_name("option")).collect();
                let open = element.attr("multiple").is_some() || attribute("size").is_some_and(|size| &*size != "1");
                let selected: Vec<_> = options.iter().filter(|option| option.has_attr("selected")).collect();
                let shown = if open {
                    options.iter().collect()
                } else if selected.is_empty() {
                    options.iter().take(1).collect()
                } else {
                    selected
                };
                self.label(&shown.iter().map(|option| values::flat(&option.text())).collect::<Vec<_>>().join(", "));
            }
            "textarea" => {
                if node.text().trim().contains('\n') {
                    self.preformatted(node, element);
                } else {
                    self.label(&node.text());
                }
            }
            _ => {
                let source = |element: &Element| {
                    ["src", "data", "data-src"]
                        .iter()
                        .find_map(|name| element.attr(name).filter(|v| !v.trim().is_empty()))
                };
                let inside = || node.children_it(false).find(|child| child.has_name("source"));
                let source = source(element).or_else(|| source(&*inside()?.element_ref()?));
                let tiny =
                    ["width", "height"].iter().any(|side| attribute(side).is_some_and(|v| matches!(&*v, "0" | "1")));
                match source.and_then(|source| self.address(&source)).filter(|_| !tiny) {
                    Some(address) => {
                        let title =
                            attribute("title").or_else(|| attribute("aria-label")).map(|title| values::flat(&title));
                        let link = super::inline::link(title.as_deref().unwrap_or(&address), &address);
                        let block = self.open(Kind::Block, None);
                        self.open(Kind::Solid(link), None);
                        self.nodes[block].end = self.nodes.len();
                    }
                    None if name == "object" => self.push_children(node),
                    None => {}
                }
            }
        }
    }

    fn input(&mut self, node: NodeRef<'_>, element: &Element) {
        let kind = element.attr("type").map(|kind| kind.to_ascii_lowercase()).unwrap_or_default();
        let value = element.attr("value");
        match kind.as_str() {
            "hidden" | "password" | "file" | "color" | "range" => {}
            "image" => self.label(&element.attr("alt").unwrap_or_default()),
            "checkbox" | "radio" => {
                // Elsewhere it's often a switch that styles use, without anything to see.
                let labelled = node
                    .parent()
                    .and_then(|parent| parent.node_name())
                    .is_some_and(|name| matches!(&*name, "li" | "label" | "p" | "td" | "th"));
                if labelled {
                    self.label(if element.attr("checked").is_some() { "[x]" } else { "[ ]" });
                }
            }
            _ => self.label(&value.unwrap_or_default()),
        }
    }

    fn label(&mut self, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        let label = self.open(Kind::Label, None);
        self.say(&format!(" {text} "));
        self.nodes[label].end = self.nodes.len();
    }
}

/// Never part of what a reader sees.
fn is_left_out(name: &str, element: &Element, node: NodeRef<'_>) -> bool {
    let class = element.class();
    let class = class.as_deref().unwrap_or("");
    match name {
        "head" | "style" | "template" | "title" | "noscript" | "noframes" | "datalist" | "rp" | "colgroup"
        | "source" | "track" | "param" | "defs" | "symbol" | "desc" | "metadata" | "mjx-math" | "annotation"
        | "annotation-xml" | "mphantom" => true,
        "script" => !element.attr("type").is_some_and(|kind| kind.starts_with("math/tex")),
        "img" => is_before_tex(node) || node.parent().is_some_and(is_before_tex),
        "span" | "div" | "i" => {
            class.starts_with("MathJax") && is_before_tex(node)
                || class == "katex-html" && node.prev_element_sibling().is_some()
                || class.contains("material-icons")
                || class.contains("material-symbols")
        }
        _ => false,
    }
}

/// Whether this draws a formula that comes next as TeX.
fn is_before_tex(node: NodeRef<'_>) -> bool {
    let next = node.next_element_sibling();
    let after = next.and_then(|next| next.next_element_sibling());
    [next, after]
        .into_iter()
        .flatten()
        .any(|script| script.has_name("script") && script.attr("type").is_some_and(|kind| kind.starts_with("math/tex")))
}

/// Whether the page hides an element until a script or a click shows it.
fn hides(name: &str, element: &Element, node: NodeRef<'_>) -> bool {
    if matches!(name, "html" | "body") || element.attr("role").is_some_and(|role| &*role == "tabpanel") {
        return false;
    }
    if element.attr("hidden").is_some() || name == "dialog" && element.attr("open").is_none() {
        return true;
    }
    let Some(style) = element.attr("style") else { return false };
    let style: String = style.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    let hidden = style.contains("display:none") || style.contains("visibility:hidden");
    // Wikipedia hides its formulas behind pictures of them.
    hidden && !node.first_element_child().is_some_and(|child| child.has_name("math"))
}

/// Hidden notices, consent texts and dialogs that nothing has opened.
fn is_popup(element: &Element) -> bool {
    const WORDS: [&str; 22] = [
        "cookie",
        "consent",
        "cmplz",
        "gdpr",
        "privacy",
        "modal",
        "dialog",
        "popup",
        "popover",
        "overlay",
        "lightbox",
        "tooltip",
        "toast",
        "warning",
        "error",
        "alert",
        "browser",
        "newsletter",
        "subscribe",
        "login",
        "signin",
        "banner",
    ];
    let role =
        element.attr("role").is_some_and(|role| matches!(&*role, "dialog" | "alertdialog" | "alert" | "tooltip"));
    let named = [element.id(), element.class()].into_iter().flatten().any(|name| {
        let name = name.to_ascii_lowercase();
        WORDS.iter().any(|word| name.contains(word))
    });
    role || named || element.attr("popover").is_some()
}

/// The name to treat an element as, and what it's for.
fn role<'n>(name: &'n str, element: &Element) -> (&'n str, Option<Region>) {
    let role = element.attr("role");
    let role = role.as_deref().unwrap_or("");
    let region = match (role, name) {
        ("navigation" | "search", _) | ("", "nav" | "search") => Some(Region::Navigation),
        ("banner", _) | ("", "header") => Some(Region::Header),
        ("contentinfo", _) | ("", "footer") => Some(Region::Footer),
        ("complementary", _) | ("", "aside") => Some(Region::Aside),
        ("main", _) | ("", "main") => Some(Region::Main),
        ("article", _) | ("", "article") => Some(Region::Article),
        _ => None,
    };
    (if role == "heading" { "heading" } else { name }, region)
}

fn level(name: &str, element: &Element) -> usize {
    let level = if name.starts_with('h') && name.len() == 2 { name[1..].parse().ok() } else { None };
    level.or_else(|| element.attr("aria-level")?.trim().parse().ok()).unwrap_or(2).clamp(1, 6)
}

/// A URL that can't end a Markdown link early.
fn destination(url: &Url) -> String {
    let mut depth = 0_i32;
    let balanced = url.as_str().chars().all(|c| {
        depth += i32::from(c == '(') - i32::from(c == ')');
        depth >= 0
    }) && depth == 0;
    let mut text = url.as_str().replace(' ', "%20").replace('<', "%3C").replace('>', "%3E");
    if !balanced {
        text = text.replace('(', "%28").replace(')', "%29");
    }
    text
}

/// Pages that load pictures late have the address in another attribute.
fn picture_address(element: &Element) -> Option<StrTendril> {
    let plain = |name: &&str| {
        element.attr(name).filter(|value| !value.trim().is_empty() && !value.trim_start().starts_with("data:"))
    };
    let first = |name: &&str| plain(name).and_then(|set| set.split_whitespace().next().map(StrTendril::from));
    ["src", "data-src", "data-original", "data-lazy-src"]
        .iter()
        .find_map(plain)
        .or_else(|| ["srcset", "data-srcset"].iter().find_map(first))
}

/// What an icon in a link is called.
fn icon_name(link: NodeRef<'_>) -> Option<String> {
    const LOOK_AT: usize = 20;
    link.descendants_it().take(LOOK_AT).find_map(|node| {
        let name = if node.has_name("title") { node.text() } else { node.attr("aria-label")? };
        (!name.trim().is_empty()).then(|| name.to_string())
    })
}

fn starts_line(name: &str) -> bool {
    matches!(
        name,
        "div" | "p" | "li" | "tr" | "ol" | "ul" | "table" | "section" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
    )
}

/// Code with several lines, although it isn't marked as preformatted.
fn has_lines(code: NodeRef<'_>) -> bool {
    code.descendants_it().any(|node| node.node_name().is_some_and(|name| &*name == "br" || starts_line(&name)))
}

/// Preformatted text as it is, with the links in it.
fn lines(node: NodeRef<'_>) -> (String, Vec<(String, String)>) {
    enum Part<'a> {
        Visit(NodeRef<'a>),
        EndLine,
        EndLink(usize, String),
    }
    let new_line = |text: &mut String| {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
    };
    let (mut text, mut links) = (String::new(), Vec::new());
    let mut parts: Vec<Part<'_>> = node.children_it(true).map(Part::Visit).collect();
    while let Some(part) = parts.pop() {
        let node = match part {
            Part::Visit(node) => node,
            Part::EndLine => {
                new_line(&mut text);
                continue;
            }
            Part::EndLink(start, href) => {
                let name = values::flat(&text[start..]);
                if !name.is_empty() {
                    links.push((name, href));
                }
                continue;
            }
        };
        if node.is_text() {
            text.push_str(&node.text());
            continue;
        }
        let Some(element) = node.element_ref() else { continue };
        let name: &str = &element.name.local;
        match name {
            "br" => text.push('\n'),
            "script" | "style" | "template" | "noscript" | "button" | "svg" => continue,
            "a" => {
                if let Some(href) = element.attr("href") {
                    parts.push(Part::EndLink(text.len(), href.to_string()));
                }
            }
            _ if starts_line(name) => {
                new_line(&mut text);
                parts.push(Part::EndLine);
            }
            _ => {}
        }
        if let Some(address) = element.attr("data-cfemail").and_then(|code| values::protected_address(&code)) {
            text.push_str(&address);
            continue;
        }
        parts.extend(node.children_it(true).map(Part::Visit));
    }
    (text, links)
}

/// The language that a block of code names in its class, the one of its `code` or the one around it.
fn language(node: NodeRef<'_>, element: &Element) -> String {
    let inner = node.first_element_child().and_then(|child| child.class());
    let outer = node.parent().and_then(|parent| parent.class());
    let classes = [element.class(), inner, outer];
    let names = classes.iter().flatten().flat_map(|class| class.split_whitespace());
    let name = names.filter_map(|class| {
        ["language-", "lang-", "highlight-source-"].iter().find_map(|prefix| class.strip_prefix(prefix))
    });
    let is_name =
        |name: &&str| name.len() <= 20 && name.chars().all(|c| c.is_ascii_alphanumeric() || "+#-_.".contains(c));
    name.filter(is_name).find(|name| !matches!(*name, "none" | "text" | "plaintext" | "plain")).unwrap_or("").to_owned()
}
