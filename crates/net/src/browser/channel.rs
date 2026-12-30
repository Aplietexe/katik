//! Commands to the browser, and what it says.

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

/// Sends commands without waiting, so that the page's events are read at any time.
#[derive(Debug)]
pub struct Commands {
    queue: mpsc::UnboundedSender<Message>,
    session: Option<String>,
    last: u32,
}

impl Commands {
    pub fn new(queue: mpsc::UnboundedSender<Message>) -> Self {
        Self { queue, session: None, last: 0 }
    }

    /// Commands go to this page from now on.
    pub fn attach(&mut self, session: String) {
        self.session = Some(session);
    }

    /// Returns the number that the reply will have.
    pub fn send(&mut self, method: &str, parameters: Value) -> u32 {
        self.last += 1;
        let mut command = json!({ "id": self.last, "method": method, "params": parameters });
        if let Some(session) = &self.session {
            command["sessionId"] = json!(session);
        }
        // Fails only once the connection is gone, which its reader notices.
        let _ = self.queue.send(Message::text(command.to_string()));
        self.last
    }
}

#[derive(Debug)]
pub enum Said {
    /// None if the browser refused the command or the page left before it was done.
    Reply(u32, Option<Value>),
    /// The page wants something and waits.
    Paused(Paused),
    Other,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Paused {
    pub request_id: String,
    /// What the browser calls the page or worker that asks.
    pub frame_id: String,
    #[serde(rename = "resourceType")]
    pub resource: Resource,
    pub request: Wanted,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
pub enum Resource {
    /// The page is about to become another one.
    Document,
    Script,
    /// `fetch`, `XMLHttpRequest` and `EventSource`. The browser loads nothing else.
    #[serde(other)]
    Data,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Wanted {
    /// Without its fragment.
    pub url: String,
    #[serde(default)]
    pub url_fragment: String,
    pub method: String,
    pub headers: serde_json::Map<String, Value>,
    #[serde(default)]
    pub post_data_entries: Vec<Part>,
}

/// A part of a request's body, in base64.
#[derive(Debug, Deserialize)]
pub struct Part {
    pub bytes: String,
}

pub fn parse(text: &str) -> serde_json::Result<Said> {
    #[derive(Deserialize)]
    struct Frame {
        id: Option<u32>,
        result: Option<Value>,
        method: Option<String>,
        params: Option<Value>,
    }
    let frame: Frame = serde_json::from_str(text)?;
    Ok(match (frame.id, frame.method.as_deref(), frame.params) {
        (Some(id), ..) => Said::Reply(id, frame.result),
        (None, Some("Fetch.requestPaused"), Some(paused)) => Said::Paused(serde_json::from_value(paused)?),
        _ => Said::Other,
    })
}
