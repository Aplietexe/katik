//! Short copies of real pages, read and then judged.

use super::*;
use katik_core::{
    judge::{Arrival, Body, End, Finding, Headers, Scripts, judge},
    verdict::Failure,
};
use proptest::{
    prelude::*,
    sample::{select, subsequence},
};

/// Each test changes what matters to it.
#[derive(Clone, Copy, Debug)]
struct Visit<'a> {
    requested: &'a str,
    /// After redirects.
    address: &'a str,
    status: u16,
    headers: &'a [(&'a str, &'a str)],
    end: End,
    browser: Option<&'a Scripts>,
    html: &'a str,
}

const LOG: &str = "https://ferry.example/log/winter-crossings-1936";
const HOME: &str = "https://ferry.example/";
const VISIT: Visit<'_> =
    Visit { requested: LOG, address: LOG, status: 200, headers: &[], end: End::Complete, browser: None, html: "" };
const RENDERED: Scripts = Scripts { refused: Vec::new() };

impl Visit<'_> {
    fn judge(&self) -> Finding {
        let [requested, address] = [self.requested, self.address].map(|address| Url::parse(address).unwrap());
        let headers = self.headers.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())).collect();
        let page = Html::parse(self.html).facts(&address);
        judge(&Arrival {
            requested: &requested,
            address: &address,
            status: self.status,
            headers: &Headers(headers),
            end: self.end,
            browser: self.browser,
            body: Body::Html(&page),
        })
    }

    /// Such as "Check Client, other identity, scripts".
    fn verdict(&self) -> String {
        match self.judge() {
            Finding::Readable { paywall: false } => "readable".to_owned(),
            Finding::Readable { paywall: true } => "readable, paywall".to_owned(),
            Finding::Failed(Failure::Site { reason, cause, .. }, hope) => {
                let other = if hope.other_identity { ", other identity" } else { "" };
                let scripts = if hope.scripts { ", scripts" } else { "" };
                format!("{reason:?} {cause:?}{other}{scripts}")
            }
            Finding::Failed(Failure::Katik(problem), _) => problem,
        }
    }

    #[track_caller]
    fn check(&self, expected: &str) {
        assert_eq!(self.verdict(), expected, "\n{self:?}");
    }
}

#[track_caller]
fn check(html: &str, expected: &str) {
    Visit { html, ..VISIT }.check(expected);
}

const PARAGRAPHS: [&str; 6] = [
    "The ferry to Marrow Island left the north pier at six every morning of that winter, except for nine days in \
     January when the harbor froze. The crew wrote down every crossing, and the library keeps all 41 volumes.",
    "Each entry gives the time of departure, the wind, the number of passengers and anything unusual. Ida Strand \
     wrote most of them. Her notes are short, but she never left out a whale, a storm or a lost hat.",
    "On 9 January the ice reached the breakwater. Strand turned back after half a mile and tried again at noon with \
     two men on the bow, who broke the floes with oars. They landed the mail and 14 passengers before dark.",
    "The next entry is from 18 January. In between, the islanders walked across, and the postmaster charged a penny \
     for every letter he carried on foot. The log calls him a man who had taken a liking to the job.",
    "February brought fog. The crew steered by the bell on the breakwater and by the smell of the cannery, and three \
     crossings took more than four hours. Nobody was hurt, although a crate of hens went overboard.",
    "By March the ferry carried seed potatoes, two pianos and the new teacher. Strand noted that the teacher could \
     name every bird they passed, and that the pianos were badly tied. One is still played at the school.",
];

fn article(paragraphs: usize) -> String {
    let text: String = PARAGRAPHS.iter().cycle().take(paragraphs).map(|text| format!("<p>{text}</p>")).collect();
    format!("<title>Winter crossings, 1936</title><h1>Winter crossings</h1>{text}")
}

/// How sites tell search engines that readers pay for an article, or for the part that a selector names.
const PAID: &str =
    r#"<script type="application/ld+json">{"@type": "NewsArticle", "isAccessibleForFree": false}</script>"#;
const PAID_PART: &str = r#"<script type="application/ld+json">{"@type": "NewsArticle", "isAccessibleForFree": "False",
    "hasPart": {"@type": "WebPageElement", "isAccessibleForFree": "False", "cssSelector": ".rest"}}</script>"#;

