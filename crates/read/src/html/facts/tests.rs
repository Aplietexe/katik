//! Short copies of real pages, read and then judged. `./check blocks` judges whole ones.

use super::*;
use katik_core::judge::{Arrival, Headers, Scripts, judge};
use url::Url;

/// Each test changes what matters to it.
#[derive(Clone, Copy, Debug)]
struct Visit<'a> {
    requested: &'a str,
    /// After redirects.
    address: &'a str,
    status: u16,
    scripts: Option<Scripts>,
    html: &'a str,
}

const LOG: &str = "https://ferry.example/log/winter-crossings-1936";
const VISIT: Visit<'_> = Visit { requested: LOG, address: LOG, status: 200, scripts: None, html: "" };

impl Visit<'_> {
    #[track_caller]
    fn check(&self, expected: &str) {
        let [requested, address] = &[self.requested, self.address].map(|address| Url::parse(address).unwrap());
        let page = Html::parse(self.html).facts();
        let judgment = judge(&Arrival {
            requested,
            address,
            status: self.status,
            headers: &Headers::default(),
            page: Some(&page),
            scripts: self.scripts,
            was_blocked: false,
        });
        let kind = if judgment.is_block { "block" } else { "page" };
        let scripts = if judgment.needs_scripts { ", scripts" } else { "" };
        assert_eq!(format!("{kind}{scripts}"), expected, "\n{self:?}\n{page:?}");
    }
}

#[track_caller]
fn check(html: &str, expected: &str) {
    Visit { html, ..VISIT }.check(expected);
}

const PARAGRAPH: &str = "The ferry to Marrow Island left the north pier at six every morning of that winter, except for
    nine days in January when the harbor froze. The crew wrote down every crossing, and the library keeps the volumes.";

fn article(paragraphs: usize) -> String {
    let text = format!("<p>{PARAGRAPH}</p>").repeat(paragraphs);
    format!("<title>Winter crossings, 1936</title><h1>Winter crossings</h1>{text}")
}

#[test]
fn checks() {
    check(
        "<title>Making sure you're not a bot!</title><script id=anubis_challenge type=application/json>{}</script>
         <main><h1>Making sure you're not a bot!</h1><p>Loading...</p><script src=/anubis/main.mjs></script></main>",
        "block, scripts",
    );
    // The code of a check, without a word.
    check("<script>document.cookie='probe=1;path=/';location.reload()</script>", "block, scripts");
    let address = "https://ferry.example/challenge?destination=%2Flog%2Fwinter-crossings-1936";
    Visit { address, html: "<title>One second</title><script src=/v.js></script>", ..VISIT }.check("block, scripts");
    Visit { status: 202, html: "<p>This page takes long to render.</p><script></script>", ..VISIT }
        .check("block, scripts");
    // These never clear by themselves.
    check(
        "<p>Please complete the following challenge to confirm this search was made by a human.</p><div class=altcha>
         </div><script src=/altcha.js></script>",
        "block",
    );
    check(
        "<title>Amazon.com.br</title><h4>Clique no botão abaixo para continuar comprando</h4><script></script>
         <form action=/errors_page/validateCaptcha><button>Continuar comprando</button></form>",
        "block",
    );
}

#[test]
fn refusals() {
    Visit { status: 403, html: "<h1>403 Forbidden</h1><hr>nginx", ..VISIT }.check("block");
    Visit { status: 403, html: &article(14), ..VISIT }.check("block");
    Visit { status: 500, html: "<p>Your request was blocked.</p>", ..VISIT }.check("block");
    check("<title>Harbor films</title><p>This film isn't available in your country.</p>", "block");
    let instagram = Visit { requested: "https://www.instagram.com/ferry/", ..VISIT };
    Visit { address: "https://www.instagram.com/accounts/login/?next=%2Fferry%2F", ..instagram }.check("block");
    let refused = Some(Scripts { refused: true });
    let shell = "<title>Ferry Museum</title><p>Menu</p>";
    Visit { scripts: refused, html: shell, ..VISIT }.check("block");
    Visit { scripts: refused, html: &article(14), ..VISIT }.check("page");
}

#[test]
fn what_everybody_gets_is_the_page() {
    let sign_in = "<h1>Sign in to continue</h1><form><input name=user><input type=password></form>";
    let offer = format!("{}<p>To read the rest of this article, subscribe for 5 euros a month.</p>", article(8));
    for (status, html) in [
        (200, sign_in),
        (200, &offer),
        (404, "<title>Page not found</title><p>Your request was rejected.</p>"),
        (503, "<h1>We are rebuilding the upper deck</h1><p>Come back in April.</p>"),
    ] {
        Visit { status, html, ..VISIT }.check("page");
    }
}

#[test]
fn a_page_can_be_about_checks() {
    let about = format!("<title>Anubis</title><p>Visitors read \"Making sure you're not a bot!\"</p>{}", article(5));
    check(&about, "page");
    // The title of a notice doesn't name what was asked for.
    let help = "https://ferry.example/help/verify-your-browser";
    let html = "<title>Verify your browser</title><p>Open the map to verify your browser, then pick a berth.</p>";
    Visit { requested: help, address: help, html, ..VISIT }.check("page");
}

#[test]
fn pages_with_little_text_need_their_scripts() {
    let script = "<script src=/main.js></script>";
    let little = format!("{}{script}", article(2));
    check(&little, "page, scripts");
    check(&format!("{}{script}", article(8)), "page");
    check(&article(2), "page");
    Visit { status: 404, html: &little, ..VISIT }.check("page");
    Visit { status: 404, html: script, ..VISIT }.check("page, scripts");
    // Text that a visitor doesn't see yet, or that isn't the page's own.
    for around in ["<div hidden>", "<div class=d-none>", "<nav>", "<div id=cookie-banner>", "<div role=dialog>"] {
        check(&format!("{little}{around}<p>{}</p></div></nav>", PARAGRAPH.repeat(8)), "page, scripts");
    }
    // Behind an open dialog, and as sites give it to search engines.
    check(&format!("{script}<div aria-hidden=true><main>{}</main></div>", article(8)), "page");
    let data = format!(r#"{{"@type": "NewsArticle", "articleBody": "{}"}}"#, "Nine days. ".repeat(200));
    check(&format!("{little}<script type='application/ld+json'>{data}</script>"), "page");
    // Asks about cookies in place of the page.
    let ad = Visit { requested: "https://www.ad.nl/a1", address: "https://myprivacy.dpgmedia.nl/consent", ..VISIT };
    Visit { html: &format!("{}{script}", article(8)), ..ad }.check("page, scripts");
}

/// What check providers and CAPTCHAs leave on pages that anybody can read.
#[test]
fn traces_of_checks_change_nothing() {
    let traces = "<script src='/cdn-cgi/challenge-platform/scripts/jsd/main.js'></script>
        <script src='/_Incapsula_Resource?SWJIYLWA=719d34d31c8e3a6e'></script><script src='/TSPD/08e3f2?type=9'></script>
        <form action=/comment><p>This question is for testing whether or not you are a human visitor.</p></form>
        <script src='https://www.google.com/recaptcha/api.js'></script><div class=cf-turnstile></div>";
    check(&format!("{traces}{}", article(8)), "page");
    Visit { status: 404, html: &format!("<h1>We couldn't find that page</h1>{traces}"), ..VISIT }.check("page");
}
