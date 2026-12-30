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
    let mut reader =
        Reader { address, base, nodes: Vec::new(), steps: Vec::new(), lists: Vec::new(), explained: HashSet::new() };
    let page = reader.open(Kind::Paragraph, None);
    reader.steps.push(Step::Close(Close { node: Some(page), ..Close::default() }));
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
    /// The element's node, unless it only passes its content on.
    node: Option<usize>,
    /// How many nodes came before its content.
    start: usize,
    datetime: Option<StrTendril>,
    title: Option<StrTendril>,
    abbreviation: bool,
    /// Stands in for content that has no text.
    label: Option<StrTendril>,
    link: Option<Target>,
    list: bool,
}

#[derive(PartialEq)]
enum Target {
    Page(String),
    /// Another place on the same page.
    Here,
    /// Nothing that can be opened.
    Nowhere,
}

/// The numbers of a list's items.
struct Numbers {
    style: StrTendril,
    next: i64,
    step: i64,
}

struct Reader<'a> {
    address: &'a Url,
    base: &'a Url,
    nodes: Vec<Node>,
    steps: Vec<Step<'a>>,
    /// The lists around the current element, with their numbers if they have any.
    lists: Vec<Option<Numbers>>,
    /// Abbreviations explained so far.
    explained: HashSet<StrTendril>,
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
        let attribute = |name: &str| attribute(element, name);
        if let Some(address) = attribute("data-cfemail").and_then(|code| values::protected_address(&code)) {
            self.say(&address);
            return;
        }
        let (role, region) = role(name, element);
        // These read their own content.
        match role {
            "math" => return math::read(node, element, &mut self.steps),
            "msup" | "msub" | "msubsup" | "mover" | "munder" | "munderover" | "mfrac" | "msqrt" | "mroot" | "mtr"
            | "mtd" => return math::parts(name, node, &mut self.steps),
            "script" => {
                let display = attribute("type").is_some_and(|kind| kind.contains("display"));
                return self.steps.push(Step::Say(math::in_dollars(&node.text(), display).into()));
            }
            "q" => return self.between("“", node, "”"),
            "rt" => return self.between("(", node, ")"),
            "pre" | "xmp" | "listing" | "plaintext" => return self.preformatted(node, element),
            "code" | "kbd" | "samp" | "tt" if has_lines(node) => return self.preformatted(node, element),
            "textarea" if node.text().trim().contains('\n') => return self.preformatted(node, element),
            "textarea" => return self.label(&node.text()),
            "input" => return self.input(node, element),
            "select" => return self.select(node, element),
            "img" => return self.picture(node, element),
            "iframe" | "frame" | "embed" | "object" | "video" | "audio" => return self.player(name, node, element),
            _ => {}
        }
        let link = (role == "a").then(|| attribute("href").map_or(Target::Nowhere, |href| self.target(&href)));
        let is_transparent = matches!(
            role,
            "u" | "ins"
                | "mark"
                | "big"
                | "font"
                | "wbr"
                | "nobr"
                | "ruby"
                | "rb"
                | "thead"
                | "tbody"
                | "tfoot"
                | "tspan"
                | "mrow"
                | "mstyle"
                | "semantics"
                | "mpadded"
        );
        let kind = (!is_transparent).then(|| match role {
            "br" => Kind::LineBreak,
            "hr" => Kind::Rule,
            "b" | "strong" => Kind::Mark("**"),
            "i" | "em" => Kind::Mark("*"),
            "s" | "del" | "strike" => Kind::Mark("~~"),
            "sup" => Kind::Script { raised: true },
            "sub" => Kind::Script { raised: false },
            "code" | "kbd" | "samp" | "tt" => Kind::Code,
            "a" => match &link {
                Some(Target::Page(address)) => Kind::Link(address.clone()),
                _ => Kind::Label,
            },
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "heading" => Kind::Heading(level(name, element)),
            "p" | "figure" | "article" | "section" | "nav" | "header" | "footer" | "aside" | "main" | "form"
            | "fieldset" | "details" | "dialog" | "address" | "dl" => Kind::Paragraph,
            "blockquote" => Kind::Quote,
            "ul" | "ol" | "menu" | "dir" => self.list(name, node, element),
            "li" => Kind::Item(self.marker(element)),
            "dt" => Kind::Term,
            "dd" => Kind::Definition,
            "table" => {
                let layout = element.attr("role").is_some_and(|role| matches!(&*role, "presentation" | "none"));
                Kind::Table { layout }
            }
            "caption" => Kind::Caption,
            "tr" => {
                let group = node.parent();
                Kind::Row {
                    group: group.map(|group| group.id),
                    header: group.is_some_and(|group| group.has_name("thead")),
                }
            }
            "td" | "th" => {
                let span = |name: &str| attribute(name).and_then(|value| value.trim().parse().ok()).unwrap_or(1);
                let to_the_end = |rows: usize| if rows == 0 { usize::MAX } else { rows };
                Kind::Cell { header: name == "th", columns: span("colspan").max(1), rows: to_the_end(span("rowspan")) }
            }
            "body" | "html" | "div" | "center" | "summary" | "legend" | "figcaption" | "hgroup" | "search"
            | "optgroup" | "frameset" => Kind::Block,
            // A label in a drawing.
            "text" => {
                self.say(" ");
                Kind::Label
            }
            // Anything else, such as `span`, `button` and custom elements.
            _ => Kind::Label,
        });
        let label = match role {
            "a" => attribute("aria-label").or_else(|| attribute("title")).or_else(|| icon_name(node)),
            _ => attribute("aria-label").filter(|_| element.attr("role").is_some_and(|role| &*role == "img")),
        };
        let close = Close {
            node: kind.map(|kind| self.open(kind, region)),
            start: self.nodes.len(),
            datetime: attribute("datetime").filter(|_| !matches!(name, "ins" | "del")),
            title: attribute("title").filter(|_| name != "svg"),
            abbreviation: matches!(name, "abbr" | "acronym"),
            label,
            link,
            list: matches!(role, "ul" | "ol" | "menu" | "dir"),
        };
        self.steps.push(Step::Close(close));
        self.push_children(node);
    }

    fn between(&mut self, before: &str, node: NodeRef<'a>, after: &'static str) {
        self.say(before);
        self.steps.push(Step::Say(after.into()));
        self.push_children(node);
    }

    fn close(&mut self, close: Close) {
        if close.list {
            self.lists.pop();
        }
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
                    let new = !text.contains(&**title) && self.explained.insert(title.clone());
                    new.then(|| values::flat(title))
                }
                title => values::exact(&text, close.datetime.as_deref(), title.as_deref()),
            };
            if let Some(added) = added {
                self.say(&format!(" ({added})"));
            }
        }
    }

    fn list(&mut self, name: &str, node: NodeRef<'_>, element: &Element) -> Kind {
        let numbers = (name == "ol").then(|| {
            let step = if element.has_attr("reversed") { -1 } else { 1 };
            let items = || node.children_it(false).filter(|child| child.has_name("li")).map(|_| 1).sum();
            let first = attribute(element, "start").and_then(|start| start.trim().parse().ok());
            let next = first.unwrap_or_else(|| if step < 0 { items() } else { 1 });
            Numbers { style: element.attr("type").unwrap_or_default(), next, step }
        });
        self.lists.push(numbers);
        // A list right inside a list looks like part of the item before it.
        let nested = node.parent().is_some_and(|parent| parent.has_name("ul") || parent.has_name("ol"));
        if nested { Kind::Item("  ".to_owned()) } else { Kind::List }
    }

    fn marker(&mut self, element: &Element) -> String {
        let Some(Some(list)) = self.lists.last_mut() else { return "- ".to_owned() };
        let number = attribute(element, "value").and_then(|value| value.trim().parse().ok()).unwrap_or(list.next);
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
        let (text, links) = lines(node);
        let text = text.trim_end().trim_start_matches('\n');
        if text.is_empty() {
            return;
        }
        let mut seen = HashSet::new();
        let links = links.into_iter().filter_map(|(text, href)| Some((text, self.address(&href)?)));
        let links = links.filter(|(text, address)| text != address && seen.insert(address.clone())).collect();
        self.open(Kind::Preformatted { language: language(node, element), text: text.to_owned(), links }, None);
    }

    fn picture(&mut self, node: NodeRef<'_>, element: &Element) {
        let Some(alt) = attribute(element, "alt") else { return };
        let is_formula = attribute(element, "class").is_some_and(|class| class.starts_with("mwe-math-fallback"));
        if is_formula && node.prev_element_sibling().is_some() {
            // Wikipedia has the same formula as MathML before it.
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

    /// A link to what a frame or a player shows.
    fn player(&mut self, name: &str, node: NodeRef<'a>, element: &Element) {
        let source = |element: &Element| ["src", "data", "data-src"].iter().find_map(|name| attribute(element, name));
        let inside = || node.children_it(false).find(|child| child.has_name("source"));
        let source = source(element).or_else(|| source(&*inside()?.element_ref()?));
        let tiny = |side| attribute(element, side).is_some_and(|length| matches!(&*length, "0" | "1"));
        if let Some(address) = source.and_then(|source| self.address(&source))
            && !tiny("width")
            && !tiny("height")
        {
            let title = attribute(element, "title").or_else(|| attribute(element, "aria-label"));
            let title = title.map_or_else(|| address.clone(), |title| values::flat(&title));
            self.open_with(Kind::Block, Kind::Solid(super::inline::link(&title, &address)));
        } else if name == "object" {
            self.push_children(node);
        }
    }

    /// The options that show before anyone opens the list.
    fn select(&mut self, node: NodeRef<'_>, element: &Element) {
        let options: Vec<NodeRef<'_>> = node.descendants_it().filter(|node| node.has_name("option")).collect();
        let is_open = element.has_attr("multiple") || attribute(element, "size").is_some_and(|size| &*size != "1");
        let text = |option: &NodeRef<'_>| values::flat(&option.text());
        let shown = options.iter().filter(|option| is_open || option.has_attr("selected"));
        let mut shown: Vec<String> = shown.map(text).collect();
        if shown.is_empty() {
            shown.extend(options.first().map(text));
        }
        self.label(&shown.join(", "));
    }

    fn input(&mut self, node: NodeRef<'_>, element: &Element) {
        let kind = element.attr("type").map(|kind| kind.to_ascii_lowercase()).unwrap_or_default();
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
                    self.label(if element.has_attr("checked") { "[x]" } else { "[ ]" });
                }
            }
            _ => self.label(&element.attr("value").unwrap_or_default()),
        }
    }

    fn label(&mut self, text: &str) {
        if !text.trim().is_empty() {
            self.open_with(Kind::Label, Kind::Text(format!(" {text} ").into()));
        }
    }

    fn open_with(&mut self, kind: Kind, content: Kind) {
        let node = self.open(kind, None);
        self.open(content, None);
        self.nodes[node].end = self.nodes.len();
    }
}

fn attribute(element: &Element, name: &str) -> Option<StrTendril> {
    element.attr(name).filter(|value| !value.trim().is_empty())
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
    let level = name.strip_prefix('h').and_then(|level| level.parse().ok());
    let level = level.or_else(|| element.attr("aria-level")?.trim().parse().ok());
    level.unwrap_or(2).clamp(1, 6)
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
    let address = |name: &&str| attribute(element, name).filter(|value| !value.trim_start().starts_with("data:"));
    let sets = || ["srcset", "data-srcset"].iter().find_map(address);
    ["src", "data-src", "data-original", "data-lazy-src"]
        .iter()
        .find_map(address)
        .or_else(|| sets()?.split_whitespace().next().map(StrTendril::from))
}

/// What an icon in a link is called.
fn icon_name(link: NodeRef<'_>) -> Option<StrTendril> {
    const LOOK_AT: usize = 20;
    link.descendants_it().take(LOOK_AT).find_map(|node| {
        let name = if node.has_name("title") { node.text() } else { node.attr("aria-label")? };
        (!name.trim().is_empty()).then_some(name)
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
