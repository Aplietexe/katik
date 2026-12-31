#[cfg(test)]
mod tests;

use super::{Html, class_hides};
use dom_query::{Element, NodeData, NodeRef};
use katik_core::judge::{MIN_PARAGRAPH_LETTERS, Page, letters};
use serde_json::Value;
use url::Url;

/// Where a text belongs. An element inside another takes the later of the two places.
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    #[default]
    Main,
    /// Menus, footers and dialogs.
    Aside,
    Hidden,
    Title,
    Code,
    DataForSearchEngines,
    Nowhere,
}

/// What the elements around a text make of it.
#[derive(Clone, Copy, Default)]
struct Context {
    place: Place,
    in_link_or_button: bool,
    in_heading: bool,
    in_article: bool,
}

/// The text between two block boundaries.
#[derive(Default)]
struct Block {
    text: String,
    linked_letters: usize,
    context: Context,
}

impl Html {
    /// What the judge needs to know about the document.
    pub fn facts(&self, address: &Url) -> Page {
        let mut reader = Reader::new(address);
        reader.walk(self.document.root());
        let Reader { mut page, paid_parts, .. } = reader;
        if !paid_parts.is_empty() {
            let parts = paid_parts.iter().filter_map(|selector| self.document.try_select(selector));
            let lengths = parts.flat_map(|part| part.nodes().to_vec()).map(|part| {
                let mut reader = Reader::new(address);
                reader.walk(part);
                reader.page.paragraph_letters + reader.page.hidden_paragraph_letters
            });
            page.paid_part_letters = lengths.sum();
        }
        page.stated_words = page.stated_words.or_else(|| stated_words(&page.code));
        page
    }
}

/// Different counts belong to a list of articles.
fn stated_words(code: &str) -> Option<usize> {
    let mut counts = code.split("wordCount").skip(1).filter_map(|rest| {
        let rest = rest.trim_start_matches(['\\', '"', ':', ' ']);
        let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        rest[..end].parse().ok().filter(|count| *count > 0)
    });
    let first = counts.next()?;
    counts.all(|count| count == first).then_some(first)
}

struct Reader<'a> {
    page: Page,
    block: Block,
    address: &'a Url,
    /// CSS selectors.
    paid_parts: Vec<String>,
}

impl<'a> Reader<'a> {
    fn new(address: &'a Url) -> Self {
        Self { page: Page::default(), block: Block::default(), address, paid_parts: Vec::new() }
    }

