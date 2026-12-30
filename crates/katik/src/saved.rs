//! A saved page or search, with everything needed to show it again without the network.

use crate::paths::Shown;
use katik_core::{
    args::Address,
    listing::{Listing, Remote},
    reference::{CopyId, Place, Reference, Session},
    reply::Reply,
    verdict::{Cause, Failure, Reason, Stage},
};
use katik_read::kind::Type;
use std::{
    fs, io,
    ops::RangeInclusive,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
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
    /// The final URL. None for a search.
    pub address: Option<Url>,
    /// None for a search.
    pub status: Option<u16>,
    pub outcome: Outcome,
    /// The `auto` text, or in Katik's words why there's nothing to search. After a failed visit, only a free preview.
    pub text: Result<Listing, String>,
    /// Katik's words about the text, such as menus that moved to the end.
    pub notes: Vec<String>,
    pub fetched: Instant,
    /// What the `Saved` line names with `auto`.
    pub file: PathBuf,
    /// None for a search.
    pub original: Option<Original>,
    /// What a search found, in order.
    pub results: Vec<Address>,
    pub files: Files,
}

/// The response as the site sent it, decompressed.
#[derive(Debug)]
pub struct Original {
    pub file: PathBuf,
    pub bytes: u64,
    pub kind: Type,
    pub content_type: Option<String>,
    /// The connection ended early.
    pub cut: bool,
    /// Scripts changed the page afterwards.
    pub scripts: bool,
}

#[derive(Debug)]
pub enum Outcome {
    Complete,
    /// The transfer stopped partway through the content.
    Incomplete,
    Failed(Box<Failed>),
}

/// A failed visit, with or without a saved response.
#[derive(Debug)]
pub struct Failed {
    pub failure: Failure,
    /// 1 for HTTP, 2 for the browser.
    pub tier: Option<u8>,
    pub status: Option<u16>,
    pub address: Option<Url>,
    /// The page that the browser judged.
    pub rendered: Option<PathBuf>,
}

/// The longest title that a reply shows in full.
const TITLE: usize = 500;

impl Saved {
    /// Everything that comes before the text or the passages, except the range of lines.
    pub fn heading(&self, reply: &mut Reply, reused: bool, warning: Option<&str>) {
        self.introduce(reply, reused);
        for note in self.notes.iter().map(String::as_str).chain(warning) {
            reply.say(note);
        }
        self.locate(reply, &self.file);
    }

    /// Which copy this is and how its visit ended.
    pub fn introduce(&self, reply: &mut Reply, reused: bool) {
        if matches!(self.outcome, Outcome::Incomplete) {
            reply.say("Incomplete");
        }
        reply.say(self.at(Place::Start));
        if let Some(title) = &self.title {
            let title = title.unmarked();
            match title.char_indices().nth(TITLE) {
                None => reply.quote_flat(&Remote::new(title)),
                Some((end, _)) => {
                    reply.quote_flat(&Remote::new(&title[..end]));
                    reply.say(format_args!("The title has {} more characters.", title[end..].chars().count()));
                }
            }
        }
        if let Outcome::Failed(failed) = &self.outcome {
            failed.explain(reply);
        } else {
            if let Some(address) = &self.address {
                reply.quote_flat(&Remote::new(address.as_str()));
            }
            if let Some(status) = self.status.filter(|status| *status != 200) {
                reply.say(format_args!("Status {status}"));
            }
        }
        if reused {
            reply.say(format_args!("Fetched {} ago. Set refresh to fetch it again.", age(self.fetched.elapsed())));
        }
    }

    /// Where the files are. `file` is what this reply shows.
    pub fn locate(&self, reply: &mut Reply, file: &Path) {
        if let Outcome::Failed(failed) = &self.outcome
            && let Some(rendered) = &failed.rendered
        {
            reply.say(format_args!("Rendered {}", self.files.shown.path(rendered)));
        }
        reply.say(format_args!("Saved {}", self.files.shown.path(file)));
    }

    pub fn at(&self, place: Place) -> Reference {
        Reference { session: self.session, copy: self.copy, place }
    }
}

