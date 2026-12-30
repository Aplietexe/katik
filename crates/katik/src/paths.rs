//! Where Katik keeps things, and how the caller's shell names those places.

use std::path::{Path, PathBuf};

/// `~/.local/share/katik`.
pub fn data() -> Result<PathBuf, String> {
    todo!()
}

/// How a caller opens a file. Windows callers of a Katik that runs in WSL get a `\\wsl.localhost\` path.
#[derive(Clone, Debug)]
pub struct Shown {}

impl Shown {
    pub fn here() -> Self {
        todo!()
    }

    pub fn windows() -> Result<Self, String> {
        todo!()
    }

    pub fn path(&self, file: &Path) -> String {
        let _ = file;
        todo!()
    }
}
