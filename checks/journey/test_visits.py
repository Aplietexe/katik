import hashlib
import json
import re
from collections.abc import Callable
from itertools import count
from urllib.parse import parse_qs, urlsplit

import pytest
from samples import PROSE, article

from client import Katik
from web import Answer, Gate, Request, Web, answer, redirect

SHELL = '<!doctype html><title>Gauges</title><div id="app" class="VISIT"></div><script src="/app.js"></script>'
APP = """
fetch("/api/level").then(reply => reply.json()).then(data => {
  const app = document.getElementById("app");
  app.innerHTML = "<h1>Gauges</h1><p>This is " + app.className + ".</p>" + data.text;
});
"""


def kind(name: str) -> str:
    return f"{name}; charset=utf-8"


def test_a_page_that_needs_its_scripts(web: Web, katik: Katik) -> None:
    data, visits = Gate(), count(1)
    level = json.dumps({"text": "".join(f"<p>{p}</p>" for p in ("The gauge read 41 metres.", *PROSE))})
    shell = SHELL.replace("></div>", ">Three gauges stand in the river, and volunteers read them.</div>")
    web["https://spa.example.org/"] = lambda _: answer(shell.replace("VISIT", f"visit-{next(visits)}"))
    web["https://spa.example.org/app.js"] = answer(APP, kind=kind("text/javascript"))
    web["https://spa.example.org/api/level"] = answer(level, kind="application/json", before_status=data)
    call = katik.begin("web_open", sources=["https://spa.example.org/"])
    data.reached()
    assert call.still_waits_after(4), "The program replied before the page had its data."
    data.release()
    page = call.entry()
    assert "The gauge read 41 metres." in page.text
    found = re.search(r"This is (visit-\d)\.", page.text)
    assert found
    raw = katik.open(page.reference, format="raw")
    assert raw.text == shell.replace("VISIT", found[1]), "This isn't the document whose scripts ran."
    assert "Scripts may have changed this page in the browser. auto shows the result." in raw.notes


def test_a_page_whose_scripts_read_its_whole_address(web: Web, katik: Katik) -> None:
    script = f"""document.getElementById("app").innerHTML =
      "<h1>Gauges</h1><p>This is the gauge " + location.hash.slice(1) + ".</p>" + {json.dumps(PROSE[1])};"""
    web["https://spa.example.org/"] = answer(SHELL)
    web["https://spa.example.org/app.js"] = answer(script, kind=kind("text/javascript"))
    for gauge in ("in-the-north", "in-the-south"):
        assert f"This is the gauge {gauge}." in katik.open(f"https://spa.example.org/#{gauge}").text


def test_a_page_whose_data_keeps_arriving(web: Web, katik: Katik) -> None:
    pauses = [Gate() for _ in range(4)]
    level = json.dumps({"text": "".join(f"<p>{p}</p>" for p in ("The gauge read 41 metres.", *PROSE))}).encode()
    web["https://spa.example.org/"] = answer(SHELL.replace("></div>", f">{PROSE[1]}</div>"))
    web["https://spa.example.org/app.js"] = answer(APP, kind=kind("text/javascript"))
    web["https://spa.example.org/api/level"] = answer(
        [part for pause in pauses for part in (b" ", pause)] + [level], kind="application/json"
    )
    call = katik.begin("web_open", sources=["https://spa.example.org/"])
    for pause in pauses:
        pause.reached()
        assert call.still_waits_after(1), "The program replied while data was still arriving."
        pause.release()
    assert "The gauge read 41 metres." in call.entry().text


def test_a_page_that_listens_to_events(web: Web, katik: Katik) -> None:
    events = [Gate() for _ in range(6)]
    text = "".join(f"<p>{p}</p>" for p in ("The gauge read 41 metres.", *PROSE))
    web["https://spa.example.org/"] = answer(SHELL)
    script = f'document.getElementById("app").innerHTML = {json.dumps(text)}; new EventSource("/events");'
    web["https://spa.example.org/app.js"] = answer(script, kind=kind("text/javascript"))
    web["https://spa.example.org/events"] = answer(
        [part for event in events for part in (b"data: 41\n\n", event)], kind="text/event-stream"
    )
    call = katik.begin("web_open", sources=["https://spa.example.org/"])
    for event in events:
        event.reached()
        if not call.still_waits_after(1):
            break
        event.release()
    else:
        pytest.fail("The program waited for the end of the events.")
    assert "The gauge read 41 metres." in call.entry().text


