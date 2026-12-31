use super::Html;
use dom_query::NodeRef;
use serde_json::Value;

/// What a page tells search engines about itself.
#[derive(Default)]
pub struct Data {
    pub article: String,
    /// The site says that readers pay for this page, or for a part of it.
    pub is_paid: bool,
}

impl Html {
    pub fn data(&self) -> Data {
        let mut data = Data::default();
        let is_data = |script: &NodeRef<'_>| script.attr("type").is_some_and(|kind| kind.contains("ld+json"));
        for script in self.elements("script").filter(is_data) {
            let Ok(value) = serde_json::from_str(&script.text()) else { continue };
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

fn is_document(kind: &Value) -> bool {
    match kind {
        Value::String(kind) => {
            ["Article", "Posting", "WebPage", "WebPageElement"].iter().any(|end| kind.ends_with(end))
        }
        Value::Array(kinds) => kinds.iter().any(is_document),
        _ => false,
    }
}
