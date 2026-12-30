use crate::listing::Remote;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Reason {
    Check,
    Refused,
    RateLimit,
    Cut,
    Timeout,
    Empty,
    Login,
    Payment,
    Country,
    SiteError,
    Unreachable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cause {
    Client,
    Place,
    Page,
    Unclear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stage {
    Connection,
    Headers,
    Redirect,
    Document,
    Rendered,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Evidence {
    pub stage: Stage,
    /// Katik's words. They contain no remote text.
    pub finding: String,
    pub quote: Option<Remote>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    Site {
        reason: Reason,
        cause: Cause,
        evidence: Evidence,
        /// A known check provider.
        by: Option<&'static str>,
        retry_after: Option<Remote>,
        /// Countries the site says it serves.
        open_from: Option<Remote>,
    },
    /// Katik itself failed. The text says what went wrong and contains no remote text.
    Katik(String),
}