const ANUBIS: &str = r#"<title>Making sure you're not a bot!</title>
<script id="anubis_challenge" type="application/json">{"rules":{"algorithm":"fast","difficulty":5}}</script>
<main><h1>Making sure you're not a bot!</h1><p id="status">Loading...</p>
<script type="module" src="/.within.website/x/cmd/anubis/static/js/main.mjs"></script>
<details><summary>Why am I seeing this?</summary><p>You are seeing this because the administrator of this website has
set up Anubis to protect the server against AI companies aggressively scraping websites.</p></details></main>"#;

const BLOCKED: &str = "<title>Attention Required! | Cloudflare</title><h1>Sorry, you have been blocked</h1>
<h2>You are unable to access ferry.example</h2><h2>Why have I been blocked?</h2><p>This website is using a security
service to protect itself from online attacks.</p><p>Cloudflare Ray ID: 8f1a2b3c4d5e6f70</p>";

#[test]
fn checks() {
    let refused = |html| Visit { status: 403, html, ..VISIT };
    check(ANUBIS, "Check Client, other identity, scripts");
    // The code of a check, without a word.
    check(
        "<script>document.cookie='probe=1;path=/';location.reload()</script>",
        "Check Client, other identity, scripts",
    );
    check(
        "<meta name=robots content=noindex><script src='/_Incapsula_Resource?SWJIYLWA=719d34d3'></script>",
        "Check Client, other identity, scripts",
    );
    let verify = "https://ferry.example/challenge?destination=%2Flog%2Fwinter-crossings-1936";
    Visit { address: verify, html: "<title>Verifying connection</title><script src=/v.js></script>", ..VISIT }
        .check("Check Client, other identity, scripts");
    // These never cleared by themselves.
    Visit {
        headers: &[("cf-mitigated", "challenge")],
        ..refused("<title>Just a moment...</title><script>window._cf_chl_opt={cType:'managed'}</script>")
    }
    .check("Check Client, other identity");
    refused(
        "<title>ferry.example</title><p>Please enable JS and disable any ad blocker</p>
         <script src='https://ct.captcha-delivery.com/c.js'></script>",
    )
    .check("Check Client, other identity");
    refused(
        "<h1>Just a quick check</h1><p>We're checking your connection to prevent automated abuse.</p>
         <div class=cf-turnstile></div><script src='https://challenges.cloudflare.com/turnstile/v0/api.js'></script>",
    )
    .check("Check Client, other identity");
    check(
        "<title>Checking your browser - reCAPTCHA</title><p>Checking your browser before accessing ferry.example...</p>
         <script src='https://www.google.com/recaptcha/enterprise.js'></script>",
        "Check Client, other identity",
    );
    check(
        "<title>DuckDuckGo</title><p>Unfortunately, bots use DuckDuckGo too.</p><p>Please complete the following
         challenge to confirm this search was made by a human.</p><p>Select all squares containing a duck:</p>
         <form action=/anomaly.js></form><script src=/duck.js></script>",
        "Check Client, other identity",
    );
}

#[test]
fn refusals() {
    let refused = |status, html| Visit { status, html, ..VISIT };
    refused(403, "<title>403 Forbidden</title><h1>403 Forbidden</h1><hr>nginx")
        .check("Refused Unclear, other identity");
    refused(403, BLOCKED).check("Refused Client, other identity");
    refused(403, "<title>Access denied</title><p>You are not authorized to access this page.</p>")
        .check("Refused Page");
    refused(429, "<title>Too many requests</title><p>Please slow down.</p>").check("RateLimit Client, other identity");
    refused(429, "<p>The daily quota of this service is used up.</p>").check("RateLimit Page");
    refused(500, "<h1>Internal Server Error</h1>").check("SiteError Page");
    check("<title>Database Error</title><h1>Error establishing a database connection</h1>", "SiteError Page");
    let abroad = "<title>Harbor films</title><p>This film isn't available in your country.</p>
        <p>It can be watched in Canada only.</p>";
    refused(200, abroad).check("Country Place");
    refused(403, abroad).check("Country Place");
}

