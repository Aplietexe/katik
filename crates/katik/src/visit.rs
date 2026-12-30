//! One visit, from the request to a saved copy.

use crate::{
    directory::Directory,
    lock,
    notes::Notes,
    paths::Shown,
    reading::{self, Reading, Request, read},
    saved::{Files, Original, Saved, explain, name},
};
use katik_core::{
    judge::{End, Finding, Hope, judge_silence},
    reference::{CopyId, Place, Session},
    reply::Reply,
    route::{self, Identity, Method, USUAL},
    verdict::{Cause, Evidence, Failure, Reason, Stage},
};
use katik_net::{
    browser::{Browser, Rendered},
    cookies::{Cookie, Cookies},
    document::{self, Document},
    http::{Http, NoResponse},
};
use katik_read::{kind::Kind, pdf};
use std::{
    collections::HashMap,
    io,
    num::NonZeroUsize,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::SystemTime,
};
use tokio::{sync::Semaphore, task::block_in_place, time::Instant};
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
    passes: Mutex<HashMap<String, Vec<Cookie>>>,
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
    document: Document,
    reading: Reading,
    /// The page after its scripts ran.
    rendered: Option<String>,
}

impl Visitor {
    pub fn new(directory: &Directory, shown: Shown, http: Http, browser: Browser, notes: Option<Notes>) -> Self {
        let (session, directory) = (directory.session, directory.path.clone());
        let (notes, turns, passes) = (notes.map(Arc::new), Mutex::default(), Mutex::default());
        let visitor = Self { session, directory, shown, http, browser, notes, turns, passes };
        visitor.with_notes(|notes| notes.forget(SystemTime::now()));
        visitor
    }

    pub fn files(&self, copy: CopyId) -> Files {
        Files::new(self.directory.clone(), copy, self.shown.clone())
    }

    /// The error is a complete reply about a visit that saved nothing.
    pub async fn visit(&self, copy: CopyId, url: &Url, until: Instant) -> Result<Arc<Saved>, Reply> {
        if let Some(file) = raw_file(url)
            && let Ok(attempt) = self.reach(&Request { url: &file, source_file: true }, until).await
            && matches!(attempt.finding, Finding::Readable { .. })
            && attempt.arrived.as_ref().is_some_and(|arrived| arrived.document.response.status == 200)
        {
            return self.save(copy, attempt, until).await;
        }
        let attempt = self.reach(&Request { url, source_file: false }, until).await?;
        self.save(copy, attempt, until).await
    }

