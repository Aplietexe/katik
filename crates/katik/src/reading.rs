//! Reads a response once, for the decision about it and for the caller.

use katik_core::{
    judge::{Arrival, Body, Finding, Hope, judge},
    listing::{Listing, Remote},
    verdict::{Failure, Reason},
};
use katik_net::{browser::Rendered, document::Document};
use katik_read::{
    decode::decode,
    html::Html,
    json,
    kind::{Kind, Type, identify},
    notebook,
    pdf::Pdf,
};
use std::panic::{AssertUnwindSafe, catch_unwind};
use url::Url;

pub struct Reading {
    pub finding: Finding,
    pub kind: Type,
    pub title: Option<Remote>,
    /// See `Saved::text`. The text of a PDF comes later, from the saved file.
    pub text: Result<Listing, String>,
    pub notes: Vec<String>,
}

/// How a document was reached.
pub struct Request<'a> {
    pub url: &'a Url,
    /// The caller wants the file itself, so that line numbers stay those of the file.
    pub source_file: bool,
}

/// `rendered` is the same document after its scripts ran.
pub fn read(request: &Request<'_>, document: &Document, rendered: Option<&Rendered>) -> Reading {
    // The readers meet whatever sites send, and the original is worth saving even if one of them breaks on it.
    catch_unwind(AssertUnwindSafe(|| read_all(request, document, rendered))).unwrap_or_else(|_| {
        let problem = "An unexpected error stopped Katik while it read the response. Try format raw.";
        Reading {
            finding: Finding::Failed(Failure::Katik(problem.into()), Hope::default()),
            kind: Type { kind: Kind::Text, name: "Text file", extension: "txt".into() },
            title: None,
            text: Err(NOTHING.into()),
            notes: Vec::new(),
        }
    })
}

const NOTHING: &str = "The visit failed, so there's no text to search.";

fn read_all(request: &Request<'_>, document: &Document, rendered: Option<&Rendered>) -> Reading {
    let response = &document.response;
    let content_type = response.headers.get("content-type");
    let mut kind = identify(&document.address, content_type, &response.body);
    if request.source_file && matches!(kind.kind, Kind::Html | Kind::Json) {
        kind.kind = Kind::Text;
    }
    let judge = |body| {
        judge(&Arrival {
            requested: request.url,
            address: &document.address,
            status: response.status,
            headers: &response.headers,
            end: response.end,
            browser: rendered.map(|rendered| &rendered.scripts),
            body,
        })
    };
    let mut notes = Vec::new();
    let mut title = None;
    let (finding, text) = match kind.kind {
        Kind::Html => {
            let html = match rendered {
                Some(rendered) => Html::parse(&rendered.html),
                None => Html::parse(&decode(&response.body, content_type, true)),
            };
            let finding = judge(Body::Html(&html.facts(&document.address)));
            title = html.title();
            let text = has_text(&finding).then(|| {
                let markdown = html.markdown(&document.address);
                if markdown.menus_moved {
                    notes.push("Menus are at the end.".into());
                }
                Listing::site(&markdown.text)
            });
            (finding, text.ok_or(NOTHING.into()))
        }
        Kind::Json | Kind::Notebook | Kind::Text => {
            let sent = decode(&response.body, content_type, false);
            let finding = judge(Body::Text(&sent));
            let converted = match kind.kind {
                Kind::Json => json::indent(&sent),
                Kind::Notebook => notebook::cells(&sent),
                _ => Some(sent.clone()),
            };
            match (kind.kind, &converted) {
                (_, None) => notes.push(format!("Katik couldn't read this {}, so here it is as sent.", kind.name)),
                (Kind::Notebook, _) => notes.push("Outputs are left out. Set format to raw to see them.".into()),
                _ => {}
            }
            let text = has_text(&finding).then(|| Listing::site(&Remote::new(&converted.unwrap_or(sent))));
            (finding, text.ok_or(NOTHING.into()))
        }
        Kind::Pdf | Kind::Image | Kind::Other => {
            let finding = judge(Body::Binary);
            let nothing = if has_text(&finding) { "This file has no text to search." } else { NOTHING };
            (finding, Err(nothing.into()))
        }
    };
    if let Finding::Readable { paywall: true } = finding {
        notes.insert(0, "The site also shows a payment notice.".into());
    }
    Reading { finding, kind, title, text, notes }
}

/// Whether the document holds the content or a free preview of it.
fn has_text(finding: &Finding) -> bool {
    match finding {
        Finding::Readable { .. } => true,
        Finding::Failed(Failure::Site { reason, .. }, _) => *reason == Reason::Payment,
        Finding::Failed(Failure::Katik(_), _) => false,
    }
}

/// A page with fewer letters than this may be a scan.
const LITTLE: usize = 100;

/// The text of a PDF by page, and which pages are better seen as an image.
pub fn pages(pdf: &Pdf) -> (Listing, Vec<usize>) {
    let mut listing = Listing::default();
    let mut bare = Vec::new();
    for (number, page) in (1..).zip(&pdf.pages) {
        listing.start_part();
        listing.push_katik(&format!("Page {number}"));
        listing.push_site(page);
        if page.unmarked().chars().filter(|c| !c.is_whitespace()).take(LITTLE).count() < LITTLE {
            bare.push(number);
        }
    }
    (listing, bare)
}

/// Numbers such as "Page 3", "Pages 3 and 9" or "Pages 1 to 40 and 52", without a final verb.
pub fn name_pages(numbers: &[usize]) -> String {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for number in numbers {
        match runs.last_mut() {
            Some((_, last)) if *last + 1 == *number => *last = *number,
            _ => runs.push((*number, *number)),
        }
    }
    let words: Vec<String> = runs
        .iter()
        .map(|(first, last)| if first == last { first.to_string() } else { format!("{first} to {last}") })
        .collect();
    let noun = if numbers.len() == 1 { "Page" } else { "Pages" };
    match words.split_last() {
        Some((last, [])) => format!("{noun} {last}"),
        Some((last, rest)) => format!("{noun} {} and {last}", rest.join(", ")),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_numbers_read_as_words() {
        for (numbers, words) in [
            (&[3][..], "Page 3"),
            (&[3, 9], "Pages 3 and 9"),
            (&[1, 2], "Pages 1 to 2"),
            (&[1, 2, 3, 7, 9, 10], "Pages 1 to 3, 7 and 9 to 10"),
        ] {
            assert_eq!(name_pages(numbers), words);
        }
    }

    #[test]
    fn pages_with_little_text_are_named() {
        let page = |text: &str| Remote::new(text);
        let pages = pages(&Pdf { title: None, pages: vec![page(&"word ".repeat(40)), page(" 2\n"), page("")] });
        assert_eq!(pages.1, [2, 3]);
        assert_eq!([1, 2, 3].map(|number| pages.0.part_start(number)), [Some(1), Some(3), Some(5)]);
    }
}