def test_a_page_that_moves_on_after_a_second(web: Web, katik: Katik) -> None:
    web["https://old.example.org/gauges"] = answer(
        '<!doctype html><title>Gauges</title><meta http-equiv="refresh" content="1; url=/new/gauges">'
        "<p>The gauges have moved to a new address. Your browser will take you there in a moment.</p>"
    )
    web["https://old.example.org/new/gauges"] = answer(article("Gauges", "The gauge read 41 metres."))
    page = katik.open("https://old.example.org/gauges")
    assert "The gauge read 41 metres." in page.text
    assert page.url == "https://old.example.org/new/gauges"


def test_a_page_that_is_refused_its_data(web: Web, katik: Katik) -> None:
    data = Gate()
    web["https://spa.example.org/"] = answer(SHELL)
    web["https://spa.example.org/app.js"] = answer(APP, kind=kind("text/javascript"))
    web["https://spa.example.org/api/level"] = answer("Slow down.", 429, before_status=data)
    call = katik.begin("web_open", sources=["https://spa.example.org/"])
    data.reached()
    assert call.still_waits_after(2), "The program replied before the page had its data."
    data.release()
    page = call.entry()
    assert page.failure["reason"] == "blocked"
    assert page.failure["stage"] == "rendered page"


BLOCK = "document.body.innerHTML = `<h1>Sorry, you have been blocked</h1>`"
FORM = """document.title = "Log in";
document.getElementById("app").innerHTML = `<div role="dialog"><h1>Log in to continue</h1>
<p>Only members can read the diary of the gauges.</p>
<form><input name="user"><input type="password"><button>Log in</button></form></div>`;
setTimeout(() => 0, 15000);"""


@pytest.mark.parametrize("text", ["", "<p>Two volunteers read the gauges at nine this morning.</p>"])
def test_a_form_that_replaces_the_page(web: Web, katik: Katik, text: str) -> None:
    sent = SHELL.replace("></div>", f">{text}</div>")
    web["https://spa.example.org/post/9"] = answer(sent)
    web["https://spa.example.org/app.js"] = answer(FORM, kind=kind("text/javascript"))
    call = katik.begin("web_open", sources=["https://spa.example.org/post/9"])
    page = call.entry()
    assert call.seconds < 10, "The program waited for a timer that changes nothing."
    assert "Log in to continue" in page.text
    assert "volunteers" not in page.text
    raw = katik.open(page.reference, format="raw")
    assert raw.text == sent
    assert raw.notes == ["Scripts may have changed this page in the browser. auto shows the result."]


def test_a_block_that_replaces_the_page(web: Web, katik: Katik) -> None:
    web["https://spa.example.org/"] = answer(SHELL)
    web["https://spa.example.org/app.js"] = answer(BLOCK, kind=kind("text/javascript"))
    page = katik.open("https://spa.example.org/")
    assert page.failure["reason"] == "blocked"
    assert page.failure["tier"] == "2"
    assert page.failure["stage"] == "rendered page"
    assert page.rendered
    assert "Sorry, you have been blocked" in page.rendered.read_text()
    assert page.saved
    assert page.saved.read_text() == SHELL
    raw = katik.open(page.reference, format="raw")
    assert raw.text == SHELL
    assert raw.notes == ["Scripts may have changed this page in the browser."]


GATE = """document.currentScript.remove();
const root = document.getElementById("app").attachShadow({ mode: "closed" });
root.innerHTML = `<div role="dialog"><h1>Welcome</h1><p>TEXT</p><button>Settings</button>
<button>I do not agree</button> <button hidden>ACCEPT</button> <button>ACCEPT</button></div>`;
root.querySelectorAll("button")[3].onclick = ({ isTrusted }) => {
  if (isTrusted) location.replace("https://news.example.org/accept?to=/story");
};"""


@pytest.mark.parametrize(
    ("text", "accept"),
    [("We and our partners store cookies on your device.", "Accept all"), ("", "Accept non-essential cookies")],
)
def test_a_page_behind_a_question_about_cookies(web: Web, katik: Katik, text: str, accept: str) -> None:
    def story(request: Request) -> Answer:
        if "consent=yes" in request.headers.get("cookie", ""):
            return answer(article("Mill", "The mill opened in 1894."))
        return redirect("https://consent.example.org/ask?back=https://news.example.org/story")

    web["https://news.example.org/story"] = story
    web["https://news.example.org/accept"] = redirect("/story", set_cookie="consent=yes")
    menu = "<nav>Today, the harbor, the island, sports, letters, the archive</nav>"
    web["https://consent.example.org/ask"] = answer(menu + SHELL)
    gate = GATE.replace("TEXT", text).replace("ACCEPT", accept)
    web["https://consent.example.org/app.js"] = answer(gate, kind=kind("text/javascript"))
    page = katik.open("https://news.example.org/story")
    assert "The mill opened in 1894." in page.text
    assert page.url == "https://news.example.org/story"


