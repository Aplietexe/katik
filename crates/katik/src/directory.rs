//! The session's own directory. It goes when the session ends, or when the next one starts if this one was killed.

use katik_core::reference::Session;
use std::{
    fs::{self, DirBuilder, File},
    hash::{BuildHasher, RandomState},
    io,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

/// Dropping it deletes everything inside.
#[derive(Debug)]
pub struct Directory {
    pub session: Session,
    pub path: PathBuf,
    /// Held as long as the session lives. The system releases it even after a kill.
    _lock: File,
}

impl Directory {
    /// Removes what killed sessions left in `sessions` and creates a directory for this one.
    pub fn claim(sessions: &Path) -> Result<Self, String> {
        let claim = || {
            // Without this, another start could remove a directory between its creation and its lock.
            let others = File::open(sessions)?;
            others.lock()?;
            remove_abandoned(sessions)?;
            loop {
                let session = Session::new(RandomState::new().hash_one(()) as u32);
                let path = sessions.join(session.to_string());
                match DirBuilder::new().mode(0o700).create(&path) {
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    created => created?,
                }
                let lock = File::open(&path)?;
                lock.lock()?;
                return Ok(Self { session, path, _lock: lock });
            }
        };
        claim().map_err(|e: io::Error| format!("Katik can't use {}: {e}.", sessions.display()))
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_dir_all(&self.path) {
            eprintln!("katik: couldn't delete {}: {e}. The next start will.", self.path.display());
        }
    }
}

fn remove_abandoned(sessions: &Path) -> io::Result<()> {
    for entry in fs::read_dir(sessions)? {
        let path = entry?.path();
        if File::open(&path).is_ok_and(|directory| directory.try_lock().is_ok())
            && let Err(e) = fs::remove_dir_all(&path)
        {
            eprintln!("katik: couldn't delete {}: {e}.", path.display());
        }
    }
    Ok(())
}
