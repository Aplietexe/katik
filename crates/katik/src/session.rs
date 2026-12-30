//! One MCP session: its saved copies and its downloads in progress.

use crate::{
    saved::{Failed, Outcome, Saved},
    visit::{self, Visited, Visitor},
};
use katik_core::{
    args::{Address, Source},
    library::{Answer, Library, Now},
    listing::{Listing, Remote},
    reference::{CopyId, Place},
    reply::Reply,
    verdict::{Failure, Stage},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
    time::Duration,
};
use tokio::{sync::watch, task::AbortHandle, time::Instant};
use url::Url;

/// How long a download may use the network. What's left of a call's 25 seconds is for reading the page and answering.
const DOWNLOAD: Duration = Duration::from_millis(23_500);

/// How many bytes of saved files a session keeps.
const SAVED: u64 = 256 << 20;

#[derive(Debug)]
pub struct Session {
    visitor: Arc<Visitor>,
    shelf: Arc<Mutex<Shelf>>,
    started: Instant,
}

/// A source that has a saved copy.
#[derive(Clone, Debug)]
pub struct Opened {
    pub saved: Arc<Saved>,
    /// Where the caller asked to start.
    pub place: Place,
    /// The copy was here before this call, and the caller named it by URL.
    pub reused: bool,
}

/// What a download brought its callers.
#[derive(Clone, Debug)]
enum Brought {
    Copy(Arc<Saved>),
    /// No response that could be saved.
    Nothing(Arc<Failed>),
    Blocked(Remote),
}

#[derive(Debug)]
struct Shelf {
    library: Library<Arc<Saved>>,
    downloads: HashMap<CopyId, Weak<Download>>,
}

/// A download in progress. It stops when the last caller lets go of it.
#[derive(Debug)]
struct Download {
    copy: CopyId,
    task: AbortHandle,
    brought: watch::Receiver<Option<Brought>>,
    shelf: Arc<Mutex<Shelf>>,
}

impl Drop for Download {
    fn drop(&mut self) {
        self.task.abort();
        lock(&self.shelf).forget(self.copy);
    }
}

enum Found {
    Copy(Arc<Saved>),
    Download(Arc<Download>),
}

impl Shelf {
    fn new(limit: u64) -> Self {
        Self { library: Library::new(limit), downloads: HashMap::new() }
    }

    fn find(&mut self, url: &str, refresh: bool, now: Now, start: impl FnOnce(CopyId) -> Arc<Download>) -> Found {
        loop {
            match self.library.open(url, refresh, now) {
                Answer::Reuse(copy) => {
                    if let Some(saved) = self.library.get(copy) {
                        return Found::Copy(saved.clone());
                    }
                }
                Answer::Join(copy) => match self.downloads.get(&copy).and_then(Weak::upgrade) {
                    Some(download) => return Found::Download(download),
                    // Its last caller is leaving, so it will never finish.
                    None => self.forget(copy),
                },
                Answer::Start(copy) => {
                    let download = start(copy);
                    self.downloads.insert(copy, Arc::downgrade(&download));
                    return Found::Download(download);
                }
            }
        }
    }

    fn forget(&mut self, copy: CopyId) {
        self.library.abandon(copy);
        self.downloads.remove(&copy);
    }
}

/// A complete reply about a source that can't be opened as asked.
pub fn mistake(words: impl std::fmt::Display) -> Reply {
    let mut reply = Reply::default();
    reply.say(format_args!("Error: {words}"));
    reply
}

fn explain(failed: &Failed) -> Reply {
    let mut reply = Reply::default();
    failed.explain(&mut reply);
    reply
}

fn without_response(failure: Failure) -> Failed {
    Failed { failure, tier: None, status: None, address: None, rendered: None }
}

/// Servers never see a fragment, and most pages open the same without it. Some sites name their pages in it.
fn without_fragment(url: &Url) -> Url {
    let mut url = url.clone();
    if url.fragment().is_some_and(|fragment| !fragment.starts_with(['/', '!'])) {
        url.set_fragment(None);
    }
    url
}

