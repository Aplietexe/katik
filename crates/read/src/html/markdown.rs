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
use outline::{Kind, Outline};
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
        let names_drawing = |title: &NodeRef<'_>| {
            title.parent().is_some_and(|parent| !parent.has_name("head") && !parent.has_name("body"))
        };
        let is_shared = |meta: &NodeRef<'_>| meta.attr("property").is_some_and(|property| &*property == "og:title");
        let own = self.elements("title").filter(|title| !names_drawing(title)).map(|title| title.text());
        let shared = self.elements("meta").filter(is_shared).filter_map(|meta| meta.attr("content"));
        let headings = self.elements("h1").map(|heading| heading.text());
        let mut titles = own.chain(shared).chain(headings).map(|title| values::flat(&title));
        titles.find(|title| !title.is_empty()).map(|title| Remote::new(&title))
    }

    /// `address` turns relative links into full ones.
    pub fn markdown(&self, address: &Url) -> Markdown {
        let base = self.elements("base").find_map(|node| node.attr("href")).and_then(|href| address.join(&href).ok());
        let base = base.as_ref().unwrap_or(address);
        let outline = reader::read(self.document.root(), address, base);
        let menus = menus::find(&outline);
        let mut page = Page::default();
        page.add(&outline, 0..outline.nodes.len(), &menus);

        if let Some(article) = self.article_in_data(&outline) {
            let article = reader::read(Html::parse(&article).document.root(), address, base);
            page.add(&article, 0..article.nodes.len(), &[]);
        }
        if !menus.is_empty() {
            page.rule();
            for menu in &menus {
                page.add(&outline, *menu..outline.nodes[*menu].end, &[]);
            }
        }
        Markdown { text: Remote::new(&page.text), menus_moved: !menus.is_empty() }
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
        (!article.is_empty() && !shows(outline, &article)).then_some(article)
    }
}

/// Whether most of an article is among the letters that a page shows.
fn shows(page: &Outline, article: &str) -> bool {
    const SAMPLES: usize = 20;
    const LENGTH: usize = 40;
    let letters = |text: &str| text.chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    let texts = page.nodes.iter().filter_map(|node| if let Kind::Text(text) = &node.kind { Some(text) } else { None });
    let page: String = texts.map(|text| letters(text)).collect();
    let article: Vec<char> = letters(&Html::parse(article).document.root().text()).chars().collect();
    let step = (article.len() / SAMPLES).max(LENGTH);
    let samples: Vec<String> = article.chunks(step).map(|part| part.iter().take(LENGTH).collect()).collect();
    let found = samples.iter().filter(|sample| page.contains(sample.as_str())).count();
    found * 5 >= samples.len() * 4
}
