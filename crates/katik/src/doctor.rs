//! `katik doctor`: what works, what doesn't and what to do about it.

use crate::{
    clients,
    keys::{self, Keys},
    notes::Notes,
    paths::{self, Installed},
};
use std::{
    env,
    io::{self, Write},
    process::{Command, ExitCode},
};

/// What works, or else the problem and what to do.
type Check = Result<String, String>;

pub fn run() -> ExitCode {
    let checks = checks();
    let mut out = io::stdout().lock();
    let program = env::current_exe().unwrap_or_default();
    // Nothing is left to do if the terminal is gone.
    let _ = writeln!(out, "Katik {}, {}", env!("CARGO_PKG_VERSION"), program.display());
    for check in &checks {
        let _ = match check {
            Ok(works) => writeln!(out, " ok  {works}"),
            Err(problem) => writeln!(out, "FIX  {problem}"),
        };
    }
    if checks.iter().all(Result::is_ok) { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn checks() -> Vec<Check> {
    let mut checks = vec![installed(), browser(), poppler(), session_files(), notes()];
    checks.extend(provider_keys());
    checks.extend(clients());
    checks
}

fn installed() -> Check {
    let command = paths::command()?;
    let running = env::current_exe().and_then(|program| program.canonicalize()).map_err(|e| e.to_string())?;
    match command.canonicalize() {
        Ok(program) if program == running => Ok(format!("Clients start this version through {}.", command.display())),
        Ok(program) => {
            Err(format!("Clients start another version, {}. Run {} setup.", program.display(), running.display()))
        }
        Err(_) => Err(format!("Katik isn't installed as {}. Run {} setup.", command.display(), running.display())),
    }
}

fn browser() -> Check {
    let browser = Installed::here()?.browser();
    let version = version(Command::new(&browser).arg("version").env("LIGHTPANDA_DISABLE_TELEMETRY", "true"));
    match version {
        Some(version) => Ok(format!("Lightpanda {version} starts.")),
        None => Err(format!("Lightpanda doesn't start from {}. Run katik setup.", browser.display())),
    }
}

/// Reads PDF files.
pub fn poppler() -> Check {
    for program in ["pdftotext", "pdftoppm", "pdfinfo"] {
        if version(Command::new(program).arg("-v").env("PATH", paths::programs())).is_none() {
            return Err(format!("Poppler's {program} doesn't start, so Katik can't read PDF files. Run katik setup."));
        }
    }
    Ok("Poppler starts.".into())
}

/// The first line that a program prints about its version.
fn version(command: &mut Command) -> Option<String> {
    let done = command.output().ok().filter(|done| done.status.success())?;
    let said = if done.stdout.is_empty() { done.stderr } else { done.stdout };
    String::from_utf8_lossy(&said).lines().next().map(str::to_owned)
}

fn session_files() -> Check {
    let directory = paths::sessions()?;
    match tempfile::tempfile_in(&directory) {
        Ok(_) => Ok(format!("Session files go to {}.", directory.display())),
        Err(e) => Err(format!("Katik can't write to {}: {e}.", directory.display())),
    }
}

fn notes() -> Check {
    Notes::open(&paths::data()?).map(|_| "The notes about what opened a site work.".into())
}

fn provider_keys() -> [Check; 2] {
    let (all, file) = (Keys::load(), Keys::from_file());
    let check = |name, key: Option<String>, in_file: Option<String>, need: &str| {
        let path = paths::keys()?;
        match (key, in_file) {
            (Some(_), Some(_)) => Ok(format!("{name} is set.")),
            (Some(_), None) => Ok(format!(
                "{name} is set in this terminal, but some clients don't pass it on. Set it in {} too.",
                path.display()
            )),
            (None, _) => Err(format!("{name} isn't set. {need} Add the line {name}=... to {}.", path.display())),
        }
    };
    [
        check(keys::OPEN_AI, all.open_ai, file.open_ai, "web_search and questions in web_find use it."),
        check(keys::BRAVE, all.brave, file.brave, "web_search uses it."),
    ]
}

fn clients() -> Vec<Check> {
    let Ok(katik) = paths::command() else { return Vec::new() };
    let answers = clients::ask_all(|client| (client.to_string(), client.is_installed().then(|| client.knows(&katik))));
    let mut checks = Vec::new();
    let mut missing = Vec::new();
    for (client, knows) in answers {
        match knows {
            Some(true) => checks.push(Ok(format!("{client} starts Katik."))),
            Some(false) => checks.push(Err(format!("{client} doesn't start this Katik. Run katik setup."))),
            None => missing.push(client),
        }
    }
    if !missing.is_empty() {
        checks.push(Ok(format!("Not installed: {}.", missing.join(", "))));
    }
    checks
}
