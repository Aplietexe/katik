//! GitHub and Google have the content of some links at another address too. The page itself shows only a part of it, or
//! nothing but a toolbar.

use crate::reading::GITHUB_FILES;
use std::{collections::HashMap, num::NonZeroUsize};
use url::{Url, form_urlencoded};

const ONLY_THE_DIFF: &str = "This is only the diff. The commit messages are at api.github.com/repos/OWNER/REPO, under \
    commits/SHA, pulls/NUMBER/commits or compare/BASE...HEAD.";
const ONLY_ONE_TAB: &str = "This is only one tab. All of them are at docs.google.com/document/d/ID/mobilebasic.";
const ONLY_ONE_SHEET: &str =
    "This is only one sheet. All of them are at docs.google.com/spreadsheets/d/ID/export?format=xlsx.";
const NO_DOWNLOADS: &str = "Google doesn't offer this sheet as a file. The list of all sheets is at \
    docs.google.com/spreadsheets/d/ID/htmlview.";
const NO_PICTURES: &str = "The slides with their pictures are at docs.google.com/presentation/d/ID/export/pdf.";

/// Google sends people here from what isn't public.
pub const SIGN_IN: &str = "accounts.google.com";

#[derive(Debug, PartialEq, Eq)]
pub struct Export {
    pub address: Url,
    /// How the content has to start.
    pub start: String,
    pub note: Option<&'static str>,
    /// If this address doesn't have the content, does the page itself help?
    pub page_helps: bool,
}

