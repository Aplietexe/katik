//! Where Katik keeps things, and how the caller's shell names those places.

use std::{
    env,
    fs::{self, DirBuilder, File},
    io,
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
};

/// `~/.local/share/katik`.
pub fn data() -> Result<PathBuf, String> {
    Ok(home()?.join(".local/share/katik"))
}

/// `~/.config/katik/keys.env`.
pub fn keys() -> Result<PathBuf, String> {
    Ok(home()?.join(".config/katik/keys.env"))
}

/// `~/.local/bin/katik`, which clients start.
pub fn command() -> Result<PathBuf, String> {
    Ok(home()?.join(".local/bin/katik"))
}

fn home() -> Result<PathBuf, String> {
    env::home_dir().filter(|home| home.is_absolute()).ok_or_else(|| "Katik can't find your home folder.".into())
}

/// `/tmp/katik-UID`, which holds one directory per session. Created if missing, and private to this user.
pub fn sessions() -> Result<PathBuf, String> {
    let user = rustix::process::getuid().as_raw();
    let path = PathBuf::from(format!("/tmp/katik-{user}"));
    let ours = || {
        make_private(&path)?;
        let found = fs::symlink_metadata(&path)?;
        if !found.is_dir() || found.uid() != user {
            return Err(io::Error::other("something else has that name"));
        }
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700))
    };
    ours().map_err(|e| format!("Katik can't keep files in {}: {e}.", path.display()))?;
    Ok(path)
}

/// Creates a directory that only this user can enter, and any missing parents.
pub fn make_private(directory: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(directory)
}

/// The directory of the running version. While this exists, `katik setup` won't remove that version.
#[derive(Debug)]
pub struct Installed {
    directory: PathBuf,
    _in_use: File,
}

impl Installed {
    /// Call it before anything else, because an update can point `~/.local/bin/katik` elsewhere at any time.
    pub fn here() -> Result<Self, String> {
        let find = || {
            let program = env::current_exe()?.canonicalize()?;
            let directory = program.parent().ok_or(io::ErrorKind::NotFound)?.to_owned();
            let in_use = File::open(&directory)?;
            in_use.lock_shared()?;
            Ok(Self { directory, _in_use: in_use })
        };
        find().map_err(|e: io::Error| format!("Katik can't find its own program: {e}."))
    }

    /// Lightpanda, which setup puts beside Katik.
    pub fn browser(&self) -> PathBuf {
        self.directory.join("lightpanda")
    }
}

/// How a caller opens a file. Windows callers of a Katik that runs in WSL get a `\\wsl.localhost\` path.
#[derive(Clone, Debug)]
pub struct Shown {
    /// What Windows calls the root directory of this WSL system, without a final backslash.
    windows_root: Option<String>,
}

impl Shown {
    pub fn here() -> Self {
        Self { windows_root: None }
    }

    pub fn windows() -> Result<Self, String> {
        let asked = Command::new("wslpath").args(["-w", "/"]).output();
        let root = asked.ok().filter(|answer| answer.status.success()).and_then(|a| String::from_utf8(a.stdout).ok());
        let root = root.ok_or("Katik can't tell what Windows calls its files. Use --windows-paths only in WSL.")?;
        Ok(Self { windows_root: Some(root.trim().trim_end_matches('\\').to_owned()) })
    }

    /// `file` is absolute.
    pub fn path(&self, file: &Path) -> String {
        let file = file.display().to_string();
        match &self.windows_root {
            None => file,
            Some(root) => root.clone() + &file.replace('/', "\\"),
        }
    }
}