#[test]
fn accounts_and_payments() {
    let form = "<title>Ferry Museum</title><h1>Welcome back</h1><form><input name=user><input type=password></form>";
    Visit { address: "https://ferry.example/login?next=%2Flog", html: form, ..VISIT }.check("Login Page");
    check("<title>Sign in - Ferry Museum</title><form><input name=user><input type=password></form>", "Login Page");
    Visit { status: 401, html: "<h1>Unauthorized</h1>", ..VISIT }.check("Login Page");
    let members = "<title>Members only</title><p>This page is private. Only members of the club can see it.</p>";
    Visit { status: 403, html: members, ..VISIT }.check("Login Page");

    Visit { status: 402, html: "<h1>Payment required</h1>", ..VISIT }.check("Payment Page");
    let offer = "<p>To read the rest of this article, subscribe for 5 euros a month.</p>";
    check(&format!("{}{offer}", article(6)), "Payment Page");
    check(&format!("{}{offer}<p>{}</p>", article(1), PARAGRAPHS[1]), "Payment Page");
    // A preview can say that something wasn't found.
    check(&format!("<h1>A lost hat</h1><p>It was never found.</p>{offer}"), "Payment Page");
    // Some previews are long.
    check(&format!("{}<p>This post is for paid subscribers</p>", article(70)), "Payment Page");
    let japanese = "<title>冬の渡し船</title><p>港が凍った九日間を除いて、船は毎朝…</p><p>この記事は会員限定です。</p>";
    check(japanese, "Payment Page");

    check(&format!("{PAID}{}", article(3)), "Payment Page");
    // Without a preview, scripts can still load the article.
    let menu = "<a href=/log>Log</a>".repeat(40);
    check(&format!("{PAID}<h1>Winter crossings</h1>{menu}<script src=/main.js></script>"), "Payment Page, scripts");
    // The part that the site sells is missing, or holds only the preview.
    let preview = article(6);
    check(&format!("{PAID_PART}{}<script></script>", article(14)), "Payment Page");
    check(&format!("{PAID_PART}<article class=rest>{preview}</article>"), "Payment Page");
}

#[test]
fn pages_without_the_requested_content() {
    let shell = "<title>Ferry Museum</title><noscript>You need to enable JavaScript to run this app.</noscript>
        <div id=root></div><script src=/static/js/main.js></script>";
    check(shell, "Empty Page, scripts");
    let reader = format!("{}<p>Opening the book…</p><script src=/reader.js></script>", article(2));
    check(&reader, "Empty Page, scripts");
    check("<meta http-equiv=refresh content='0; url=/logs/1936'><p>This page has moved.", "Empty Page, scripts");
    check("", "Empty Unclear");

    let museum = "<title>Ferry Museum</title><h1>Welcome aboard</h1><p>We are open from Tuesday to Sunday. Children
        and members of the crew get in free. Dogs are welcome on the upper deck, except in the restaurant.</p>";
    Visit { address: HOME, html: museum, ..VISIT }.check("Empty Page");
    Visit { requested: "https://ferry.example/?p=1936", address: HOME, html: museum, ..VISIT }.check("Empty Page");
    Visit { requested: "https://ferry.example/plans/engine-room-1936.pdf", html: museum, ..VISIT }.check("Empty Page");
    let search = "https://ferry.example/?s=frozen+harbor";
    Visit { requested: search, address: search, html: museum, ..VISIT }.check("Empty Page");
    let bell = "https://ferry.example/shop/40417/brass-bell";
    let mug = "<link rel=canonical href=/shop/52296/enamel-mug><title>Enamel mug</title><p>Blue, 300 ml, 12 euros.</p>";
    Visit { requested: bell, address: bell, html: mug, ..VISIT }.check("Empty Page");
    check("<title>ferry.example</title><p>The domain ferry.example is for sale. Buy this domain.</p>", "Empty Page");
}