@pytest.mark.parametrize(
    ("text", "accept", "reason"),
    [
        ("Tea on Friday", "Accept invitation", "empty"),
        ("Tea on Friday at four, in the garden behind the harbor library", "Accept cookies", None),
    ],
)
def test_a_button_that_stays_unpressed(web: Web, katik: Katik, text: str, accept: str, reason: str | None) -> None:
    form = f"""<form method=post action=/answer><p>{text}</p><button>{accept}</button></form>
<a href=/privacy>Privacy</a>"""
    web["https://tea.example.org/"] = answer(SHELL)
    web["https://tea.example.org/app.js"] = answer(f"document.body.innerHTML = `{form}`;", kind=kind("text/javascript"))
    web["https://tea.example.org/answer"] = answer(article("Thanks", "See you on Friday."))
    assert katik.open("https://tea.example.org/").failure.get("reason") == reason
    assert not web.seen("https://tea.example.org/answer")


PASS = "techaro.lol-anubis-auth"
CHECK = """<!doctype html><html lang="en"><head><title>Making sure you're not a bot!</title>
<meta name="robots" content="noindex,nofollow">
<script id="anubis_version" type="application/json">"v1.21.3"</script>
<script id="anubis_challenge" type="application/json">{"rules":{"difficulty":3},"challenge":"5ca1ab1e"}</script>
</head><body><main><h1 id="title">Making sure you're not a bot!</h1><p id="status">Loading...</p></main>
<script type="module">
const {challenge, rules} = JSON.parse(document.getElementById("anubis_challenge").textContent);
for (let nonce = 0; ; nonce++) {
  const bytes = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(challenge + nonce));
  const hash = [...new Uint8Array(bytes)].map(b => b.toString(16).padStart(2, "0")).join("");
  if (hash.startsWith("0".repeat(rules.difficulty))) {
    const answer = new URLSearchParams({response: hash, nonce, redir: location.href});
    location.replace("/.within.website/x/cmd/anubis/api/pass-challenge?" + answer);
    break;
  }
}
</script></body></html>"""


def guarded(web: Web, host: str, value: str, for_katik: Answer | None = None) -> None:
    def pages(request: Request) -> Answer:
        if for_katik and request.agent == "Katik":
            return for_katik
        if f"{PASS}={value}" in request.headers.get("cookie", ""):
            return answer(article("Notes", f"Welcome to {request.url}, where the lock opens at nine."))
        return answer(CHECK)

    def judge(request: Request) -> Answer:
        found = re.search(r"response=(\w+)&nonce=(\d+)", request.url)
        assert found
        assert hashlib.sha256(f"5ca1ab1e{found[2]}".encode()).hexdigest() == found[1]
        (back,) = parse_qs(urlsplit(request.url).query)["redir"]
        return redirect(back, set_cookie=f"{PASS}={value}; Domain=example.org; Path=/; Secure; HttpOnly")

    for number in range(1, 4):
        web[f"https://{host}/notes/{number}"] = pages
    web[f"https://{host}/.within.website/x/cmd/anubis/api/pass-challenge"] = judge


def test_a_check_that_clears_by_itself(web: Web, start: Callable[[], Katik]) -> None:
    guarded(web, "git.example.org", "secret-pass-1")
    guarded(web, "wiki.example.org", "secret-pass-2")
    first, second = start(), start()
    page = first.open("https://git.example.org/notes/1")
    assert "Welcome to https://git.example.org/notes/1" in page.text
    assert page.url == "https://git.example.org/notes/1"

    assert "notes/2" in first.open("https://git.example.org/notes/2").text
    assert ["secret-pass-1" in r.headers.get("cookie", "") for r in web.seen("https://git.example.org/notes/2")] == [
        True
    ]
    assert "notes/1" in first.open("https://wiki.example.org/notes/1").text
    assert "notes/3" in second.open("https://git.example.org/notes/3").text
    assert "cookie" not in web.seen("https://git.example.org/notes/3")[0].headers
    for request in web.requests:
        if "git.example.org" not in request.url:
            assert "secret-pass-1" not in repr(request)
    kept = b"".join(file.read_bytes() for katik in (first, second) for file in katik.files() if file.is_file())
    assert b"secret-pass" not in kept
    assert "secret-pass" not in "".join(first.transcript + second.transcript)


