//! The owner's provider keys.

use crate::paths;
use std::{env, fmt, fs, io::ErrorKind};

pub const OPEN_AI: &str = "OPENAI_API_KEY";
pub const BRAVE: &str = "BRAVE_API_KEY";

/// Read from the environment first and then from `~/.config/katik/keys.env`. Its `Debug` output hides them.
#[derive(Clone)]
pub struct Keys {
    pub open_ai: Option<String>,
    pub brave: Option<String>,
}

impl Keys {
    pub fn load() -> Self {
        let from_environment = |name| env::var(name).ok().filter(|value| !value.is_empty());
        let file = Self::from_file();
        Self { open_ai: from_environment(OPEN_AI).or(file.open_ai), brave: from_environment(BRAVE).or(file.brave) }
    }

    /// Only what every client gets. Some don't pass on keys from the environment.
    pub fn from_file() -> Self {
        let file = read_file().unwrap_or_else(|problem| {
            eprintln!("{problem}");
            String::new()
        });
        Self { open_ai: find(&file, OPEN_AI), brave: find(&file, BRAVE) }
    }
}

impl fmt::Debug for Keys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let shown = |key: &Option<String>| if key.is_some() { "set" } else { "not set" };
        f.debug_struct("Keys").field("open_ai", &shown(&self.open_ai)).field("brave", &shown(&self.brave)).finish()
    }
}

fn read_file() -> Result<String, String> {
    let path = paths::keys()?;
    match fs::read_to_string(&path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(String::new()),
        read => read.map_err(|e| format!("Katik can't read {}: {e}.", path.display())),
    }
}

/// The last line `NAME=value` counts. The value may be in quotes, and a comment may follow it.
fn find(file: &str, name: &str) -> Option<String> {
    let value = file.lines().rev().find_map(|line| {
        let (found, value) = line.split_once('=')?;
        (found.trim() == name).then(|| value.trim())
    })?;
    let value = match value.chars().next()? {
        quote @ ('"' | '\'') => value[1..].split(quote).next()?,
        _ => value.split_whitespace().next()?,
    };
    Some(value.to_owned()).filter(|value| !value.is_empty() && !value.starts_with('#'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_allows_quotes_and_comments() {
        let file = "# OPENAI_API_KEY=old\n\n OPENAI_API_KEY = \"sk-a#1=\" # mine\nBRAVE_API_KEY=BSA'x # theirs\r\n";
        assert_eq!(find(file, OPEN_AI).as_deref(), Some("sk-a#1="));
        assert_eq!(find(file, BRAVE).as_deref(), Some("BSA'x"));
        for unset in ["", "BRAVE_API_KEY=", "BRAVE_API_KEY=''", "BRAVE_API_KEY= # later", "MY_BRAVE_API_KEY=x"] {
            assert_eq!(find(unset, BRAVE), None, "{unset}");
        }
    }

    #[test]
    fn debug_output_hides_the_keys() {
        let keys = Keys { open_ai: Some("sk-secret".into()), brave: None };
        assert_eq!(format!("{keys:?}"), r#"Keys { open_ai: "set", brave: "not set" }"#);
    }
}
