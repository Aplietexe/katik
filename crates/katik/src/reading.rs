use katik_core::{
    judge::{Arrival, Body, End, Finding, Hope, judge},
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

/// Where GitHub keeps the files of its repositories.
pub const GITHUB_FILES: &str = "raw.githubusercontent.com";

pub struct Reading {
    pub kind: Type,
    pub title: Option<Remote>,
    /// See `Saved::text`. The text of a PDF comes later, from the saved file.
    pub text: Result<Listing, String>,
    pub notes: Vec<String>,
}

pub fn read(requested: &Url, document: &Document, rendered: Option<&Rendered>) -> (Finding, Reading) {
    // The readers meet whatever sites send, and the original is worth saving even if one of them breaks on it.
    catch_unwind(AssertUnwindSafe(|| read_all(requested, document, rendered))).unwrap_or_else(|_| {
        let problem = "An unexpected error stopped Katik while it read the response. Try format raw.";
        let kind = Type { kind: Kind::Text, name: "Text file", extension: "txt".into() };
        let reading = Reading { kind, title: None, text: Err(NOTHING.into()), notes: Vec::new() };
        (Finding::Failed(Failure::Katik(problem.into()), Hope::default()), reading)
    })
}

pub const NOTHING: &str = "This file has no text to search.";

fn read_all(requested: &Url, document: &Document, rendered: Option<&Rendered>) -> (Finding, Reading) {
    let response = &document.response;
    let content_type = response.headers.get("content-type");
    let mut kind = identify(&document.final_url, content_type, &response.body);
    let is_on_github = document.final_url.host_str() == Some(GITHUB_FILES);
    if is_on_github && kind.kind == Kind::Json && response.body.trim_ascii().contains(&b'\n') {
        // So that line numbers stay those of the file.
        kind.kind = Kind::Text;
    }
    let judge = |body| {
        judge(&Arrival {
            requested,
            address: &document.final_url,
            status: response.status,
            headers: &response.headers,
            end: if rendered.is_some_and(|rendered| rendered.is_late) { End::Late } else { response.end },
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
            let finding = judge(Body::Html(&html.facts(&document.final_url)));
            title = html.title();
            let text = has_text(&finding).then(|| {
                let markdown = html.markdown(&document.final_url);
                if markdown.menus_moved {
                    notes.push("Menus are at the end.".into());
                }
                Listing::site(&markdown.text)
            });
            (finding, text.ok_or(NOTHING.into()))
        }
        Kind::Json | Kind::Notebook | Kind::Text => {
            let sent = decode(&response.body, content_type, false);
            // GitHub sends the file even if it's empty or reads like a notice.
            let is_whole_file = is_on_github && response.end == End::Complete;
            let finding = judge(if is_whole_file { Body::File } else { Body::Text(&sent) });
            // Files without an extension, such as `Makefile`, are "txt" as well.
            let has_emphasis = match &*kind.extension {
                "md" | "markdown" | "mdx" | "rst" | "adoc" => true,
                "txt" | "json" => !is_on_github,
                _ => false,
            };
            let list = if has_emphasis { Listing::site } else { Listing::code };
            let text = has_text(&finding).then(|| {
                let converted = match kind.kind {
                    Kind::Json => json::indent(&sent).map(|text| list(&Remote::new(&text))),
                    Kind::Notebook => notebook::cells(&sent),
                    _ => return list(&Remote::new(&sent)),
                };
                converted.unwrap_or_else(|| {
                    notes.push("This isn't valid JSON, so here it is as sent.".into());
                    list(&Remote::new(&sent))
                })
            });
            (finding, text.ok_or(NOTHING.into()))
        }
        Kind::Pdf | Kind::Image | Kind::Other => (judge(Body::File), Err(NOTHING.into())),
    };
    if let Finding::Readable { paywall: true, .. } = finding {
        notes.insert(0, "The site also shows a payment notice.".into());
    }
    (finding, Reading { kind, title, text, notes })
}

fn has_text(finding: &Finding) -> bool {
    match finding {
        Finding::Readable { .. } => true,
        Finding::Failed(Failure::Site { reason, .. }, _) => *reason == Reason::Payment,
        Finding::Failed(Failure::Katik(_), _) => false,
    }
}

pub fn pages(pdf: &Pdf) -> Listing {
    let mut listing = Listing::default();
    for (number, page) in (1..).zip(&pdf.pages) {
        listing.start_part(&format!("Page {number}"));
        listing.push_site(page);
    }
    listing
}
