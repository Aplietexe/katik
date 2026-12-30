//! The owner's provider keys.

/// Read from the environment first and then from `~/.config/katik/keys.env`. Its `Debug` output hides them.
#[derive(Clone)]
pub struct Keys {
    pub open_ai: Option<String>,
    pub brave: Option<String>,
}

impl Keys {
    pub fn load() -> Self {
        todo!()
    }
}
