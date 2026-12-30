//! OpenAI and Brave. Each key goes only to the fixed address of its provider.

use katik_core::listing::Remote;
use reqwest::{
    Client,
    header::{ACCEPT, AUTHORIZATION, HeaderName, HeaderValue},
    redirect, retry,
};
use serde_json::Value;
use tokio::time::{Instant, timeout_at};
use url::Url;

const OPEN_AI: &str = "https://api.openai.com/v1/responses";
const BRAVE: &str = "https://api.search.brave.com/res/v1/web/search";
const BRAVE_KEY: HeaderName = HeaderName::from_static("x-subscription-token");

/// A connection to one provider. Its `Debug` output hides the key.
#[derive(Debug)]
pub struct Provider {
    client: Client,
    address: &'static str,
    header: HeaderName,
    key: HeaderValue,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// The provider answered with an error. The message is empty if the provider gave none.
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
        Self::new(OPEN_AI, AUTHORIZATION, &format!("Bearer {key}"))
    }

    pub fn brave(key: &str) -> Result<Self, String> {
        Self::new(BRAVE, BRAVE_KEY, key)
    }

    fn new(address: &'static str, header: HeaderName, key: &str) -> Result<Self, String> {
        let mut key = HeaderValue::from_str(key).map_err(|_| "The key contains a character that no key has.")?;
        key.set_sensitive(true);
        let client = Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(redirect::Policy::none())
            .retry(retry::never())
            .user_agent("Katik/0.1")
            .build()
            .map_err(|_| "Katik can't set up a secure connection.")?;
        Ok(Self { client, address, header, key })
    }

    /// Asks once, without retries. OpenAI gets the question as JSON. For Brave, each field is a parameter of the query.
    pub async fn ask(&self, question: &Value, until: Instant) -> Result<Value, Problem> {
        timeout_at(until, self.exchange(question)).await.unwrap_or(Err(Problem::Timeout))
    }

    async fn exchange(&self, question: &Value) -> Result<Value, Problem> {
        let request = if self.header == BRAVE_KEY {
            let fields = question.as_object().into_iter().flatten();
            let fields = fields.filter_map(|(name, value)| Some((name, value.as_str()?)));
            let address = Url::parse_with_params(self.address, fields)
                .map_err(|_| Problem::Unexpected("Katik couldn't build the request.".into()))?;
            self.client.get(address)
        } else {
            self.client.post(self.address).json(question)
        };
        let request = request.header(ACCEPT, "application/json").header(&self.header, &self.key);
        let response = request.send().await.map_err(|_| Problem::Unreachable)?;
        let status = response.status();
        let body = response.bytes().await.map_err(|_| Problem::Unreachable)?;
        let answer = serde_json::from_slice(&body);
        if !status.is_success() {
            let message = answer.ok().and_then(|answer| self.message(status.as_u16(), &answer));
            return Err(Problem::Refused { status: status.as_u16(), message: message.unwrap_or_default() });
        }
        answer.map_err(|_| Problem::Unexpected("its answer isn't JSON.".into()))
    }

    /// What the provider says about an error, unless it could repeat the key. OpenAI quotes parts of a wrong one.
    fn message(&self, status: u16, answer: &Value) -> Option<Remote> {
        let error = answer.get("error")?;
        let message = error.get("message").or_else(|| error.get("detail"))?.as_str()?;
        let key = self.key.to_str().ok()?;
        let key = key.strip_prefix("Bearer ").unwrap_or(key);
        (status != 401 && !message.contains(key)).then(|| Remote::new(message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_key_stays_out_of_errors_and_debug_output() {
        for provider in [Provider::open_ai("sk-secret"), Provider::brave("sk-secret")] {
            let provider = provider.expect("a valid key");
            assert!(!format!("{provider:?}").contains("secret"));
            let told = |status, text: &str| {
                let message = provider.message(status, &json!({"error": {"message": text}}));
                message.map(|message| message.unmarked().to_owned())
            };
            assert_eq!(told(429, "Slow down").as_deref(), Some("Slow down"));
            assert_eq!(told(401, "Incorrect API key provided: sk-s***ret"), None);
            assert_eq!(told(400, "No access for sk-secret"), None);
        }
        assert!(Provider::brave("sk-sec\nret").is_err_and(|problem| !problem.contains("ret")));
    }
}
