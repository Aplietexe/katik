//! A saved page or search, with everything needed to show it again without the network.

use crate::{lock, paths::Shown};
use katik_core::{
    args::Address,
    library::Ending,
    listing::{Listing, Remote},
    reference::{CopyId, Place, Reference, Session},
    reply::Reply,
    verdict::{Cause, Failure, Reason, Stage},
};
use katik_read::kind::Type;
use std::{
    collections::HashMap,
    fs, io,
    ops::RangeInclusive,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};
use tokio::time::Instant;
use url::Url;

/// Dropping it deletes its files.
#[derive(Debug)]
pub struct Saved {
    pub session: Session,
    pub copy: CopyId,
    pub title: Option<Remote>,
    /// None for a search.
    pub original: Option<Original>,
    /// Why the response isn't the requested content.
    pub failure: Option<Failure>,
    /// The page that the browser judged, if the visit failed.
    pub rendered: Option<PathBuf>,
    /// The `auto` text, or in Katik's words why there's nothing to search. After a failed visit, only a free preview.
    pub text: Result<Listing, String>,
    /// Katik's words about the text, such as menus that moved to the end.
    pub notes: Vec<String>,
    pub fetched: Instant,
    /// What the `Saved` line names with `auto`.
    pub file: PathBuf,
    /// What a search found, in order.
    pub results: Vec<Address>,
    pub files: Files,
}

/// The response as the site sent it, decompressed.
#[derive(Debug)]
pub struct Original {
    /// After redirects.
    pub address: Url,
    pub status: u16,
    pub file: PathBuf,
    pub bytes: u64,
    pub kind: Type,
    pub content_type: Option<String>,
    /// The connection ended early.
    pub cut: bool,
    /// Scripts changed the page afterwards.
    pub scripts: bool,
}

/// The longest title that a reply shows in full.
const TITLE: usize = 500;

impl Saved {
    /// Which copy this is and how its visit ended.
    pub fn introduce(&self, reply: &mut Reply, reused: bool) {
        if self.is_incomplete() {
            reply.say("Incomplete");
        }
        reply.say(self.at(Place::Start));
        if let Some(title) = &self.title {
            let title = title.unmarked();
            let (shown, rest) = title.split_at(title.char_indices().nth(TITLE).map_or(title.len(), |(end, _)| end));
            reply.quote_flat(&Remote::new(shown));
            if !rest.is_empty() {
                reply.say(format_args!("The title has {} more characters.", rest.chars().count()));
            }
        }
        match (&self.original, &self.failure) {
            (Some(original), Some(failure)) => {
                let tier = if original.scripts { 2 } else { 1 };
                reply.append(explain(failure, Some(tier), Some(original.status), Some(&original.address)));
            }
            (Some(original), None) => {
                reply.quote_flat(&Remote::new(original.address.as_str()));
                if original.status != 200 {
                    reply.say(format_args!("Status {}", original.status));
                }
            }
            (None, _) => {}
        }
        if reused {
            reply.say(format_args!("Fetched {} ago. Set refresh to fetch it again.", age(self.fetched.elapsed())));
        }
    }

    /// Where the files are. `file` is what this reply shows.
    pub fn locate(&self, reply: &mut Reply, file: &Path) {
        if let Some(rendered) = &self.rendered {
            reply.say(format_args!("Rendered {}", self.files.shown.path(rendered)));
        }
        reply.say(format_args!("Saved {}", self.files.shown.path(file)));
    }

    /// The transfer stopped partway through the content.
    pub fn is_incomplete(&self) -> bool {
        self.ending() == Ending::Partial && self.failure.is_none()
    }

    pub fn ending(&self) -> Ending {
        match (&self.original, &self.failure) {
            (Some(Original { cut: true, .. }), _) => Ending::Partial,
            (_, Some(_)) => Ending::Failed,
            (_, None) => Ending::Readable,
        }
    }

    pub fn at(&self, place: Place) -> Reference {
        Reference { session: self.session, copy: self.copy, place }
    }
}

