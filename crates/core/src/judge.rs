//! Did the requested page arrive?

use crate::verdict::Failure;
use url::Url;

/// Header names are lower case. A name can occur more than once.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Headers(pub Vec<(String, String)>);

impl Headers {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.iter().find(|(n, _)| n == name).map(|(_, value)| value.as_str())
    }
}

/// What the HTML reader learned about a document.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub title: String,
}

#[derive(Debug)]
pub enum Body<'a> {
    Html(&'a Page),
    /// JSON and other text.
    Text(&'a str),
    Binary,
}

#[derive(Debug)]
pub struct Arrival<'a> {
    pub requested: &'a Url,
    /// After redirects.
    pub address: &'a Url,
    pub status: u16,
    pub headers: &'a Headers,
    pub end: End,
    /// Set if scripts have run in the browser. `status` and `headers` still belong to the last document.
    pub browser: Option<&'a Scripts>,
    pub body: Body<'a>,
}

/// How a transfer ended once a response had started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Complete,
    /// The site closed the connection early.
    Cut,
    /// Time ran out.
    Late,
}

/// What happened while a page's scripts ran.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scripts {
    /// Requests for data that a site refused, with the status.
    pub refused: Vec<(Url, u16)>,
}

/// Why no document arrived at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Silence {
    /// No connection. The text says why and contains no remote text.
    Unreachable(String),
    /// The site closed the connection, perhaps during the TLS handshake.
    Cut,
    Timeout {
        connected: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Finding {
    /// The requested content is here. With `paywall`, the site sent it in full behind a payment notice.
    Readable { paywall: bool },
    /// For `Payment`, the document may still hold a free preview.
    Failed(Failure, Hope),
}

/// Which further attempts could still bring the content. None if there's strong evidence against all of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hope {
    pub other_identity: bool,
    /// The page is empty until its scripts run, or its check may clear by itself.
    pub scripts: bool,
}

pub fn judge(arrival: &Arrival<'_>) -> Finding {
    let _ = arrival;
    todo!()
}

pub fn judge_silence(silence: &Silence) -> Finding {
    let _ = silence;
    todo!()
}
