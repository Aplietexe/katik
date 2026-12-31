use crate::{
    github, lock,
    mcp::{DELIVERY_TIME, OPEN_TIME},
    saved::{Original, Saved},
    visit::Visitor,
};
use futures_util::{
    FutureExt,
    future::{BoxFuture, Shared, WeakShared, ready},
};
use katik_core::{
    args::{Address, Source},
    library::{Answer, Ending, Library},
    listing::Listing,
    reference::{CopyId, Kind, Place},
    reply::Reply,
};
use std::{
    collections::HashMap,
    num::NonZeroUsize,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::Instant;
use tokio_util::task::AbortOnDropHandle;
use url::Url;

const READING_TIME: Duration = Duration::from_secs(1);
const DOWNLOAD_TIME: Duration = OPEN_TIME.saturating_sub(DELIVERY_TIME).saturating_sub(READING_TIME);

const MAX_SAVED_BYTES: u64 = 256 << 20;

#[derive(Debug)]
pub struct Session {
    pub visitor: Arc<Visitor>,
    shelf: Arc<Mutex<Shelf>>,
    started: Instant,
}

#[derive(Debug)]
pub struct Opened {
    pub saved: Arc<Saved>,
    pub place: Place,
    /// The line of the file that the address names. Counts the lines as sent, whatever Katik makes of them.
    pub file_line: Option<NonZeroUsize>,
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

pub fn mistake(words: impl std::fmt::Display) -> Reply {
    let mut reply = Reply::default();
    reply.say(format_args!("Error: {words}"));
    reply
}

impl Session {
    pub fn new(visitor: Visitor) -> Self {
        let is_in_use = |saved: &Arc<Saved>| Arc::strong_count(saved) > 1;
        let library = Library::new(MAX_SAVED_BYTES, |saved: &Arc<Saved>| saved.files.bytes(), is_in_use);
        let shelf = Arc::new(Mutex::new(Shelf { library, downloads: HashMap::new() }));
        Self { visitor: Arc::new(visitor), shelf, started: Instant::now() }
    }

    /// Opens a URL or reference. Shares a download that another caller already started. The error is a complete reply
    /// for this source: a visit that brought nothing, a private destination or a mistake in the reference.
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
            place => Ok(Opened { saved, place, file_line: None, reused: false }),
        }
    }

    async fn open_address(&self, address: &Address, refresh: bool, until: Instant) -> Result<Opened, Reply> {
        let (file, line) = github::line(address.url()).unzip();
        let (download, reused) = self.download(file.as_ref().unwrap_or(address.url()), refresh);
        let saved = match tokio::time::timeout_at(until, download).await {
            Ok(Some(visited)) => visited?,
            Ok(None) => return Err(mistake("An unexpected error stopped this visit.")),
            Err(_) => return Err(mistake("Time ran out while Katik was reading the response.")),
        };
        let is_file = |original: &Original| original.final_url.host_str() == Some(github::FILES);
        let file_line = line.filter(|_| saved.original.as_ref().is_some_and(is_file));
        Ok(Opened { saved, place: Place::Start, file_line, reused })
    }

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
            let visited = visitor.visit(copy, &url, Instant::now() + DOWNLOAD_TIME).await;
            let mut shelf = lock(&shelf);
            shelf.downloads.remove(&copy);
            match &visited {
                Ok(saved) => {
                    let ending = match (saved.is_incomplete, saved.is_block) {
                        (true, _) => Ending::Incomplete,
                        (false, true) => Ending::Blocked,
                        (false, false) => Ending::Complete,
                    };
                    shelf.library.finish(copy, ending, saved.clone(), started.elapsed());
                }
                Err(_) => shelf.library.abandon(copy),
            }
            visited
        });
        AbortOnDropHandle::new(task).map(Result::ok).boxed().shared()
    }

    pub fn save_search(&self, listing: Listing, results: Vec<Address>) -> Result<Arc<Saved>, String> {
        let copy = lock(&self.shelf).library.next_id(Kind::Search);
        let files = self.visitor.files(copy);
        let file = files.write("txt", listing.file().as_bytes());
        let saved = Arc::new(Saved {
            session: self.visitor.session,
            copy,
            title: None,
            original: None,
            is_block: false,
            is_incomplete: false,
            text: Ok(listing),
            notes: Vec::new(),
            fetched: Instant::now(),
            auto_file: file.map_err(|e| format!("Katik couldn't save the search: {e}."))?,
            results,
            files,
        });
        lock(&self.shelf).library.add(copy, saved.clone());
        Ok(saved)
    }
}
