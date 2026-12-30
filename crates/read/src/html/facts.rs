//! What the judge needs to know about a document.

#[cfg(test)]
mod tests;

use super::Html;
use dom_query::{Element, NodeData, NodeRef};
use katik_core::judge::{Page, weight};
use serde_json::Value;
use url::Url;

/// Where a text belongs. An element inside another takes the later of the two places.
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    #[default]
    Main,
    Menu,
    Dialog,
    Hidden,
    Title,
    Code,
    Data,
    Nowhere,
}

#[derive(Clone, Copy, Default)]
struct Inside {
    place: Place,
    /// In a link or a button.
    link: bool,
    heading: bool,
    article: bool,
}

/// The text between two block boundaries.
#[derive(Default)]
struct Block {
    text: String,
    /// The weight of the part in links and buttons.
    linked: usize,
    inside: Inside,
}

impl Html {
    pub fn facts(&self, address: &Url) -> Page {
        let mut reader = Reader::new(address);
        reader.walk(self.document.root());
        let paid = std::mem::take(&mut reader.paid);
        let mut page = reader.page;
        if !paid.is_empty() {
            let parts = paid.iter().filter_map(|selector| self.document.try_select(selector));
            let weights = parts.flat_map(|part| part.nodes().to_vec()).map(|part| {
                let mut reader = Reader::new(address);
                reader.walk(part);
                reader.page.prose + reader.page.hidden
            });
            page.sold = Some(weights.sum());
        }
        page
    }
}

struct Reader<'a> {
    page: Page,
    block: Block,
    address: &'a Url,
    /// Selectors of what the site marks as paid.
    paid: Vec<String>,
}

impl<'a> Reader<'a> {
    fn new(address: &'a Url) -> Self {
        Self { page: Page::default(), block: Block::default(), address, paid: Vec::new() }
    }

