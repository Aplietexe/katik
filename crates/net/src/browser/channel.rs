use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandId(u32);

#[derive(Debug)]
pub struct Commands {
    queue: mpsc::UnboundedSender<Message>,
    session: Option<String>,
    last: CommandId,
}

impl Commands {
    pub fn new(queue: mpsc::UnboundedSender<Message>) -> Self {
        Self { queue, session: None, last: CommandId(0) }
    }

    pub fn attach(&mut self, session: String) {
        self.session = Some(session);
    }

    pub fn send(&mut self, method: &str, parameters: Value) -> CommandId {
        self.last.0 += 1;
        let mut command = json!({ "id": self.last, "method": method, "params": parameters });
        if let Some(session) = &self.session {
            command["sessionId"] = json!(session);
        }
        let _ = self.queue.send(Message::text(command.to_string()));
        self.last
    }
}

#[derive(Debug)]
pub enum Said {
    /// None if the browser refused the command or the page left before it was done.
    Reply(CommandId, Option<Value>),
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
    Document,
    Script,
    /// `fetch`, `XMLHttpRequest` and `EventSource`. The browser loads nothing else.
    #[serde(other)]
    Data,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Wanted {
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
        id: Option<CommandId>,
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
