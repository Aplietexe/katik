use crate::github;
use katik_core::{
    judge::{Arrival, Judgment, judge},
    listing::{Listing, Remote},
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
    pub kind: Type,
    pub title: Option<Remote>,
    /// See `Saved::text`. The text of a PDF comes later, from the saved file.
    pub text: Result<Listing, String>,
    /// See `Saved::notes`.
    pub notes: Vec<String>,
}

pub const NOTHING: &str = "This file has no text to search.";

/// `was_blocked` says whether the site already turned Katik away during this visit.
pub fn judge_response(
    requested: &Url,
    document: &Document,
    kind: &Type,
    rendered: Option<&Rendered>,
    was_blocked: bool,
) -> Judgment {
    let Document { final_url: address, response } = document;
    let page = (kind.kind == Kind::Html).then(|| html(document, rendered).facts());
    judge(&Arrival {
        requested,
        address,
        status: response.status,
        headers: &response.headers,
        page: page.as_ref(),
        scripts: rendered.map(|rendered| rendered.scripts),
        was_blocked,
    })
}

pub fn kind(Document { final_url, response }: &Document) -> Type {
    identify(final_url, response.headers.get("content-type"), &response.body)
}

fn html(Document { response, .. }: &Document, rendered: Option<&Rendered>) -> Html {
    match rendered {
        Some(rendered) => Html::parse(&rendered.html),
        None => Html::parse(&decode(&response.body, response.headers.get("content-type"), true)),
    }
}

pub fn read(document: &Document, kind: Type, rendered: Option<&Rendered>) -> Reading {
    // The readers meet whatever sites send, and the original is worth saving even if one of them breaks on it.
    catch_unwind(AssertUnwindSafe(|| read_all(document, kind.clone(), rendered))).unwrap_or_else(|_| {
        let problem = "An unexpected error stopped Katik while it read the response. Try format raw.";
        Reading { kind, title: None, text: Err(problem.into()), notes: Vec::new() }
    })
}

fn read_all(document: &Document, mut kind: Type, rendered: Option<&Rendered>) -> Reading {
    let response = &document.response;
    if document.final_url.host_str() == Some(github::FILES)
        && kind.kind == Kind::Json
        && response.body.trim_ascii().contains(&b'\n')
    {
        // So that line numbers stay those of the file.
        kind.kind = Kind::Text;
    }
    let (mut title, mut notes) = (None, Vec::new());
    let text = match kind.kind {
        Kind::Html => {
            let html = html(document, rendered);
            title = html.title();
            let markdown = html.markdown(&document.final_url);
            if markdown.menus_moved {
                notes.push("Menus are at the end.".into());
            }
            Ok(Listing::page(&markdown.text))
        }
        Kind::Json | Kind::Notebook | Kind::Text => {
            let sent = decode(&response.body, response.headers.get("content-type"), false);
            let is_markdown = matches!(&*kind.extension, "md" | "markdown" | "mdx");
            let list = if is_markdown { Listing::markdown } else { Listing::site };
            let converted = match kind.kind {
                Kind::Json => json::indent(&sent).map(|text| list(&Remote::new(&text))),
                Kind::Notebook => notebook::cells(&sent),
                _ => Some(list(&Remote::new(&sent))),
            };
            Ok(converted.unwrap_or_else(|| {
                notes.push("This isn't valid JSON, so here it is as sent.".into());
                list(&Remote::new(&sent))
            }))
        }
        Kind::Pdf | Kind::Image | Kind::Other => Err(NOTHING.into()),
    };
    Reading { kind, title, text, notes }
}

pub fn pages(pdf: &Pdf) -> Listing {
    let mut listing = Listing::default();
    for (number, page) in (1..).zip(&pdf.pages) {
        listing.start_part(&format!("Page {number}"));
        listing.push_site(page);
    }
    listing
}
