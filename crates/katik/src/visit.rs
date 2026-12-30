//! One visit, from the request to a saved copy.

use crate::{
    notes::Notes,
    paths::Shown,
    reading::{self, Reading, Request, read},
    saved::{Failed, Files, Original, Outcome, Saved, name},
};
use katik_core::{
    judge::{End, Finding, Hope, judge_silence},
    library::Ending,
    listing::Remote,
    reference::{CopyId, Place, Session},
    route::{self, Identity, Method, USUAL},
    verdict::{Cause, Evidence, Failure, Reason, Stage},
};
use katik_net::{
    browser::Browser,
    cookies::{Cookie, Cookies},
    document::{self, Document},
    http::{Http, NoResponse},
};
use katik_read::{kind::Kind, pdf};
use std::{
    collections::HashMap,
    io,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::SystemTime,
};
use tokio::{sync::Semaphore, time::Instant};
use url::Url;

/// How many visits one host gets at the same time.
const TURNS: usize = 2;

/// Opens pages for one session.
#[derive(Debug)]
pub struct Visitor {
    pub session: Session,
    directory: PathBuf,
    shown: Shown,
    http: Http,
    browser: Browser,
    /// None if they can't be opened, which costs only speed.
    notes: Option<Arc<Notes>>,
    /// By host.
    turns: Mutex<HashMap<String, Arc<Semaphore>>>,
    /// By host, the cookies of a check that the browser passed as Chrome.
    passes: Mutex<HashMap<String, Cookies>>,
}

pub enum Visited {
    Saved {
        saved: Arc<Saved>,
        ending: Ending,
        bytes: u64,
    },
    /// There is nothing to save.
    Failed(Arc<Failed>),
    /// The destination isn't public.
    Blocked(Remote),
}

/// What later visits can learn from this one.
#[derive(Debug, Default)]
pub struct Lesson {
    worked: Option<(Url, Method)>,
    late_block: Option<Url>,
}

/// One way of opening the page, and what came of it.
struct Attempt {
    method: Method,
    /// Where it ended, even if nothing arrived from there.
    address: Url,
    finding: Finding,
    arrived: Option<Arrived>,
}

struct Arrived {
    document: Arc<Document>,
    reading: Reading,
    /// The page after its scripts ran.
    rendered: Option<String>,
}

/// What one identity holds during a visit.
#[derive(Default)]
struct Guest {
    cookies: Cookies,
    fetched: Option<Arc<Document>>,
}

impl Visitor {
    pub fn new(
        session: Session,
        directory: PathBuf,
        shown: Shown,
        http: Http,
        browser: Browser,
        notes: Option<Notes>,
    ) -> Self {
        let (notes, turns, passes) = (notes.map(Arc::new), Mutex::default(), Mutex::default());
        let visitor = Self { session, directory, shown, http, browser, notes, turns, passes };
        visitor.with_notes(|notes| notes.forget(SystemTime::now()));
        visitor
    }

    pub fn files(&self, copy: CopyId) -> Files {
        Files::new(self.directory.clone(), copy, self.shown.clone())
    }

    pub async fn visit(&self, copy: CopyId, url: &Url, until: Instant) -> (Visited, Lesson) {
        if let Some(file) = raw_file(url) {
            let request = Request { url: &file, source_file: true };
            if let (Ok(attempt), lesson) = self.reach(&request, until).await
                && matches!(attempt.finding, Finding::Readable { .. })
                && attempt.arrived.as_ref().is_some_and(|arrived| arrived.document.response.status == 200)
            {
                return (self.save(copy, attempt, until).await, lesson);
            }
        }
        let (reached, lesson) = self.reach(&Request { url, source_file: false }, until).await;
        let visited = match reached {
            Ok(attempt) => self.save(copy, attempt, until).await,
            Err(destination) => Visited::Blocked(destination),
        };
        (visited, lesson)
    }

