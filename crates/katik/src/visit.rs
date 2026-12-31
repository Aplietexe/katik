use crate::{
    directory::Directory,
    lock,
    notes::Notes,
    paths::CallerPaths,
    reading::{self, GITHUB_FILES, NOTHING, Reading, read},
    saved::{Files, Original, Saved, Tier, explain, name_ranges},
};
use katik_core::{
    judge::{End, Finding, Hope, judge_silence, stands_for_all},
    reference::{CopyId, Place, Session},
    reply::Reply,
    route::{self, Identity, Method, USUAL},
    verdict::{Cause, Evidence, Failure, Reason, Stage},
};
use katik_net::{
    browser::{Browser, Rendered},
    cookies::Cookies,
    document::{self, Document, NoDocument},
    http::{Http, NoResponse},
};
use katik_read::{kind::Kind, pdf};
use std::{
    collections::HashMap,
    io,
    num::NonZeroUsize,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};
use tokio::{sync::Semaphore, task::block_in_place, time::Instant};
use url::Url;

const VISITS_PER_HOST: usize = 2;
/// A page that's ready waits this long for what the site says to a made-up address.
const PATIENCE: Duration = Duration::from_secs(3);

#[derive(Debug)]
pub struct Visitor {
    pub session: Session,
    directory: PathBuf,
    caller_paths: CallerPaths,
    http: Http,
    browser: Browser,
    /// None if they can't be opened, which costs only speed.
    notes: Option<Arc<Notes>>,
    turns_by_host: Mutex<HashMap<String, Arc<Semaphore>>>,
    check_cookies_by_host: Mutex<HashMap<String, Cookies>>,
}

struct Attempt {
    method: Method,
    final_url: Url,
    finding: Finding,
    arrived: Option<Arrived>,
}

struct Arrived {
    document: Document,
    reading: Reading,
    rendered: Option<String>,
}

impl Visitor {
    pub fn new(
        directory: &Directory,
        caller_paths: CallerPaths,
        http: Http,
        browser: Browser,
        notes: Option<Notes>,
    ) -> Self {
        let (session, directory) = (directory.session, directory.path.clone());
        let (notes, turns_by_host, check_cookies_by_host) = (notes.map(Arc::new), Mutex::default(), Mutex::default());
        let visitor =
            Self { session, directory, caller_paths, http, browser, notes, turns_by_host, check_cookies_by_host };
        visitor.with_notes(|notes| notes.forget(SystemTime::now()));
        visitor
    }

    pub fn files(&self, copy: CopyId) -> Files {
        Files::new(self.directory.clone(), copy, self.caller_paths.clone())
    }

    pub async fn visit(&self, copy: CopyId, url: &Url, until: Instant) -> Result<Arc<Saved>, Reply> {
        let texts = github_texts(url);
        let attempt = match self.first_text(&texts, until).await {
            Some(text) => text,
            None => {
                let page = self.reach(url, until).await?;
                // A link to a file can look like one to a folder until GitHub redirects it.
                let others = github_texts(&page.final_url);
                let text = if others == texts { None } else { self.first_text(&others, until).await };
                text.unwrap_or(page)
            }
        };
        self.save(copy, attempt, until).await
    }

    async fn first_text(&self, texts: &[(Url, String)], until: Instant) -> Option<Attempt> {
        for (address, start) in texts {
            let mut attempt = self.reach(address, until).await.ok()?;
            if matches!(attempt.finding, Finding::Readable { .. })
                && let Some(Arrived { document, reading, .. }) = &mut attempt.arrived
                && document.response.status == 200
                && document.response.body.starts_with(start.as_bytes())
            {
                if address.host_str() == Some("github.com") && address.path().ends_with(".diff") {
                    reading.notes.push(ONLY_THE_DIFF.into());
                }
                return Some(attempt);
            }
        }
        None
    }

