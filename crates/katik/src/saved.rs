use crate::{lock, paths::CallerPaths};
use katik_core::{
    args::Address,
    listing::{Listing, Remote},
    reference::{CopyId, Place, Reference, Session},
    reply::Reply,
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
    /// Every attempt ended in a block.
    pub is_block: bool,
    pub is_incomplete: bool,
    /// The `auto` text, or in Katik's words why there's nothing to search.
    pub text: Result<Listing, String>,
    /// What to know about `text`.
    pub notes: Vec<String>,
    pub fetched: Instant,
    pub auto_file: PathBuf,
    pub results: Vec<Address>,
    pub files: Files,
}

/// The response as the site sent it, decompressed.
#[derive(Debug)]
pub struct Original {
    pub final_url: Url,
    pub status: u16,
    pub file: PathBuf,
    pub bytes: u64,
    pub kind: Type,
    pub content_type: Option<String>,
    pub is_whole: bool,
    pub ran_scripts: bool,
}

const TITLE_CHARS: usize = 500;

impl Saved {
    pub fn introduce(&self, reply: &mut Reply, reused: bool) {
        if self.is_incomplete {
            reply.say("Incomplete");
        }
        if self.is_block {
            reply.say("Blocked");
        }
        reply.say(self.at(Place::Start));
        if let Some(title) = &self.title {
            let title = title.unmarked();
            let (shown, rest) =
                title.split_at(title.char_indices().nth(TITLE_CHARS).map_or(title.len(), |(end, _)| end));
            reply.quote_flat(&Remote::new(shown));
            if !rest.is_empty() {
                reply.say(format_args!("The title has {} more characters.", rest.chars().count()));
            }
        }
        if let Some(original) = &self.original {
            reply.quote_flat(&Remote::new(original.final_url.as_str()));
            if original.status != 200 {
                reply.say(format_args!("Status {}", original.status));
            }
        }
        if reused {
            reply.say(format_args!(
                "Fetched {} ago. Open it with refresh to fetch it again.",
                age(self.fetched.elapsed())
            ));
        }
    }

    pub fn locate(&self, reply: &mut Reply, shown_file: &Path) {
        reply.say(format_args!("Saved {}", self.files.caller_paths.of(shown_file)));
    }

    pub fn at(&self, place: Place) -> Reference {
        Reference { session: self.session, copy: self.copy, place }
    }
}

fn age(time: Duration) -> String {
    let (count, unit) = match time.as_secs() {
        seconds @ ..60 => (seconds, "second"),
        seconds => (seconds / 60, "minute"),
    };
    format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
}

pub fn with_thousands_separators(number: u64) -> String {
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

pub fn name_ranges(noun: &str, ranges: &[RangeInclusive<usize>]) -> String {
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

#[derive(Debug)]
pub struct Files {
    directory: PathBuf,
    copy: CopyId,
    pub caller_paths: CallerPaths,
    written: Mutex<HashMap<PathBuf, u64>>,
}

impl Files {
    pub fn new(directory: PathBuf, copy: CopyId, caller_paths: CallerPaths) -> Self {
        Self { directory, copy, caller_paths, written: Mutex::default() }
    }

    pub fn path(&self, ending: &str) -> PathBuf {
        self.directory.join(format!("{}.{ending}", self.copy))
    }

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
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use katik_core::reference::Kind;

    pub fn page(directory: &Path, number: u32) -> Saved {
        let copy = CopyId { kind: Kind::Page, number };
        let files = Files::new(directory.to_owned(), copy, CallerPaths::here());
        let file = files.write("md", b"one\ntwo\n").expect("a writable directory");
        Saved {
            session: "p1-k7qm".parse::<Reference>().expect("a reference").session,
            copy,
            title: Some(Remote::new("River\n survey")),
            original: Some(Original {
                final_url: Url::parse("https://example.org/survey").expect("a URL"),
                status: 200,
                file: file.clone(),
                bytes: 8,
                kind: Type { kind: katik_read::kind::Kind::Html, name: "HTML page", extension: "html".into() },
                content_type: None,
                is_whole: true,
                ran_scripts: false,
            }),
            is_block: false,
            is_incomplete: false,
            text: Ok(Listing::site(&Remote::new("one\ntwo"))),
            notes: Vec::new(),
            fetched: Instant::now(),
            auto_file: file,
            results: Vec::new(),
            files,
        }
    }

    fn told(saved: &Saved, reused: bool) -> String {
        let mut reply = Reply::default();
        saved.introduce(&mut reply, reused);
        saved.locate(&mut reply, &saved.auto_file);
        reply.into_text().replace(&*saved.files.directory.to_string_lossy(), "DIR")
    }

    #[test]
    fn a_page_introduces_itself() {
        let directory = tempfile::tempdir().expect("a directory");
        let mut saved = page(directory.path(), 4);
        assert_eq!(told(&saved, false), "p4-k7qm\n|River survey\n|https://example.org/survey\nSaved DIR/p4.md\n");
        saved.original = saved.original.map(|original| Original { status: 404, ..original });
        saved.is_incomplete = true;
        saved.fetched = Instant::now() - Duration::from_secs(299);
        assert_eq!(
            told(&saved, true),
            "Incomplete\np4-k7qm\n|River survey\n|https://example.org/survey\nStatus 404\n\
             Fetched 4 minutes ago. Open it with refresh to fetch it again.\nSaved DIR/p4.md\n"
        );
        (saved.is_incomplete, saved.is_block) = (false, true);
        saved.title = Some(Remote::new(&"é".repeat(TITLE_CHARS + 7)));
        let start = format!("Blocked\np4-k7qm\n|{}\nThe title has 7 more characters.\n", "é".repeat(TITLE_CHARS));
        assert!(told(&saved, false).starts_with(&start));
    }

    #[test]
    fn numbers_and_ages_read_naturally() {
        assert_eq!(name_ranges("Page", &[1..=2, 9..=9]), "Pages 1 to 2 and 9");
        assert_eq!(name_ranges("Line", &[2..=3, 5..=5, 7..=90]), "Lines 2 to 3, 5 and 7 to 90");
        assert_eq!(
            [7, 999, 1000, 48211, 1234567].map(with_thousands_separators),
            ["7", "999", "1,000", "48,211", "1,234,567"]
        );
        let ages = [0, 1, 59, 60, 119, 120, 899].map(|seconds| age(Duration::from_secs(seconds)));
        assert_eq!(ages, ["0 seconds", "1 second", "59 seconds", "1 minute", "1 minute", "2 minutes", "14 minutes"]);
    }
}
