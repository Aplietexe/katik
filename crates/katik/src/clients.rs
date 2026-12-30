//! The coding agents that can start Katik, on this computer and on the Windows side of WSL. Their own commands read
//! and change their settings.

use crate::paths;
use std::{
    env, fmt,
    path::Path,
    process::{Command, Stdio},
    thread,
};

/// Windows runs a program's commands through this, because some are scripts.
const WINDOWS_SHELL: &str = "/mnt/c/Windows/System32/cmd.exe";

#[derive(Clone, Copy, Debug)]
struct Kind {
    name: &'static str,
    program: &'static str,
    /// Deletes an older entry, for a client that won't replace it.
    remove: Option<&'static str>,
    /// Goes before the command that starts Katik.
    add: &'static str,
    /// Prints the entry.
    show: &'static str,
}

const KINDS: [Kind; 4] = [
    Kind {
        name: "Claude Code",
        program: "claude",
        remove: Some("mcp remove --scope user katik"),
        add: "mcp add --scope user katik --",
        show: "mcp get katik",
    },
    Kind { name: "Codex", program: "codex", remove: None, add: "mcp add katik --", show: "mcp get katik" },
    Kind {
        name: "OpenCode",
        program: "opencode",
        remove: None,
        add: "mcp add --global katik --",
        // Its `mcp list` misses servers that are still starting.
        show: "debug config --standalone",
    },
    Kind { name: "Antigravity", program: "agy", remove: None, add: "mcp add katik --", show: "mcp list" },
];

#[derive(Clone, Debug)]
pub struct Client {
    kind: Kind,
    /// The WSL system to start Katik in, for a client on Windows.
    from_windows: Option<String>,
}

impl fmt::Display for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.kind.name)?;
        if self.from_windows.is_some() { f.write_str(" on Windows") } else { Ok(()) }
    }
}

/// Asks all clients at once, because each takes a second or so to answer.
pub fn ask_all<T: Send>(ask: impl Fn(&Client) -> T + Sync) -> Vec<T> {
    let mut clients = KINDS.map(|kind| Client { kind, from_windows: None }).to_vec();
    if let Some(system) = paths::wsl_name().filter(|_| Path::new(WINDOWS_SHELL).exists()) {
        clients.extend(KINDS.map(|kind| Client { kind, from_windows: Some(system.clone()) }));
    }
    thread::scope(|scope| {
        let asked: Vec<_> = clients.iter().map(|client| scope.spawn(|| ask(client))).collect();
        asked.into_iter().filter_map(|answer| answer.join().ok()).collect()
    })
}

impl Client {
    pub fn is_installed(&self) -> bool {
        match self.from_windows {
            None => env::split_paths(&paths::programs()).any(|folder| folder.join(self.kind.program).is_file()),
            Some(_) => run(Command::new(WINDOWS_SHELL).args(["/c", "where", self.kind.program])).is_ok(),
        }
    }

    /// Whether it starts `katik`, which is `~/.local/bin/katik`.
    pub fn knows(&self, katik: &Path) -> bool {
        self.ask(self.kind.show, &[]).is_ok_and(|entry| entry.contains(&*katik.to_string_lossy()))
    }

    /// Adds Katik, in place of any other entry with its name. The error is what the client said.
    pub fn register(&self, katik: &Path) -> Result<(), String> {
        if let Some(remove) = self.kind.remove {
            // It complains if there's nothing to remove.
            let _ = self.ask(remove, &[]);
        }
        let katik = katik.to_string_lossy();
        let start = match &self.from_windows {
            None => vec![&*katik],
            Some(system) => vec!["wsl.exe", "-d", system, "-e", &*katik, "--windows-paths"],
        };
        self.ask(self.kind.add, &start).map(drop)
    }

    fn ask(&self, request: &str, more: &[&str]) -> Result<String, String> {
        let mut command = match self.from_windows {
            None => Command::new(self.kind.program),
            Some(_) => Command::new(WINDOWS_SHELL),
        };
        if self.from_windows.is_some() {
            command.args(["/c", self.kind.program]);
        }
        run(command.args(request.split(' ')).args(more))
    }
}

fn run(command: &mut Command) -> Result<String, String> {
    if command.get_program() == WINDOWS_SHELL {
        // It can't start in a folder of WSL.
        command.current_dir("/mnt/c");
    } else {
        command.env("PATH", paths::programs());
    }
    let done = command.stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    let said = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
    if done.status.success() {
        Ok(said(&done.stdout))
    } else {
        Err([said(&done.stderr), said(&done.stdout)].join("\n").trim().to_owned())
    }
}