    /// Tries one method after another and returns the attempt to report, or the destination that isn't public.
    async fn reach(&self, request: &Request<'_>, until: Instant) -> (Result<Attempt, Remote>, Lesson) {
        let mut lesson = Lesson::default();
        let turns = self.turns(request.url);
        let Ok(Ok(_turn)) = tokio::time::timeout_at(until, turns.acquire()).await else {
            let failure = timeout(Stage::Connection, "Other visits to this host took all the time.");
            let finding = Finding::Failed(failure, Hope::default());
            return (Ok(Attempt { method: USUAL, address: request.url.clone(), finding, arrived: None }), lesson);
        };
        let passes = lock(&self.passes).clone();
        let passed = |url: &Url| url.host_str().is_some_and(|host| passes.contains_key(host));
        let mut cookies = Cookies::default();
        passes.values().flat_map(Cookies::all).for_each(|cookie| cookies.put(cookie.clone()));
        let mut guests = HashMap::from([(Identity::Chrome, Guest { cookies, fetched: None })]);
        let noted = self.notes.as_ref().and_then(|notes| notes.known(request.url, SystemTime::now()));
        // The cookies of a passed check belong to Chrome.
        let known = noted.filter(|_| !passed(request.url)).unwrap_or(USUAL);
        let mut method = Method { browser: false, ..known };
        let mut attempts: Vec<Attempt> = Vec::new();
        let reported = loop {
            let guest = guests.entry(method.identity).or_default();
            let attempt = match self.attempt(method, request, guest, until).await {
                Ok(attempt) => attempt,
                Err(destination) => return (Err(destination), lesson),
            };
            if method == USUAL && reason(&attempt.finding) == Some(Reason::Check) {
                // They no longer help, wherever the check stands.
                let mut passes = lock(&self.passes);
                for url in [request.url, &attempt.address] {
                    passes.remove(url.host_str().unwrap_or_default());
                }
            }
            attempts.push(attempt);
            let findings: Vec<_> = attempts.iter().map(|attempt| (attempt.method, &attempt.finding)).collect();
            match route::next(known, &findings).filter(|_| Instant::now() < until) {
                Some(next) => method = next,
                None => break route::most_telling(&findings),
            }
        };

        let found = |method| attempts.iter().find(|attempt| attempt.method == method).and_then(|a| reason(&a.finding));
        let method = attempts[reported].method;
        let late = |identity| {
            found(Method { identity, browser: false }) == Some(Reason::Empty)
                && found(Method { identity, browser: true }).is_some_and(denies)
        };
        if late(Identity::Chrome) || late(Identity::Katik) {
            lesson.late_block = Some(request.url.clone());
        }
        let checked = found(Method { browser: false, ..method }) == Some(Reason::Check);
        let attempt = attempts.swap_remove(reported);
        if matches!(attempt.finding, Finding::Readable { .. })
            && attempt.arrived.as_ref().is_some_and(|arrived| arrived.document.response.end == End::Complete)
        {
            // With the cookies of a passed check, a plain visit says nothing about the next session.
            if (noted.is_some() || method != USUAL) && !passed(&attempt.address) {
                lesson.worked = Some((request.url.clone(), method));
            }
            if checked && method.identity == Identity::Chrome {
                let host = attempt.address.host_str().unwrap_or_default();
                let cookies = guests.remove(&Identity::Chrome).unwrap_or_default().cookies;
                lock(&self.passes).insert(host.to_owned(), only_for(host, &cookies));
            }
        }
        (Ok(attempt), lesson)
    }

    /// `Err` holds the destination that isn't public.
    async fn attempt(
        &self,
        method: Method,
        request: &Request<'_>,
        guest: &mut Guest,
        until: Instant,
    ) -> Result<Attempt, Remote> {
        let arrived = match (&guest.fetched, method.browser) {
            (Some(document), true) => {
                self.render(method.identity, request, document.clone(), &mut guest.cookies, until).await
            }
            _ => {
                let fetched =
                    document::fetch(&self.http, method.identity, request.url, &mut guest.cookies, until).await;
                fetched.map(|document| {
                    let document = Arc::new(document);
                    guest.fetched = Some(document.clone());
                    let reading = tokio::task::block_in_place(|| read(request, &document, None));
                    Arrived { document, reading, rendered: None }
                })
            }
        };
        let (address, finding, arrived) = match arrived {
            Ok(arrived) => (arrived.document.address.clone(), arrived.reading.finding.clone(), Some(arrived)),
            Err((_, NoResponse::Blocked(destination))) => return Err(destination),
            Err((address, NoResponse::Site(silence))) => (address, judge_silence(&silence), None),
            Err((address, NoResponse::Katik(problem))) => {
                (address, Finding::Failed(Failure::Katik(problem), Hope::default()), None)
            }
        };
        Ok(Attempt { method, address, finding, arrived })
    }