    fn walk(&mut self, root: NodeRef<'_>) {
        let mut open: Vec<(NodeRef<'_>, Inside, bool)> = Vec::new();
        let mut next = root.first_child();
        let mut inside = Inside::default();
        while let Some(node) = next {
            let (now, block) = self.enter(&node, inside);
            if block {
                self.end_block();
            }
            if let Some(child) = node.first_child() {
                open.push((node, inside, block));
                inside = now;
                next = Some(child);
                continue;
            }
            if block {
                self.end_block();
            }
            next = node.next_sibling();
            while next.is_none() {
                let Some((parent, before, block)) = open.pop() else { return self.end_block() };
                if block {
                    self.end_block();
                }
                inside = before;
                next = parent.next_sibling();
            }
        }
    }

    /// Returns what applies to the node's children, and whether the node starts and ends a block.
    fn enter(&mut self, node: &NodeRef<'_>, inside: Inside) -> (Inside, bool) {
        node.query_or((inside, false), |node| match &node.data {
            NodeData::Text { contents } => {
                self.text(contents, inside);
                (inside, false)
            }
            NodeData::Element(element) => self.element(element, inside),
            _ => (inside, false),
        })
    }

    fn text(&mut self, text: &str, inside: Inside) {
        match inside.place {
            Place::Code => return add(&mut self.page.code, text),
            Place::Data => return self.data(text),
            Place::Nowhere => return,
            Place::Main | Place::Menu | Place::Dialog | Place::Hidden | Place::Title => {}
        }
        if self.block.text.is_empty() {
            self.block.inside = inside;
        }
        self.block.text.push_str(text);
        if inside.link {
            self.block.linked += weight(text);
        }
    }

    fn end_block(&mut self) {
        let block = std::mem::take(&mut self.block);
        let text = block.text.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty() {
            return;
        }
        let own = weight(&text).saturating_sub(block.linked);
        let page = &mut self.page;
        match block.inside.place {
            Place::Main => {
                page.own += own;
                if own >= 80 {
                    page.prose += own;
                }
                if block.inside.heading {
                    add(&mut page.headings, &text);
                }
                add(&mut page.text, &text);
            }
            Place::Title => add(&mut page.title, &text),
            Place::Hidden => {
                if own >= 80 {
                    page.hidden += own;
                }
                add(&mut page.rest, &text);
            }
            _ => {
                if block.inside.heading {
                    add(&mut page.headings, &text);
                }
                add(&mut page.rest, &text);
            }
        }
    }

    /// An article can arrive as data for search engines.
    fn data(&mut self, json: &str) {
        let Ok(data) = serde_json::from_str::<Value>(json) else { return };
        let mut open = vec![&data];
        while let Some(value) = open.pop() {
            match value {
                Value::Array(values) => open.extend(values),
                Value::Object(fields) => {
                    if let Some(Value::String(article)) = fields.get("articleBody") {
                        self.page.data += weight(article);
                        add(&mut self.page.rest, article);
                    }
                    let is_sold = match fields.get("isAccessibleForFree") {
                        Some(Value::Bool(free)) => !free,
                        Some(Value::String(free)) => free.eq_ignore_ascii_case("false"),
                        _ => false,
                    };
                    // Museums and songs use the same word.
                    self.page.paid |= is_sold && fields.get("@type").is_some_and(is_document);
                    let part = fields.get("cssSelector").and_then(Value::as_str).filter(|_| is_sold);
                    self.paid.extend(part.map(str::to_owned));
                    open.extend(fields.values().filter(|value| value.is_array() || value.is_object()));
                }
                _ => {}
            }
        }
    }

    fn element(&mut self, element: &Element, mut inside: Inside) -> (Inside, bool) {
        let name: &str = &element.name.local;
        let attribute =
            |name: &str| element.attrs.iter().find(|a| &a.name.local == name).map(|a| a.value.as_ref() as &str);
        let is = |name: &str, value: &str| attribute(name).is_some_and(|v| v.trim().eq_ignore_ascii_case(value));

        let place = match name {
            "title" => Place::Title,
            "script" if is("type", "application/ld+json") => Place::Data,
            "script" => Place::Code,
            "style" | "svg" | "noscript" | "noframes" | "template" | "select" | "textarea" | "iframe" | "object"
            | "video" | "audio" | "canvas" => Place::Nowhere,
            // Before what is hidden, because a closed dialog is no part of the article.
            _ if !matches!(name, "body" | "html") && is_dialog(name, attribute) => Place::Dialog,
            _ if attribute("hidden").is_some()
                || is("aria-hidden", "true")
                || attribute("style").is_some_and(invisible) =>
            {
                Place::Hidden
            }
            "body" | "html" => Place::Main,
            _ if is_menu(name, attribute("role"), inside.article) => Place::Menu,
            _ => Place::Main,
        };
        inside.place = inside.place.max(place);
        inside.article |= matches!(name, "article" | "main");
        inside.link |= matches!(name, "a" | "button");
        inside.heading |= name == "h1";

        let page = &mut self.page;
        let visible = inside.place <= Place::Menu;
        match name {
            "a" if attribute("href").is_some() && inside.place == Place::Main => page.links += 1,
            "img" | "picture" | "video" | "audio" | "embed" | "canvas" | "object" if inside.place == Place::Main => {
                page.media += 1;
            }
            "iframe" => {
                add(&mut page.code, attribute("src").unwrap_or_default());
                page.media += 1;
            }
            "frame" => {
                let source = attribute("src").and_then(|source| self.address.join(source).ok());
                page.frames += usize::from(source.is_some_and(|source| source.host() == self.address.host()));
            }
            "form" => add(&mut page.code, attribute("action").unwrap_or_default()),
            "input" if visible && ["text", "search"].contains(&attribute("type").unwrap_or("text")) => {
                add(&mut page.rest, attribute("value").unwrap_or_default());
            }
            "script" => {
                add(&mut page.code, attribute("src").unwrap_or_default());
                page.scripts += usize::from(!is("type", "application/ld+json"));
            }
            "meta" => {
                let content = attribute("content").unwrap_or_default();
                if is("http-equiv", "refresh") {
                    page.refresh |= leads_on(content);
                    add(&mut page.code, content);
                }
                if is("property", "og:url") && page.canonical.is_none() {
                    page.canonical = self.address.join(content).ok();
                }
                if is("property", "og:title") || is("property", "og:description") || is("name", "description") {
                    add(&mut page.summary, content);
                }
            }
            "link" if is("rel", "canonical") => {
                page.canonical = attribute("href").and_then(|href| self.address.join(href).ok());
            }
            _ => {}
        }
        if let Some(id) = attribute("id").filter(|_| page.ids.len() < 4000) {
            add(&mut page.ids, id);
        }
        (inside, is_block(name))
    }
}

/// Does a refresh open another address within seconds?
fn leads_on(refresh: &str) -> bool {
    let (seconds, target) = refresh.split_once([';', ',']).unwrap_or_default();
    !target.trim().is_empty() && seconds.trim().parse().is_ok_and(|seconds: f32| seconds < 10.0)
}

fn is_document(kind: &Value) -> bool {
    match kind {
        Value::String(kind) => ["Article", "Posting", "WebPage"].iter().any(|end| kind.ends_with(end)),
        Value::Array(kinds) => kinds.iter().any(is_document),
        _ => false,
    }
}

fn is_menu(name: &str, role: Option<&str>, in_article: bool) -> bool {
    let role = role.unwrap_or_default().trim().to_ascii_lowercase();
    matches!(name, "nav" | "footer" | "aside")
        || name == "header" && !in_article
        || matches!(
            role.as_str(),
            "navigation" | "banner" | "contentinfo" | "complementary" | "search" | "menu" | "menubar"
        )
}

fn is_dialog<'a>(name: &str, attribute: impl Fn(&str) -> Option<&'a str>) -> bool {
    let has = |name: &str, words: &[&str]| {
        attribute(name).is_some_and(|value| {
            let value = value.to_ascii_lowercase();
            words.iter().any(|word| value.contains(word))
        })
    };
    let consent = ["cookie", "consent", "gdpr", "onetrust", "didomi"];
    name == "dialog"
        || has("role", &["dialog"])
        || has("aria-modal", &["true"])
        || has("id", &consent)
        || has("class", &consent)
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "body"
            | "center"
            | "dd"
            | "details"
            | "dialog"
            | "dir"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "head"
            | "header"
            | "hr"
            | "html"
            | "legend"
            | "li"
            | "main"
            | "menu"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "search"
            | "section"
            | "summary"
            | "table"
            | "tbody"
            | "td"
            | "tfoot"
            | "th"
            | "thead"
            | "title"
            | "tr"
            | "ul"
    )
}

fn invisible(style: &str) -> bool {
    let style: String = style.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    style.contains("display:none") || style.contains("visibility:hidden")
}

fn add(text: &mut String, more: &str) {
    if !more.is_empty() {
        text.push_str(more);
        text.push('\n');
    }
}
