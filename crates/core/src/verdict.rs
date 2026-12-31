use crate::listing::Remote;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Reason {
    /// The site turned Katik away. Somebody else may still get the page.
    Blocked,
    Cut,
    Timeout,
    Empty,
    Unreachable,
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
        evidence: Evidence,
        /// A known check provider.
        by: Option<&'static str>,
        retry_after: Option<Remote>,
    },
    /// Katik itself failed. The text says what went wrong and contains no remote text.
    Katik(String),
}