#[test]
fn transfers_that_ended_early() {
    let started = format!("{}<p>The next", article(2));
    let menu = "<title>Winter crossings, 1936</title><a href=/>Home</a> <a href=/log>Log</a> <a href=/visit>Visit</a>";
    for (html, cut, late) in [
        ("<html><head><title>Winter crossings, 1936</title><script>", "Cut Unclear, other identity", "Timeout Unclear"),
        (menu, "Cut Unclear, other identity", "Timeout Unclear"),
        (&started, "readable", "readable"),
    ] {
        Visit { end: End::Cut, html, ..VISIT }.check(cut);
        Visit { end: End::Late, html, ..VISIT }.check(late);
    }
}

#[test]
fn pages_after_their_scripts_ran() {
    let shell = "<title>Ferry Museum</title><p>Menu</p><script src=/static/js/main.js></script>";
    let data = Url::parse("https://ferry.example/api/log/1936").unwrap();
    let [forbidden, limited] = [403, 429].map(|status| Scripts { refused: vec![(data.clone(), status)] });
    for (browser, html, expected) in [
        (&RENDERED, shell, "Empty Page"),
        (&RENDERED, "<title>Winter crossings</title><h1>Winter crossings</h1><p>Loading…</p>", "Empty Page"),
        (&RENDERED, "<title>Winter log</title><p>Winter log</p><p>Please wait while the log loads.</p>", "Empty Page"),
        (
            &RENDERED,
            "<title>Brass bell - Search</title><p>There are no results for brass bell.</p><p>Check your spelling.</p>
             <p>Loading…</p>",
            "readable",
        ),
        (&forbidden, shell, "Refused Unclear, other identity"),
        (&limited, shell, "RateLimit Client, other identity"),
        (&forbidden, &article(4), "readable"),
        (&RENDERED, ANUBIS, "Check Client, other identity"),
    ] {
        Visit { browser: Some(browser), html, ..VISIT }.check(expected);
    }
}

#[test]
fn pages_that_only_look_like_failures() {
    let anubis = "https://github.com/TecharoHQ/anubis";
    let about_checks = format!(
        "<title>GitHub - TecharoHQ/anubis: Weighs the soul of incoming HTTP requests to stop AI crawlers</title>
         <h1>Anubis</h1><p>Anubis asks a browser to solve a small challenge before it shows the page. Visitors read
         \"Making sure you're not a bot!\" while it checks the connection, and most of them never need a CAPTCHA.</p>
         <p>Add this line to verify that a visitor is human.</p>{}",
        article(4)
    );
    Visit { requested: anubis, address: anubis, html: &about_checks, ..VISIT }.check("readable");

    let missing = "<title>Page not found - Ferry Museum</title><h1>We couldn't find that page</h1>";
    let akamai = [("server", "AkamaiGHost"), ("set-cookie", "_abck=A1B2C3~-1~YAAQ; Domain=.ferry.example")];
    Visit { status: 404, headers: &akamai, html: missing, ..VISIT }.check("readable");
    Visit { address: HOME, html: missing, ..VISIT }.check("readable");

    let short = "https://heeeeeeeey.com/";
    Visit { requested: short, address: short, html: "<title>heeeeeeeey</title><b>heeeeeeeey</b>", ..VISIT }
        .check("readable");

    let login = "https://ferry.example/join/login-popup/";
    let form = "<title>Log in</title><h1>Log in</h1><p>Welcome back to the crew.</p><input type=password>";
    Visit { requested: login, address: login, html: form, ..VISIT }.check("readable");

    let dialog = "<div role=dialog><p>Before you continue, choose how we may use your data.</p></div>";
    check(&format!("{dialog}<div aria-hidden=true>{}</div><script></script>", article(4)), "readable");
    check(
        "<title>One Moment in Time - Whitney Houston</title><p>Released in 1988 for the Olympic Games.</p>",
        "readable",
    );
    check("<title>Map of the harbor</title><img src=map.png>", "readable");
    check("<title>Tide tables</title><frameset><frame src=/menu><frame src=/tides></frameset>", "readable");
    let japanese = "<title>冬の渡し船</title><h1>冬の渡し船</h1><p>港が凍った九日間を除いて、船は毎朝六時に出た。</p>";
    check(japanese, "readable");

    Visit { headers: &[("memento-datetime", "Tue, 24 Mar 2026 10:15:00 GMT")], html: ANUBIS, ..VISIT }
        .check("readable");
}

