use crate::paths;
use std::{
    env, fmt,
    path::{Path, PathBuf},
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
    add: &'static str,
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

#[derive(Debug)]
pub struct Client {
    kind: Kind,
    side: Side,
}

#[derive(Clone, Debug)]
enum Side {
    Here { folder: PathBuf },
    Windows { wsl_system: String },
}

pub fn ask_all<T: Send>(ask: impl Fn(&Client) -> T + Sync) -> (Vec<T>, Vec<String>) {
    let windows = paths::wsl_name().filter(|_| Path::new(WINDOWS_SHELL).exists());
    let ask = &ask;
    thread::scope(|scope| {
        let here = KINDS.map(|kind| (kind.name.to_owned(), scope.spawn(move || find_here(kind).as_ref().map(ask))));
        let there = windows.iter().flat_map(|system| {
            KINDS.map(|kind| {
                let name = format!("{} on Windows", kind.name);
                (name, scope.spawn(move || find_on_windows(kind, system).as_ref().map(ask)))
            })
        });
        let mut answers = Vec::new();
        let mut missing = Vec::new();
        for (name, answer) in here.into_iter().chain(there.collect::<Vec<_>>()) {
            match answer.join().ok().flatten() {
                Some(answer) => answers.push(answer),
                None => missing.push(name),
            }
        }
        (answers, missing)
    })
}

fn find_here(kind: Kind) -> Option<Client> {
    let folder = env::split_paths(&paths::programs()).find(|folder| folder.join(kind.program).is_file())?;
    Some(Client { kind, side: Side::Here { folder } })
}

fn find_on_windows(kind: Kind, wsl_system: &str) -> Option<Client> {
    run(windows_command(&["where", kind.program])).ok()?;
    Some(Client { kind, side: Side::Windows { wsl_system: wsl_system.to_owned() } })
}

impl fmt::Display for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.side {
            Side::Here { .. } => write!(f, "{}", self.kind.name),
            Side::Windows { .. } => write!(f, "{} on Windows", self.kind.name),
        }
    }
}

impl Client {
    pub fn starts(&self, katik: &Path) -> bool {
        // OpenCode shows JSON, and the others put labels before the program and its arguments.
        let words = |text: &str| -> Vec<String> {
            let words = text.split(|c: char| c.is_whitespace() || "\",[]".contains(c));
            words.filter(|word| !word.is_empty() && !word.ends_with(':')).map(str::to_owned).collect()
        };
        let start = words(&self.start(katik).join(" "));
        let entry = self.ask(self.kind.show, &[]);
        entry.is_ok_and(|entry| words(&entry).windows(start.len()).any(|run| run == start))
    }

    pub fn register(&self, katik: &Path) -> Result<(), String> {
        if let Some(remove) = self.kind.remove {
            // It complains if there's nothing to remove.
            let _ = self.ask(remove, &[]);
        }
        self.ask(self.kind.add, &self.start(katik)).map(drop)
    }

    /// The command that starts Katik from this client.
    fn start(&self, katik: &Path) -> Vec<String> {
        let katik = &*katik.to_string_lossy();
        let words = match &self.side {
            Side::Here { .. } => vec![katik],
            Side::Windows { wsl_system } => vec!["wsl.exe", "-d", wsl_system, "-e", katik, "--windows-paths"],
        };
        words.into_iter().map(str::to_owned).collect()
    }

    fn ask(&self, request: &str, more: &[String]) -> Result<String, String> {
        let mut command = match &self.side {
            Side::Here { folder } => {
                // A client written for Node needs the one it was installed with.
                let mut path = folder.clone().into_os_string();
                path.push(":");
                path.push(paths::programs());
                let mut command = Command::new(folder.join(self.kind.program));
                command.env("PATH", path);
                // Setup may run in a project with settings of its own, which don't count elsewhere.
                if let Ok(home) = paths::home() {
                    command.current_dir(home);
                }
                command
            }
            Side::Windows { .. } => windows_command(&[self.kind.program]),
        };
        command.args(request.split(' ')).args(more);
        run(command)
    }
}

fn windows_command(words: &[&str]) -> Command {
    let mut command = Command::new(WINDOWS_SHELL);
    // It can't start in a folder of WSL.
    command.arg("/c").args(words).current_dir("/mnt/c");
    command
}

fn run(mut command: Command) -> Result<String, String> {
    let done = command.stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    let said = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
    if done.status.success() {
        Ok(said(&done.stdout))
    } else {
        Err([said(&done.stderr), said(&done.stdout)].join("\n").trim().to_owned())
    }
}