    async fn reach(&self, requested: &Url, until: Instant) -> Result<Attempt, Reply> {
        let turns = self.turns(requested);
        let Ok(Ok(_turn)) = tokio::time::timeout_at(until, turns.acquire()).await else {
            let failure = timeout(Stage::Connection, "Other visits to this host took all the time.");
            return Err(explain(&failure, Some(Tier::Http), None, Some(requested)));
        };
        let check_cookies_by_host = lock(&self.check_cookies_by_host).clone();
        let has_check_cookies = |url: &Url| url.host_str().is_some_and(|host| check_cookies_by_host.contains_key(host));
        let mut chrome = Cookies::default();
        check_cookies_by_host.values().for_each(|cookies| chrome.extend(cookies));
        let mut cookies = HashMap::from([(Identity::Chrome, chrome)]);

        let noted = self.notes.as_ref().and_then(|notes| notes.known(requested, SystemTime::now()));
        // The cookies of a passed check belong to Chrome.
        let known = noted.filter(|_| !has_check_cookies(requested)).unwrap_or(USUAL);
        let mut method = Method { browser: false, ..known };
        let mut tried: Vec<Attempt> = Vec::new();
        let reported = loop {
            let cookies = cookies.entry(method.identity).or_default();
            let attempt = self.attempt(method, requested, &tried, cookies, until).await?;
            if method == USUAL && reason(&attempt.finding) == Some(Reason::Check) {
                let mut check_cookies_by_host = lock(&self.check_cookies_by_host);
                for url in [requested, &attempt.final_url] {
                    check_cookies_by_host.remove(url.host_str().unwrap_or_default());
                }
            }
            tried.push(attempt);
            let findings: Vec<_> = tried.iter().map(|attempt| (attempt.method, &attempt.finding)).collect();
            match route::next(known, &findings).filter(|_| Instant::now() < until) {
                Some(next) => method = next,
                None => break route::most_telling(&findings),
            }
        };

        let found = |method| tried.iter().find(|attempt| attempt.method == method).and_then(|a| reason(&a.finding));
        let late_block = |identity| {
            found(Method { identity, browser: false }) == Some(Reason::Empty)
                && found(Method { identity, browser: true }).is_some_and(denies)
        };
        if late_block(Identity::Chrome) || late_block(Identity::Katik) {
            self.keep_for_review(requested, "late block");
        }
        let method = tried[reported].method;
        let checked = found(Method { browser: false, ..method }) == Some(Reason::Check);
        let mut attempt = tried.swap_remove(reported);
        if attempt.arrived.is_none() {
            let is_its_document =
                |other: &&mut Attempt| other.method.identity == method.identity && other.final_url == attempt.final_url;
            attempt.arrived = tried.iter_mut().find(is_its_document).and_then(|fetched| fetched.arrived.take());
        }
        if let Finding::Readable { neighbor: Some(neighbor), .. } = &attempt.finding {
            let until = until.min(Instant::now() + PATIENCE);
            if document::destination(&self.http, method.identity, neighbor, until).await == attempt.final_url {
                attempt.finding = stands_for_all(&attempt.final_url);
                if let Some(Arrived { reading, .. }) = &mut attempt.arrived {
                    (reading.text, reading.notes) = (Err(NOTHING.into()), Vec::new());
                }
            }
        }
        if matches!(attempt.finding, Finding::Readable { .. })
            && attempt.arrived.as_ref().is_some_and(|arrived| arrived.document.response.end == End::Complete)
        {
            let tells_about_the_next_session = !has_check_cookies(&attempt.final_url);
            if (noted.is_some() || method != USUAL) && tells_about_the_next_session {
                let url = requested.clone();
                self.with_notes(move |notes| notes.learn(&url, method, SystemTime::now()));
            }
            if checked && method.identity == Identity::Chrome {
                let host = attempt.final_url.host_str().unwrap_or_default();
                if let Some(cookies) = cookies[&Identity::Chrome].only_for(host) {
                    lock(&self.check_cookies_by_host).insert(host.to_owned(), cookies);
                }
            }
        }
        Ok(attempt)
    }