    async fn render(
        &self,
        who: Identity,
        request: &Request<'_>,
        document: Arc<Document>,
        cookies: &mut Cookies,
        until: Instant,
    ) -> Result<Arrived, (Url, NoResponse)> {
        let mut latest = None;
        let rendered = self
            .browser
            .render(&self.http, who, Document::clone(&document), cookies, until, |page| {
                let reading = tokio::task::block_in_place(|| read(request, &page.document, Some(page)));
                let enough = matches!(reading.finding, Finding::Readable { .. });
                latest = Some(reading);
                enough
            })
            .await?;
        let reading = latest
            .unwrap_or_else(|| tokio::task::block_in_place(|| read(request, &rendered.document, Some(&rendered))));
        Ok(Arrived { document: Arc::new(rendered.document), reading, rendered: Some(rendered.html) })
    }

    async fn save(&self, copy: CopyId, attempt: Attempt, until: Instant) -> Visited {
        let Attempt { method, address, finding, arrived } = attempt;
        let failed = |failure, status| Failed {
            failure,
            tier: Some(if method.browser { 2 } else { 1 }),
            status,
            address: Some(address.clone()),
            rendered: None,
        };
        let failure = match finding {
            Finding::Readable { .. } => None,
            Finding::Failed(failure, _) => Some(failure),
        };
        let Some(Arrived { document, mut reading, rendered }) = arrived else {
            let failure = failure.unwrap_or(Failure::Katik("Nothing arrived.".into()));
            return Visited::Failed(Arc::new(failed(failure, None)));
        };
        let status = document.response.status;
        let cut = document.response.end != End::Complete;
        let (outcome, ending) = match failure {
            None if cut => (Outcome::Incomplete, Ending::Partial),
            None => (Outcome::Complete, Ending::Readable),
            Some(failure) => {
                let ending = if cut { Ending::Partial } else { Ending::Failed };
                (Outcome::Failed(Box::new(failed(failure, Some(status)))), ending)
            }
        };
        let mut saved = Saved {
            session: self.session,
            copy,
            title: reading.title.take(),
            address: Some(document.address.clone()),
            status: Some(status),
            outcome,
            text: reading.text,
            notes: reading.notes,
            fetched: Instant::now(),
            file: PathBuf::new(),
            original: None,
            results: Vec::new(),
            files: self.files(copy),
        };
        let content_type = document.response.headers.get("content-type").map(str::to_owned);
        let kind = reading.kind;
        let is_pdf = kind.kind == Kind::Pdf && !matches!(saved.outcome, Outcome::Failed(_));
        let write = move || {
            let mut bytes = 0;
            let mut write = |ending: &str, content: &[u8]| {
                bytes += content.len() as u64;
                saved.files.write(ending, content)
            };
            let file = write(&kind.extension, &document.response.body)?;
            saved.file = match &saved.text {
                Ok(markdown) if kind.kind == Kind::Html => write("md", markdown.file().as_bytes())?,
                _ => file.clone(),
            };
            let scripts = rendered.is_some();
            if let Outcome::Failed(failed) = &mut saved.outcome
                && let Some(html) = rendered
            {
                failed.rendered = Some(write("rendered.html", html.as_bytes())?);
            }
            let size = document.response.body.len() as u64;
            saved.original = Some(Original { file, bytes: size, kind, content_type, cut, scripts });
            Ok((saved, bytes))
        };
        // Once started, writing goes on even if the visit is cancelled. `saved` then deletes its files.
        let written = tokio::task::spawn_blocking(write).await.unwrap_or_else(|e| Err(io::Error::other(e)));
        let (mut saved, bytes) = match written {
            Ok(written) => written,
            Err(e) => {
                let problem = format!("Katik couldn't save the response: {}.", e.kind());
                return Visited::Failed(Arc::new(failed(Failure::Katik(problem), Some(status))));
            }
        };
        if is_pdf {
            read_pdf(&mut saved, until).await;
        }
        Visited::Saved { saved: Arc::new(saved), ending, bytes }
    }

    /// Remembers what worked. Call it once the answer is out, because writing can wait for the disk.
    pub fn teach(&self, lesson: Lesson) {
        if lesson.worked.is_none() && lesson.late_block.is_none() {
            return;
        }
        self.with_notes(move |notes| {
            if let Some((url, method)) = lesson.worked {
                notes.learn(&url, method, SystemTime::now());
            }
            if let Some(url) = lesson.late_block {
                notes.suspect(&url, "late block", SystemTime::now());
            }
        });
    }

    /// The caller looks behind a block that Katik reported.
    pub fn suspect(&self, url: Url) {
        self.with_notes(move |notes| notes.suspect(&url, "caller looked closer", SystemTime::now()));
    }

