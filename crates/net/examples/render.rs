//! Opens pages in the browser, for checks that watch what a site sees and what a caller gets.

use katik_core::{judge::Rest, route::Identity};
use katik_net::{
    browser::Browser,
    cookies::Cookies,
    document::{self, Document, NoDocument},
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
        let result = result.await?.unwrap_or_else(|missing| failed(&missing));
        writeln!(io::stdout(), "{result}")?;
    }
    Ok(())
}

async fn run(http: &Http, browser: &Browser, url: &Url, order: &Value) -> Result<Value, NoDocument> {
    let who = if order["who"] == "katik" { Identity::Katik } else { Identity::Chrome };
    let until = Instant::now() + Duration::from_millis(order["within"].as_u64().unwrap_or(20_000));
    let mut cookies = Cookies::default();
    let document = document::fetch(http, who, url, &mut cookies, until).await?;
    let fetched = Instant::now();
    let mut reads = Vec::new();
    let page = browser
        .render(http, who, document, &mut cookies, until, |page| {
            reads.push(fetched.elapsed().as_millis());
            let is_there = order["need"].as_str().is_some_and(|need| page.html.contains(need));
            if is_there { Rest::Nothing } else { Rest::Content }
        })
        .await?;
    let Document { final_url, response } = page.document;
    let refused = page.scripts.refused.iter().map(|refusal| json!([refusal.address.as_str(), refusal.status]));
    let refused: Vec<_> = refused.collect();
    Ok(json!({
        "address": final_url.as_str(),
        "status": response.status,
        "sent": String::from_utf8_lossy(&response.body[..response.body.len().min(4096)]),
        "html": page.html,
        "refused": refused,
        "cookies": cookies,
        "reads": reads,
        "ms": fetched.elapsed().as_millis(),
    }))
}

fn failed(NoDocument { final_url, why }: &NoDocument) -> Value {
    let (kind, why) = match why {
        NoResponse::Site(silence) => ("silence", format!("{silence:?}")),
        NoResponse::Unrendered(why) => ("unrendered", (*why).to_owned()),
        NoResponse::Blocked(what) => ("blocked", what.unmarked().to_owned()),
        NoResponse::Katik(why) => ("katik", why.clone()),
    };
    json!({ "address": final_url.as_str(), kind: why })
}