    async fn attempt(
        &self,
        method: Method,
        requested: &Url,
        tried: &[Attempt],
        cookies: &mut Cookies,
        until: Instant,
    ) -> Result<Attempt, Reply> {
        let fetched = tried.iter().find(|attempt| attempt.method == Method { browser: false, ..method });
        let arrived = match fetched.and_then(|attempt| attempt.arrived.as_ref()) {
            None => document::fetch(&self.http, method.identity, requested, cookies, until).await.map(|document| {
                let (finding, reading) = block_in_place(|| read(requested, &document, None));
                (finding, Arrived { document, reading, rendered: None })
            }),
            Some(Arrived { document, .. }) => {
                let look = |page: &Rendered| block_in_place(|| read(requested, &page.document, Some(page)));
                let enough = |page: &Rendered| !matches!(look(page).0, Finding::Failed(_, hope) if hope.scripts);
                let (who, document) = (method.identity, document.clone());
                self.browser.render(&self.http, who, document, cookies, until, enough).await.map(|page| {
                    // Since the last look, time may have run out, or the site may have refused the page its data.
                    let (finding, reading) = look(&page);
                    (finding, Arrived { document: page.document, reading, rendered: Some(page.html) })
                })
            }
        };
        let (final_url, finding, arrived) = match arrived {
            Ok((finding, arrived)) => (arrived.document.final_url.clone(), finding, Some(arrived)),
            Err(NoDocument { why: NoResponse::Blocked(destination), .. }) => {
                let mut reply = Reply::default();
                reply.say("Blocked: Katik connects only to public addresses.");
                reply.quote(&destination);
                return Err(reply);
            }
            Err(NoDocument { final_url, why: NoResponse::Site(silence) }) => (final_url, judge_silence(&silence), None),
            Err(NoDocument { final_url, why: NoResponse::Unrendered(why) }) => {
                (final_url, Finding::Failed(timeout(Stage::Rendered, why), Hope::default()), None)
            }
            Err(NoDocument { final_url, why: NoResponse::Katik(problem) }) => {
                (final_url, Finding::Failed(Failure::Katik(problem), Hope::default()), None)
            }
        };
        Ok(Attempt { method, final_url, finding, arrived })
    }

    async fn save(&self, copy: CopyId, attempt: Attempt, until: Instant) -> Result<Arc<Saved>, Reply> {
        let Attempt { method, final_url, finding, arrived } = attempt;
        let tier = if method.browser { Tier::Browser } else { Tier::Http };
        let failure = match finding {
            Finding::Readable { .. } => None,
            Finding::Failed(failure, _) => Some(failure),
        };
        let Some(Arrived { document: Document { response, .. }, reading, rendered }) = arrived else {
            let failure = failure.unwrap_or(Failure::Katik("Nothing arrived.".into()));
            return Err(explain(&failure, Some(tier), None, Some(&final_url)));
        };
        let Reading { kind, title, text, notes } = reading;
        let files = self.files(copy);
        // The browser wraps other files in a page of its own.
        let rendered = rendered.filter(|_| kind.kind == Kind::Html);
        let ran_scripts = rendered.is_some();
        let write = || {
            let original = files.write(&kind.extension, &response.body)?;
            let auto_file = match &text {
                Ok(markdown) if kind.kind == Kind::Html => files.write("md", markdown.file().as_bytes())?,
                _ => original.clone(),
            };
            let page = rendered.filter(|_| failure.is_some());
            let page = page.map(|html| files.write("rendered.html", html.as_bytes())).transpose()?;
            Ok::<_, io::Error>((original, auto_file, page))
        };
        let (original, auto_file, page) = block_in_place(write).map_err(|e| {
            let problem = format!("Katik couldn't save the response: {}.", e.kind());
            explain(&Failure::Katik(problem), Some(tier), Some(response.status), Some(&final_url))
        })?;
        let is_pdf = kind.kind == Kind::Pdf && failure.is_none();
        let mut saved = Saved {
            session: self.session,
            copy,
            title,
            original: Some(Original {
                final_url,
                status: response.status,
                file: original,
                bytes: response.body.len() as u64,
                kind,
                content_type: response.headers.get("content-type").map(str::to_owned),
                ended_early: response.end != End::Complete,
                tier,
                ran_scripts,
            }),
            failure,
            rendered: page,
            text,
            notes,
            fetched: Instant::now(),
            auto_file,
            results: Vec::new(),
            files,
        };
        if is_pdf {
            read_pdf(&mut saved, until).await;
        }
        Ok(Arc::new(saved))
    }

    pub fn keep_for_review(&self, url: &Url, why: &'static str) {
        let url = url.clone();
        self.with_notes(move |notes| notes.keep_for_review(&url, why, SystemTime::now()));
    }

    fn with_notes(&self, write: impl FnOnce(&Notes) + Send + 'static) {
        if let Some(notes) = self.notes.clone() {
            tokio::task::spawn_blocking(move || write(&notes));
        }
    }

    fn turns(&self, url: &Url) -> Arc<Semaphore> {
        let host = url.host_str().unwrap_or_default().to_owned();
        lock(&self.turns_by_host).entry(host).or_insert_with(|| Arc::new(Semaphore::new(VISITS_PER_HOST))).clone()
    }
}

