//! PDF files, read by Poppler in child processes that end with the future.

use katik_core::listing::Remote;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pdf {
    pub title: Option<Remote>,
    /// The text of each page.
    pub pages: Vec<Remote>,
}

/// The error is Katik's own words.
pub async fn text(file: &Path) -> Result<Pdf, String> {
    let _ = file;
    todo!()
}

/// Draws a page, counting from one, as a PNG. The error is Katik's own words.
pub async fn draw(file: &Path, page: usize) -> Result<Vec<u8>, String> {
    let _ = (file, page);
    todo!()
}
