//! What a response is.

use url::Url;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Html,
    Json,
    Notebook,
    /// Text, code, Markdown, CSV, XML and YAML.
    Text,
    Pdf,
    /// PNG, JPEG, GIF or WebP.
    Image,
    /// Anything Katik only saves.
    Other,
}

/// What to call a file and which extension to save it with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Type {
    pub kind: Kind,
    /// Such as "ZIP archive". Katik's own words.
    pub name: &'static str,
    /// Without a dot.
    pub extension: String,
}

/// Judges by the content first, then the declared type, then the address.
pub fn identify(address: &Url, content_type: Option<&str>, body: &[u8]) -> Type {
    let _ = (address, content_type, body);
    todo!()
}