/// The failure fields of a visit, whether or not it saved a response. `tier` is 1 for HTTP and 2 for the browser.
pub fn explain(failure: &Failure, tier: Option<u8>, status: Option<u16>, address: Option<&Url>) -> Reply {
    let mut reply = Reply::default();
    match failure {
        Failure::Site { reason, cause, evidence, by, .. } => {
            reply.say(format_args!("reason: {}", reason_word(*reason)));
            reply.say(format_args!("cause: {}", cause_word(*cause)));
            reply.say(format_args!("evidence: {} ({})", evidence.finding, stage_word(evidence.stage)));
            if let Some(quote) = &evidence.quote {
                reply.quote(quote);
            }
            if let Some(by) = by {
                reply.say(format_args!("by: {by}"));
            }
        }
        Failure::Katik(problem) => {
            reply.say("reason: katik");
            reply.say(format_args!("evidence: {problem}"));
        }
    }
    if let Some(tier) = tier {
        reply.say(format_args!("tier: {tier}"));
    }
    if let Some(status) = status {
        reply.say(format_args!("status: {status}"));
    }
    let mut field = |name: &str, value: &Remote| {
        reply.say(format_args!("{name}:"));
        reply.quote_flat(value);
    };
    if let Some(address) = address {
        field("final_url", &Remote::new(address.as_str()));
    }
    if let Failure::Site { retry_after, open_from, .. } = failure {
        if let Some(retry_after) = retry_after {
            field("retry_after", retry_after);
        }
        if let Some(open_from) = open_from {
            field("open_from", open_from);
        }
    }
    reply
}

fn reason_word(reason: Reason) -> &'static str {
    match reason {
        Reason::Check => "check",
        Reason::Refused => "refused",
        Reason::RateLimit => "rate_limit",
        Reason::Cut => "cut",
        Reason::Timeout => "timeout",
        Reason::Empty => "empty",
        Reason::Login => "login",
        Reason::Payment => "payment",
        Reason::Country => "country",
        Reason::SiteError => "site_error",
        Reason::Unreachable => "unreachable",
    }
}

fn cause_word(cause: Cause) -> &'static str {
    match cause {
        Cause::Client => "client",
        Cause::Place => "place",
        Cause::Page => "page",
        Cause::Unclear => "unclear",
    }
}

fn stage_word(stage: Stage) -> &'static str {
    match stage {
        Stage::Connection => "connection",
        Stage::Headers => "headers",
        Stage::Redirect => "redirect",
        Stage::Document => "document",
        Stage::Rendered => "rendered page",
    }
}

fn age(time: Duration) -> String {
    let (count, unit) = match time.as_secs() {
        seconds @ ..60 => (seconds, "second"),
        seconds => (seconds / 60, "minute"),
    };
    format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
}

/// 48211 as "48,211".
pub fn grouped(number: u64) -> String {
    let digits = number.to_string();
    let mut grouped = String::new();
    for (at, digit) in digits.char_indices() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// Such as "Page 3" or "Lines 2 to 3, 5 and 7 to 9".
pub fn name(noun: &str, ranges: &[RangeInclusive<usize>]) -> String {
    let is_one = |range: &RangeInclusive<usize>| range.start() == range.end();
    let word = |range: &RangeInclusive<usize>| {
        if is_one(range) { range.start().to_string() } else { format!("{} to {}", range.start(), range.end()) }
    };
    let words: Vec<String> = ranges.iter().map(word).collect();
    let numbers = match words.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => words.concat(),
    };
    let ending = if ranges.len() == 1 && is_one(&ranges[0]) { "" } else { "s" };
    format!("{noun}{ending} {numbers}")
}

/// The files of one copy, named after it. Dropping this deletes them.
#[derive(Debug)]
pub struct Files {
    directory: PathBuf,
    copy: CopyId,
    pub shown: Shown,
    /// How many bytes each takes.
    written: Mutex<HashMap<PathBuf, u64>>,
}

impl Files {
    pub fn new(directory: PathBuf, copy: CopyId, shown: Shown) -> Self {
        Self { directory, copy, shown, written: Mutex::default() }
    }

    pub fn path(&self, ending: &str) -> PathBuf {
        self.directory.join(format!("{}.{ending}", self.copy))
    }

    /// Readers see the whole file or none.
    pub fn write(&self, ending: &str, content: &[u8]) -> io::Result<PathBuf> {
        let path = self.path(ending);
        lock(&self.written).insert(path.clone(), content.len() as u64);
        let mut file = tempfile::NamedTempFile::new_in(&self.directory)?;
        io::Write::write_all(&mut file, content)?;
        file.persist(&path)?;
        Ok(path)
    }