/// A panic while the lock was held can't leave the shelf half changed in a way that matters to later calls.
fn lock(shelf: &Mutex<Shelf>) -> MutexGuard<'_, Shelf> {
    shelf.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Session {
    pub fn new(visitor: Visitor) -> Self {
        Self { visitor: Arc::new(visitor), shelf: Arc::new(Mutex::new(Shelf::new(SAVED))), started: Instant::now() }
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
                    0 => mistake("This search found nothing."),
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
        let url = without_fragment(address.url());
        let now = self.started.elapsed();
        let found = lock(&self.shelf).find(url.as_str(), refresh, now, |copy| self.start(copy, url.clone()));
        let opened = |saved: Arc<Saved>, reused| Opened { place: visit::line(address.url(), &saved), saved, reused };
        let download = match found {
            Found::Copy(saved) => return Ok(opened(saved, true)),
            Found::Download(download) => download,
        };
        let mut brought = download.brought.clone();
        let brought = match tokio::time::timeout_at(until, brought.wait_for(Option::is_some)).await {
            Ok(Ok(brought)) => brought.clone(),
            // The task ended without an answer, which only a panic can do.
            Ok(Err(_)) => None,
            // A download stops using the network before any of its callers runs out of time.
            Err(_) => {
                let failure = visit::timeout(Stage::Document, "Time ran out while Katik was reading the response.");
                return Err(explain(&without_response(failure)));
            }
        };
        match brought {
            Some(Brought::Copy(saved)) => Ok(opened(saved, false)),
            Some(Brought::Nothing(failed)) => Err(explain(&failed)),
            Some(Brought::Blocked(destination)) => {
                let mut reply = Reply::default();
                reply.say("Blocked: Katik connects only to public addresses.");
                reply.quote(&destination);
                Err(reply)
            }
            None => {
                let failure = Failure::Katik("An unexpected error stopped this visit.".into());
                Err(explain(&without_response(failure)))
            }
        }
    }

    fn start(&self, copy: CopyId, url: Url) -> Arc<Download> {
        let (tell, brought) = watch::channel(None);
        let (visitor, shelf, started) = (self.visitor.clone(), self.shelf.clone(), self.started);
        let task = tokio::spawn(async move {
            let (visited, lesson) = visitor.visit(copy, &url, Instant::now() + DOWNLOAD).await;
            let brought = match visited {
                Visited::Saved { saved, ending, bytes } => {
                    lock(&shelf).library.finish(copy, ending, saved.clone(), bytes, started.elapsed());
                    Brought::Copy(saved)
                }
                Visited::Failed(failed) => Brought::Nothing(failed),
                Visited::Blocked(destination) => Brought::Blocked(destination),
            };
            tell.send_replace(Some(brought));
            visitor.teach(lesson);
        });
        Arc::new(Download { copy, task: task.abort_handle(), brought, shelf: self.shelf.clone() })
    }

    /// `results` holds the URL of each result in the listing.
    pub fn save_search(&self, listing: Listing, results: Vec<Address>) -> Result<Arc<Saved>, String> {
        let copy = lock(&self.shelf).library.number_search();
        let files = self.visitor.files(copy);
        let content = listing.file();
        let file = files.write("txt", content.as_bytes());
        let saved = Arc::new(Saved {
            session: self.visitor.session,
            copy,
            title: None,
            address: None,
            status: None,
            outcome: Outcome::Complete,
            text: Ok(listing),
            notes: Vec::new(),
            fetched: Instant::now(),
            file: file.map_err(|e| format!("Katik couldn't save the search: {e}."))?,
            original: None,
            results,
            files,
        });
        lock(&self.shelf).library.save_search(copy, saved.clone(), content.len() as u64);
        Ok(saved)
    }

    /// Counts a file that was added to a copy.
    pub fn grow(&self, copy: CopyId, bytes: u64) {
        lock(&self.shelf).library.grow(copy, bytes);
    }

    /// Notes that a caller looked behind a block that Katik reported.
    pub fn suspect(&self, url: &Url) {
        self.visitor.suspect(url.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saved;
    use katik_core::library::Ending;

    const URL: &str = "https://example.org/";

    /// A download that never ends by itself.
    fn endless(shelf: &Arc<Mutex<Shelf>>, copy: CopyId) -> Arc<Download> {
        let task = tokio::spawn(std::future::pending::<()>()).abort_handle();
        Arc::new(Download { copy, task, brought: watch::channel(None).1, shelf: shelf.clone() })
    }

    fn join(shelf: &Arc<Mutex<Shelf>>, guard: &mut Shelf) -> Arc<Download> {
        match guard.find(URL, false, Now::ZERO, |copy| endless(shelf, copy)) {
            Found::Download(download) => download,
            Found::Copy(saved) => panic!("nothing was saved, but {} answered", saved.copy),
        }
    }

    /// The last caller has let go but hasn't stopped the download yet when another one asks for the same URL.
    #[tokio::test]
    async fn a_caller_that_meets_a_leaving_download_starts_over() {
        let shelf = Arc::new(Mutex::new(Shelf::new(100)));
        let first = join(&shelf, &mut lock(&shelf));
        let second = join(&shelf, &mut lock(&shelf));
        assert_eq!(first.copy, second.copy);
        drop(second);
        let (leaving, watched) = (first.copy, Arc::downgrade(&first));

        let mut held = lock(&shelf);
        let last = std::thread::spawn(move || drop(first));
        // The count reaches zero before the drop waits for the lock that this test holds.
        while watched.strong_count() > 0 {
            std::thread::yield_now();
        }
        let next = join(&shelf, &mut held);
        drop(held);
        last.join().expect("the last caller leaves");

        assert_ne!(next.copy, leaving);
        assert!(!next.task.is_finished());
        assert_eq!(join(&shelf, &mut lock(&shelf)).copy, next.copy, "the leaving download took the new one with it");
        drop(next);
        assert!(lock(&shelf).downloads.is_empty());
    }

    #[tokio::test]
    async fn a_copy_leaves_with_its_files() {
        let directory = tempfile::tempdir().expect("a directory");
        let shelf = Arc::new(Mutex::new(Shelf::new(20)));
        let mut files = Vec::new();
        for number in 1..=3 {
            let url = format!("{URL}{number}");
            let mut shelf_now = lock(&shelf);
            let Found::Download(download) = shelf_now.find(&url, false, Now::ZERO, |copy| endless(&shelf, copy)) else {
                panic!("nothing was saved yet");
            };
            let saved = saved::tests::page(directory.path(), number);
            assert_eq!(saved.copy, download.copy);
            files.push(saved.file.clone());
            shelf_now.library.finish(download.copy, Ending::Readable, Arc::new(saved), 8, Now::ZERO);
            drop(shelf_now);
        }
        assert_eq!(files.iter().map(|file| file.exists()).collect::<Vec<_>>(), [false, true, true]);
        assert_eq!(std::fs::read_dir(directory.path()).expect("a directory").count(), 2);
    }
}
