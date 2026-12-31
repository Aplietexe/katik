use super::Html;
use dom_query::NodeRef;
use serde_json::Value;

/// What a page tells search engines about itself.
#[derive(Default)]
pub struct Data {
    pub article: String,
    pub is_paid: bool,
    /// CSS selectors.
    pub paid_parts: Vec<String>,
    pub stated_words: Option<usize>,
}

impl Html {
    pub fn data(&self) -> Data {
        let mut data = Data::default();
        let is_data = |script: &NodeRef<'_>| script.attr("type").is_some_and(|kind| kind.contains("ld+json"));
        for script in self.elements("script").filter(is_data) {
            let json = script.text();
            data.stated_words = data.stated_words.or_else(|| stated_words(&json));
            let Ok(value) = serde_json::from_str(&json) else { continue };
            let mut parts = vec![value];
            while let Some(part) = parts.pop() {
                match part {
                    Value::Array(items) => parts.extend(items),
                    Value::Object(mut fields) => {
                        let costs_money = match fields.get("isAccessibleForFree") {
                            Some(Value::Bool(is_free)) => !is_free,
                            Some(Value::String(is_free)) => is_free.eq_ignore_ascii_case("false"),
                            _ => false,
                        };
                        // Museums and songs use the same word.
                        data.is_paid |= costs_money && fields.get("@type").is_some_and(is_document);
                        let part = fields.get("cssSelector").and_then(Value::as_str).filter(|_| costs_money);
                        data.paid_parts.extend(part.map(str::to_owned));
                        if let Some(Value::String(article)) = fields.remove("articleBody")
                            && article.len() > data.article.len()
                        {
                            data.article = article;
                        }
                        // The items of a list have pages of their own.
                        fields.remove("itemListElement");
                        parts.extend(fields.into_values());
                    }
                    _ => {}
                }
            }
        }
        data
    }
}

/// Different counts belong to a list of articles.
pub fn stated_words(code: &str) -> Option<usize> {
    let mut counts = code.split("wordCount").skip(1).filter_map(|rest| {
        let rest = rest.trim_start_matches(['\\', '"', ':', ' ']);
        let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        rest[..end].parse().ok().filter(|count| *count > 0)
    });
    let first = counts.next()?;
    counts.all(|count| count == first).then_some(first)
}

fn is_document(kind: &Value) -> bool {
    match kind {
        Value::String(kind) => ["Article", "Posting", "WebPage"].iter().any(|end| kind.ends_with(end)),
        Value::Array(kinds) => kinds.iter().any(is_document),
        _ => false,
    }
}
