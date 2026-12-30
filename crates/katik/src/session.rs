//! One MCP session: its saved copies and its downloads in progress.

use crate::{
    lock,
    saved::{Saved, explain},
    visit::{self, Visitor},
};
use futures_util::{
    FutureExt,
    future::{BoxFuture, Shared, WeakShared, ready},
};
use katik_core::{
    args::{Address, Source},
    library::{Answer, Library},
    listing::Listing,
    reference::{CopyId, Kind, Place},
    reply::Reply,
    verdict::{Failure, Stage},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::Instant;
use tokio_util::task::AbortOnDropHandle;
use url::Url;

/// How long a download may use the network. What's left of a call's 25 seconds is for reading the page and answering.
const DOWNLOAD: Duration = Duration::from_millis(23_500);

/// How many bytes of saved files a session keeps.
const SAVED: u64 = 256 << 20;

#[derive(Debug)]
pub struct Session {
    pub visitor: Arc<Visitor>,
    shelf: Arc<Mutex<Shelf>>,
    started: Instant,
}

/// A source that has a saved copy.
#[derive(Debug)]
pub struct Opened {
    pub saved: Arc<Saved>,
    /// Where the caller asked to start.
    pub place: Place,
    /// The copy was here before this call, and the caller named it by URL.
    pub reused: bool,
}

/// A visit in progress, for every caller that waits for it. It stops when the last of them lets go. None is a panic.
type Download = Shared<Visit>;
type Visit = BoxFuture<'static, Option<Result<Arc<Saved>, Reply>>>;

#[derive(Debug)]
struct Shelf {
    library: Library<Arc<Saved>>,
    downloads: HashMap<CopyId, WeakShared<Visit>>,
}

/// A complete reply about a source that can't be opened as asked.
pub fn mistake(words: impl std::fmt::Display) -> Reply {
    let mut reply = Reply::default();
    reply.say(format_args!("Error: {words}"));
    reply
}

impl Session {
    pub fn new(visitor: Visitor) -> Self {
        let library = Library::new(SAVED, |saved: &Arc<Saved>| saved.files.bytes());
        let shelf = Arc::new(Mutex::new(Shelf { library, downloads: HashMap::new() }));
        Self { visitor: Arc::new(visitor), shelf, started: Instant::now() }
    }

    /// Opens a URL or reference. Shares a download that another caller already started. The error is a complete reply
    /// for this source: a failed visit that saved nothing, a blocked destination or a mistake in the reference.
    /// Dropping the future stops work that nobody else needs.
    pub async fn open(&self, source: &Source, refresh: bool, until: Instant) -> Result<Opened, Reply> {
        let reference = match source {
            Source::Address(address) => return self.open_address(address, refresh, until).await,
            Source::Reference(reference) => reference,
        };
        if reference.session != self.visitor.session {
            return Err(mistake("This reference belongs to another session. Open the URL instead."));
        }
        let saved = lock(&self.shelf).library.get(reference.copy).cloned();
        let saved = saved.ok_or_else(|| mistake("Katik doesn't have this copy any more. Open the URL again."))?;
        match reference.place {
            Place::Result(number) => {
                let address = saved.results.get(number.get() - 1);
                let address = address.ok_or_else(|| match saved.results.len() {
                    1 => mistake("This search has only one result."),
                    count => mistake(format_args!("This search has only {count} results.")),
                })?;
                self.open_address(address, refresh, until).await
            }
            _ if refresh => {
                Err(mistake("Only a URL or a search result such as s1-k7qm:r3 can be refreshed. Leave out refresh."))
            }
            place => Ok(Opened { saved, place, reused: false }),
        }
    }

    async fn open_address(&self, address: &Address, refresh: bool, until: Instant) -> Result<Opened, Reply> {
        let (download, reused) = self.download(&address.page(), refresh);
        let failed = |failure| Err(explain(&failure, None, None, None));
        let saved = match tokio::time::timeout_at(until, download).await {
            Ok(Some(visited)) => visited?,
            Ok(None) => return failed(Failure::Katik("An unexpected error stopped this visit.".into())),
            // A download stops using the network before any of its callers runs out of time.
            Err(_) => {
                let problem = "Time ran out while Katik was reading the response.";
                return failed(visit::timeout(Stage::Document, problem));
            }
        };
        Ok(Opened { place: visit::line(address.url(), &saved), saved, reused })
    }

    /// Also tells whether the copy was here already.
    fn download(&self, url: &Url, refresh: bool) -> (Download, bool) {
        let mut shelf = lock(&self.shelf);
        loop {
            match shelf.library.open(url.as_str(), refresh, self.started.elapsed()) {
                Answer::Reuse(copy) => {
                    if let Some(saved) = shelf.library.get(copy) {
                        return (ready(Some(Ok(saved.clone()))).boxed().shared(), true);
                    }
                }
                Answer::Join(copy) => match shelf.downloads.get(&copy).and_then(WeakShared::upgrade) {
                    Some(download) => return (download, false),
                    // Its last caller left, so it will never finish.
                    None => shelf.library.abandon(copy),
                },
                Answer::Start(copy) => {
                    let download = self.start(copy, url.clone());
                    if let Some(download) = download.downgrade() {
                        shelf.downloads.insert(copy, download);
                    }
                    return (download, false);
                }
            }
        }
    }

    fn start(&self, copy: CopyId, url: Url) -> Download {
        let (visitor, shelf, started) = (self.visitor.clone(), self.shelf.clone(), self.started);
        let task = tokio::spawn(async move {
            let visited = visitor.visit(copy, &url, Instant::now() + DOWNLOAD).await;
            let mut shelf = lock(&shelf);
            shelf.downloads.remove(&copy);
            match &visited {
                Ok(saved) => shelf.library.finish(copy, saved.ending(), saved.clone(), started.elapsed()),
                Err(_) => shelf.library.abandon(copy),
            }
            visited
        });
        AbortOnDropHandle::new(task).map(Result::ok).boxed().shared()
    }

    /// `results` holds the URL of each result in the listing.
    pub fn save_search(&self, listing: Listing, results: Vec<Address>) -> Result<Arc<Saved>, String> {
        let copy = lock(&self.shelf).library.number(Kind::Search);
        let files = self.visitor.files(copy);
        let file = files.write("txt", listing.file().as_bytes());
        let saved = Arc::new(Saved {
            session: self.visitor.session,
            copy,
            title: None,
            original: None,
            failure: None,
            rendered: None,
            text: Ok(listing),
            notes: Vec::new(),
            fetched: Instant::now(),
            file: file.map_err(|e| format!("Katik couldn't save the search: {e}."))?,
            results,
            files,
        });
        lock(&self.shelf).library.add(copy, saved.clone());
        Ok(saved)
    }

    /// Makes room for a file that was added to a copy.
    pub fn grow(&self, copy: CopyId) {
        lock(&self.shelf).library.grow(copy);
    }
}
