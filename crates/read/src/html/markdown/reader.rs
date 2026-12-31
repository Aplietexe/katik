use super::outline::{Kind, Mark, Node, Outline, Region};
use super::{inline, math, values};
use crate::html::class_hides;
use dom_query::{Element, NodeData, NodeRef};
use html5ever::tendril::StrTendril;
use katik_core::args::names_page;
use std::borrow::Cow;
use std::collections::HashSet;
use url::{Position, Url};

/// From the HTML standard.
const MOST_COLUMNS_IN_A_CELL: usize = 1000;

pub fn read(root: NodeRef<'_>, address: &Url, base: &Url) -> Outline {
    let mut reader = Reader {
        address,
        base,
        nodes: Vec::new(),
        steps: Vec::new(),
        lists: Vec::new(),
        explained: HashSet::new(),
        controlled: HashSet::new(),
    };
    for ids in root.descendants_it().filter_map(|node| node.attr("aria-controls")) {
        reader.controlled.extend(ids.split_whitespace().map(str::to_owned));
    }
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
    Say(Cow<'static, str>),
    Close(Close),
}

#[derive(Default)]
pub struct Close {
    node: Option<usize>,
    content_start: usize,
    datetime: Option<StrTendril>,
    title: Option<StrTendril>,
    abbreviation: bool,
    fallback_text: Option<StrTendril>,
    holds_picture: bool,
    link: Option<Target>,
    list: bool,
}

#[derive(PartialEq)]
enum Target {
    Page(String),
    SamePage,
    Unopenable,
}

struct Numbers {
    next: i64,
    step: i64,
}

struct Reader<'a> {
    address: &'a Url,
    base: &'a Url,
    nodes: Vec<Node>,
    steps: Vec<Step<'a>>,
    lists: Vec<Option<Numbers>>,
    explained: HashSet<StrTendril>,
    controlled: HashSet<String>,
}

impl<'a> Reader<'a> {
    fn open(&mut self, kind: Kind, region: Option<Region>) -> usize {
        let at = self.nodes.len();
        self.nodes.push(Node { kind, subtree_end: at + 1, region, hidden: false });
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
        if hidden && (is_popup(&element) || name == "dialog" && is_form(node)) {
            return;
        }
        let is_answer = || element.id().is_some_and(|id| self.controlled.contains(&*id)) && holds_mostly_text(node);
        let may_be_scrap = hidden && !is_answer();
        let first = self.nodes.len();
        self.read_element(name, &element, node);
        if let Some(node) = self.nodes.get_mut(first) {
            node.hidden = may_be_scrap;
        }
    }