async fn read_pdf(saved: &mut Saved, until: Instant) {
    let pdf = tokio::time::timeout_at(until, pdf::text(&saved.auto_file)).await.unwrap_or_else(|_| {
        Err("Time ran out while Katik was reading this PDF. Open it with refresh to try again.".into())
    });
    saved.text = pdf.map(|pdf| {
        let sparse = pdf.sparse_pages();
        if let Some(first) = sparse.first().and_then(|page| NonZeroUsize::new(*page)) {
            let runs: Vec<_> = sparse.chunk_by(|a, b| a + 1 == *b).map(|run| run[0]..=run[run.len() - 1]).collect();
            let (verb, which) = if sparse.len() == 1 { ("has", "it") } else { ("have", "one") };
            saved.notes.push(format!(
                "{} {verb} little text. Open {} with format image to see {which}.",
                name_ranges("Page", &runs),
                saved.at(Place::PdfPage(first))
            ));
        }
        let listing = reading::pages(&pdf);
        saved.title = pdf.title;
        listing
    });
}

fn reason(finding: &Finding) -> Option<Reason> {
    match finding {
        Finding::Failed(Failure::Site { reason, .. }, _) => Some(*reason),
        _ => None,
    }
}

pub fn denies(reason: Reason) -> bool {
    use Reason::{Check, Country, Login, Payment, RateLimit, Refused};
    matches!(reason, Check | Refused | RateLimit | Login | Payment | Country)
}

pub fn timeout(stage: Stage, finding: &str) -> Failure {
    Failure::Site {
        reason: Reason::Timeout,
        cause: Cause::Unclear,
        evidence: Evidence { stage, finding: finding.into(), quote: None },
        by: None,
        retry_after: None,
        open_from: None,
    }
}

const ONLY_THE_DIFF: &str = "This is only the diff. The commit messages are at api.github.com/repos/OWNER/REPO, under \
    commits/SHA, pulls/NUMBER/commits or compare/BASE...HEAD.";

/// Where GitHub has a file, a commit or a comparison as plain text, the best first, and how each has to start. Its pages
/// show only part of a large diff.
fn github_texts(url: &Url) -> Vec<(Url, String)> {
    if url.host_str() != Some("github.com") {
        return Vec::new();
    }
    let parts: Vec<&str> = url.path().trim_end_matches('/').split('/').skip(1).collect();
    let [owner, repository, kind, name @ ..] = &parts[..] else { return Vec::new() };
    let page = format!("https://github.com/{owner}/{repository}");
    let any = |address: String| (address, String::new());
    let texts = match (*kind, name) {
        ("blob", [_, _, ..]) => vec![any(format!("https://{GITHUB_FILES}/{owner}/{repository}/{}", name.join("/")))],
        ("commit" | "compare", [.., last]) if last.ends_with(".diff") || last.ends_with(".patch") => vec![],
        // The patch has the message too, but for a merge GitHub sends the patches of other commits.
        ("commit", [commit]) | ("pull", [_, "commits", commit]) => vec![
            (format!("{page}/commit/{commit}.patch"), format!("From {commit}")),
            any(format!("{page}/commit/{commit}.diff")),
        ],
        ("pull", [number, "files" | "changes"]) => vec![any(format!("{page}/pull/{number}.diff"))],
        ("compare", [_, ..]) => vec![any(format!("{page}/compare/{}.diff", name.join("/")))],
        _ => vec![],
    };
    texts.into_iter().filter_map(|(address, start)| Some((Url::parse(&address).ok()?, start))).collect()
}

pub fn github_line(url: &Url, saved: &Saved) -> Option<NonZeroUsize> {
    let final_url = &saved.original.as_ref()?.final_url;
    let digits = url.fragment()?.strip_prefix('L')?.split(|c: char| !c.is_ascii_digit()).next()?;
    (final_url.host_str() == Some(GITHUB_FILES)).then(|| digits.parse().ok())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_links_name_plain_texts() {
        let texts = |url: &str| {
            let texts = github_texts(&Url::parse(url).expect("a URL")).into_iter();
            texts.map(|(address, _)| address.into()).collect::<Vec<String>>().join(" ")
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
            assert_eq!(texts(&format!("{github}{page}")), expected, "{page}");
        }
        assert_eq!(texts("https://example.org/rust-lang/rust/blob/master/x.rs"), "");
    }
}
