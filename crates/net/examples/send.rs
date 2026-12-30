//! Sends requests, for checks that watch what a site sees.

use katik_core::{judge::Silence, route::Identity};
use katik_net::{
    cookies::Cookies,
    document::{self, NoDocument},
    http::{Http, NoResponse, Purpose, Request, Response},
};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Write},
    sync::Arc,
    time::Duration,
};
use tokio::time::{Instant, sleep};
use url::Url;

#[tokio::main]
async fn main() -> io::Result<()> {
    let http = Arc::new(Http::new().map_err(io::Error::other)?);
    let mut running = Vec::new();
    for line in io::stdin().lock().lines() {
        let order: Value = serde_json::from_str(&line?)?;
        let http = http.clone();
        running.push(tokio::spawn(async move { run(&http, &order).await }));
    }
    let mut out = io::stdout().lock();
    for result in running {
        writeln!(out, "{}", result.await?.map_err(io::Error::other)?)?;
    }
    Ok(())
}

async fn run(http: &Http, order: &Value) -> Result<Value, String> {
    let text = |name: &str| order[name].as_str().map(str::to_owned);
    let millis = |name: &str| order[name].as_u64().map(Duration::from_millis);
    let url = |name: &str| text(name).map(|url| Url::parse(&url).map_err(|e| format!("{name}: {e}"))).transpose();
    let address = url("url")?.ok_or("url is missing")?;
    let method = text("method").unwrap_or("GET".into()).parse().map_err(|e| format!("method: {e}"))?;
    let who = if text("who").as_deref() == Some("katik") { Identity::Katik } else { Identity::Chrome };
    if let Some(wait) = millis("after") {
        sleep(wait).await;
    }
    let started = Instant::now();
    let until = started + millis("within").unwrap_or(Duration::from_secs(20));

    let work = async {
        if order["follow"] == true {
            let mut cookies = Cookies::default();
            let result = document::fetch(http, who, &address, &mut cookies, until).await;
            return match result {
                Ok(document) => described(&document.final_url, Ok(document.response)),
                Err(NoDocument { final_url, why }) => described(&final_url, Err(why)),
            };
        }
        let request = Request {
            method,
            url: address.clone(),
            purpose: if order["purpose"] == "data" { Purpose::Data } else { Purpose::Document },
            page: url("page").ok().flatten(),
            headers: Vec::new(),
            body: text("body").unwrap_or_default().into_bytes(),
            goes_on: Arc::default(),
        };
        described(&address, http.send(who, request, until).await)
    };
    let mut result = match millis("drop") {
        Some(patience) => tokio::time::timeout(patience, work).await.unwrap_or(json!({"dropped": true})),
        None => work.await,
    };
    result["ms"] = json!(started.elapsed().as_millis());
    Ok(result)
}

fn described(address: &Url, result: Result<Response, NoResponse>) -> Value {
    let mut described = match result {
        Ok(Response { status, headers, body, end }) => json!({
            "status": status,
            "headers": headers.0,
            "length": body.len(),
            "start": String::from_utf8_lossy(&body[..body.len().min(4096)]),
            "end": format!("{end:?}"),
        }),
        Err(NoResponse::Site(Silence::Unreachable(why))) => json!({"unreachable": why}),
        Err(NoResponse::Site(silence)) => json!({"silence": format!("{silence:?}")}),
        Err(NoResponse::Blocked(what)) => json!({"blocked": what.unmarked()}),
        Err(NoResponse::Katik(why)) => json!({"katik": why}),
        Err(NoResponse::Unrendered(why)) => json!({"unrendered": why}),
    };
    described["address"] = json!(address.as_str());
    described
}
