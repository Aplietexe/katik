//! GitHub has files and changes as plain text too. Its pages show only part of a large one.

use std::num::NonZeroUsize;
use url::Url;

/// Where the files of repositories are.
pub const FILES: &str = "raw.githubusercontent.com";

/// The address of the plain text behind a link to a file, a commit, a comparison or a pull request's changed files.
pub fn plain_text(url: &Url) -> Option<Url> {
    if url.host_str() != Some("github.com") {
        return None;
    }
    let parts: Vec<&str> = url.path().trim_matches('/').split('/').collect();
    let [owner, repository, kind, name @ ..] = &parts[..] else { return None };
    let diff = |name: String| format!("https://github.com/{owner}/{repository}/{name}.diff");
    let address = match (*kind, name) {
        // A link to a folder can name a file too, as those in Python's documentation do.
        ("blob" | "tree", [_, _, ..]) => format!("https://{FILES}/{owner}/{repository}/{}", name.join("/")),
        ("commit" | "compare", [.., last]) if last.ends_with(".diff") || last.ends_with(".patch") => return None,
        ("commit", [commit]) | ("pull", [_, "commits", commit]) => diff(format!("commit/{commit}")),
        ("pull", [number, "files" | "changes"]) => diff(format!("pull/{number}")),
        ("compare", [_, ..]) => diff(format!("compare/{}", name.join("/"))),
        _ => return None,
    };
    Url::parse(&address).ok()
}

/// The address of a file without the line that it names, so that links to several lines share a copy.
pub fn line(url: &Url) -> Option<(Url, NonZeroUsize)> {
    let digits = url.fragment()?.strip_prefix('L')?.split(|c: char| !c.is_ascii_digit()).next()?;
    let line = digits.parse().ok().filter(|_| matches!(url.host_str(), Some("github.com" | FILES)))?;
    let mut file = url.clone();
    file.set_fragment(None);
    Some((file, line))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_lead_to_plain_text() {
        let plain = |url: &str| plain_text(&Url::parse(url).expect("a URL")).map(String::from);
        let page = "https://github.com/rust-lang/rust";
        for (link, expected) in [
            ("/commit/9fc6b43", "/commit/9fc6b43.diff"),
            ("/pull/7/commits/9fc6b43#diff-1", "/commit/9fc6b43.diff"),
            ("/pull/7/files/", "/pull/7.diff"),
            ("/pull/7/changes", "/pull/7.diff"),
            ("/compare/1.95.0...fix/a-leak", "/compare/1.95.0...fix/a-leak.diff"),
        ] {
            assert_eq!(plain(&format!("{page}{link}")), Some(format!("{page}{expected}")), "{link}");
        }
        assert_eq!(
            plain(&format!("{page}/blob/master/library/std/src/lib.rs?plain=1#L120-L130")).as_deref(),
            Some("https://raw.githubusercontent.com/rust-lang/rust/master/library/std/src/lib.rs")
        );
        for link in
            ["", "/blob/master", "/commit/9fc6b43.diff", "/compare", "/compare/1...2.patch", "/pull/7", "/tree/x"]
        {
            assert_eq!(plain(&format!("{page}{link}")), None, "{link}");
        }
        assert_eq!(plain("https://example.org/rust-lang/rust/blob/master/x.rs"), None);
    }
}
