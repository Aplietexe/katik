//! Three MCP tools to search the web, open sources and find passages.

mod clients;
mod doctor;
mod find;
mod keys;
mod notes;
mod paths;
mod saved;
mod search;
mod session;
mod setup;

use std::{env, process::ExitCode};

fn main() -> ExitCode {
    match env::args().nth(1).as_deref() {
        Some("setup") => setup::run(),
        Some("doctor") => doctor::run(),
        _ => ExitCode::FAILURE,
    }
}
