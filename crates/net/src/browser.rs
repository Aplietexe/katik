//! Tier 2. Lightpanda runs a page's scripts without any network access of its own. Katik's HTTP client answers every
//! request the page makes.

mod channel;
mod page;
mod patience;
mod process;

use crate::{
    cookies::Cookies,
    document::{Document, NoDocument},
    http::{Http, NoResponse, chrome, katik},
};
use channel::Commands;
use futures_util::{SinkExt, StreamExt};
use katik_core::{
    judge::{Rest, Scripts},
    route::Identity,
};
use page::Visit;
use serde_json::{Value, json};
use std::{
    convert::Infallible,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
use tokio::{
    sync::{Semaphore, mpsc},
    time::{Instant, timeout_at},
};

const PAGES_AT_ONCE: usize = 4;
const NOT_READY: &str = "Time ran out before the browser could run the page's scripts.";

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
    /// Time ran out while scripts could still bring the content.
    pub is_late: bool,
}

impl Browser {
    /// `directory` belongs to the session and holds the sockets. Its path is short and has no colon.
    pub fn new(program: PathBuf, directory: PathBuf) -> Self {
        Self { program, directory, turns: Semaphore::new(PAGES_AT_ONCE), started: AtomicU64::new(0) }
    }

    /// Runs the scripts of a document that `who` fetched. Ends once they can bring nothing more, as `rest` says of what
    /// the page holds so far, they have nothing left to do or time runs out. If the page still lacks its content and has a
    /// button that accepts cookies or terms, it's pressed once. The cookies end up as the browser left them.
    pub async fn render(
        &self,
        http: &Http,
        who: Identity,
        document: Document,
        cookies: &mut Cookies,
        until: Instant,
        rest: impl FnMut(&Rendered) -> Rest + Send,
    ) -> Result<Rendered, NoDocument> {
        let final_url = document.final_url.clone();
        let failed = |why| Err(NoDocument { final_url, why });
        let Ok(_turn) = timeout_at(until, self.turns.acquire()).await else {
            return failed(NoResponse::Unrendered("Other pages kept the browser busy until time ran out."));
        };
        let socket = self.directory.join(format!("b{}.sock", self.started.fetch_add(1, Ordering::Relaxed)));
        let (_keeper, stream) = match timeout_at(until, process::start(&self.program, &socket)).await {
            Ok(Ok(started)) => started,
            Ok(Err(_)) => return failed(NoResponse::Katik("The browser didn't start. Run `katik doctor`.".into())),
            Err(_) => return failed(NoResponse::Unrendered(NOT_READY)),
        };
        let (mut sink, said) = stream.split();
        let (queue, mut commands) = mpsc::unbounded_channel();
        let send = async {
            while let Some(command) = commands.recv().await {
                if sink.send(command).await.is_err() {
                    break;
                }
            }
            None::<Infallible>
        };
        let visit = Visit { http, who, cookies, until, rest };
        tokio::select! {
            rendered = page::run(Commands::new(queue), said, document, visit) => rendered,
            Some(never) = send => match never {},
        }
    }
}

fn navigator_properties(who: Identity) -> Value {
    if who == Identity::Katik {
        let version = katik::USER_AGENT.trim_start_matches("Katik/");
        return json!({ "userAgent": katik::USER_AGENT, "appVersion": version });
    }
    let list = |full: fn(&str) -> String| -> Vec<Value> {
        let brands = chrome::BRANDS.split(", ").filter_map(|brand| brand.split_once(";v="));
        brands
            .map(|(brand, version)| (brand.trim_matches('"'), version.trim_matches('"')))
            .map(|(brand, version)| json!({ "brand": brand, "version": full(version) }))
            .collect()
    };
    let full = |version: &str| match chrome::FULL_VERSION.starts_with(version) {
        true => chrome::FULL_VERSION.to_owned(),
        false => format!("{version}.0.0.0"),
    };
    json!({
        "userAgent": chrome::USER_AGENT,
        "appVersion": chrome::USER_AGENT.trim_start_matches("Mozilla/"),
        "platform": if cfg!(target_os = "macos") { "MacIntel" } else { "Linux x86_64" },
        "vendor": "Google Inc.",
        "brands": list(str::to_owned),
        "versions": list(full),
    })
}