#[test]
fn articles_sent_in_full_behind_a_payment_notice() {
    let offer = "<p>To read the rest of this article, subscribe for 5 euros a month.</p>";
    let [preview, all] = [article(1), article(14)];
    check(&format!("{PAID}{all}"), "readable, paywall");
    check(&format!("{PAID_PART}{preview}<div class=rest>{all}</div>"), "readable, paywall");
    check(&format!("{preview}{offer}<div style='display: none'>{all}</div>"), "readable, paywall");
    let data = format!(
        r#"<script type="application/ld+json">{{"articleBody": "{}"}}</script>"#,
        PARAGRAPHS.concat().repeat(2)
    );
    check(&format!("{data}{preview}{offer}"), "readable, paywall");
    check(&format!("{preview}{offer}{}", article(70)), "readable, paywall");
}

#[test]
fn what_a_failure_tells() {
    let told = |visit: Visit<'_>| match visit.judge() {
        Finding::Failed(Failure::Site { evidence, by, retry_after, open_from, .. }, _) => {
            let [quote, retry_after, open_from] = [evidence.quote, retry_after, open_from]
                .map(|text| text.map_or(String::new(), |text| text.unmarked().to_owned()));
            format!(
                "{:?}: {} {quote} | {} | {retry_after} | {open_from}",
                evidence.stage,
                evidence.finding,
                by.unwrap_or_default()
            )
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(
        told(Visit { status: 403, html: BLOCKED, ..VISIT }),
        "Document: The site says it blocked this visitor. Sorry, you have been blocked | Cloudflare |  | "
    );
    assert_eq!(
        told(Visit { status: 429, headers: &[("retry-after", "120")], html: "<h1>Slow down</h1>", ..VISIT }),
        "Headers: The site limits requests. Slow down |  | 120 | "
    );
    let abroad = "<title>Harbor films</title><p>This film isn't available in your country.</p>
        <p>It can be watched in Canada only.</p>";
    assert_eq!(
        told(Visit { browser: Some(&RENDERED), html: abroad, ..VISIT }),
        "Rendered: The site says it doesn't serve this country. This film isn't available in your country. |  |  | Canada"
    );
    let login = "https://ferry.example/login?next=%2Flog";
    assert_eq!(
        told(Visit { address: login, html: "<h1>Welcome back</h1>", ..VISIT }),
        format!("Redirect: The site sent the visit to a sign-in page. {login} |  |  | ")
    );
}

/// What check providers and CAPTCHAs leave on pages that anybody can read.
const TRACES: [&str; 11] = [
    "<script>(function(){var a=document.createElement('script');a.src='/cdn-cgi/challenge-platform/scripts/jsd/main.js';
     document.head.appendChild(a)})()</script>",
    "<script src='/_Incapsula_Resource?SWJIYLWA=719d34d31c8e3a6e6fffd425f7e032f3&ns=1&cb=1037685241' async></script>",
    "<script src='/_fs-ch-1T1wmsGaOgGaSxcX/assets/script.js'></script>",
    "<script src='/.bunny-shield/bd/bunnyprint.js'></script>",
    "<script src='https://js.datadome.co/tags.js'></script>",
    "<script src='https://client.px-cloud.net/PXa1b2c3/main.min.js'></script>",
    "<script src='/149e9513-01fa-4fb0-aad4-566afd725d1b/2d206a39-8ed7-437e-a3be-862e0f06eea3/p.js'></script>",
    "<script src='/TSPD/08e3f2a1bcab2000?type=9'></script>",
    "<form action=/comment><p>CAPTCHA</p><p>This question is for testing whether or not you are a human visitor and to
     prevent automated spam submissions.</p><div class=g-recaptcha></div></form>
     <script src='https://www.google.com/recaptcha/api.js'></script>",
    "<form action=/newsletter><p>Subscribe to our newsletter</p><div class=h-captcha></div></form>
     <script src='https://js.hcaptcha.com/1/api.js'></script>",
    "<div class=cf-turnstile></div><script src='https://challenges.cloudflare.com/turnstile/v0/api.js'></script>",
];