type Found = (String, String, Option<&'static str>);

/// Where the content of a link is, the best address first.
pub fn exports(url: &Url) -> Vec<Export> {
    let parts: Vec<&str> = url.path().trim_end_matches('/').split('/').skip(1).collect();
    let (found, page_helps) = match url.host_str() {
        Some("github.com") => (on_github(&parts), true),
        Some("docs.google.com" | "drive.google.com") => (on_google(url, &parts), false),
        _ => (vec![], true),
    };
    let export = |(address, start, note): Found| {
        let address = Url::parse(&address).ok()?;
        Some(Export { address, start, note, page_helps })
    };
    found.into_iter().filter_map(export).collect()
}

/// A file, a commit or a comparison as plain text. The page shows only part of a large diff.
fn on_github(parts: &[&str]) -> Vec<Found> {
    let [owner, repository, kind, name @ ..] = parts else { return vec![] };
    let page = format!("https://github.com/{owner}/{repository}");
    let diff = |name: String| (format!("{page}/{name}.diff"), "diff ".to_owned(), Some(ONLY_THE_DIFF));
    match (*kind, name) {
        ("blob", [_, _, ..]) => {
            vec![(format!("https://{GITHUB_FILES}/{owner}/{repository}/{}", name.join("/")), String::new(), None)]
        }
        ("commit" | "compare", [.., last]) if last.ends_with(".diff") || last.ends_with(".patch") => vec![],
        // The patch has the message too, but for a merge GitHub sends the patches of other commits.
        ("commit", [commit]) | ("pull", [_, "commits", commit]) => vec![
            (format!("{page}/commit/{commit}.patch"), format!("From {commit}"), None),
            diff(format!("commit/{commit}")),
        ],
        ("pull", [number, "files" | "changes"]) => vec![diff(format!("pull/{number}"))],
        ("compare", [_, ..]) => vec![diff(format!("compare/{}", name.join("/")))],
        _ => vec![],
    }
}

/// The text of a document, of one of its tabs or of slides with their notes, one sheet, or a file on Google Drive.
fn on_google(url: &Url, parts: &[&str]) -> Vec<Found> {
    let ([kind, .., "d", id] | [kind, .., "d", id, "edit" | "view" | "preview" | "embed"]) = parts else {
        return vec![];
    };
    let in_fragment = form_urlencoded::parse(url.fragment().unwrap_or_default().as_bytes());
    let parameters: HashMap<_, _> = url.query_pairs().chain(in_fragment).collect();
    let parameter = |name| parameters.get(name).map(|value| format!("&{name}={value}")).unwrap_or_default();
    let document = format!("https://docs.google.com/{kind}/d/{id}");
    let found = match *kind {
        "document" => match parameters.get("tab") {
            // Browsers show this one in the address of the whole document.
            Some(tab) if tab != "t.0" => vec![(format!("{document}/mobilebasic?tab={tab}"), Some(ONLY_ONE_TAB))],
            _ => vec![(format!("{document}/mobilebasic"), None)],
        },
        "presentation" => vec![(format!("{document}/htmlpresent"), Some(NO_PICTURES))],
        "spreadsheets" => {
            let gid = parameter("gid");
            // Its owner can switch off downloads. Without a `gid`, only the list says which sheet is the first.
            let table = if gid.is_empty() { String::new() } else { format!("/sheet?headers=true{gid}") };
            vec![
                (format!("{document}/export?format=csv{gid}"), Some(ONLY_ONE_SHEET)),
                (format!("{document}/htmlview{table}"), Some(NO_DOWNLOADS)),
            ]
        }
        "file" => {
            // Files from before 2021 can need the key. Without `confirm`, a large file starts with a warning of viruses.
            let key = parameter("resourcekey");
            vec![(format!("https://drive.usercontent.google.com/download?id={id}&confirm=t{key}"), None)]
        }
        _ => vec![],
    };
    found.into_iter().map(|(address, note)| (address, String::new(), note)).collect()
}

/// The address of a file on GitHub without the line that it names, so that links to several lines share a copy.
pub fn github_line(url: &Url) -> Option<(Url, NonZeroUsize)> {
    let digits = url.fragment()?.strip_prefix('L')?.split(|c: char| !c.is_ascii_digit()).next()?;
    let line = digits.parse().ok().filter(|_| matches!(url.host_str(), Some("github.com" | GITHUB_FILES)))?;
    let mut file = url.clone();
    file.set_fragment(None);
    Some((file, line))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_name_their_exports() {
        let addresses = |url: &str| {
            let exports = exports(&Url::parse(url).expect("a URL")).into_iter();
            exports.map(|export| export.address.into()).collect::<Vec<String>>().join(" ")
        };
        let github = "https://github.com/rust-lang/rust";
        let commit = format!("{github}/commit/9fc6b43");
        let both = format!("{commit}.patch {commit}.diff");
        for (page, expected) in [
            (
                "/blob/master/library/std/src/lib.rs?plain=1#L120-L130",
                "https://raw.githubusercontent.com/rust-lang/rust/master/library/std/src/lib.rs",
            ),
            ("/commit/9fc6b43", &both),
            ("/pull/7/commits/9fc6b43#diff-1", &both),
            ("/pull/7/files/", &format!("{github}/pull/7.diff")),
            ("/compare/1.95.0...fix/a-leak", &format!("{github}/compare/1.95.0...fix/a-leak.diff")),
            ("", ""),
            ("/blob/master", ""),
            ("/blob/master/", ""),
            ("/commit/9fc6b43.diff", ""),
            ("/compare", ""),
            ("/compare/1.95.0...1.96.0.patch", ""),
            ("/pull/7", ""),
            ("/tree/master/library", ""),
        ] {
            assert_eq!(addresses(&format!("{github}{page}")), expected, "{page}");
        }
        assert_eq!(addresses("https://example.org/rust-lang/rust/blob/master/x.rs"), "");

        let (docs, file) =
            ("https://docs.google.com", "https://drive.usercontent.google.com/download?id=0B7&confirm=t");
        let document = format!("{docs}/document/d/1aB/mobilebasic");
        let sheet = format!("{docs}/spreadsheets/d/1aB");
        let seventh = format!("{sheet}/export?format=csv&gid=7 {sheet}/htmlview/sheet?headers=true&gid=7");
        for (page, expected) in [
            ("docs.google.com/document/d/1aB/edit?tab=t.0", &*document),
            ("docs.google.com/document/u/1/d/1aB/", &document),
            ("docs.google.com/presentation/d/1aB/edit", &format!("{docs}/presentation/d/1aB/htmlpresent")),
            ("docs.google.com/spreadsheets/d/1aB/edit#gid=7", &seventh),
            ("docs.google.com/spreadsheets/d/1aB/edit?gid=7#gid=7", &seventh),
            ("docs.google.com/spreadsheets/d/1aB", &format!("{sheet}/export?format=csv {sheet}/htmlview")),
            ("drive.google.com/file/d/0B7/view?usp=sharing", file),
            ("docs.google.com/file/d/0B7/edit?resourcekey=0-G", &format!("{file}&resourcekey=0-G")),
            ("docs.google.com/document/d/1aB/export?format=txt", ""),
            ("docs.google.com/document/d/e/2PA/pub", ""),
            ("docs.google.com/forms/d/1aB/viewform", ""),
            ("drive.google.com/drive/folders/1aB", ""),
        ] {
            assert_eq!(addresses(&format!("https://{page}")), expected, "{page}");
        }
    }
}
