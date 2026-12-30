//! Bytes to text.

/// Uses a byte order mark, the declared character set, the one an HTML page declares inside, or a guess, in that order.
pub fn decode(body: &[u8], content_type: Option<&str>, html: bool) -> String {
    let _ = (body, content_type, html);
    todo!()
}
