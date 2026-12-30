//! Where Katik keeps things, and how the caller's shell names those places.

use std::{
    env,
    ffi::OsString,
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

pub fn home() -> Result<PathBuf, String> {
    env::home_dir().filter(|home| home.is_absolute()).ok_or_else(|| "Katik can't find your home folder.".into())
}

/// `PATH` and the usual places that aren't on it outside a terminal, for finding clients and Homebrew.
pub fn programs() -> OsString {
    let mut folders: Vec<_> = env::split_paths(&env::var_os("PATH").unwrap_or_default()).collect();
    // WSL adds the folders of Windows, where npm puts scripts with the names of Linux programs.
    folders.retain(|folder| !folder.starts_with("/mnt/c"));
    folders.extend(["/usr/bin", "/opt/homebrew/bin"].map(PathBuf::from));
    if let Ok(home) = home() {
        folders.extend([".local/bin", ".opencode/bin"].map(|folder| home.join(folder)));
        // Programs from npm. Many shells load nvm only when it's first used.
        let versions = fs::read_dir(home.join(".nvm/versions/node")).into_iter().flatten().flatten();
        folders.extend(versions.map(|version| version.path().join("bin")));
    }
    env::join_paths(folders).unwrap_or_default()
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

/// Marks the directory of a version as in use until the file is dropped or the process ends, however it ends.
pub fn hold(directory: &Path) -> io::Result<File> {
    let file = File::open(directory)?;
    file.lock_shared()?;
    Ok(file)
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
            Ok(Self { _in_use: hold(&directory)?, directory })
        };
        find().map_err(|e: io::Error| format!("Katik can't find its own program: {e}."))
    }

    /// Lightpanda, which setup puts beside Katik.
    pub fn browser(&self) -> PathBuf {
        self.directory.join("lightpanda")
    }
}

/// Such as `\\\\wsl.localhost\\Ubuntu`. None outside WSL.
fn windows_root() -> Option<String> {
    let answer = Command::new("wslpath").args(["-w", "/"]).output().ok().filter(|answer| answer.status.success())?;
    Some(String::from_utf8(answer.stdout).ok()?.trim().trim_end_matches('\\').to_owned())
}

/// The name of this WSL system. None outside WSL.
pub fn wsl_name() -> Option<String> {
    windows_root()?.rsplit('\\').next().map(str::to_owned)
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
        let root =
            windows_root().ok_or("Katik can't tell what Windows calls its files. Use --windows-paths in WSL.")?;
        Ok(Self { windows_root: Some(root) })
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