    fn read_element(&mut self, name: &str, element: &Element, node: NodeRef<'a>) {
        let attribute = |name: &str| attribute(element, name);
        if let Some(address) = attribute("data-cfemail").and_then(|code| values::protected_address(&code)) {
            self.say(&address);
            return;
        }
        let picture_name = attribute("aria-label").filter(|_| element.attr("role").is_some_and(|role| &*role == "img"));
        if is_icon(name, element) {
            if let Some(name) = picture_name {
                self.say(&name);
            }
            return;
        }
        let (treated_as, region) = treatment(name, element, node);
        match treated_as {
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
            "code" | "kbd" | "samp" | "tt" if has_several_lines(node, element) => {
                return self.preformatted(node, element);
            }
            "div" | "table" if is_sample(node) => return self.preformatted(node, element),
            "textarea" if node.text().trim().contains('\n') => return self.preformatted(node, element),
            "textarea" => return self.say_separately(&node.text()),
            "input" => return self.input(node, element),
            "select" => return self.select(node, element),
            "img" => return self.picture(element),
            "iframe" | "frame" | "embed" | "object" | "video" | "audio" => return self.player(name, node, element),
            "include-fragment" => self.files_of_release(element),
            _ => {}
        }
        let link = (treated_as == "a").then(|| attribute("href").map_or(Target::Unopenable, |href| self.target(&href)));
        let is_transparent = matches!(
            treated_as,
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
        let kind = (!is_transparent).then(|| match treated_as {
            "br" => Kind::LineBreak,
            "hr" => Kind::Rule,
            "b" | "strong" => Kind::Mark(Mark::Bold),
            "i" | "em" => Kind::Mark(Mark::Italic),
            "s" | "del" | "strike" => Kind::Mark(Mark::Strikethrough),
            "sup" => Kind::Script { raised: true },
            "sub" => Kind::Script { raised: false },
            "code" | "kbd" | "samp" | "tt" => Kind::Code,
            "a" => match &link {
                Some(Target::Page(address)) => Kind::Link(address.clone()),
                _ => Kind::Separate,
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
                Kind::Cell {
                    header: name == "th",
                    columns: span("colspan").clamp(1, MOST_COLUMNS_IN_A_CELL),
                    rows: to_the_end(span("rowspan")),
                }
            }
            "body" | "html" | "div" | "center" | "summary" | "legend" | "figcaption" | "hgroup" | "search"
            | "optgroup" | "frameset" => Kind::Block,
            "text" => {
                self.say(" ");
                Kind::Separate
            }
            _ => Kind::Separate,
        });
        let fallback_text = match treated_as {
            "a" => ["aria-label", "title", "alt"].into_iter().find_map(attribute).or_else(|| icon_name(node)),
            _ => picture_name,
        };
        let close = Close {
            node: kind.map(|kind| self.open(kind, region)),
            content_start: self.nodes.len(),
            datetime: attribute("datetime").filter(|_| !matches!(name, "ins" | "del")),
            title: attribute("title").filter(|_| name != "svg"),
            abbreviation: matches!(name, "abbr" | "acronym"),
            fallback_text,
            holds_picture: treated_as == "a" && holds_picture(node),
            link,
            list: matches!(treated_as, "ul" | "ol" | "menu" | "dir"),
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
        if close.link.is_some() || close.title.is_some() || close.datetime.is_some() || close.fallback_text.is_some() {
            self.complete(&close);
        }
        if let Some(node) = close.node
            && node < self.nodes.len()
        {
            self.nodes[node].subtree_end = self.nodes.len();
        }
    }

    fn complete(&mut self, close: &Close) {
        let (mut text, mut has_pictures, mut hidden_end) = (String::new(), false, 0);
        for (at, node) in self.nodes.iter().enumerate().skip(close.content_start) {
            if node.hidden {
                hidden_end = hidden_end.max(node.subtree_end);
            }
            match &node.kind {
                _ if at < hidden_end => {}
                Kind::Text(piece) => text.push_str(piece),
                Kind::FinishedMarkdown(_) | Kind::Preformatted { .. } => has_pictures = true,
                _ => {}
            }
        }
        let is_sign = !text.contains(char::is_alphanumeric) && !has_pictures;
        let marks_its_own_heading = close.link == Some(Target::SamePage) && is_sign;
        let shows_nothing = text.trim().is_empty() && !has_pictures;
        if marks_its_own_heading {
            self.remove_element(close);
        } else if shows_nothing {
            match (&close.fallback_text, &close.link) {
                (Some(fallback_text), None | Some(Target::Page(_))) => self.replace_content(close, fallback_text),
                (_, Some(Target::Page(address))) if close.holds_picture && self.leads_on(address) => {
                    self.nodes.truncate(close.content_start);
                    let node = &mut self.nodes[close.content_start - 1];
                    node.kind = Kind::LinkedPicture(address.clone());
                }
                (_, Some(_)) => self.replace_element_with_space(close),
                _ => {}
            }
        } else {
            self.add_exact_value(close, &text);
        }
    }

    /// Many pictures lead only to a larger one, and logos to the front page.
    fn leads_on(&self, address: &str) -> bool {
        let Ok(url) = Url::parse(address) else { return false };
        let is_picture = url.path().ends_with(".svg") || image::ImageFormat::from_path(url.path()).is_ok();
        let is_front_page = url.path() == "/" && url.host() == self.address.host();
        !is_picture && !is_front_page
    }

    fn remove_element(&mut self, close: &Close) {
        self.nodes.truncate(close.node.unwrap_or(close.content_start));
    }

    fn replace_element_with_space(&mut self, close: &Close) {
        self.remove_element(close);
        self.say(" ");
    }

    fn replace_content(&mut self, close: &Close, text: &str) {
        self.nodes.truncate(close.content_start);
        self.say(text);
    }

    fn add_exact_value(&mut self, close: &Close, text: &str) {
        let added = match &close.title {
            Some(title) if close.abbreviation => {
                let is_new = !text.contains(&**title) && self.explained.insert(title.clone());
                is_new.then(|| values::flat(title))
            }
            title => values::exact(text, close.datetime.as_deref(), title.as_deref()),
        };
        if let Some(added) = added {
            self.say(&format!(" ({added})"));
        }
    }

    fn list(&mut self, name: &str, node: NodeRef<'_>, element: &Element) -> Kind {
        let numbers = (name == "ol").then(|| {
            let step = if element.has_attr("reversed") { -1 } else { 1 };
            let items = || node.children_it(false).filter(|child| child.has_name("li")).map(|_| 1).sum();
            let first = attribute(element, "start").and_then(|start| start.trim().parse().ok());
            let next = first.unwrap_or_else(|| if step < 0 { items() } else { 1 });
            Numbers { next, step }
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
        format!("{number}. ")
    }

    fn target(&self, href: &str) -> Target {
        let href = href.trim();
        if href.strip_prefix('#').is_some_and(|fragment| !names_page(fragment)) {
            return Target::SamePage;
        }
        let Ok(url) = self.base.join(href).map(without_google) else { return Target::Unopenable };
        if matches!(url.scheme(), "javascript" | "vbscript" | "data" | "blob" | "about") {
            return Target::Unopenable;
        }
        if url[..Position::AfterQuery] == self.address[..Position::AfterQuery]
            && !url.fragment().is_some_and(names_page)
        {
            return Target::SamePage;
        }
        Target::Page(link_safe(&url))
    }

    fn address(&self, reference: &str) -> Option<String> {
        match self.target(reference) {
            Target::Page(address) => Some(address),
            Target::SamePage | Target::Unopenable => None,
        }
    }

    fn preformatted(&mut self, node: NodeRef<'_>, element: &Element) {
        if is_line_number(element, node) {
            return;
        }
        let (text, links) = text_and_links(node);
        let text = text.trim_end().trim_start_matches('\n');
        if text.is_empty() {
            return;
        }
        let mut seen = HashSet::new();
        let links = links.into_iter().filter_map(|(text, href)| Some((text, self.address(&href)?)));
        let links = links.filter(|(text, address)| text != address && seen.insert(address.clone())).collect();
        self.open(Kind::Preformatted { language: language(node, element), text: text.to_owned(), links }, None);
    }

    fn picture(&mut self, element: &Element) {
        let Some(alt) = attribute(element, "alt") else { return };
        if !alt.contains(char::is_alphanumeric) {
            self.say(&alt);
            return;
        }
        let address = picture_address(element).and_then(|source| self.address(&source));
        let alt = values::flat(&alt).replace('[', "\\[").replace(']', "\\]");
        self.open(Kind::FinishedMarkdown(address.map_or(format!("![{alt}]"), |url| format!("![{alt}]({url})"))), None);
    }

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
            self.open_with(Kind::Block, Kind::FinishedMarkdown(inline::link(&title, &address)));
        } else if name == "object" {
            self.push_children(node);
        }
    }

    /// A page of releases on GitHub has the first ten files of a release or none, and the address of the whole list.
    fn files_of_release(&mut self, element: &Element) {
        let address = attribute(element, "src").or_else(|| attribute(element, "data-deferred-src"));
        let address = address.filter(|address| address.contains("/releases/expanded_assets/"));
        if let Some(address) = address.and_then(|address| self.address(&address)) {
            self.open_with(Kind::Block, Kind::FinishedMarkdown(inline::link(&address, &address)));
        }
    }

    fn select(&mut self, node: NodeRef<'_>, element: &Element) {
        let options: Vec<NodeRef<'_>> = node.descendants_it().filter(|node| node.has_name("option")).collect();
        let is_open = element.has_attr("multiple") || attribute(element, "size").is_some_and(|size| &*size != "1");
        let text = |option: &NodeRef<'_>| values::flat(&option.text());
        let shown = options.iter().filter(|option| is_open || option.has_attr("selected"));
        let mut shown: Vec<String> = shown.map(text).collect();
        if shown.is_empty() {
            shown.extend(options.first().map(text));
        }
        self.say_separately(&shown.join(", "));
    }

    fn input(&mut self, node: NodeRef<'_>, element: &Element) {
        let kind = element.attr("type").map(|kind| kind.to_ascii_lowercase()).unwrap_or_default();
        match kind.as_str() {
            "hidden" | "password" | "file" | "color" | "range" => {}
            "image" => self.say_separately(&element.attr("alt").unwrap_or_default()),
            "checkbox" | "radio" => {
                // Elsewhere it's often a switch that styles use, without anything to see.
                let labelled = node
                    .parent()
                    .and_then(|parent| parent.node_name())
                    .is_some_and(|name| matches!(&*name, "li" | "label" | "p" | "td" | "th"));
                if labelled {
                    self.say_separately(if element.has_attr("checked") { "[x]" } else { "[ ]" });
                }
            }
            _ => self.say_separately(&element.attr("value").unwrap_or_default()),
        }
    }

    fn say_separately(&mut self, text: &str) {
        if !text.trim().is_empty() {
            self.open_with(Kind::Separate, Kind::Text(format!(" {text} ").into()));
        }
    }

    fn open_with(&mut self, kind: Kind, content: Kind) {
        let node = self.open(kind, None);
        self.open(content, None);
        self.nodes[node].subtree_end = self.nodes.len();
    }
}

fn attribute(element: &Element, name: &str) -> Option<StrTendril> {
    element.attr(name).filter(|value| !value.trim().is_empty())
}

fn is_left_out(name: &str, element: &Element, node: NodeRef<'_>) -> bool {
    let class = element.class();
    let class = class.as_deref().unwrap_or("");
    match name {
        "head" | "style" | "template" | "title" | "noscript" | "noframes" | "datalist" | "rp" | "colgroup"
        | "source" | "track" | "param" | "defs" | "symbol" | "desc" | "metadata" | "mjx-math" | "annotation"
        | "annotation-xml" | "mphantom" => true,
        // GitHub has its closed menus there, and the name of each file in a folder once more for small screens.
        "details-menu" => true,
        "td" => class == "react-directory-row-name-cell-small-screen",
        // In Rust's documentation this button runs the sample before it, and its address holds the sample once more.
        "a" => class == "test-arrow",
        "script" => !element.attr("type").is_some_and(|kind| kind.starts_with("math/tex")),
        "img" => is_before_tex(node) || node.parent().is_some_and(is_before_tex),
        "span" | "div" | "i" => {
            class.starts_with("MathJax") && is_before_tex(node)
                || class == "katex-html" && node.prev_element_sibling().is_some()
        }
        _ => false,
    }
}

/// These fonts draw an icon in place of a word such as `check`.
fn is_icon(name: &str, element: &Element) -> bool {
    let is_font = |class: StrTendril| class.contains("material-icons") || class.contains("material-symbols");
    matches!(name, "span" | "div" | "i") && element.class().is_some_and(is_font)
}

fn is_before_tex(node: NodeRef<'_>) -> bool {
    let next = node.next_element_sibling();
    let after = next.and_then(|next| next.next_element_sibling());
    [next, after]
        .into_iter()
        .flatten()
        .any(|script| script.has_name("script") && script.attr("type").is_some_and(|kind| kind.starts_with("math/tex")))
}

fn hides(name: &str, element: &Element, node: NodeRef<'_>) -> bool {
    if matches!(name, "html" | "body") || element.attr("role").is_some_and(|role| &*role == "tabpanel") {
        return false;
    }
    let hidden = element.attr("hidden").is_some_and(|value| !value.eq_ignore_ascii_case("until-found"))
        || element.has_attr("inert");
    let by_class = element.class().is_some_and(|class| class_hides(&class));
    if hidden || by_class || name == "dialog" && element.attr("open").is_none() || is_in_closed_menu(name, node) {
        return true;
    }
    let Some(style) = element.attr("style") else { return false };
    let style: String = style.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    style.contains("display:none") || style.contains("visibility:hidden")
}

/// Elsewhere what opens in `<details>` is an answer, a list of sources or another part of the text.
fn is_in_closed_menu(name: &str, node: NodeRef<'_>) -> bool {
    let is_article = |outer: NodeRef<'_>| outer.has_name("main") || outer.has_name("article");
    let holds_menus = |outer: NodeRef<'_>| {
        outer.has_name("nav") || outer.has_name("header") && !outer.ancestors_it(None).any(is_article)
    };
    let is_tip = |details: &NodeRef<'_>| {
        let class = details.class().unwrap_or_default().to_ascii_lowercase();
        class.contains("tooltip") || class.contains("popover")
    };
    let is_closed = |parent: &NodeRef<'_>| parent.has_name("details") && !parent.has_attr("open");
    let is_menu = |details: NodeRef<'_>| is_tip(&details) || details.ancestors_it(None).any(holds_menus);
    name != "summary" && node.parent().filter(is_closed).is_some_and(is_menu)
}

