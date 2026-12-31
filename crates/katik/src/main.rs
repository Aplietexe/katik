mod clients;
mod directory;
mod doctor;
mod exports;
mod find;
mod keys;
mod mcp;
mod notes;
mod open;
mod paths;
mod providers;
mod reading;
mod saved;
mod search;
mod session;
mod setup;
mod visit;

use katik_net::{browser::Browser, http::Http};
use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
use std::{
    process::ExitCode,
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

const USAGE: &str = "\
katik                   serve MCP over standard input and output
katik --windows-paths   the same, for a Windows client that starts Katik in WSL
katik setup             install or update Katik and register it with your coding agents
katik doctor            find installation and configuration problems";

fn main() -> ExitCode {
    // The usual message could quote the text of a page.
    std::panic::set_hook(Box::new(|panic| match panic.location() {
        Some(at) => eprintln!("katik: unexpected error at {}:{}", at.file(), at.line()),
        None => eprintln!("katik: unexpected error"),
    }));
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let served = match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        [] => serve(false),
        ["--windows-paths"] => serve(true),
        ["setup"] => return setup::run(),
        ["doctor"] => return doctor::run(),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(problem) => {
            eprintln!("katik: {problem}");
            ExitCode::FAILURE
        }
    }
}

fn serve(windows: bool) -> Result<(), String> {
    allow_more_files();
    let installed = paths::Installed::here()?;
    let caller_paths = if windows { paths::CallerPaths::windows()? } else { paths::CallerPaths::here() };
    let notes = notes::Notes::open(&paths::data()?).inspect_err(|problem| eprintln!("katik: {problem}")).ok();
    let directory = directory::Directory::claim(&paths::sessions()?)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| format!("Katik can't start: {e}."))?;
    let served = runtime.block_on(async {
        let browser = Browser::new(installed.browser(), directory.path.clone());
        let visitor = visit::Visitor::new(&directory, caller_paths, Http::new()?, browser, notes);
        mcp::serve(session::Session::new(visitor), keys::Keys::load()).await
    });
    // Whatever still runs has no caller left. A note about the last visit gets a moment to reach the disk.
    runtime.shutdown_timeout(Duration::from_secs(1));
    drop(directory);
    served
}

/// Several pages at a time can need more than the 256 files and connections that macOS allows by default. It gives a
/// program that asks up to 10,240.
fn allow_more_files() {
    const ENOUGH: u64 = 10_240;
    let limit = getrlimit(Resource::Nofile);
    if limit.current.is_some_and(|current| current < ENOUGH) {
        let current = limit.maximum.map_or(ENOUGH, |maximum| maximum.min(ENOUGH));
        let _ = setrlimit(Resource::Nofile, Rlimit { current: Some(current), ..limit });
    }
}

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}
