//! Short copies of real pages, read and then judged.

use super::*;
use katik_core::{
    judge::{Arrival, Body, End, Finding, Headers, Refusal, Scripts, judge},
    verdict::Failure,
};
use proptest::{
    prelude::*,
    sample::{select, subsequence},
};
use url::Url;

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
    was_blocked: bool,
    html: &'a str,
}

const LOG: &str = "https://ferry.example/log/winter-crossings-1936";
const HOME: &str = "https://ferry.example/";
const VISIT: Visit<'_> = Visit {
    requested: LOG,
    address: LOG,
    status: 200,
    headers: &[],
    end: End::Complete,
    browser: None,
    was_blocked: false,
    html: "",
};
const RENDERED: Scripts = Scripts { refused: Vec::new() };

impl Visit<'_> {
    fn judge(&self) -> Finding {
        let [requested, address] = [self.requested, self.address].map(|address| Url::parse(address).unwrap());
        let headers = self.headers.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())).collect();
        let page = Html::parse(self.html).facts();
        judge(&Arrival {
            requested: &requested,
            address: &address,
            status: self.status,
            headers: &Headers(headers),
            end: self.end,
            browser: self.browser,
            was_blocked: self.was_blocked,
            body: Body::Html(&page),
        })
    }

    /// Such as "Blocked, other identity, scripts".
    fn verdict(&self) -> String {
        match self.judge() {
            Finding::Readable { scripts } => (if scripts { "readable, scripts" } else { "readable" }).to_owned(),
            Finding::Failed(Failure::Site { reason, .. }, hope) => {
                let other = if hope.other_identity { ", other identity" } else { "" };
                let scripts = if hope.scripts { ", scripts" } else { "" };
                format!("{reason:?}{other}{scripts}")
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

/// The whole article as sites give it to search engines.
fn article_in_data() -> String {
    let text = PARAGRAPHS.concat().repeat(2);
    format!(r#"<script type="application/ld+json">{{"@type": "NewsArticle", "articleBody": "{text}"}}</script>"#)
}

const ANUBIS: &str = r#"<title>Making sure you're not a bot!</title>
<script id="anubis_challenge" type="application/json">{"rules":{"algorithm":"fast","difficulty":5}}</script>
<main><h1>Making sure you're not a bot!</h1><p id="status">Loading...</p>
<script type="module" src="/.within.website/x/cmd/anubis/static/js/main.mjs"></script>
<details><summary>Why am I seeing this?</summary><p>You are seeing this because the administrator of this website has
set up Anubis to protect the server against AI companies aggressively scraping websites.</p></details></main>"#;

const SIGN_IN: &str = "<title>Ferry Museum</title><h1>Sign in to continue</h1>
<form><input name=user><input type=password></form>";

const BLOCKED: &str = "<title>Attention Required! | Cloudflare</title><h1>Sorry, you have been blocked</h1>
<h2>You are unable to access ferry.example</h2><h2>Why have I been blocked?</h2><p>This website is using a security
service to protect itself from online attacks.</p><p>Cloudflare Ray ID: 8f1a2b3c4d5e6f70</p>";

#[test]
fn checks() {
    let refused = |html| Visit { status: 403, html, ..VISIT };
    check(ANUBIS, "Blocked, other identity, scripts");
    // The code of a check, without a word.
    check("<script>document.cookie='probe=1;path=/';location.reload()</script>", "Blocked, other identity, scripts");
    check(
        "<meta name=robots content=noindex><script src='/_Incapsula_Resource?SWJIYLWA=719d34d3'></script>",
        "Blocked, other identity, scripts",
    );
    let verify = "https://ferry.example/challenge?destination=%2Flog%2Fwinter-crossings-1936";
    Visit { address: verify, html: "<title>Verifying connection</title><script src=/v.js></script>", ..VISIT }
        .check("Blocked, other identity, scripts");
    // These never cleared by themselves.
    Visit {
        headers: &[("cf-mitigated", "challenge")],
        ..refused("<title>Just a moment...</title><script>window._cf_chl_opt={cType:'managed'}</script>")
    }
    .check("Blocked, other identity");
    refused(
        "<title>ferry.example</title><p>Please enable JS and disable any ad blocker</p>
         <script src='https://ct.captcha-delivery.com/c.js'></script>",
    )
    .check("Blocked, other identity");
    refused(
        "<h1>Just a quick check</h1><p>We're checking your connection to prevent automated abuse.</p>
         <div class=cf-turnstile></div><script src='https://challenges.cloudflare.com/turnstile/v0/api.js'></script>",
    )
    .check("Blocked, other identity");
    check(
        "<title>Checking your browser - reCAPTCHA</title><p>Checking your browser before accessing ferry.example...</p>
         <script src='https://www.google.com/recaptcha/enterprise.js'></script>",
        "Blocked, other identity",
    );
    check(
        "<title>DuckDuckGo</title><p>Unfortunately, bots use DuckDuckGo too.</p><p>Please complete the following
         challenge to confirm this search was made by a human.</p><p>Select all squares containing a duck:</p>
         <form action=/anomaly.js></form><script src=/duck.js></script>",
        "Blocked, other identity",
    );
    check(
        "<title>Amazon.com.br</title><h4>Clique no botão abaixo para continuar comprando</h4>
         <form action=/errors_page/validateCaptcha><button>Continuar comprando</button></form>",
        "Blocked, other identity",
    );
}

#[test]
fn refusals() {
    fn refused(status: u16, html: &str) -> Visit<'_> {
        Visit { status, html, ..VISIT }
    }
    refused(403, "<title>403 Forbidden</title><h1>403 Forbidden</h1><hr>nginx").check("Blocked, other identity");
    refused(403, BLOCKED).check("Blocked, other identity");
    // Cloudflare and Akamai also serve what the site itself refuses.
    let code = "<script>var u='/cdn-cgi/challenge-platform/scripts/jsd/main.js?ray=a6eee7ffebca5676'</script>";
    refused(403, &format!("<title>403 Forbidden</title><h1>403 Forbidden</h1>{code}")).check("Blocked, other identity");
    let error = "<title>Error</title><h1>An error occurred while processing your request.</h1>Reference #97.2d7a1cb8";
    Visit { headers: &[("server", "AkamaiGHost")], ..refused(403, error) }.check("Blocked, other identity");
    refused(429, "<title>Too many requests</title><p>Please slow down.</p>").check("Blocked, other identity");
    let error = refused(503, "<title>Service unavailable</title><h1>Try again later.</h1>");
    error.check("readable");
    // The site may turn away Katik's own name this way, after a check turned away Chrome.
    Visit { was_blocked: true, ..error }.check("Blocked, other identity");
    // Everybody gets this form when the status is 200. Quora shows it only to visitors that it takes for bots.
    refused(403, SIGN_IN).check("Blocked, other identity");
    // The title only repeats the number from the address.
    let issue = "https://ferry.example/issues/1936";
    let denied = "<title>[1936] - Ferry</title><h1>Issue 1936</h1><p>Access is denied to this issue.</p>";
    Visit { requested: issue, address: issue, html: denied, ..VISIT }.check("Blocked, other identity");
    let rules = article(14).replace("Winter crossings", "Reading room");
    refused(403, &rules).check("Blocked, other identity");
    let abroad = "<title>Harbor films</title><p>This film isn't available in your country.</p>
        <p>It can be watched in Canada only.</p>";
    refused(200, abroad).check("Blocked, other identity");
    refused(451, abroad).check("Blocked, other identity");
}

#[test]
fn what_everybody_gets_is_the_page() {
    let login = "https://ferry.example/login?next=%2Flog";
    let offer = format!("{}<p>To read the rest of this article, subscribe for 5 euros a month.</p>", article(6));
    let works = "<title>Ferry Museum</title><h1>We are rebuilding the upper deck</h1><p>Come back in April.</p>";
    let countries = "<title>Ferry Museum</title><h1>Choose your country.</h1><p>Canada</p><p>Peru</p>";
    for (address, status, html) in [
        (login, 200, SIGN_IN),
        (LOG, 200, &offer),
        (LOG, 200, countries),
        (LOG, 404, "<title>Page not found</title>"),
        (LOG, 500, "<h1>Internal Server Error</h1>"),
        (LOG, 503, works),
    ] {
        Visit { address, status, html, ..VISIT }.check("readable");
    }
}

#[test]
fn pages_that_hold_nothing_yet() {
    let shell = "<title>Ferry Museum</title><noscript>You need to enable JavaScript to run this app.</noscript>
        <div id=root></div><script src=/static/js/main.js></script>";
    check(shell, "Empty, scripts");
    Visit { status: 404, html: shell, ..VISIT }.check("Empty, scripts");
    let crossings = "<title>404 crossings of the harbor</title><div id=root></div><script src=/main.js></script>";
    check(crossings, "Empty, scripts");
    Visit { browser: Some(&RENDERED), html: crossings, ..VISIT }.check("Empty, scripts");
    let gone = "<title>Ferry Museum</title><p>Page not found</p><script src=/main.js></script>";
    check(gone, "Empty, scripts");
    Visit { status: 404, html: gone, ..VISIT }.check("readable");
    Visit { browser: Some(&RENDERED), html: gone, ..VISIT }.check("readable");
    let picture = "<title>Page not found</title><img src=/dog.png alt='Our dog'><script src=/main.js></script>";
    check(picture, "Empty, scripts");
    Visit { status: 404, html: picture, ..VISIT }.check("readable");
    let topic = "https://ferry.example/forum/index.php?/topic/1936-letters-from-the-crossings/";
    Visit { requested: topic, address: topic, html: shell, ..VISIT }.check("Empty, scripts");
    let consent =
        "<div id=cookie-banner><p>We and our partners store cookies on your device to keep the site running, to
        count visits and to show you exhibitions that you may like. You can accept all of them, reject all of them or
        choose for yourself. You can change your mind at any time on the page about our data policy.</p></div>";
    let menu = "<nav><p>The museum, its ships, the harbor library and the log of the ferry to Marrow Island</p>
        <p>Opening hours, tickets, guided tours, school visits and how to reach us by bus or on foot</p>
        <p>Friends of the museum, volunteers, donations, the newsletter and the shop on the upper deck</p></nav>";
    // What scripts leave as it was is the page, except for a notice.
    for (around, in_the_end) in [(consent, "Empty, scripts"), (menu, "readable, scripts")] {
        let html = &format!("{around}{shell}");
        check(html, "Empty, scripts");
        Visit { browser: Some(&RENDERED), html, ..VISIT }.check(in_the_end);
    }
    check("<title>Tide tables</title><p>Tide tables of the north pier</p><script></script>", "Empty, scripts");
    let table = format!("<p>{{{{ log.count | number }}}} crossings</p>{}<script src=/main.js></script>", article(14));
    check(&table, "Empty, scripts");
    Visit { browser: Some(&RENDERED), html: &table, ..VISIT }.check("readable");
    let working =
        "<title>Notebooks</title><p>This notebook takes long to render. The page reloads in a few seconds.</p>";
    Visit { status: 202, html: working, ..VISIT }.check("Blocked, other identity, scripts");
    let moved = "<meta http-equiv=refresh content='3; url=/logs/1936'><p>This page has moved to a new address. If your
        browser doesn't take you there within a few seconds, please follow the link on the left.</p>";
    check(moved, "Empty, scripts");
    Visit { browser: Some(&RENDERED), html: moved, ..VISIT }.check("Empty, scripts");
    check("", "Empty, other identity");

    let game = "<title>Marrow Island</title><p>This game needs 3D graphics. Your browser couldn't start WebGL.</p>";
    Visit { browser: Some(&RENDERED), html: game, ..VISIT }.check("Empty");
}

#[test]
fn a_page_can_be_about_anything() {
    let museum = "<title>Ferry Museum</title><h1>Welcome aboard</h1><p>The museum is open from Tuesday to Sunday.</p>";
    let sale = "<title>ferry.example</title><p>The domain ferry.example is for sale. Buy this domain.</p>";
    for (address, html) in [(LOG, museum), (HOME, museum), (LOG, sale), (HOME, sale)] {
        Visit { address, html, ..VISIT }.check("readable");
    }
}

#[test]
fn addresses_that_only_scripts_can_serve() {
    let manual = format!("{}<script src=/search.js></script>", article(8));
    let found = format!("{manual}<input name=search value=Ice>");
    let marked = format!("<a name=été></a><h2 id=tides>Tides</h2>{manual}");
    for (search, browser, html, expected) in [
        ("search=ice", None, &manual, "readable, scripts"),
        ("q=C", None, &manual, "readable, scripts"),
        ("q=ice9", None, &manual, "readable, scripts"),
        ("q=404", None, &manual, "readable, scripts"),
        ("q=()", None, &manual, "readable, scripts"),
        ("q=+", None, &manual, "readable"),
        // The title has both words anyway.
        ("q=cross", None, &manual, "readable, scripts"),
        ("q=winter", None, &manual, "readable, scripts"),
        ("q=crossings", None, &manual, "readable"),
        ("search=ice", None, &found, "readable"),
        ("s=eels", None, &manual, "readable, scripts"),
        // Where a visitor comes from, and a session.
        ("s=r", None, &manual, "readable"),
        ("s=20", None, &manual, "readable"),
        ("s=823889b656928620d2e9aa37eb4e0940", None, &manual, "readable"),
        ("v=2#ice", None, &marked, "readable, scripts"),
        ("v=2#tides", None, &marked, "readable"),
        ("v=2#%C3%A9t%C3%A9", None, &marked, "readable"),
        ("v=2#:~:text=ice", None, &marked, "readable"),
        ("v=2#ice", Some(&RENDERED), &marked, "readable"),
        ("q=ice", Some(&RENDERED), &manual, "readable"),
        ("q=C", Some(&RENDERED), &manual, "readable"),
        ("q=404", Some(&RENDERED), &manual, "readable"),
        ("q=()", Some(&RENDERED), &manual, "readable"),
        ("q=the+eels", Some(&RENDERED), &manual, "readable, scripts"),
        ("q=ice9", Some(&RENDERED), &manual, "readable, scripts"),
    ] {
        let address = &format!("https://ferry.example/manual/winter?{search}");
        Visit { requested: address, address, browser, html, ..VISIT }.check(expected);
    }
}

#[test]
fn a_short_page_gets_a_second_look_with_scripts() {
    let poem = "<title>The harbor</title><p>The harbor froze, and the bell rang for no one.</p><script></script>";
    check(poem, "readable, scripts");
    for hidden in ["<p class=gl-hidden>", "<p inert>"] {
        check(&poem.replace("<p>", hidden), "Empty, scripts");
    }
    let short = format!("{}<script src=/main.js></script>", article(3));
    check(&short, "readable, scripts");
    check(&format!("{short}<div hidden>{}</div>", article(8)), "readable, scripts");
    check(&format!("{short}{}", article_in_data()), "readable");
    Visit { browser: Some(&RENDERED), html: &short, ..VISIT }.check("readable");
    Visit { status: 404, html: &short, ..VISIT }.check("readable");
    check(&format!("{}<script src=/main.js></script>", article(8)), "readable");
}

#[test]
fn transfers_that_ended_early() {
    let started = format!("{}<p>The next", article(2));
    let menu = "<title>Winter crossings, 1936</title><a href=/>Home</a> <a href=/log>Log</a> <a href=/visit>Visit</a>";
    for (html, cut, late) in [
        ("<html><head><title>Winter crossings, 1936</title><script>", "Cut, other identity", "Timeout"),
        (menu, "Cut, other identity", "Timeout"),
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
    let refused = |status, headers| Scripts { refused: vec![Refusal { address: data.clone(), status, headers }] };
    let [forbidden, limited] = [403, 429].map(|status| refused(status, Headers::default()));
    let checked = refused(403, Headers(vec![("cf-mitigated".into(), "challenge".into())]));
    let gone = "<title>Ferry Museum</title><p>This log has been removed or never existed.</p>";
    let links = "<title>Ferry Museum</title><h1>Ferry Museum</h1><a href=/log>The log of the ferry</a>
        <a href=/crossings>All crossings</a> <a href=/crew>The crew</a>";
    for (browser, html, expected) in [
        (&RENDERED, shell, "Empty, scripts"),
        // Front pages can be this short. As long as scripts run, more may come.
        (&RENDERED, links, "readable"),
        (&RENDERED, &format!("{links}<script src=/main.js></script>"), "readable, scripts"),
        (
            &RENDERED,
            "<title>Brass bell - Search</title><p>There are no results for brass bell.</p><p>Check your spelling.</p>
             <p>Loading…</p>",
            "readable",
        ),
        // The title names the site, and the address names the page.
        (&RENDERED, "<title>Ferry Museum</title><p>In the winter of 1936, 212 crossings took place.</p>", "readable"),
        (&RENDERED, &format!("<title>Tide tables</title><p>{}</p>", PARAGRAPHS.concat()), "readable"),
        (&forbidden, shell, "Blocked, other identity, scripts"),
        (&limited, shell, "Blocked, other identity, scripts"),
        (&checked, shell, "Blocked, other identity, scripts"),
        (&forbidden, &article(4), "readable"),
        (&RENDERED, gone, "readable"),
        // Many sites refuse to say who the visitor is before a sign-in.
        (&forbidden, gone, "readable"),
        (&checked, gone, "Blocked, other identity"),
        (&RENDERED, ANUBIS, "Blocked, other identity, scripts"),
        (
            &RENDERED,
            "<title>Checking your browser - reCAPTCHA</title><p>Checking your browser before accessing ferry.example</p>
             <script src=https://www.gstatic.com/recaptcha/releases/1/recaptcha__en.js></script>",
            "Blocked, other identity",
        ),
        (
            &RENDERED,
            "<title>Wir stellen sicher, dass Sie kein Bot sind!</title><script id=anubis_challenge></script>
             <h1>Wir stellen sicher, dass Sie kein Bot sind!</h1><p>Sie sehen diese Seite, weil der Betreiber seinen
             Server mit Anubis vor Unternehmen schützt, die massenhaft Texte abrufen. Ihr Browser löst dafür eine kleine
             Rechenaufgabe. Wer eine Seite liest, merkt davon fast nichts. Wer Millionen Seiten lädt, zahlt viel.</p>",
            "Blocked, other identity, scripts",
        ),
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
    let captcha = "https://en.wikipedia.org/wiki/CAPTCHA";
    for address in [anubis, captcha] {
        Visit { requested: address, address, html: &about_checks, ..VISIT }.check("readable");
    }

    let missing = "<title>Page not found - Ferry Museum</title><h1>We couldn't find that page</h1>";
    let akamai = [("server", "AkamaiGHost"), ("set-cookie", "_abck=A1B2C3~-1~YAAQ; Domain=.ferry.example")];
    Visit { status: 404, headers: &akamai, html: missing, ..VISIT }.check("readable");
    let typed =
        "<title>Ferry Museum</title><p>We can't find that page. If you typed its address into your browser, check
        that it's right.</p>";
    Visit { status: 404, html: typed, ..VISIT }.check("readable");
    check(&format!("<html style='display: none'>{}", article(14)), "readable");
    let guarded = format!("{missing}<script>window._cf_chl_opt = {{}}</script>");
    Visit { status: 404, html: &guarded, ..VISIT }.check("readable");

    // A notice opens the page.
    let songs = "<title>Harbor songs</title><h1>Harbor songs</h1><p>Pick a song of the crew and play it at any tempo. You can
        mute a part, change the key and loop the hard bars.</p><p>Every song comes from the collection of the harbor library. Most
        of them were written down on Marrow Island before the winter of 1936.</p><p>Links to the old archive are blocked by
        its bot check, so copy the file instead.</p>";
    check(songs, "readable");

    check(&format!("<meta http-equiv=refresh content='1800; url=/log'>{}", article(3)), "readable");

    let search = "https://ferry.example/?s=frozen+harbor";
    let nothing =
        "<title>Results for frozen harbor</title><p>No posts found. Try a different search?</p><script></script>";
    // The manual of the Zig language says so before anybody has searched.
    Visit { requested: search, address: search, html: nothing, ..VISIT }.check("readable, scripts");
    // Library guides put their tabs into a menu.
    let tabs = format!(
        "<title>Winter crossings</title><div role=navigation><p>{}</p></div><script></script>",
        PARAGRAPHS[..2].concat()
    );
    check(&tabs, "readable, scripts");

    let days: String = (1..=31).map(|day| format!("<a href=/log/{day}>Crossings on {day} January</a> ")).collect();
    let days = format!("<p>Loading the weather…</p>{days}<script></script>");
    check(&format!("<title>Winter crossings</title>{days}"), "readable, scripts");
    check(&format!("<title>Winter crossings</title><h1>January</h1>{days}"), "readable");

    let short = "https://heeeeeeeey.com/";
    Visit { requested: short, address: short, html: "<title>heeeeeeeey</title><b>heeeeeeeey</b>", ..VISIT }
        .check("readable");

    // The title of a notice doesn't name what was asked for.
    let help = "https://ferry.example/help/verify-your-browser";
    let steps = "<title>Verify your browser</title><p>Open the map to verify your browser, then pick a berth.</p>";
    Visit { requested: help, address: help, html: steps, ..VISIT }.check("readable");

    check(&format!("<section id=module-cookies>{}</section>", article(2)), "readable");
    check(
        "<title>High tides</title><p><i aria-hidden=true>schedule</i> The next high tide is at noon, at the north pier.</p>",
        "readable",
    );
    let dialog = "<div role=dialog><p>Before you continue, choose how we may use your data.</p></div>";
    let quote = "<script>const link = 'https://news.example/?__cf_chl_tk=qEqjAsdQ4wLl'</script>";
    check(&format!("{dialog}<div aria-hidden=true>{}</div>{quote}", article(8)), "readable, scripts");
    let behind = "Eleven crossings in the winter of 1936, with their captains and the state of the ice.";
    for behind in [
        format!("<div aria-hidden=true><main>{behind}</main></div>"),
        format!("<main aria-hidden=true>{behind}</main>"),
    ] {
        check(&format!("<title>Winter crossings</title>{dialog}{behind}"), "readable");
    }
    check(
        "<title>One Moment in Time - Whitney Houston</title><p>Houston sang it in 1988 for the Olympic Games.</p>",
        "readable",
    );
    check("<title>Tide tables</title><frameset><frame src=/menu><frame src=/tides></frameset>", "readable");
}

#[test]
fn what_a_failure_tells() {
    let told = |visit: Visit<'_>| match visit.judge() {
        Finding::Failed(Failure::Site { evidence, by, retry_after, .. }, _) => {
            let [quote, retry_after] =
                [evidence.quote, retry_after].map(|text| text.map_or(String::new(), |text| text.unmarked().to_owned()));
            let by = by.unwrap_or_default();
            format!("{:?}: {} {quote} | {by} | {retry_after}", evidence.stage, evidence.finding)
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(
        told(Visit { status: 403, html: BLOCKED, ..VISIT }),
        "Document: The site says it blocked this visitor. Sorry, you have been blocked | Cloudflare | "
    );
    assert_eq!(
        told(Visit { status: 429, headers: &[("retry-after", "120")], html: "<h1>Slow down</h1>", ..VISIT }),
        "Headers: The site refused the request. Slow down |  | 120"
    );
    let abroad = "<title>Harbor films</title><p>This film isn't available in your country.</p>";
    assert_eq!(
        told(Visit { browser: Some(&RENDERED), html: abroad, ..VISIT }),
        "Rendered: The site says it doesn't serve this country. This film isn't available in your country. |  | "
    );
    let verify = "https://ferry.example/challenge?destination=%2Flog";
    assert_eq!(
        told(Visit { address: verify, html: "<h1>One second</h1>", ..VISIT }),
        format!("Redirect: The site sent the visit to a check. {verify} |  | ")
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
const FRAMES: [(Visit<'_>, &str, &str); 9] = {
    const SCRIPT: &str = "<script src=/main.js></script>";
    [
        (VISIT, "", ""),
        (VISIT, "<title>Winter crossings, 1936</title>", SCRIPT),
        (VISIT, "<p>Opening the book…</p>", SCRIPT),
        (VISIT, "<p>Verify that you are human.</p>", ""),
        (Visit { status: 403, ..VISIT }, "<title>Winter crossings, 1936</title>", ""),
        (Visit { status: 404, ..VISIT }, "", SCRIPT),
        (Visit { status: 500, ..VISIT }, "<title>Winter crossings, 1936</title>", ""),
        (Visit { end: End::Cut, ..VISIT }, "<a href=/>Home</a> <a href=/log>Log</a>", ""),
        (Visit { browser: Some(&RENDERED), ..VISIT }, "<title>Ferry Museum</title>", SCRIPT),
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