fn holds_mostly_text(node: NodeRef<'_>) -> bool {
    let letters = |node: NodeRef<'_>| node.text().chars().filter(|c| c.is_alphanumeric()).count();
    let mut letters_in_links = 0;
    for inside in node.descendants_it() {
        match inside.node_name().as_deref() {
            Some("button" | "input" | "select" | "textarea") => return false,
            Some("a") => letters_in_links += letters(inside),
            _ => {}
        }
    }
    letters_in_links * 2 < letters(node)
}

fn is_form(node: NodeRef<'_>) -> bool {
    node.descendants_it().any(|inside| matches!(inside.node_name().as_deref(), Some("input" | "select" | "textarea")))
}

fn is_popup(element: &Element) -> bool {
    const NAMES: [&str; 17] = [
        "consent",
        "cmplz",
        "gdpr",
        "modal",
        "dialog",
        "popup",
        "popover",
        "overlay",
        "tooltip",
        "warning",
        "error",
        "alert",
        "browser",
        "newsletter",
        "subscribe",
        "signin",
        "banner",
    ];
    let role =
        element.attr("role").is_some_and(|role| matches!(&*role, "dialog" | "alertdialog" | "alert" | "tooltip"));
    let named = [element.id(), element.class()].into_iter().flatten().any(|names| {
        let names = with_words_apart(&names);
        let mut words = names.split(|c: char| !c.is_alphabetic());
        words.any(|word| word.starts_with("cookie") || NAMES.contains(&word))
    });
    role || named
}

