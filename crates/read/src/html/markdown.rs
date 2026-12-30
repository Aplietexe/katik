//! HTML to Markdown.

mod inline;
mod math;
mod menus;
mod outline;
mod page;
mod reader;
mod sentences;
mod table;
#[cfg(test)]
mod tests;
mod values;

use super::Html;
use dom_query::NodeRef;
use katik_core::listing::Remote;
use outline::Outline;
use page::Page;
use serde_json::Value;
use url::Url;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Markdown {
    pub text: Remote,
    /// Menus went to the end.
    pub menus_moved: bool,
}

impl Html {
    pub fn title(&self) -> Option<Remote> {
        let text = |node: NodeRef<'_>| Some(values::flat(&node.text()));
        let first = |name: &str, read: &dyn Fn(NodeRef<'_>) -> Option<String>| {
            self.elements(name).filter_map(read).find(|title| !title.is_empty())
        };
        let in_drawing = |node: NodeRef<'_>| {
            node.parent().is_some_and(|parent| !parent.has_name("head") && !parent.has_name("body"))
        };
        first("title", &|node| if in_drawing(node) { None } else { text(node) })
            .or_else(|| {
                first("meta", &|node| {
                    let named = node.attr("property").is_some_and(|property| &*property == "og:title");
                    if named { Some(node.attr("content")?.trim().to_owned()) } else { None }
                })
            })
            .or_else(|| first("h1", &text))
            .map(|title| Remote::new(&title))
    }

    /// `address` turns relative links into full ones.
    pub fn markdown(&self, address: &Url) -> Markdown {
        let base = self.elements("base").find_map(|node| node.attr("href")).and_then(|href| address.join(&href).ok());
        let base = base.as_ref().unwrap_or(address);
        let outline = reader::read(self.document.root(), address, base);
        let menus = menus::find(&outline);
        let mut page = Page::new();
        page.add(&outline, 0..outline.nodes.len(), &menus);

        if let Some(article) = self.article_in_data(&outline) {
            page.add_document(&article, address, base);
        }
        if page.is_empty() {
            for fallback in self.elements("noscript") {
                page.add_document(&fallback.text(), address, base);
            }
        }
        if !menus.is_empty() {
            page.rule();
            for menu in &menus {
                page.add(&outline, *menu..outline.nodes[*menu].end, &[]);
            }
        }
        Markdown { text: Remote::new(&page.into_text()), menus_moved: !menus.is_empty() }
    }

    fn elements(&self, name: &str) -> impl Iterator<Item = NodeRef<'_>> {
        let tree = &self.document.tree;
        tree.descendant_ids_of_it(&tree.root().id)
            .map(|id| NodeRef::new(id, tree))
            .filter(move |node| node.has_name(name))
    }

    /// The article that the page carries as data for search engines, unless the page shows it.
    fn article_in_data(&self, outline: &Outline) -> Option<String> {
        let mut longest = String::new();
        for script in self.elements("script") {
            if !script.attr("type").is_some_and(|kind| kind.contains("ld+json")) {
                continue;
            }
            let Ok(data) = serde_json::from_str(&script.text()) else { continue };
            let mut parts = vec![data];
            while let Some(part) = parts.pop() {
                match part {
                    Value::Array(items) => parts.extend(items),
                    Value::Object(mut fields) => {
                        if let Some(Value::String(article)) = fields.remove("articleBody")
                            && article.len() > longest.len()
                        {
                            longest = article;
                        }
                        parts.extend(fields.into_values());
                    }
                    _ => {}
                }
            }
        }
        // A line break in the data ends a paragraph.
        let article = longest.replace('\n', "<p>");
        (!article.is_empty() && !shows(&letters(outline), &article)).then_some(article)
    }
}

impl Page {
    fn add_document(&mut self, html: &str, address: &Url, base: &Url) {
        let html = Html::parse(html);
        let outline = reader::read(html.document.root(), address, base);
        self.add(&outline, 0..outline.nodes.len(), &[]);
    }
}

/// Whether most of an article is among the letters that a page shows.
fn shows(page: &str, article: &str) -> bool {
    const SAMPLES: usize = 20;
    const LENGTH: usize = 40;
    let article = letters_of(&Html::parse(article).document.root().text());
    let letters: Vec<char> = article.chars().collect();
    let step = (letters.len() / SAMPLES).max(LENGTH);
    let samples: Vec<String> = letters.chunks(step).map(|part| part.iter().take(LENGTH).collect()).collect();
    let found = samples.iter().filter(|sample| page.contains(sample.as_str())).count();
    found * 5 >= samples.len() * 4
}

fn letters(outline: &Outline) -> String {
    let texts = outline.nodes.iter().filter_map(|node| match &node.kind {
        outline::Kind::Text(text) => Some(letters_of(text)),
        _ => None,
    });
    texts.collect()
}

fn letters_of(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).collect()
}