const TRACE_HEADERS: [(&str, &str); 8] = [
    ("server", "cloudflare"),
    ("server", "AkamaiGHost"),
    ("x-datadome", "protected"),
    ("x-iinfo", "14-52406197-0 0NNN RT(1766563200000 0) q(0 -1 -1 -1) r(0 -1)"),
    ("set-cookie", "__cf_bm=5Xk1; path=/; HttpOnly"),
    ("set-cookie", "_abck=A1B2C3~-1~YAAQ; path=/"),
    ("set-cookie", "incap_ses_1226_2851=Q0r5; path=/"),
    ("set-cookie", "datadome=3xAmPl3; path=/"),
];

/// Pages around an article, which is missing between the two parts.
const FRAMES: [(Visit<'_>, &str, &str); 17] = {
    const OFFER: &str = "<p>To read the rest of this article, subscribe for 5 euros a month.</p>";
    const SCRIPT: &str = "<script src=/main.js></script>";
    const SEARCH: &str = "https://ferry.example/?s=frozen+harbor";
    [
        (VISIT, "", ""),
        (VISIT, "<title>Winter crossings, 1936</title>", SCRIPT),
        (VISIT, "<p>Opening the book…</p>", SCRIPT),
        (VISIT, "", OFFER),
        (VISIT, OFFER, ""),
        (VISIT, "<p>A brass bell is the pride of the museum, and visitors may ring it at noon.</p>", OFFER),
        (VISIT, "<div hidden>", "</div><p>To read the rest of this article, subscribe for 5 euros a month.</p>"),
        (VISIT, PAID, ""),
        (VISIT, PAID_PART, ""),
        (VISIT, "<div class=rest>", PAID_PART),
        (Visit { status: 403, ..VISIT }, "<title>Winter crossings, 1936</title>", ""),
        (Visit { status: 404, ..VISIT }, "", SCRIPT),
        (Visit { status: 500, ..VISIT }, "<title>Winter crossings, 1936</title>", ""),
        (Visit { end: End::Cut, ..VISIT }, "<a href=/>Home</a> <a href=/log>Log</a>", ""),
        (Visit { browser: Some(&RENDERED), ..VISIT }, "<title>Ferry Museum</title>", SCRIPT),
        (Visit { address: HOME, ..VISIT }, "<title>Ferry Museum</title>", ""),
        (Visit { requested: SEARCH, address: SEARCH, ..VISIT }, "<title>Ferry Museum</title>", ""),
    ]
};

proptest! {
    #[test]
    fn traces_of_checks_change_nothing(
        traces in subsequence(&TRACES[..], 0..=TRACES.len()),
        headers in subsequence(&TRACE_HEADERS[..], 0..=TRACE_HEADERS.len()),
        first in any::<bool>(),
        (status, page) in select(vec![
            (200, article(8)),
            (200, format!("{}<p>To read the rest of this article, subscribe for 5 euros a month.</p>", article(8))),
            (404, "<title>Page not found</title><h1>We couldn't find that page</h1><p>Try the log instead.</p>".to_owned()),
        ]),
    ) {
        let traces = traces.concat();
        let html = if first { format!("{traces}{page}") } else { format!("{page}{traces}") };
        let plain = Visit { status, html: &page, ..VISIT };
        prop_assert_eq!(Visit { headers: &headers, html: &html, ..plain }.verdict(), plain.verdict());
    }

    #[test]
    fn less_text_never_makes_a_page_readable(
        (frame, before, after) in select(&FRAMES[..]),
        kept in prop::collection::vec((any::<bool>(), any::<bool>()), 0..80),
    ) {
        let with = |keep: &dyn Fn(&(bool, bool)) -> bool| {
            let paragraphs = kept.iter().zip(PARAGRAPHS.iter().cycle()).filter(|(kept, _)| keep(kept));
            let text: String = paragraphs.map(|(_, text)| format!("<p>{text}</p>")).collect();
            Visit { html: &format!("{before}{text}{after}"), ..frame }.verdict()
        };
        let (more, less) = (with(&|(more, _)| *more), with(&|(more, less)| *more && *less));
        prop_assert!(more.starts_with("readable") || !less.starts_with("readable"), "{more} became {less}");
    }
}
