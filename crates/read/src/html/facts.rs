use super::{Html, class_hides, declares};
use dom_query::{Element, NodeData, NodeRef};
use katik_core::judge::{Page, letters};

/// Where a text belongs. An element inside another takes the later of the two places.
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    #[default]
    Main,
    Title,
    /// Menus, footers, notices, styles and what is hidden.
    Aside,
    Code,
}

/// What the elements around a text make of it.
#[derive(Clone, Copy, Default)]
struct Context {
    place: Place,
    in_link_or_button: bool,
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
    pub fn facts(&self) -> Page {
        let mut reader = Reader::default();
        reader.walk(self.document.root());
        let mut page = reader.page;
        page.letters += letters(&self.article());
        page
    }
}

#[derive(Default)]
struct Reader {
    page: Page,
    block: Block,
}

impl Reader {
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
            Place::Aside => return,
            Place::Main | Place::Title => {}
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
        if context.place == Place::Title {
            add(&mut page.title, &text);
        } else if unlinked > 0 {
            page.letters += unlinked;
            add(&mut page.text, &text);
        }
    }

    fn element(&mut self, node: &NodeRef<'_>, element: &Element, mut context: Context) -> (Context, bool) {
        let name: &str = &element.name.local;
        let attribute =
            |name: &str| element.attrs.iter().find(|a| &a.name.local == name).map(|a| a.value.as_ref() as &str);
        let is = |name: &str, value: &str| attribute(name).is_some_and(|v| v.trim().eq_ignore_ascii_case(value));

        let role = attribute("role").unwrap_or_default();
        let id = attribute("id").unwrap_or_default();
        let is_data = attribute("type").is_some_and(|kind| kind.contains("ld+json"));
        let place = match name {
            "title" => Place::Title,
            "script" if !is_data => Place::Code,
            "script" | "style" | "svg" | "noscript" | "select" | "iframe" => Place::Aside,
            // Some sites hide the whole page until a script has run.
            "body" | "html" => Place::Main,
            _ if name == "dialog" || role.contains("dialog") || asks_for_consent(node, id) => Place::Aside,
            // An open dialog hides the page behind it this way too, but only from screen readers and the keyboard.
            _ if attribute("hidden").is_some()
                || (is("aria-hidden", "true") || attribute("inert").is_some())
                    && name != "main"
                    && !node.descendants_it().any(|inside| inside.has_name("main"))
                // Pages such as those of geeksforgeeks.org have `visibility:hidden` around all of their text at first.
                || attribute("style").is_some_and(|style| declares(style, &["display:none"]))
                || attribute("class").is_some_and(class_hides)
                || is_menu(name, role, context.in_article) =>
            {
                Place::Aside
            }
            _ => Place::Main,
        };
        context.place = context.place.max(place);
        context.in_article |= matches!(name, "article" | "main");
        context.in_link_or_button |= matches!(name, "a" | "button");

        let page = &mut self.page;
        match name {
            "a" => page.links += usize::from(attribute("href").is_some() && context.place == Place::Main),
            "form" => add(&mut page.code, attribute("action").unwrap_or_default()),
            "iframe" => add(&mut page.code, attribute("src").unwrap_or_default()),
            "script" => {
                add(&mut page.code, attribute("src").unwrap_or_default());
                page.scripts += usize::from(!is_data);
            }
            "meta" if is("http-equiv", "refresh") => {
                page.scripts += usize::from(attribute("content").is_some_and(moves_on));
            }
            _ => {}
        }
        add(&mut page.code, id);
        (context, is_block(name))
    }
}

/// Some pages only reload themselves every few minutes.
fn moves_on(refresh: &str) -> bool {
    let (seconds, target) = refresh.split_once(';').unwrap_or_default();
    !target.trim().is_empty() && seconds.trim().parse().is_ok_and(|seconds: f32| seconds < 10.0)
}

fn is_menu(name: &str, role: &str, in_article: bool) -> bool {
    matches!(name, "nav" | "footer" | "aside")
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

fn add(text: &mut String, more: &str) {
    if !more.is_empty() {
        text.push_str(more);
        text.push('\n');
    }
}

#[cfg(test)]
mod tests;