impl Failed {
    /// The failure fields.
    pub fn explain(&self, reply: &mut Reply) {
        match &self.failure {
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
        if let Some(tier) = self.tier {
            reply.say(format_args!("tier: {tier}"));
        }
        if let Some(status) = self.status {
            reply.say(format_args!("status: {status}"));
        }
        let mut field = |name: &str, value: &Remote| {
            reply.say(format_args!("{name}:"));
            reply.quote_flat(value);
        };
        if let Some(address) = &self.address {
            field("final_url", &Remote::new(address.as_str()));
        }
        if let Failure::Site { retry_after, open_from, .. } = &self.failure {
            if let Some(retry_after) = retry_after {
                field("retry_after", retry_after);
            }
            if let Some(open_from) = open_from {
                field("open_from", open_from);
            }
        }
    }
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
    written: Mutex<Vec<PathBuf>>,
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
        self.written.lock().unwrap_or_else(PoisonError::into_inner).push(path.clone());
        let mut file = tempfile::NamedTempFile::new_in(&self.directory)?;
        io::Write::write_all(&mut file, content)?;
        file.persist(&path)?;
        Ok(path)
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        for path in self.written.get_mut().unwrap_or_else(PoisonError::into_inner) {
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
            address: Url::parse("https://example.org/survey").ok(),
            status: Some(200),
            outcome: Outcome::Complete,
            text: Ok(Listing::site(&Remote::new("one\ntwo"))),
            notes: Vec::new(),
            fetched: Instant::now(),
            file,
            original: None,
            results: Vec::new(),
            files,
        }
    }

    fn heading(saved: &Saved, reused: bool) -> String {
        let mut reply = Reply::default();
        saved.heading(&mut reply, reused, None);
        reply.into_text().replace(&*saved.files.directory.to_string_lossy(), "DIR")
    }

    fn failed(failure: Failure) -> Outcome {
        Outcome::Failed(Box::new(Failed {
            failure,
            tier: Some(2),
            status: Some(403),
            address: Url::parse("https://example.org/a").ok(),
            rendered: Some(PathBuf::from("/tmp/p4.rendered.html")),
        }))
    }

    #[test]
    fn a_page_introduces_itself() {
        let directory = tempfile::tempdir().expect("a directory");
        let mut saved = page(directory.path(), 4);
        assert_eq!(heading(&saved, false), "p4-k7qm\n|River survey\n|https://example.org/survey\nSaved DIR/p4.md\n");
        saved.outcome = Outcome::Incomplete;
        saved.status = Some(404);
        saved.notes = vec!["Menus are at the end.".into()];
        saved.fetched = Instant::now() - Duration::from_secs(299);
        assert_eq!(
            heading(&saved, true),
            "Incomplete\np4-k7qm\n|River survey\n|https://example.org/survey\nStatus 404\n\
             Fetched 4 minutes ago. Set refresh to fetch it again.\nMenus are at the end.\nSaved DIR/p4.md\n"
        );
        saved.title = Some(Remote::new(&"é".repeat(TITLE + 7)));
        assert!(
            heading(&saved, false).contains(&format!("\n|{}\nThe title has 7 more characters.\n", "é".repeat(TITLE)))
        );
    }

    #[test]
    fn a_failed_visit_explains_itself() {
        let directory = tempfile::tempdir().expect("a directory");
        let mut saved = page(directory.path(), 5);
        saved.outcome = failed(Failure::Site {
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
            heading(&saved, false),
            "p5-k7qm\n|River survey\nreason: rate_limit\ncause: client\n\
             evidence: The page asks to slow down. (rendered page)\n|Too many\n|tier: 1\nby: Cloudflare\ntier: 2\n\
             status: 403\nfinal_url:\n|https://example.org/a\nretry_after:\n|60 status: 200\nopen_from:\n\
             |United States\nRendered /tmp/p4.rendered.html\nSaved DIR/p5.md\n"
        );
        saved.outcome = failed(Failure::Katik("The browser stopped.".into()));
        assert_eq!(
            heading(&saved, false),
            "p5-k7qm\n|River survey\nreason: katik\nevidence: The browser stopped.\ntier: 2\nstatus: 403\n\
             final_url:\n|https://example.org/a\nRendered /tmp/p4.rendered.html\nSaved DIR/p5.md\n"
        );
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