    fn with_notes(&self, write: impl FnOnce(&Notes) + Send + 'static) {
        if let Some(notes) = self.notes.clone() {
            tokio::task::spawn_blocking(move || write(&notes));
        }
    }

    fn turns(&self, url: &Url) -> Arc<Semaphore> {
        let host = url.host_str().unwrap_or_default().to_owned();
        lock(&self.turns).entry(host).or_insert_with(|| Arc::new(Semaphore::new(TURNS))).clone()
    }
}

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The cookies that a host gets, changed so that no other host gets them.
fn only_for(host: &str, cookies: &Cookies) -> Cookies {
    let mut own = Cookies::default();
    for cookie in cookies.all() {
        let above = || host.strip_suffix(&cookie.domain).is_some_and(|rest| rest.ends_with('.'));
        if cookie.domain == host || cookie.subdomains && above() {
            own.put(Cookie { domain: host.to_owned(), subdomains: false, ..cookie.clone() });
        }
    }
    own
}

async fn read_pdf(saved: &mut Saved, until: Instant) {
    let Some(original) = &saved.original else { return };
    saved.text = match tokio::time::timeout_at(until, pdf::text(&original.file)).await {
        Ok(Ok(pdf)) => {
            let sparse = pdf.sparse_pages();
            if let Some(first) = sparse.first().and_then(|page| std::num::NonZeroUsize::new(*page)) {
                let runs: Vec<_> = sparse.chunk_by(|a, b| a + 1 == *b).map(|run| run[0]..=run[run.len() - 1]).collect();
                let (verb, which) = if sparse.len() == 1 { ("has", "it") } else { ("have", "one") };
                saved.notes.push(format!(
                    "{} {verb} little text. Open {} with format image to see {which}.",
                    name("Page", &runs),
                    saved.at(Place::PdfPage(first))
                ));
            }
            let listing = reading::pages(&pdf);
            saved.title = pdf.title;
            Ok(listing)
        }
        Ok(Err(problem)) => Err(problem),
        Err(_) => Err("Time ran out while Katik was reading this PDF. Set refresh to try again.".into()),
    };
}

fn reason(finding: &Finding) -> Option<Reason> {
    match finding {
        Finding::Failed(Failure::Site { reason, .. }, _) => Some(*reason),
        _ => None,
    }
}

/// Whether a site kept the page from this caller, rather than failing to deliver it.
pub fn denies(reason: Reason) -> bool {
    match reason {
        Reason::Check | Reason::Refused | Reason::RateLimit | Reason::Login | Reason::Payment | Reason::Country => true,
        Reason::Cut | Reason::Timeout | Reason::Empty | Reason::SiteError | Reason::Unreachable => false,
    }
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

/// Where GitHub serves the file that a link shows.
fn raw_file(url: &Url) -> Option<Url> {
    if url.host_str() != Some("github.com") {
        return None;
    }
    let mut parts = url.path().strip_prefix('/')?.splitn(4, '/');
    let (owner, repository, blob, file) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    // The rest is a branch or commit and a path.
    let named = blob == "blob" && file.split_once('/').is_some_and(|(_, path)| !path.is_empty());
    named.then(|| Url::parse(&format!("https://raw.githubusercontent.com/{owner}/{repository}/{file}")).ok())?
}

/// The line that a link to a file on GitHub names, if the copy is that file.
pub fn line(url: &Url, saved: &Saved) -> Place {
    let line = || {
        let file = raw_file(url)?;
        let copy = saved.address.as_ref()?;
        let digits = url.fragment()?.strip_prefix('L')?.split(|c: char| !c.is_ascii_digit()).next()?;
        (copy.host_str() == file.host_str()).then(|| digits.parse().ok())?
    };
    line().map_or(Place::Start, Place::Line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_links_name_a_file() {
        let raw = |url: &str| raw_file(&Url::parse(url).expect("a URL")).map(String::from);
        assert_eq!(
            raw("https://github.com/rust-lang/rust/blob/master/library/std/src/lib.rs?plain=1#L120-L130").as_deref(),
            Some("https://raw.githubusercontent.com/rust-lang/rust/master/library/std/src/lib.rs")
        );
        for other in [
            "https://github.com/rust-lang/rust",
            "https://github.com/rust-lang/rust/blob/master",
            "https://github.com/rust-lang/rust/blob/master/",
            "https://github.com/rust-lang/rust/tree/master/library",
            "https://example.org/rust-lang/rust/blob/master/x.rs",
        ] {
            assert_eq!(raw(other), None, "{other}");
        }
    }
}
