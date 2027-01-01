use crate::{
    directory::Directory,
    github, lock,
    notes::Notes,
    paths::CallerPaths,
    reading::{self, Reading, judge_response, read},
    saved::{Files, Original, Saved, name_ranges},
    session::mistake,
};
use katik_core::{
    judge::Judgment,
    listing::Remote,
    reference::{CopyId, Place, Session},
    reply::Reply,
    route::{self, Identity, Method, Tried, USUAL},
};
use katik_net::{
    browser::{Browser, Rendered},
    cookies::Cookies,
    document::{self, Document, NoDocument},
    http::{Http, NoResponse},
};
use katik_read::{
    kind::{Kind, Type},
    pdf,
};
use std::{
    collections::HashMap,
    io,
    num::NonZeroUsize,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::{sync::Semaphore, task::block_in_place, time::Instant};
use url::Url;

const VISITS_PER_HOST: usize = 2;

#[derive(Debug)]
pub struct Visitor {
    pub session: Session,
    directory: PathBuf,
    caller_paths: CallerPaths,
    http: Http,
    browser: Browser,
    notes: Notes,
    turns_by_host: Mutex<HashMap<String, Arc<Semaphore>>>,
    /// What sites set while Chrome passed their checks.
    check_cookies: Mutex<Cookies>,
}

struct Arrived {
    document: Document,
    kind: Type,
    rendered: Option<Rendered>,
    judged: Judgment,
}

impl Visitor {
    pub fn new(directory: &Directory, caller_paths: CallerPaths, http: Http, browser: Browser, notes: Notes) -> Self {
        let (session, directory) = (directory.session, directory.path.clone());
        let (turns_by_host, check_cookies) = (Mutex::default(), Mutex::default());
        Self { session, directory, caller_paths, http, browser, notes, turns_by_host, check_cookies }
    }

    pub fn files(&self, copy: CopyId) -> Files {
        Files::new(self.directory.clone(), copy, self.caller_paths.clone())
    }

    pub async fn visit(&self, copy: CopyId, url: &Url, until: Instant) -> Result<Arc<Saved>, Reply> {
        if let Some(plain) = github::plain_text(url)
            && let Ok((arrived, is_partial)) = self.reach(&plain, until).await
            && arrived.document.response.status == 200
        {
            return self.save(copy, arrived, is_partial, until).await;
        }
        let (arrived, is_partial) = self.reach(url, until).await?;
        self.save(copy, arrived, is_partial, until).await
    }

    /// Also tells whether scripts that Katik couldn't run to the end may have brought more.
    async fn reach(&self, requested: &Url, until: Instant) -> Result<(Arrived, bool), Reply> {
        let turns = self.turns(requested);
        let Ok(Ok(_turn)) = tokio::time::timeout_at(until, turns.acquire()).await else {
            return Err(mistake("Other visits to this host took all the time."));
        };
        let check_cookies = lock(&self.check_cookies).clone();
        // The cookies of a passed check belong to Chrome.
        let has_passed = check_cookies.header(requested).is_some();
        let known = self.notes.known(requested).filter(|_| !has_passed).unwrap_or(USUAL);
        let mut cookies = HashMap::from([(Identity::Chrome, check_cookies)]);

        let mut method = Method { browser: false, ..known };
        let mut tried: Vec<Tried> = Vec::new();
        let mut attempts: Vec<Result<Arrived, NoDocument>> = Vec::new();
        let is_block = |(_, judged): &Tried| judged.is_some_and(|judged| judged.is_block);
        loop {
            let fetched = tried.iter().position(|(tried, _)| *tried == Method { browser: false, ..method });
            let fetched = fetched.and_then(|at| attempts[at].as_ref().ok()).map(|fetched| &fetched.document);
            let cookies = cookies.entry(method.identity).or_default();
            let attempt = self.attempt(method, requested, fetched, tried.iter().any(is_block), cookies, until).await;
            match &attempt {
                Err(NoDocument { why: NoResponse::Private(_) | NoResponse::TooLong, .. }) => {
                    return attempt.map(|arrived| (arrived, false)).map_err(|missing| explain(&missing));
                }
                _ => tried.push((method, attempt.as_ref().ok().map(|arrived| arrived.judged))),
            }
            attempts.push(attempt);
            match route::next(known, &tried).filter(|_| Instant::now() < until) {
                Some(next) => method = next,
                None => break,
            }
        }

        let best = route::best(&tried);
        let method = tried[best].0;
        let arrived = attempts.swap_remove(best).map_err(|missing| explain(&missing))?;
        let is_partial = route::is_partial(&tried[best]);
        if best > 0 && !arrived.judged.is_block && !is_partial {
            if tried[..best].iter().any(|(_, judged)| judged.is_none_or(|judged| judged.is_block)) {
                self.notes.learn(requested, method);
            }
            let passed_a_check = tried.iter().any(|attempt| attempt.0 == USUAL && is_block(attempt));
            if method == (Method { browser: true, ..USUAL }) && passed_a_check {
                let host = arrived.document.final_url.host_str().unwrap_or_default();
                lock(&self.check_cookies).extend(&cookies[&Identity::Chrome].only_for(host));
            }
        }
        Ok((arrived, is_partial))
    }

    async fn attempt(
        &self,
        method: Method,
        requested: &Url,
        fetched: Option<&Document>,
        was_blocked: bool,
        cookies: &mut Cookies,
        until: Instant,
    ) -> Result<Arrived, NoDocument> {
        let judge = |document: &Document, rendered: Option<&Rendered>| {
            block_in_place(|| {
                let kind = reading::kind(document);
                (judge_response(requested, document, &kind, rendered, was_blocked), kind)
            })
        };
        let (document, rendered) = match fetched.filter(|_| method.browser) {
            None => (document::fetch(&self.http, method.identity, requested, cookies, until).await?, None),
            Some(document) => {
                let has_enough =
                    |document: &Document, rendered: &Rendered| !judge(document, Some(rendered)).0.needs_scripts;
                let (who, document) = (method.identity, document.clone());
                let page = self.browser.render(&self.http, who, document, cookies, until, has_enough).await?;
                (page.0, Some(page.1))
            }
        };
        let (judged, kind) = judge(&document, rendered.as_ref());
        Ok(Arrived { document, kind, rendered, judged })
    }

    async fn save(
        &self,
        copy: CopyId,
        arrived: Arrived,
        is_partial: bool,
        until: Instant,
    ) -> Result<Arc<Saved>, Reply> {
        let Arrived { document, kind, rendered, judged } = arrived;
        let Reading { kind, title, text, notes } = block_in_place(|| read(&document, kind, rendered.as_ref()));
        let Document { final_url, response } = document;
        let files = self.files(copy);
        let write = || {
            let original = files.write(&kind.extension, &response.body)?;
            let auto_file = match &text {
                Ok(markdown) if kind.kind == Kind::Html => files.write("md", markdown.file().as_bytes())?,
                _ => original.clone(),
            };
            Ok::<_, io::Error>((original, auto_file))
        };
        let (original, auto_file) = block_in_place(write)
            .map_err(|e| mistake(format_args!("Katik couldn't save the response: {}.", e.kind())))?;
        let is_pdf = kind.kind == Kind::Pdf;
        let mut saved = Saved {
            session: self.session,
            copy,
            title,
            is_block: judged.is_block,
            is_incomplete: is_partial || !response.is_whole || rendered.as_ref().is_some_and(|page| page.is_late),
            original: Some(Original {
                final_url,
                status: response.status,
                file: original,
                bytes: response.body.len() as u64,
                content_type: response.headers.get("content-type").map(str::to_owned),
                is_whole: response.is_whole,
                // The browser wraps other files in a page of its own.
                ran_scripts: rendered.is_some() && kind.kind == Kind::Html,
                kind,
            }),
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

    fn turns(&self, url: &Url) -> Arc<Semaphore> {
        let host = url.host_str().unwrap_or_default().to_owned();
        lock(&self.turns_by_host).entry(host).or_insert_with(|| Arc::new(Semaphore::new(VISITS_PER_HOST))).clone()
    }
}

fn explain(NoDocument { final_url, why }: &NoDocument) -> Reply {
    let (mut reply, about) = match why {
        NoResponse::Nothing(why) => (mistake(why), &Remote::new(final_url.as_str())),
        NoResponse::Private(destination) => (mistake("Katik connects only to public addresses."), destination),
        NoResponse::TooLong => (
            mistake("The download is larger than 256 MiB, the most that Katik keeps."),
            &Remote::new(final_url.as_str()),
        ),
    };
    reply.quote_flat(about);
    reply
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
