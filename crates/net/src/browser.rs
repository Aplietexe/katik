//! Tier 2. Lightpanda runs a page's scripts without any network access of its own. Katik's HTTP client answers every
//! request the page makes.

mod channel;
mod cookies;
mod page;
mod patience;
mod process;

use crate::{
    cookies::Cookies,
    document::Document,
    http::{Http, NoResponse, chrome, katik},
};
use channel::Commands;
use futures_util::{SinkExt, StreamExt};
use katik_core::{judge::Scripts, route::Identity};
use page::Visit;
use process::Process;
use serde_json::{Value, json};
use std::{
    convert::Infallible,
    future::pending,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
use tokio::{
    sync::{Semaphore, mpsc},
    time::{Instant, timeout_at},
};
use url::Url;

/// How many pages run at once.
const PAGES: usize = 4;
/// Chrome's full version, which it only tells scripts that ask for it.
const BUILD: &str = "159.0.8154.112";

/// Runs each page in a process of its own, which starts in a few milliseconds.
#[derive(Debug)]
pub struct Browser {
    program: PathBuf,
    directory: PathBuf,
    turns: Semaphore,
    started: AtomicU64,
}

#[derive(Clone, Debug)]
pub struct Rendered {
    /// The last document the page loaded, as the site sent it.
    pub document: Document,
    /// The page after its scripts ran, with the text of its shadow trees. Means nothing if `document` isn't HTML.
    pub html: String,
    pub scripts: Scripts,
}

impl Browser {
    /// `directory` belongs to the session and holds the sockets. Its path is short and has no colon.
    pub fn new(program: PathBuf, directory: PathBuf) -> Self {
        Self { program, directory, turns: Semaphore::new(PAGES), started: AtomicU64::new(0) }
    }

    /// Runs the scripts of a document that `who` fetched. Ends once `enough` accepts the page, the page has nothing
    /// left to do or time runs out. The cookies end up as the browser left them.
    pub async fn render(
        &self,
        http: &Http,
        who: Identity,
        document: Document,
        cookies: &mut Cookies,
        until: Instant,
        enough: impl FnMut(&Rendered) -> bool + Send,
    ) -> Result<Rendered, (Url, NoResponse)> {
        let address = document.address.clone();
        let failed = |why: &str| Err((address, NoResponse::Katik(why.into())));
        let Ok(_turn) = timeout_at(until, self.turns.acquire()).await else {
            return failed("Other pages kept the browser busy until time ran out.");
        };
        let socket = self.directory.join(format!("b{}.sock", self.started.fetch_add(1, Ordering::Relaxed)));
        let (_process, stream) = match timeout_at(until, Process::start(&self.program, &socket)).await {
            Ok(Ok(started)) => started,
            Ok(Err(_)) => return failed("The browser didn't start. Run `katik doctor`."),
            Err(_) => return failed("Time ran out before the browser could run the page's scripts."),
        };
        let (mut sink, said) = stream.split();
        let (queue, mut commands) = mpsc::unbounded_channel();
        let send = async {
            while let Some(command) = commands.recv().await {
                if sink.send(command).await.is_err() {
                    break;
                }
            }
            // The page notices that the browser is gone.
            pending::<Infallible>().await
        };
        let visit = Visit { http, who, cookies, until, enough };
        tokio::select! {
            rendered = page::run(Commands::new(queue), said, document, visit) => rendered,
            never = send => match never {},
        }
    }
}

/// What the page's scripts see of the identity that makes the requests.
fn identity(who: Identity) -> Value {
    let agent = match who {
        Identity::Chrome => chrome::USER_AGENT,
        Identity::Katik => {
            let version = katik::USER_AGENT.trim_start_matches("Katik/");
            return json!({ "userAgent": katik::USER_AGENT, "appVersion": version });
        }
    };
    let list = |full: fn(&str) -> String| -> Vec<Value> {
        let brands = chrome::BRANDS.split(", ").filter_map(|brand| brand.split_once(";v="));
        brands
            .map(|(brand, version)| (brand.trim_matches('"'), version.trim_matches('"')))
            .map(|(brand, version)| json!({ "brand": brand, "version": full(version) }))
            .collect()
    };
    json!({
        "userAgent": agent,
        "appVersion": agent.trim_start_matches("Mozilla/"),
        "platform": if cfg!(target_os = "macos") { "MacIntel" } else { "Linux x86_64" },
        "vendor": "Google Inc.",
        "brands": list(str::to_owned),
        "versions": list(|version| if BUILD.starts_with(version) { BUILD.into() } else { format!("{version}.0.0.0") }),
    })
}