fn with_words_apart(names: &str) -> String {
    let mut apart = String::new();
    for c in names.chars() {
        if c.is_uppercase() && apart.ends_with(char::is_lowercase) {
            apart.push(' ');
        }
        apart.push(c);
    }
    apart.to_lowercase()
}

fn treatment<'n>(name: &'n str, element: &Element, node: NodeRef<'_>) -> (&'n str, Option<Region>) {
    let role = element.attr("role");
    let role = role.as_deref().unwrap_or("");
    let region = match (role, name) {
        ("navigation" | "search", _) | ("", "nav" | "search") => Some(Region::Navigation),
        ("banner", _) | ("", "header") => Some(Region::Header),
        // Between paragraphs these hold a remark, the author of a quotation or, on Discourse, a quotation.
        ("contentinfo" | "complementary", _) | ("", "footer" | "aside") if is_beside_text(node) => None,
        ("contentinfo", _) | ("", "footer") => Some(Region::Footer),
        ("complementary", _) | ("", "aside") => Some(Region::Aside),
        ("main", _) | ("", "main") => Some(Region::Main),
        // Google's slides are such groups, each with its notes in an `<aside>`.
        ("article" | "group", _) | ("", "article") => Some(Region::Article),
        // Closed menus of Bootstrap and of Git's manuals.
        _ if ["dropdown-menu", "dropdown-panel"].iter().any(|class| node.has_class(class)) => Some(Region::Dropdown),
        _ => None,
    };
    // Lobsters calls each comment a heading.
    let is_heading = role == "heading" && !node.descendants_it().any(|inside| inside.has_name("p"));
    // The documentation sites of Mintlify have their paragraphs in such a `<span>`.
    let is_paragraph = element.attr("data-as").is_some_and(|name| &*name == "p");
    let treated_as = if is_heading {
        "heading"
    } else if is_paragraph {
        "p"
    } else if name == "area" {
        "a"
    } else {
        name
    };
    (treated_as, region)
}

