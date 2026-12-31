//! Compares what Katik takes for a block with the labels of saved public pages. `AGENTS.md` describes the collection.

use katik_core::judge::{Arrival, Headers, judge};
use katik_read::{html::Html, kind::Kind, kind::identify};
use serde::Deserialize;
use std::{
    collections::HashMap,
    fs::File,
    io::{self, BufRead, BufReader, Write},
    path::PathBuf,
    process::ExitCode,
    sync::Mutex,
    thread,
};
use url::Url;

/// One line of `pages.jsonl`.
#[derive(Deserialize)]
struct Saved {
    url: Url,
    r#final: Url,
    status: u16,
    headers: HashMap<String, String>,
    source: String,
}

/// One line of `labels.jsonl`.
#[derive(Deserialize)]
struct Label {
    url: Url,
    is_block: bool,
    /// Set if Katik gets this page wrong. Says what happens.
    mistake: Option<String>,
}

fn is_taken_for_a_block(page: &Saved) -> bool {
    let headers = Headers(page.headers.iter().map(|(name, value)| (name.to_lowercase(), value.clone())).collect());
    // The text was decoded when it was saved.
    let kind = identify(&page.r#final, headers.get("content-type"), page.source.as_bytes()).kind;
    let facts = (kind == Kind::Html).then(|| Html::parse(&page.source).facts());
    let arrival = Arrival {
        requested: &page.url,
        address: &page.r#final,
        status: page.status,
        headers: &headers,
        page: facts.as_ref(),
        scripts: None,
        was_blocked: false,
    };
    judge(&arrival).is_block
}

fn lines(file: PathBuf) -> io::Result<impl Iterator<Item = io::Result<String>>> {
    let file = File::open(&file).map_err(|e| io::Error::other(format!("{}: {e}", file.display())))?;
    Ok(BufReader::new(file).lines())
}

fn main() -> io::Result<ExitCode> {
    let folder = std::env::args().nth(1).ok_or_else(|| io::Error::other("Name the folder of the collection."))?;
    let folder = PathBuf::from(folder);
    let mut labels = HashMap::new();
    for line in lines(folder.join("labels.jsonl"))? {
        let label: Label = serde_json::from_str(&line?)?;
        labels.insert(label.url.clone(), label);
    }

    let pages = Mutex::new(lines(folder.join("pages.jsonl"))?);
    let judged = Mutex::new(HashMap::new());
    let work = || -> io::Result<()> {
        loop {
            let line = pages.lock().map_err(|_| io::Error::other("another thread failed"))?.next();
            let Some(line) = line else { return Ok(()) };
            let page: Saved = serde_json::from_str(&line?)?;
            let is_block = is_taken_for_a_block(&page);
            judged.lock().map_err(|_| io::Error::other("another thread failed"))?.insert(page.url, is_block);
        }
    };
    thread::scope(|scope| {
        let threads = thread::available_parallelism().map_or(1, usize::from);
        // Pages nest deeply.
        let start = |_| thread::Builder::new().stack_size(64 << 20).spawn_scoped(scope, work);
        let threads: Vec<_> = (0..threads).map(start).collect::<io::Result<_>>()?;
        threads.into_iter().try_for_each(|thread| thread.join().map_err(|_| io::Error::other("a thread failed"))?)
    })?;
    let judged = judged.into_inner().unwrap_or_default();

    let mut out = io::stdout().lock();
    let (mut known, mut wrong, mut righted, mut missing) = (vec![], vec![], vec![], vec![]);
    for Label { url, is_block, mistake } in labels.values() {
        let truth = if *is_block { "is a block" } else { "isn't a block" };
        match (judged.get(url), mistake) {
            (None, _) => missing.push(format!("{url}")),
            (Some(taken), None) if taken != is_block => wrong.push(format!("{url} {truth}")),
            (Some(taken), Some(why)) if taken != is_block => known.push(format!("{url} {truth}. {why}")),
            (Some(_), Some(_)) => righted.push(format!("{url} {truth}")),
            (Some(_), None) => {}
        }
    }
    let failed = !wrong.is_empty() || !missing.is_empty();
    for (title, pages) in [
        ("Known mistakes", &mut known),
        ("Known mistakes that come out right now. Remove their notes", &mut righted),
        ("Labels without a page", &mut missing),
        ("Working pages that come out wrong", &mut wrong),
    ] {
        pages.sort();
        writeln!(out, "{title}: {}", pages.len())?;
        for page in pages {
            writeln!(out, "  {page}")?;
        }
    }
    writeln!(out, "{} pages in all.", labels.len())?;
    Ok(if failed { ExitCode::FAILURE } else { ExitCode::SUCCESS })
}
