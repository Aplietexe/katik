//! Opens pages in the browser, for checks that watch what a site sees and what a caller gets.
//!
//! Reads one JSON object per line, opens all pages at once in one browser and writes a line with each result, in the
//! same order.

use katik_core::route::Identity;
use katik_net::{
    browser::Browser,
    cookies::Cookies,
    document::{self, Document},
    http::{Http, NoResponse},
};
use serde_json::{Value, json};
use std::{
    env,
    io::{self, BufRead, Write},
    sync::Arc,
    time::Duration,
};
use tokio::time::Instant;
use url::Url;

#[tokio::main]
async fn main() -> io::Result<()> {
    let program = env::var_os("BROWSER").ok_or_else(|| io::Error::other("BROWSER is missing"))?;
    let folder = tempfile::tempdir()?;
    let tools = Arc::new((Http::new().map_err(io::Error::other)?, Browser::new(program.into(), folder.path().into())));
    let mut running = Vec::new();
    for line in io::stdin().lock().lines() {
        let order: Value = serde_json::from_str(&line?)?;
        let url: Url = serde_json::from_value(order["url"].clone())?;
        let tools = tools.clone();
        running.push(tokio::spawn(async move { run(&tools.0, &tools.1, &url, &order).await }));
    }
    for result in running {
        let result = result.await?.unwrap_or_else(|(address, problem)| failed(&address, &problem));
        writeln!(io::stdout(), "{result}")?;
    }
    Ok(())
}

async fn run(http: &Http, browser: &Browser, url: &Url, order: &Value) -> Result<Value, (Url, NoResponse)> {
    let who = if order["who"] == "katik" { Identity::Katik } else { Identity::Chrome };
    let until = Instant::now() + Duration::from_millis(order["within"].as_u64().unwrap_or(20_000));
    let mut cookies = Cookies::default();
    let document = document::fetch(http, who, url, &mut cookies, until).await?;
    let fetched = Instant::now();
    let mut reads = Vec::new();
    let page = browser
        .render(http, who, document, &mut cookies, until, |page| {
            reads.push(fetched.elapsed().as_millis());
            order["need"].as_str().is_some_and(|need| page.html.contains(need))
        })
        .await?;
    let Document { address, response } = page.document;
    let refused: Vec<_> = page.scripts.refused.iter().map(|(url, status)| json!([url.as_str(), status])).collect();
    Ok(json!({
        "address": address.as_str(),
        "status": response.status,
        "sent": String::from_utf8_lossy(&response.body[..response.body.len().min(4096)]),
        "html": page.html,
        "refused": refused,
        "cookies": cookies.all().iter().map(|cookie| [&cookie.name, &cookie.value]).collect::<Vec<_>>(),
        "reads": reads,
        "ms": fetched.elapsed().as_millis(),
    }))
}

fn failed(address: &Url, problem: &NoResponse) -> Value {
    let (kind, why) = match problem {
        NoResponse::Site(silence) => ("silence", format!("{silence:?}")),
        NoResponse::Blocked(what) => ("blocked", what.unmarked().to_owned()),
        NoResponse::Katik(why) => ("katik", why.clone()),
    };
    json!({ "address": address.as_str(), kind: why })
}
