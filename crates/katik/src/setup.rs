//! `katik setup`: installs the running program for this user and registers it with the clients. Every step looks at
//! what is there and changes only what's missing, so repeating it is safe.

use crate::{clients, doctor, paths};
use katik_core::{
    judge::{End, Silence},
    route::Identity,
};
use katik_net::{
    cookies::Cookies,
    document,
    http::{Http, NoResponse, Response},
};
use sha2::{Digest, Sha256};
use std::{
    env,
    fs::{self, File, OpenOptions, Permissions},
    io::{self, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    time::Duration,
};
use tokio::time::Instant;
use url::Url;

/// Lightpanda 1.0.11 for this computer: the file's name and SHA-256 in its release on GitHub.
const BROWSER: (&str, &str) = if cfg!(target_os = "macos") {
    ("lightpanda-aarch64-macos", "0abcfce928daa82d7ff7235351abc5b3f4fe906f5ce7a87d3765cced1e01ca53")
} else {
    ("lightpanda-x86_64-linux", "8734662871929c56651670a4ce382d5a08e8aa701db5cff333fff8296a1ec120")
};
const BROWSER_RELEASE: &str = "https://github.com/lightpanda-io/browser/releases/download/1.0.11/";

const EMPTY_KEYS: &str = "\
# Katik sends each key only to its provider.
# OPENAI_API_KEY=
# BRAVE_API_KEY=
";

pub fn run() -> ExitCode {
    let command = match install() {
        Ok(command) => command,
        Err(problem) => {
            eprintln!("Katik wasn't installed, and nothing changed for its clients. {problem}");
            return ExitCode::FAILURE;
        }
    };
    let mut complete = true;
    let mut problem = |text: String| {
        eprintln!("{text}");
        complete = false;
    };
    if let Err(e) = install_poppler() {
        problem(e);
    }
    if let Err(e) = offer_keys_file() {
        problem(e);
    }
    let (registered, _) = clients::ask_all(|client| {
        if client.knows(&command) {
            return Ok(None);
        }
        client.register(&command).map_err(|e| format!("{client} didn't accept Katik: {e}"))?;
        Ok(Some(format!("Registered Katik with {client}. Sessions that are already open don't have it yet.")))
    });
    for outcome in registered {
        match outcome {
            Ok(Some(done)) => eprintln!("{done}"),
            Ok(None) => {}
            Err(e) => problem(e),
        }
    }
    // Last, so that a program started just before the switch has had time to mark its version as in use.
    if let Err(e) = versions().and_then(|versions| remove_unused(&versions, &command).map_err(|e| e.to_string())) {
        problem(format!("Katik couldn't remove its old versions: {e}."));
    }
    eprintln!();
    if let Err(e) = Command::new(&command).arg("doctor").status() {
        problem(format!("The installed Katik doesn't start: {e}."));
    }
    if complete { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

/// Puts this program and Lightpanda in a directory of their own and points `~/.local/bin/katik` there.
fn install() -> Result<PathBuf, String> {
    let program =
        env::current_exe().and_then(fs::read).map_err(|e| format!("Katik can't read its own program: {e}."))?;
    // Two builds of the same version can differ, and a session may be using the other one.
    let version = format!("{}-{}", env!("CARGO_PKG_VERSION"), &sha256(&program)[..8]);
    let directory = versions()?.join(&version);
    let cannot_write = |e: io::Error| format!("Katik can't write to {}: {e}.", directory.display());
    paths::make_private(&directory).map_err(cannot_write)?;
    // Another setup that runs at the same time must not take it for an old version.
    let _in_use = paths::hold(&directory).map_err(cannot_write)?;
    place(&directory.join("lightpanda"), &browser()?).map_err(cannot_write)?;
    place(&directory.join("katik"), &program).map_err(cannot_write)?;

    let command = paths::command()?;
    let bin = command.parent().unwrap_or(&command);
    let switch = || {
        fs::create_dir_all(bin)?;
        let staging = tempfile::tempdir_in(bin)?;
        let link = staging.path().join("katik");
        symlink(directory.join("katik"), &link)?;
        fs::rename(link, &command)
    };
    switch().map_err(|e| format!("Katik can't write to {}: {e}.", bin.display()))?;
    eprintln!("Installed Katik {version} as {}.", command.display());
    if !env::split_paths(&env::var_os("PATH").unwrap_or_default()).any(|folder| folder == bin) {
        eprintln!("{} isn't on your PATH, so type the full path to run Katik yourself.", bin.display());
    }
    Ok(command)
}

fn versions() -> Result<PathBuf, String> {
    Ok(paths::data()?.join("versions"))
}

/// Lightpanda from an installed version, or else from GitHub.
fn browser() -> Result<Vec<u8>, String> {
    let (name, hash) = BROWSER;
    let installed = fs::read_dir(versions()?).into_iter().flatten().flatten();
    let mut installed = installed.filter_map(|version| fs::read(version.path().join("lightpanda")).ok());
    if let Some(browser) = installed.find(|browser| sha256(browser) == hash) {
        return Ok(browser);
    }
    eprintln!("Downloading Lightpanda, about 90 MB.");
    let browser = download(&format!("{BROWSER_RELEASE}{name}"))
        .map_err(|e| format!("Lightpanda couldn't be downloaded from GitHub: {e}. Run setup again."))?;
    if sha256(&browser) == hash {
        Ok(browser)
    } else {
        Err("The download of Lightpanda isn't the expected file. Run setup again.".into())
    }
}

fn download(url: &str) -> Result<Vec<u8>, String> {
    let url = Url::parse(url).map_err(|e| e.to_string())?;
    let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    runtime.block_on(async {
        let until = Instant::now() + Duration::from_secs(60 * 60);
        let http = Http::new()?;
        let answer = document::fetch(&http, Identity::Katik, &url, &mut Cookies::default(), until).await;
        let document = answer.map_err(|(_, why)| match why {
            NoResponse::Katik(why) | NoResponse::Site(Silence::Unreachable(why)) => why,
            NoResponse::Blocked(_) => "its address isn't public".into(),
            NoResponse::Site(Silence::Cut | Silence::Timeout { .. }) => "it didn't answer".into(),
        })?;
        match document.response {
            Response { status: 200, end: End::Complete, body, .. } => Ok(body),
            Response { status: 200, .. } => Err("the connection ended early".into()),
            Response { status, .. } => Err(format!("it answered with status {status}")),
        }
    })
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Puts a complete program in place, unless it's there already.
fn place(file: &Path, program: &[u8]) -> io::Result<()> {
    if fs::read(file).is_ok_and(|present| present == program) {
        return Ok(());
    }
    let directory = file.parent().ok_or(io::ErrorKind::NotFound)?;
    let mut new = tempfile::Builder::new().permissions(Permissions::from_mode(0o755)).tempfile_in(directory)?;
    new.write_all(program)?;
    new.persist(file)?;
    Ok(())
}

fn install_poppler() -> Result<(), String> {
    if doctor::poppler().is_ok() {
        return Ok(());
    }
    let install = if cfg!(target_os = "macos") {
        "brew install poppler"
    } else if rustix::process::getuid().is_root() {
        "apt-get install -y poppler-utils"
    } else {
        "sudo -n apt-get install -y poppler-utils"
    };
    eprintln!("Installing Poppler, which reads PDF files.");
    let mut words = install.split(' ');
    let _ = Command::new(words.next().unwrap_or_default()).args(words).env("PATH", paths::programs()).status();
    doctor::poppler().map(drop).map_err(|_| {
        let command = install.replace("sudo -n", "sudo");
        format!("Poppler is missing, so Katik can't read PDF files. Install it with: {command}")
    })
}

/// Creates a file for the keys that only the owner can read.
fn offer_keys_file() -> Result<(), String> {
    let path = paths::keys()?;
    let create = || {
        fs::create_dir_all(path.parent().ok_or(io::ErrorKind::NotFound)?)?;
        OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?.write_all(EMPTY_KEYS.as_bytes())
    };
    match create() {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => {
            Err(format!("Katik can't create {}: {e}.", path.display()))
        }
        _ => Ok(()),
    }
}

/// Removes every version except those in use and the one that `command` links to.
fn remove_unused(versions: &Path, command: &Path) -> io::Result<()> {
    let current = command.canonicalize()?;
    for version in fs::read_dir(versions.canonicalize()?)? {
        let version = version?.path();
        // Finder leaves a file in every folder that it shows.
        if !version.is_dir() || current.starts_with(&version) {
            continue;
        }
        let lock = File::open(&version)?;
        if lock.try_lock().is_ok() {
            fs::remove_dir_all(&version)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_stays_while_a_session_uses_it() -> io::Result<()> {
        let home = tempfile::tempdir()?;
        for version in ["unused", "in use", "current"] {
            fs::create_dir(home.path().join(version))?;
            fs::write(home.path().join(version).join("katik"), version)?;
        }
        fs::write(home.path().join(".DS_Store"), "")?;
        let links = tempfile::tempdir()?;
        let command = links.path().join("katik");
        symlink(home.path().join("current/katik"), &command)?;
        let left = || -> io::Result<Vec<_>> {
            remove_unused(home.path(), &command)?;
            let mut left = fs::read_dir(home.path())?.map(|v| Ok(v?.file_name())).collect::<io::Result<Vec<_>>>()?;
            left.sort();
            Ok(left)
        };

        let session = paths::hold(&home.path().join("in use"))?;
        assert_eq!(left()?, [".DS_Store", "current", "in use"]);
        drop(session);
        assert_eq!(left()?, [".DS_Store", "current"]);
        Ok(())
    }
}