def test_a_check_that_clears_without_a_cookie(web: Web, katik: Katik) -> None:
    notes = [f"https://git.example.org/notes/{number}" for number in range(6)]
    cleared = article("Notes", "The lock opens at nine.")
    for url in notes:
        web[url] = lambda request: answer(cleared if "cleared" in request.url else CHECK)
    web["https://git.example.org/.within.website/x/cmd/anubis/api/pass-challenge"] = lambda request: redirect(
        parse_qs(urlsplit(request.url).query)["redir"][0] + "?cleared"
    )
    first, *later = notes
    assert "The lock opens at nine." in katik.open(first).text
    assert agents(web, first) == ["Chrome", "Katik"]
    for url in later:
        assert "The lock opens at nine." in katik.open(url).text
    assert agents(web, later[-1]) == ["Chrome"], "Katik's own name didn't help before."

    data = "https://git.example.org/notes.json"
    web[data] = lambda request: answer('{"opens": 9}' if "cleared" in request.url else CHECK, kind="")
    raw = katik.open(data, format="raw")
    assert raw.text == '{"opens": 9}'
    assert not raw.notes, "No script changed the file."


def test_a_check_that_clears_although_katik_gets_an_error(web: Web, katik: Katik) -> None:
    url = "https://git.example.org/notes/1"
    down = "<!doctype html><title>Service unavailable</title><h1>Service unavailable</h1><p>Try again later.</p>"
    guarded(web, "git.example.org", "secret-pass-1", for_katik=answer(down, 503))
    page = katik.open(url)
    assert agents(web, url)[:2] == ["Chrome", "Katik"], "The error has to come before the browser's turn."
    assert f"Welcome to {url}" in page.text


def test_cookies_last_one_visit(web: Web, katik: Katik) -> None:
    def door(request: Request) -> Answer:
        if "seen=yes" in request.headers.get("cookie", ""):
            return answer(article("Hall", "The hall is open."), set_cookie="visitor=17; Path=/")
        return redirect("https://hall.example.org/", set_cookie="seen=yes; Path=/")

    web["https://hall.example.org/"] = door
    assert "The hall is open." in katik.open("https://hall.example.org/").text
    assert "The hall is open." in katik.open("https://hall.example.org/", refresh=True).text
    assert [r.headers.get("cookie") for r in web.seen("https://hall.example.org/")] == [None, "seen=yes"] * 2


def only_for(agent: str) -> Callable[[Request], Answer]:
    def respond(request: Request) -> Answer:
        if request.agent == agent:
            return answer(article("Prices", f"Bread costs 3 euros at {request.url}."))
        return answer("<!doctype html><title>403 Forbidden</title><h1>403 Forbidden</h1>", 403)

    return respond


def agents(web: Web, url: str) -> list[str]:
    return [request.agent for request in web.seen(url)]


def eventually_starts_with(web: Web, katik: Katik, site: str, agent: str) -> bool:
    for _ in range(5):
        url = f"{site}/later/{len(web.requests)}"
        web[url] = only_for(agent)
        assert "Bread costs 3 euros" in katik.open(url).text
        if agents(web, url) == [agent]:
            return True
    return False


def test_a_site_that_accepts_one_identity(web: Web, start: Callable[[], Katik]) -> None:
    shop, market = "https://shop.example.org", "https://market.example.org"
    for url in (f"{shop}/0", f"{market}/0"):
        web[url] = only_for("Katik")
    first, second = start(), start()
    assert "Bread costs 3 euros" in first.open(f"{shop}/0").text
    assert agents(web, f"{shop}/0") == ["Chrome", "Katik"]
    assert "Bread costs 3 euros" in first.open(f"{market}/0").text
    assert agents(web, f"{market}/0") == ["Chrome", "Katik"]
    assert eventually_starts_with(web, first, shop, "Katik")
    web[f"{shop}/1"] = only_for("Katik")
    assert "Bread costs 3 euros" in second.open(f"{shop}/1").text
    assert agents(web, f"{shop}/1") == ["Katik"], "Another session starts with what worked."
    web[f"{shop}/2"] = only_for("Chrome")
    assert "Bread costs 3 euros" in second.open(f"{shop}/2").text
    assert agents(web, f"{shop}/2") == ["Katik", "Chrome"]
    assert eventually_starts_with(web, second, shop, "Chrome")


def test_a_site_that_refuses_everybody(web: Web, katik: Katik) -> None:
    web["https://club.example.org/list"] = only_for("nobody")
    assert katik.open("https://club.example.org/list").failure["reason"] == "blocked"
    seen = agents(web, "https://club.example.org/list")
    assert set(seen) == {"Chrome", "Katik"}
    assert max(map(seen.count, seen)) <= 2, "Each identity gets one attempt per tier."
