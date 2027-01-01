use super::Html;
use dom_query::NodeRef;
use serde_json::Value;

impl Html {
    /// The article as the page gives it to search engines.
    pub(super) fn article(&self) -> String {
        let mut longest = String::new();
        let is_data = |script: &NodeRef<'_>| script.attr("type").is_some_and(|kind| kind.contains("ld+json"));
        for script in self.elements("script").filter(is_data) {
            let mut parts: Vec<Value> = serde_json::from_str(&script.text()).into_iter().collect();
            while let Some(part) = parts.pop() {
                match part {
                    Value::Array(items) => parts.extend(items),
                    Value::Object(mut fields) => {
                        if let Some(Value::String(article)) = fields.remove("articleBody")
                            && article.len() > longest.len()
                        {
                            longest = article;
                        }
                        // The items of a list have pages of their own.
                        fields.remove("itemListElement");
                        parts.extend(fields.into_values());
                    }
                    _ => {}
                }
            }
        }
        longest
    }
}