    fn walk(&mut self, root: NodeRef<'_>) {
        let mut open: Vec<(NodeRef<'_>, Context, bool)> = Vec::new();
        let mut next = root.first_child();
        let mut context = Context::default();
        while let Some(node) = next {
            let (inner, is_block) = self.enter(&node, context);
            if is_block {
                self.end_block();
            }
            if let Some(child) = node.first_child() {
                open.push((node, context, is_block));
                context = inner;
                next = Some(child);
                continue;
            }
            if is_block {
                self.end_block();
            }
            next = node.next_sibling();
            while next.is_none() {
                let Some((parent, outer, is_block)) = open.pop() else { return self.end_block() };
                if is_block {
                    self.end_block();
                }
                context = outer;
                next = parent.next_sibling();
            }
        }
    }

    /// Returns the context of the node's children, and whether the node starts and ends a block.
    fn enter(&mut self, node: &NodeRef<'_>, context: Context) -> (Context, bool) {
        node.query_or((context, false), |data| match &data.data {
            NodeData::Text { contents } => {
                self.text(contents, context);
                (context, false)
            }
            NodeData::Element(element) => self.element(node, element, context),
            _ => (context, false),
        })
    }

    fn text(&mut self, text: &str, context: Context) {
        match context.place {
            Place::Code => return add(&mut self.page.code, text),
            Place::DataForSearchEngines => return self.data_for_search_engines(text),
            Place::Nowhere => return,
            Place::Main | Place::Aside | Place::Hidden | Place::Title => {}
        }
        if self.block.text.is_empty() {
            self.block.context = context;
        }
        self.block.text.push_str(text);
        if context.in_link_or_button {
            self.block.linked_letters += letters(text);
        }
    }

    fn end_block(&mut self) {
        let Block { text, linked_letters, context } = std::mem::take(&mut self.block);
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty() {
            return;
        }
        let page = &mut self.page;
        let unlinked = letters(&text).saturating_sub(linked_letters);
        let in_paragraph = if unlinked >= MIN_PARAGRAPH_LETTERS { unlinked } else { 0 };
        if context.in_heading && context.place <= Place::Aside {
            add(&mut page.headings, &text);
        }
        match context.place {
            Place::Main => {
                page.unlinked_letters += unlinked;
                page.heading_letters += if context.in_heading { unlinked } else { 0 };
                page.paragraph_letters += in_paragraph;
                add(&mut page.text, &text);
                if unlinked == 0 {
                    add(&mut page.linked_lines, &text);
                }
            }
            Place::Title => add(&mut page.title, &text),
            Place::Hidden => {
                page.hidden_paragraph_letters += in_paragraph;
                add(&mut page.text_elsewhere, &text);
            }
            _ => add(&mut page.text_elsewhere, &text),
        }
    }

    fn data_for_search_engines(&mut self, json: &str) {
        self.page.stated_words = self.page.stated_words.or_else(|| stated_words(json));
        let Ok(data) = serde_json::from_str::<Value>(json) else { return };
        let mut open = vec![&data];
        while let Some(value) = open.pop() {
            match value {
                Value::Array(values) => open.extend(values),
                Value::Object(fields) => {
                    if let Some(Value::String(article)) = fields.get("articleBody") {
                        self.page.article_data_letters += letters(article);
                        add(&mut self.page.text_elsewhere, article);
                    }
                    let costs_money = match fields.get("isAccessibleForFree") {
                        Some(Value::Bool(is_free)) => !is_free,
                        Some(Value::String(is_free)) => is_free.eq_ignore_ascii_case("false"),
                        _ => false,
                    };
                    // Museums and songs use the same word.
                    self.page.is_paid |= costs_money && fields.get("@type").is_some_and(is_document);
                    let part = fields.get("cssSelector").and_then(Value::as_str).filter(|_| costs_money);
                    self.paid_parts.extend(part.map(str::to_owned));
                    // The items of a list have pages of their own.
                    let is_part = |(name, value): &(&String, &Value)| {
                        *name != "itemListElement" && (value.is_array() || value.is_object())
                    };
                    open.extend(fields.iter().filter(is_part).map(|(_, value)| value));
                }
                _ => {}
            }
        }
    }

    fn element(&mut self, node: &NodeRef<'_>, element: &Element, around: Context) -> (Context, bool) {
        let mut context = around;
        let name: &str = &element.name.local;
        let attribute =
            |name: &str| element.attrs.iter().find(|a| &a.name.local == name).map(|a| a.value.as_ref() as &str);
        let is = |name: &str, value: &str| attribute(name).is_some_and(|v| v.trim().eq_ignore_ascii_case(value));

        let role = attribute("role").unwrap_or_default();
        let id = attribute("id").unwrap_or_default();
        let is_data = name == "script" && is("type", "application/ld+json");
        let place = match name {
            "title" => Place::Title,
            "script" if is_data => Place::DataForSearchEngines,
            "script" => Place::Code,
            "style" | "svg" | "noscript" | "select" | "iframe" => Place::Nowhere,
            // Some sites hide the whole page until a script has run.
            "body" | "html" => Place::Main,
            // Before what is hidden, because a closed dialog is no part of the article.
            _ if role.contains("dialog") || asks_for_consent(node, id) => Place::Aside,
            // An open dialog hides the page behind it this way too, but only from screen readers and the keyboard.
            _ if attribute("hidden").is_some()
                || (is("aria-hidden", "true") || attribute("inert").is_some())
                    && name != "main"
                    && !node.descendants_it().any(|inside| inside.has_name("main"))
                || attribute("style").is_some_and(hides)
                || attribute("class").is_some_and(class_hides) =>
            {
                Place::Hidden
            }
            _ if is_menu(name, role, context.in_article) => Place::Aside,
            _ => Place::Main,
        };
        context.place = context.place.max(place);
        context.in_article |= matches!(name, "article" | "main");
        context.in_link_or_button |= matches!(name, "a" | "button");
        context.in_heading |= name == "h1";

        let page = &mut self.page;
        let is_visible = context.place <= Place::Aside;
        match name {
            "a" if attribute("href").is_some() && context.place == Place::Main => page.links += 1,
            "iframe" => add(&mut page.code, attribute("src").unwrap_or_default()),
            "frame" => page.frames += 1,
            "input" if is_visible && ["text", "search"].contains(&attribute("type").unwrap_or("text")) => {
                add(&mut page.fields, attribute("value").unwrap_or_default());
            }
            "script" => {
                add(&mut page.code, attribute("src").unwrap_or_default());
                page.scripts += usize::from(!is_data);
            }
            "meta" => {
                page.moves_on |= is("http-equiv", "refresh") && attribute("content").is_some_and(moves_on);
            }
            "link" if is("rel", "canonical") => {
                page.canonical = attribute("href").and_then(|href| self.address.join(href).ok());
            }
            _ => {}
        }
        add(&mut page.code, id);
        // The hidden name of an icon says nothing about the line it stands in.
        let is_hidden_part = place == Place::Hidden && around.place < Place::Hidden;
        (context, is_block(name) || is_hidden_part)
    }
}

/// Some pages only reload themselves every few minutes.
fn moves_on(refresh: &str) -> bool {
    let (seconds, target) = refresh.split_once(';').unwrap_or_default();
    !target.trim().is_empty() && seconds.trim().parse().is_ok_and(|seconds: f32| seconds < 10.0)
}

fn is_document(kind: &Value) -> bool {
    match kind {
        Value::String(kind) => ["Article", "Posting", "WebPage"].iter().any(|end| kind.ends_with(end)),
        Value::Array(kinds) => kinds.iter().any(is_document),
        _ => false,
    }
}

fn is_menu(name: &str, role: &str, in_article: bool) -> bool {
    matches!(name, "nav" | "footer" | "aside" | "dialog")
        || name == "header" && !in_article
        || matches!(role, "banner" | "contentinfo")
}

/// The documentation of cookies has such ids too, but the heading of the page as well.
fn asks_for_consent(node: &NodeRef<'_>, id: &str) -> bool {
    let id = id.to_ascii_lowercase();
    (id.contains("cookie") || id.contains("consent")) && !node.descendants_it().any(|inside| inside.has_name("h1"))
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

fn hides(style: &str) -> bool {
    let style: String = style.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    style.contains("display:none")
}

fn add(text: &mut String, more: &str) {
    if !more.is_empty() {
        text.push_str(more);
        text.push('\n');
    }
}
