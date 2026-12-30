//! Images small enough for the clients to show.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub bytes: Vec<u8>,
    pub media_type: &'static str,
    /// As the site sent it.
    pub original: Size,
    pub shown: Size,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

/// Reduces a PNG, JPEG, GIF or WebP only if it's too large to show. The error is Katik's own words.
pub fn fit(file: &[u8]) -> Result<Image, String> {
    let _ = file;
    todo!()
}
