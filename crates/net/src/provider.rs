//! OpenAI and Brave. Each key goes only to the fixed address of its provider.

use katik_core::listing::Remote;
use serde_json::Value;
use tokio::time::Instant;

#[derive(Debug)]
pub struct Provider {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// The provider answered with an error.
    Refused {
        status: u16,
        message: Remote,
    },
    Unreachable,
    Timeout,
    /// The answer isn't what the provider documents. The text contains no remote text.
    Unexpected(String),
}

impl Provider {
    pub fn open_ai(key: &str) -> Result<Self, String> {
        let _ = key;
        todo!()
    }

    pub fn brave(key: &str) -> Result<Self, String> {
        let _ = key;
        todo!()
    }

    /// Asks once, without retries.
    pub async fn ask(&self, body: &Value, until: Instant) -> Result<Value, Problem> {
        let _ = (body, until);
        todo!()
    }
}
