//! PDF files, read by Poppler in child processes that end with the future.

use crate::image::{LONGEST_SIDE, MOST_BYTES};
use katik_core::listing::Remote;
use std::{ffi::OsStr, io::ErrorKind, path::Path, process::Stdio};
use tokio::process::Command;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pdf {
    pub title: Option<Remote>,
    /// The text of each page.
    pub pages: Vec<Remote>,
}

impl Pdf {
    /// Pages, counting from one, with so little text that an image may show more.
    pub fn sparse_pages(&self) -> Vec<usize> {
        let sparse = |page: &Remote| page.unmarked().chars().filter(|c| c.is_alphanumeric()).nth(99).is_none();
        (1..).zip(&self.pages).filter(|(_, page)| sparse(page)).map(|(number, _)| number).collect()
    }
}

/// The error is Katik's own words.
pub async fn text(file: &Path) -> Result<Pdf, String> {
    let file = file.as_os_str();
    let text = ["-layout", "-enc", "UTF-8"].map(OsStr::new);
    let info = ["-enc", "UTF-8"].map(OsStr::new);
    let (text, info) = tokio::try_join!(
        poppler("pdftotext", text.into_iter().chain([file, OsStr::new("-")])),
        poppler("pdfinfo", info.into_iter().chain([file])),
    )?;
    let mut pages: Vec<_> = String::from_utf8_lossy(&text).split('\u{c}').map(Remote::new).collect();
    // Every page ends with a form feed.
    pages.pop();
    let info = String::from_utf8_lossy(&info);
    let title = info.lines().find_map(|line| line.strip_prefix("Title:")).map(str::trim);
    Ok(Pdf { title: title.filter(|title| !title.is_empty()).map(Remote::new), pages })
}

/// Draws a page, counting from one, as a PNG. The error is Katik's own words.
pub async fn draw(file: &Path, page: usize) -> Result<Vec<u8>, String> {
    let page = page.to_string();
    let mut side = LONGEST_SIDE;
    loop {
        let scale = side.to_string();
        let options = ["-png", "-singlefile", "-cropbox", "-f", &page, "-l", &page, "-scale-to", &scale];
        let png = poppler("pdftoppm", options.map(OsStr::new).into_iter().chain([file.as_os_str()])).await?;
        if png.len() <= MOST_BYTES {
            return Ok(png);
        }
        side = side * 3 / 4;
    }
}

/// What the program wrote.
async fn poppler(program: &str, arguments: impl Iterator<Item = &OsStr>) -> Result<Vec<u8>, String> {
    // Programs started from the Dock on macOS don't see Homebrew.
    let path = std::env::var("PATH").unwrap_or("/bin".into()) + ":/usr/bin:/opt/homebrew/bin:/usr/local/bin";
    let output = Command::new(program)
        .args(arguments)
        .env_clear()
        .env("PATH", path)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|error| match error.kind() {
            ErrorKind::NotFound => "Poppler is missing. Run katik setup to install it, then open this PDF again.",
            _ => "Poppler didn't start. Run katik doctor to see why.",
        })?;
    let complaint = String::from_utf8_lossy(&output.stderr);
    if output.status.success() {
        Ok(output.stdout)
    } else if complaint.contains("Incorrect password") {
        Err("This PDF needs a password.".into())
    } else if complaint.contains("Wrong page range") && !complaint.contains("last page (0)") {
        Err("This PDF has no such page.".into())
    } else {
        Err("Poppler couldn't read this PDF. It may be damaged.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two pages, 200 by 100 points. The first has a small table and the second only a line.
    const TWO_PAGES: &str = "%PDF-1.4
1 0 obj <</Type /Catalog /Pages 2 0 R>> endobj
2 0 obj <</Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 200 100]>> endobj
3 0 obj <</Type /Page /Parent 2 0 R /Contents 5 0 R /Resources <</Font <</F 7 0 R>>>>>> endobj
4 0 obj <</Type /Page /Parent 2 0 R /Contents 6 0 R>> endobj
5 0 obj <</Length 112>> stream
BT /F 9 Tf 10 80 Td (Station) Tj 90 0 Td (Depth) Tj -90 -12 Td (Upstream) Tj 90 0 Td (4.50) Tj ET               
endstream endobj
6 0 obj <</Length 20>> stream
10 10 m 190 90 l S  
endstream endobj
7 0 obj <</Type /Font /Subtype /Type1 /BaseFont /Courier>> endobj
8 0 obj <</Title (River survey)>> endobj
trailer <</Root 1 0 R /Info 8 0 R>>
";

    fn saved(content: &str) -> tempfile::NamedTempFile {
        let file = tempfile::NamedTempFile::new().expect("a file");
        std::fs::write(file.path(), content).expect("room on disk");
        file
    }

    #[tokio::test]
    async fn text_comes_by_page_with_values_under_their_columns() {
        let file = saved(TWO_PAGES);
        let pdf = text(file.path()).await.expect("readable");
        assert_eq!(pdf.title, Some(Remote::new("River survey")));
        assert_eq!(pdf.pages.len(), 2);
        let lines: Vec<_> = pdf.pages[0].unmarked().lines().collect();
        assert_eq!(lines[0].split_whitespace().collect::<Vec<_>>(), ["Station", "Depth"]);
        assert_eq!(lines[1].split_whitespace().collect::<Vec<_>>(), ["Upstream", "4.50"]);
        assert_eq!(lines[0].find("Depth"), lines[1].find("4.50"));
        assert_eq!(pdf.pages[1].unmarked().trim(), "");
        assert_eq!(pdf.sparse_pages(), [1, 2]);
    }

    #[tokio::test]
    async fn a_page_is_drawn_as_large_as_clients_show() {
        let file = saved(TWO_PAGES);
        let page = crate::image::fit(&draw(file.path(), 2).await.expect("a page")).expect("an image");
        assert_eq!((page.media_type, page.original.width, page.original.height), ("image/png", 2048, 1024));
        assert_eq!(page.shown, page.original);
        assert_eq!(draw(file.path(), 3).await, Err("This PDF has no such page.".into()));
    }

    #[tokio::test]
    async fn a_damaged_file_gives_an_error() {
        let without_pages = TWO_PAGES.replace("/Count 2", "/Count 0").replace("3 0 R 4 0 R", "");
        for content in ["%PDF-1.4\nnothing else", &without_pages] {
            let file = saved(content);
            let damaged = "Poppler couldn't read this PDF. It may be damaged.";
            assert_eq!(text(file.path()).await, Err(damaged.into()));
            assert_eq!(draw(file.path(), 1).await, Err(damaged.into()));
        }
    }
}