    /// Tries one method after another and returns the attempt to report.
    async fn reach(&self, request: &Request<'_>, until: Instant) -> Result<Attempt, Reply> {
        let turns = self.turns(request.url);
        let Ok(Ok(_turn)) = tokio::time::timeout_at(until, turns.acquire()).await else {
            let failure = timeout(Stage::Connection, "Other visits to this host took all the time.");
            return Err(explain(&failure, Some(1), None, Some(request.url)));
        };
        let passes = lock(&self.passes).clone();
        let passed = |url: &Url| url.host_str().is_some_and(|host| passes.contains_key(host));
        let mut chrome = Cookies::default();
        passes.values().flatten().for_each(|cookie| chrome.put(cookie.clone()));
        let mut cookies = HashMap::from([(Identity::Chrome, chrome)]);

        let noted = self.notes.as_ref().and_then(|notes| notes.known(request.url, SystemTime::now()));
        // The cookies of a passed check belong to Chrome.
        let known = noted.filter(|_| !passed(request.url)).unwrap_or(USUAL);
        let mut method = Method { browser: false, ..known };
        let mut tried: Vec<Attempt> = Vec::new();
        let reported = loop {
            let cookies = cookies.entry(method.identity).or_default();
            let attempt = self.attempt(method, request, &tried, cookies, until).await?;
            if method == USUAL && reason(&attempt.finding) == Some(Reason::Check) {
                // They no longer help, wherever the check stands.
                let mut passes = lock(&self.passes);
                for url in [request.url, &attempt.address] {
                    passes.remove(url.host_str().unwrap_or_default());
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
            self.suspect(request.url, "late block");
        }
        let method = tried[reported].method;
        let checked = found(Method { browser: false, ..method }) == Some(Reason::Check);
        let attempt = tried.swap_remove(reported);
        if matches!(attempt.finding, Finding::Readable { .. })
            && attempt.arrived.as_ref().is_some_and(|arrived| arrived.document.response.end == End::Complete)
        {
            // With the cookies of a passed check, a plain visit says nothing about the next session.
            if (noted.is_some() || method != USUAL) && !passed(&attempt.address) {
                let url = request.url.clone();
                self.with_notes(move |notes| notes.learn(&url, method, SystemTime::now()));
            }
            if checked && method.identity == Identity::Chrome {
                let host = attempt.address.host_str().unwrap_or_default();
                lock(&self.passes).insert(host.to_owned(), only_for(host, &cookies[&Identity::Chrome]));
            }
        }
        Ok(attempt)
    }

    /// The browser runs the scripts of the document that the same identity fetched before.
    async fn attempt(
        &self,
        method: Method,
        request: &Request<'_>,
        tried: &[Attempt],
        cookies: &mut Cookies,
        until: Instant,
    ) -> Result<Attempt, Reply> {
        let fetched = tried.iter().find(|attempt| attempt.method == Method { browser: false, ..method });
        let arrived = match fetched.and_then(|attempt| attempt.arrived.as_ref()) {
            None => document::fetch(&self.http, method.identity, request.url, cookies, until).await.map(|document| {
                let (finding, reading) = block_in_place(|| read(request, &document, None));
                (finding, Arrived { document, reading, rendered: None })
            }),
            Some(Arrived { document, .. }) => {
                let mut latest = None;
                let look = |page: &Rendered| block_in_place(|| read(request, &page.document, Some(page)));
                let enough = |page: &Rendered| {
                    let (finding, _) = latest.insert(look(page));
                    matches!(finding, Finding::Readable { .. })
                };
                let (who, document) = (method.identity, document.clone());
                self.browser.render(&self.http, who, document, cookies, until, enough).await.map(|page| {
                    let (finding, reading) = latest.unwrap_or_else(|| look(&page));
                    (finding, Arrived { document: page.document, reading, rendered: Some(page.html) })
                })
            }
        };
        let (address, finding, arrived) = match arrived {
            Ok((finding, arrived)) => (arrived.document.address.clone(), finding, Some(arrived)),
            Err((_, NoResponse::Blocked(destination))) => {
                let mut reply = Reply::default();
                reply.say("Blocked: Katik connects only to public addresses.");
                reply.quote(&destination);
                return Err(reply);
            }
            Err((address, NoResponse::Site(silence))) => (address, judge_silence(&silence), None),
            Err((address, NoResponse::Katik(problem))) => {
                (address, Finding::Failed(Failure::Katik(problem), Hope::default()), None)
            }
        };
        Ok(Attempt { method, address, finding, arrived })
    }

    async fn save(&self, copy: CopyId, attempt: Attempt, until: Instant) -> Result<Arc<Saved>, Reply> {
        let Attempt { method, address, finding, arrived } = attempt;
        let tier = Some(if method.browser { 2 } else { 1 });
        let failure = match finding {
            Finding::Readable { .. } => None,
            Finding::Failed(failure, _) => Some(failure),
        };
        let Some(Arrived { document: Document { response, .. }, reading, rendered }) = arrived else {
            let failure = failure.unwrap_or(Failure::Katik("Nothing arrived.".into()));
            return Err(explain(&failure, tier, None, Some(&address)));
        };
        let Reading { kind, title, text, notes } = reading;
        let files = self.files(copy);
        let scripts = rendered.is_some();
        let write = || {
            let original = files.write(&kind.extension, &response.body)?;
            let file = match &text {
                Ok(markdown) if kind.kind == Kind::Html => files.write("md", markdown.file().as_bytes())?,
                _ => original.clone(),
            };
            let page = rendered.filter(|_| failure.is_some());
            let page = page.map(|html| files.write("rendered.html", html.as_bytes())).transpose()?;
            Ok::<_, io::Error>((original, file, page))
        };
        let (original, file, page) = block_in_place(write).map_err(|e| {
            let problem = format!("Katik couldn't save the response: {}.", e.kind());
            explain(&Failure::Katik(problem), tier, Some(response.status), Some(&address))
        })?;
        let is_pdf = kind.kind == Kind::Pdf && failure.is_none();
        let mut saved = Saved {
            session: self.session,
            copy,
            title,
            original: Some(Original {
                address,
                status: response.status,
                file: original,
                bytes: response.body.len() as u64,
                kind,
                content_type: response.headers.get("content-type").map(str::to_owned),
                cut: response.end != End::Complete,
                scripts,
            }),
            failure,
            rendered: page,
            text,
            notes,
            fetched: Instant::now(),
            file,
            results: Vec::new(),
            files,
        };
        if is_pdf {
            read_pdf(&mut saved, until).await;
        }
        Ok(Arc::new(saved))
    }

    /// Keeps a URL to look into a possible mistake.
    pub fn suspect(&self, url: &Url, why: &'static str) {
        let url = url.clone();
        self.with_notes(move |notes| notes.suspect(&url, why, SystemTime::now()));
    }

    /// Writing can wait for the disk, so nothing waits for it.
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

/// The cookies that a host gets, changed so that no other host gets them.
fn only_for(host: &str, cookies: &Cookies) -> Vec<Cookie> {
    let gets = |cookie: &&Cookie| {
        let is_above = || host.strip_suffix(&cookie.domain).is_some_and(|rest| rest.ends_with('.'));
        cookie.domain == host || cookie.subdomains && is_above()
    };
    let own = |cookie: &Cookie| Cookie { domain: host.to_owned(), subdomains: false, ..cookie.clone() };
    cookies.all().iter().filter(gets).map(own).collect()
}

async fn read_pdf(saved: &mut Saved, until: Instant) {
    let pdf = tokio::time::timeout_at(until, pdf::text(&saved.file))
        .await
        .unwrap_or_else(|_| Err("Time ran out while Katik was reading this PDF. Set refresh to try again.".into()));
    saved.text = pdf.map(|pdf| {
        let sparse = pdf.sparse_pages();
        if let Some(first) = sparse.first().and_then(|page| NonZeroUsize::new(*page)) {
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
        listing
    });
}

fn reason(finding: &Finding) -> Option<Reason> {
    match finding {
        Finding::Failed(Failure::Site { reason, .. }, _) => Some(*reason),
        _ => None,
    }
}

/// Whether a site kept the page from this caller, rather than failing to deliver it.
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
        let copy = &saved.original.as_ref()?.address;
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