    pub fn bytes(&self) -> u64 {
        lock(&self.written).values().sum()
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        for path in lock(&self.written).keys() {
            // A file whose writing failed isn't there. Whatever else stays behind goes with the session's directory.
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use katik_core::{reference::Kind, verdict::Evidence};

    /// A page of two lines, titled "River survey", whose files are in `directory`.
    pub fn page(directory: &Path, number: u32) -> Saved {
        let copy = CopyId { kind: Kind::Page, number };
        let files = Files::new(directory.to_owned(), copy, Shown::here());
        let file = files.write("md", b"one\ntwo\n").expect("a writable directory");
        Saved {
            session: "p1-k7qm".parse::<Reference>().expect("a reference").session,
            copy,
            title: Some(Remote::new("River\n survey")),
            original: Some(Original {
                address: Url::parse("https://example.org/survey").expect("a URL"),
                status: 200,
                file: file.clone(),
                bytes: 8,
                kind: Type { kind: katik_read::kind::Kind::Html, name: "HTML page", extension: "html".into() },
                content_type: None,
                cut: false,
                scripts: false,
            }),
            failure: None,
            rendered: None,
            text: Ok(Listing::site(&Remote::new("one\ntwo"))),
            notes: Vec::new(),
            fetched: Instant::now(),
            file,
            results: Vec::new(),
            files,
        }
    }

    fn told(saved: &Saved, reused: bool) -> String {
        let mut reply = Reply::default();
        saved.introduce(&mut reply, reused);
        saved.locate(&mut reply, &saved.file);
        reply.into_text().replace(&*saved.files.directory.to_string_lossy(), "DIR")
    }

    #[test]
    fn a_page_introduces_itself() {
        let directory = tempfile::tempdir().expect("a directory");
        let mut saved = page(directory.path(), 4);
        assert_eq!(told(&saved, false), "p4-k7qm\n|River survey\n|https://example.org/survey\nSaved DIR/p4.md\n");
        saved.original = saved.original.map(|original| Original { status: 404, cut: true, ..original });
        saved.fetched = Instant::now() - Duration::from_secs(299);
        assert_eq!(
            told(&saved, true),
            "Incomplete\np4-k7qm\n|River survey\n|https://example.org/survey\nStatus 404\n\
             Fetched 4 minutes ago. Set refresh to fetch it again.\nSaved DIR/p4.md\n"
        );
        saved.title = Some(Remote::new(&"é".repeat(TITLE + 7)));
        assert!(told(&saved, false).contains(&format!("\n|{}\nThe title has 7 more characters.\n", "é".repeat(TITLE))));
    }

    #[test]
    fn a_failed_visit_explains_itself() {
        let directory = tempfile::tempdir().expect("a directory");
        let mut saved = page(directory.path(), 5);
        saved.original = saved.original.map(|original| Original { status: 403, scripts: true, ..original });
        saved.rendered = Some("/tmp/p5.rendered.html".into());
        saved.failure = Some(Failure::Site {
            reason: Reason::RateLimit,
            cause: Cause::Client,
            evidence: Evidence {
                stage: Stage::Rendered,
                finding: "The page asks to slow down.".into(),
                quote: Some(Remote::new("Too many\ntier: 1")),
            },
            by: Some("Cloudflare"),
            retry_after: Some(Remote::new("60\nstatus: 200")),
            open_from: Some(Remote::new("United States")),
        });
        assert_eq!(
            told(&saved, false),
            "p5-k7qm\n|River survey\nreason: rate_limit\ncause: client\n\
             evidence: The page asks to slow down. (rendered page)\n|Too many\n|tier: 1\nby: Cloudflare\ntier: 2\n\
             status: 403\nfinal_url:\n|https://example.org/survey\nretry_after:\n|60 status: 200\nopen_from:\n\
             |United States\nRendered /tmp/p5.rendered.html\nSaved DIR/p5.md\n"
        );
        let unanswered = explain(&Failure::Katik("The browser stopped.".into()), None, None, None);
        assert_eq!(unanswered.into_text(), "reason: katik\nevidence: The browser stopped.\n");
    }

    #[test]
    fn numbers_and_ages_read_naturally() {
        assert_eq!(name("Page", &[1..=2, 9..=9]), "Pages 1 to 2 and 9");
        assert_eq!(name("Line", &[2..=3, 5..=5, 7..=90]), "Lines 2 to 3, 5 and 7 to 90");
        assert_eq!([7, 999, 1000, 48211, 1234567].map(grouped), ["7", "999", "1,000", "48,211", "1,234,567"]);
        let ages = [0, 1, 59, 60, 119, 120, 899].map(|seconds| age(Duration::from_secs(seconds)));
        assert_eq!(ages, ["0 seconds", "1 second", "59 seconds", "1 minute", "1 minute", "2 minutes", "14 minutes"]);
    }
}