fn is_beside_text(node: NodeRef<'_>) -> bool {
    const NAMES: [&str; 12] = ["p", "ul", "ol", "dl", "pre", "blockquote", "h1", "h2", "h3", "h4", "h5", "h6"];
    let beside = [node.prev_element_sibling(), node.next_element_sibling()];
    beside.into_iter().flatten().any(|other| other.node_name().is_some_and(|name| NAMES.contains(&&*name)))
}

fn level(name: &str, element: &Element) -> usize {
    let level = name.strip_prefix('h').and_then(|level| level.parse().ok());
    let level = level.or_else(|| element.attr("aria-level")?.trim().parse().ok());
    level.unwrap_or(2).clamp(1, 6)
}

/// The links of a Google document lead to `https://www.google.com/url?q=ADDRESS` and more parameters.
fn without_google(url: Url) -> Url {
    if url.host_str() != Some("www.google.com") || url.path() != "/url" {
        return url;
    }
    let address = url.query_pairs().find(|(name, _)| name == "q");
    address.and_then(|(_, address)| Url::parse(&address).ok()).unwrap_or(url)
}

fn link_safe(url: &Url) -> String {
    let text = url.as_str().replace(' ', "%20").replace('<', "%3C").replace('>', "%3E").replace('|', "%7C");
    if inline::is_balanced(&text, '(', ')') { text } else { text.replace('(', "%28").replace(')', "%29") }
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

fn holds_picture(link: NodeRef<'_>) -> bool {
    let is_part_of_picture = link.has_name("area");
    is_part_of_picture || link.descendants_it().any(|node| ["img", "svg", "i"].iter().any(|name| node.has_name(name)))
}

fn icon_name(link: NodeRef<'_>) -> Option<StrTendril> {
    link.descendants_it().find_map(|node| {
        let name = match &*node.node_name()? {
            "title" => Some(node.text()),
            "i" => node.attr("aria-label").or_else(|| node.attr("title")),
            _ => node.attr("aria-label"),
        };
        name.filter(|name| !name.trim().is_empty())
    })
}

fn starts_line(name: &str) -> bool {
    const NAMES: [&str; 18] = [
        "div", "p", "li", "tr", "ol", "ul", "table", "section", "pre", "center", "details", "summary", "h1", "h2",
        "h3", "h4", "h5", "h6",
    ];
    NAMES.contains(&name)
}

/// Samples that stand neither in `<pre>` nor in `<code>`.
fn is_sample(node: NodeRef<'_>) -> bool {
    let is_only_text = || node.children_it(false).all(|child| child.is_text());
    let jetbrains = || node.has_class("code-block") && is_only_text();
    let is_line_or_part = |first: NodeRef<'_>| first.has_class("line") || first.has_class("foldopen");
    let doxygen = || node.has_class("fragment") && node.first_element_child().is_some_and(is_line_or_part);
    let gist = || node.has_class("js-file-line-container");
    jetbrains() || doxygen() || gist()
}

/// The first class says so, as in `token-line` or `CodeLines`. Later ones can say that a comment is one line long.
fn is_line(node: &NodeRef<'_>) -> bool {
    let says_so =
        |name: &str| name.starts_with("line") || ["-line", "_line", "Line"].iter().any(|word| name.contains(word));
    node.class().is_some_and(|class| class.split_whitespace().next().is_some_and(says_so))
}

fn has_several_lines(code: NodeRef<'_>, element: &Element) -> bool {
    // Without a highlighter, a line break in the text comes from the page's editor.
    !language(code, element).is_empty() && code.text().trim().contains('\n')
        || code.descendants_it().any(|node| node.node_name().is_some_and(|name| &*name == "br" || starts_line(&name)))
}

/// Parts of a sample that aren't code.
fn is_beside_code(name: &str, element: &Element, node: NodeRef<'_>) -> bool {
    match name {
        "script" | "style" | "template" | "noscript" | "svg" => true,
        // Supabase has names in its samples as buttons. Those for copying stand outside the code.
        "button" => !node.ancestors_it(None).any(|outer| outer.has_name("code")),
        // Google's documentation has the name of a file in its samples.
        "div" if node.has_class("nocode") => true,
        // Laravel has each sample once per color theme.
        "code" if element.has_attr("data-theme") => {
            node.prev_element_sibling().is_some_and(|before| before.text() == node.text())
        }
        _ => hides(name, element, node) || is_line_number(element, node) || explains_a_name(element, node),
    }
}

/// Some samples explain a name when the mouse is over it. These are the ways of Doxygen, Vue, Svelte and Shiki.
fn explains_a_name(element: &Element, node: NodeRef<'_>) -> bool {
    let is_hidden = || element.attr("aria-hidden").is_some_and(|hidden| &*hidden == "true");
    let waits = || node.parent().and_then(|name| name.class()).is_some_and(|class| &*class == "twoslash-hover");
    node.has_class("ttc") || node.has_class("v-popper__popper--hidden") || is_popup(element) && (is_hidden() || waits())
}

/// Line numbers have a class that says so or their own number as an id, as in `<a id="L7">7</a>`.
fn is_line_number(element: &Element, node: NodeRef<'_>) -> bool {
    let says_so = |name: &str| {
        let name = name.to_ascii_lowercase().replace('-', "");
        let ends = ["lineno", "linenos", "linenumber", "linenumbers", "lines"];
        matches!(&*name, "ln" | "lnt") || ends.iter().any(|end| name.ends_with(end))
    };
    let is_own = |id: &str| {
        let number = id.trim_start_matches(|c: char| c.is_ascii_alphabetic());
        !number.is_empty() && number == node.text().trim()
    };
    let is_marked = element.class().is_some_and(|class| class.split_whitespace().any(says_so))
        || element.id().is_some_and(|id| is_own(&id));
    is_marked && node.text().chars().all(|c| c.is_ascii_digit() || c.is_whitespace())
}

fn text_and_links(node: NodeRef<'_>) -> (String, Vec<(String, String)>) {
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
            // The space between the rows and cells of a table or between Doxygen's lines doesn't show.
            let doesnt_show = |around: NodeRef<'_>| match around.node_name().as_deref() {
                Some("table" | "tbody" | "tr") => true,
                Some("div") => around.has_class("fragment") || around.has_class("foldopen"),
                _ => false,
            };
            if !node.parent().is_some_and(doesnt_show) {
                text.push_str(&node.text());
            }
            continue;
        }
        let Some(element) = node.element_ref() else { continue };
        let name: &str = &element.name.local;
        if is_beside_code(name, &element, node) {
            continue;
        }
        match name {
            "br" => text.push('\n'),
            "a" => {
                if let Some(href) = element.attr("href") {
                    parts.push(Part::EndLink(text.len(), href.to_string()));
                }
            }
            // Vue has the names it explains in such blocks.
            _ if starts_line(name) && !node.has_class("v-popper") => {
                new_line(&mut text);
                parts.push(Part::EndLine);
            }
            // Some sites leave the breaks between lines to their style.
            "span" if is_line(&node) && node.prev_sibling().is_some_and(|before| is_line(&before)) => {
                new_line(&mut text);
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
