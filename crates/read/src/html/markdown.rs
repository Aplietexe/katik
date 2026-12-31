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
    pub menus_moved: bool,
}

impl Html {
    pub fn title(&self) -> Option<Remote> {
        let names_drawing = |title: &NodeRef<'_>| {
            title.parent().is_some_and(|parent| !parent.has_name("head") && !parent.has_name("body"))
        };
        let is_shared = |meta: &NodeRef<'_>| meta.attr("property").is_some_and(|property| &*property == "og:title");
        let text = |node: NodeRef<'_>| Some(values::flat(&node.text())).filter(|text| !text.is_empty());
        let own: Vec<_> = self.elements("title").filter(|title| !names_drawing(title)).filter_map(text).collect();
        // Medium starts with a title that's only its own name, which the title of the article contains.
        let is_part = |title: &String| own.iter().any(|other| other != title && other.contains(title.as_str()));
        let own = own.iter().find(|title| !is_part(title)).cloned();
        let shared = self.elements("meta").filter(is_shared).filter_map(|meta| meta.attr("content"));
        let shared = shared.map(|title| values::flat(&title)).find(|title| !title.is_empty());
        own.or(shared).or_else(|| self.elements("h1").find_map(text)).map(|title| Remote::new(&title))
    }

    /// `address` turns relative links into full ones.
    pub fn markdown(&self, address: &Url) -> Markdown {
        let base = self.elements("base").find_map(|node| node.attr("href")).and_then(|href| address.join(&href).ok());
        let base = base.as_ref().unwrap_or(address);
        let outline = reader::read(self.document.root(), address, base);
        let menus = menus::find(&outline);
        let mut page = Page::default();
        page.add(&outline, 0..outline.nodes.len(), &menus);

        let article = self.article_in_data();
        if !article.is_empty() {
            // GitHub has the Markdown of an issue there, with its pictures as HTML.
            let is_html = article.contains("</p>") || article.contains("<img ");
            let article = if is_html { article } else { article.replace('<', "&lt;").replace('\n', "<p>") };
            let article = Self::parse(&article);
            let article = reader::read(article.document.root(), address, base);
            if !shows_most_of(&outline, &article) {
                page.add(&article, 0..article.nodes.len(), &[]);
            }
        }
        if !menus.is_empty() {
            page.rule();
            for menu in &menus {
                page.add(&outline, *menu..outline.nodes[*menu].subtree_end, &[]);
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

    fn article_in_data(&self) -> String {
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
        longest
    }
}

fn shows_most_of(page: &Outline, article: &Outline) -> bool {
    const SAMPLES: usize = 20;
    const LENGTH: usize = 12;
    let (page, article) = (letters(page), letters(article).chars().collect::<Vec<_>>());
    let shows = |part: &[char]| page.contains(&part.iter().collect::<String>());
    let samples = article.chunks((article.len() / SAMPLES).max(LENGTH)).map(|part| &part[..part.len().min(LENGTH)]);
    let (shown, hidden): (Vec<_>, Vec<_>) = samples.partition(|sample| shows(sample));
    // A preview can be most of an article. A last link or reference can look different on the page.
    let mut ending = article[article.len().saturating_sub(120)..].chunks(40);
    shown.len() >= hidden.len() && ending.any(shows)
}

/// The addresses in an issue's Markdown don't show on its page.
fn letters(outline: &Outline) -> String {
    let texts = outline.nodes.iter().filter_map(|node| match &node.kind {
        Kind::Text(text) => Some(&**text),
        Kind::Preformatted { text, .. } => Some(text),
        _ => None,
    });
    let words = texts.flat_map(str::split_whitespace).filter(|word| !word.contains("://"));
    words.flat_map(str::chars).filter(|c| c.is_alphanumeric()).collect()
}
