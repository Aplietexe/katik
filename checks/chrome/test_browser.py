"""What callers get from pages that need JavaScript, and what those pages can reach."""

import contextlib
import html
import json
import os
import re
import signal
import socket
import subprocess
import time
from collections.abc import Callable, Generator
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import pytest
from server import Answer, Exchange, Headers, Site
from world import OTHER, SITE, SITE_V6

type Render = Callable[..., list[dict]]

HTML = [("Content-Type", "text/html; charset=utf-8")]
SCRIPT = [("Content-Type", "text/javascript")]
# The checks look for the word in HTML that includes the script, so the script never has it in one piece.
WRITE = """const write = (text = "nee" + "dle") =>
  document.body.append(Object.assign(document.createElement("p"), { textContent: text }));"""


@pytest.fixture(scope="session")
def render(site: Site) -> Render:
    """Open pages in one browser, all at once. The results come in the same order."""
    assert site

    def render(*orders: dict) -> list[dict]:
        with rendering(*orders) as program:
            out, _ = program.communicate(timeout=60)
        assert program.returncode == 0
        return [json.loads(line) for line in out.splitlines()]

    return render


@contextlib.contextmanager
def rendering(*orders: dict) -> Generator[subprocess.Popen[str]]:
    with subprocess.Popen([os.environ["RENDER"]], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as program:
        assert program.stdin
        program.stdin.write("".join(json.dumps(order) + "\n" for order in orders))
        program.stdin.close()
        program.stdin = None
        yield program


def page(script: str = "", body: str = "", headers: Headers | None = None, status: int = 200) -> Answer:
    """Make a document that is empty until its script runs."""
    text = f"<!doctype html><title>t</title><body>{body}<script>{WRITE}\n{script}</script>"
    return Answer(text.encode(), [*HTML, *(headers or [])], status)


def later(answer: Answer, seconds: float) -> Callable[[Exchange], None]:
    def reply(exchange: Exchange) -> None:
        time.sleep(seconds)
        exchange.reply(answer.body, answer.status, answer.headers)

    return reply


def silent(exchange: Exchange) -> None:
    """Keep the client waiting for longer than any of these pages lasts."""
    assert exchange
    time.sleep(8)


def browsers() -> dict[int, int]:
    """Find every running browser process and the memory it uses, in pages."""
    found = {}
    for process in Path("/proc").glob("[0-9]*"):
        with contextlib.suppress(OSError):
            if (process / "cmdline").read_bytes().startswith(os.environ["BROWSER"].encode()):
                found[int(process.name)] = int((process / "statm").read_text().split()[1])
    return found


def soon(condition: Callable[[], bool], seconds: float = 3) -> bool:
    end = time.monotonic() + seconds
    while not condition():
        if time.monotonic() > end:
            return False
        time.sleep(0.01)
    return True


def test_text_arrives_however_a_page_brings_it(site: Site, render: Render) -> None:
    """Each page also ends by itself soon after its text, whether or not anyone accepts it."""
    fetch = "fetch('/answer').then(answer => answer.text()).then(write)"
    site.answers |= {
        "/answer": later(Answer(b"needle"), 0.6),
        "/data": page(fetch),
        "/timer": page("setTimeout(() => write(), 1500)"),
        "/both": page(f"setTimeout(() => {fetch.replace('write)', 'text => setTimeout(write, 700, text))')}, 700)"),
        "/chain": page(f"setTimeout(() => setTimeout(() => {fetch}, 250), 200)"),
        "/polls": page(
            "let ready = false; setTimeout(() => ready = true, 1200);"
            "const wait = setInterval(() => { if (ready) { clearInterval(wait); write(); } }, 500);"
        ),
        "/link": page("setTimeout(() => link.href = '/nee' + 'dle', 300)", "<a id=link href=#>read on</a>"),
        "/idle": page("requestIdleCallback(() => requestAnimationFrame(() => write()), { timeout: 9000 })"),
        "/leaves": page("write('one moment'); setTimeout(() => location.href = '/arrival#part', 300)"),
        "/arrival": later(page("write()"), 0.6),
        "/module": Answer(b"<!doctype html><script type=module src=/outer.js></script><body></body>", HTML),
        "/outer.js": Answer(b"import { text } from './inner.js'; document.body.append(await text());", SCRIPT),
        "/inner.js": Answer(b"export const text = async () => (await import('/lazy.js')).default;", SCRIPT),
        "/lazy.js": later(Answer(b"export default 'needle'", SCRIPT), 0.3),
        "/shadow": page(
            "customElements.define('x-card', class extends HTMLElement { connectedCallback() {"
            "  this.attachShadow({ mode: 'open' }).innerHTML ="
            "    '<b>nee<slot></slot></b><i><slot name=end></slot></i>'; } });"
            "document.body.append(document.createElement('x-card'));"
            "setTimeout(() => document.querySelector('x-card').innerHTML = '<span slot=end>last</span>dle', 300);"
        ),
        "/worker": page("new Worker('/worker.js').onmessage = message => write(message.data)"),
        "/worker.js": Answer(b"fetch('/answer').then(a => a.text()).then(text => postMessage(text))", SCRIPT),
        "/socket": page("new WebSocket('wss://site.example/').onerror = () => write()"),
        "/redials": page(
            "const dial = () => { new WebSocket('ws://site.example/').onclose = () => setTimeout(dial, 100); };"
            "dial(); write();"
        ),
        "/noscript": Answer(
            b"<!doctype html><script>const tag = '<noscript>'</script><p>needle</p><noscript>Please enable</noscript>",
            HTML,
        ),
        "/windows-1252": Answer(
            b"<!doctype html><p>caf\xe9 needle", [("Content-Type", "text/html; charset=windows-1252")]
        ),
        "/meta": Answer(
            b"<!doctype html><meta charset=iso-8859-2><p>\xb3\xf3d\xbc needle", [("Content-Type", "text/html")]
        ),
    }
    slowest = {"data": 1.0, "timer": 1.9, "both": 2.5, "polls": 1.7, "idle": 0.4, "leaves": 1.3, "module": 0.8}
    slowest |= {
        "chain": 1.2,
        "link": 0.5,
        "shadow": 0.7,
        "worker": 1.1,
        "socket": 0.4,
        "redials": 1.4,
        "noscript": 0.4,
        "windows-1252": 0.4,
        "meta": 0.4,
    }
    paths = list(slowest)
    # Four at once, so that no page waits for its turn.
    orders = [{"url": f"http://site.example/{path}"} | more for more in ({"need": "needle"}, {}) for path in paths]
    with ThreadPoolExecutor() as pool:
        groups = pool.map(lambda at: render(*orders[at : at + 4]), range(0, len(orders), 4))
        results = [result for group in groups for result in group]
    accepted, on_their_own = results[: len(paths)], results[len(paths) :]
    for path, *results in zip(paths, accepted, on_their_own, strict=True):
        for result in results:
            assert "needle" in result["html"], (path, result)
            assert result["ms"] < slowest[path] * 1000 + 400, (path, result)
    by_path = dict(zip(paths, accepted, strict=True))
    assert by_path["leaves"]["address"] == "http://site.example/arrival#part"
    assert "write()" in by_path["leaves"]["sent"]
    assert "one moment" not in by_path["leaves"]["html"]
    assert "Please enable" not in by_path["noscript"]["html"]
    assert "last</span></i>" in by_path["shadow"]["html"]
    assert "caf\u00e9" in by_path["windows-1252"]["html"]
    assert "\u0142\u00f3d\u017a" in by_path["meta"]["html"]


def test_a_long_page_comes_back_whole(site: Site, render: Render) -> None:
    site.answers["/long"] = Answer(b"<!doctype html><body>" + b"<p>some text</p>" * 1_900_000 + b"<p>needle</p>", HTML)
    [result] = render({"url": "http://site.example/long"})
    assert result["html"].count("some text") == 1_900_000
    assert "needle" in result["html"]
    # Without care, following the changes of a page takes several times longer than loading it.
    assert result["ms"] < 6000


def test_a_busy_page_ends_once_its_text_is_enough(site: Site, render: Render) -> None:
    """Without acceptance it runs until time is up, and the caller still gets what's there."""
    busy = (
        "setInterval(() => clock.textContent = Date.now(), 30);"
        "const ask = () => fetch('/nothing').then(() => setTimeout(ask, 20)); ask();"
        "new EventSource('/stream'); fetch('/stream'); setTimeout(() => write(), 500);"
    )
    site.answers |= {
        "/busy": page(busy, "<p id=clock></p>"),
        "/nothing": Answer(b"{}"),
        "/stream": silent,
        "/leaves-slowly": page("write('one moment'); location.href = '/far'"),
        "/far": later(page("write()"), 4),
        "/at-last": page("setTimeout(() => fetch('/nothing').then(() => write()), 1600)"),
    }
    enough, never, left, late = render(
        {"url": "http://site.example/busy", "need": "needle"},
        {"url": "http://site.example/busy", "within": 5000},
        {"url": "http://site.example/leaves-slowly", "need": "moment"},
        {"url": "http://site.example/at-last", "within": 2000},
    )
    for result in (enough, never, left, late):
        assert "needle" in result["html"]
    assert 2000 < enough["ms"] < 4500
    assert 4400 < never["ms"] <= 5100


def test_a_stuck_or_crashed_page_fails_alone(site: Site, render: Render) -> None:
    def crash(exchange: Exchange) -> None:
        """Kill the browser that uses the most memory."""
        running = browsers()
        os.kill(max(running, key=lambda process: running[process]), signal.SIGKILL)
        exchange.reply(b"too late")

    site.answers |= {
        "/loop": page("for (;;);", "<p>before"),
        "/loop-later": page("setTimeout(() => { for (;;); }, 400)", "<p>before"),
        "/crash": page("window.held = new Uint8Array(3e8).fill(1); fetch('/crash-now').then(() => write())"),
        "/crash-now": crash,
        "/fine": page("setTimeout(() => write(), 1500)"),
    }
    paths = ["loop", "loop-later", "crash", "fine", "fine", "fine"]
    loop, later, crashed, *fine = render(*({"url": f"http://site.example/{path}", "within": 4000} for path in paths))
    assert "connected: true" in loop["silence"]
    # The page was read before it got stuck.
    assert "before" in later["html"]
    assert "browser stopped" in crashed["katik"]
    for result in fine:
        assert "needle" in result["html"], result


def test_no_browser_outlives_its_page_or_katik(site: Site) -> None:
    alive: list[int] = []

    def count(exchange: Exchange) -> None:
        alive.append(len(browsers()))
        exchange.reply()

    site.answers |= {
        "/short": page("write()"),
        "/counts": page("setTimeout(() => fetch('/count'), 800)"),
        "/count": count,
        "/loop": page("for (;;);"),
        "/waits": page("fetch('/stream')"),
        "/stream": silent,
    }
    urls = [{"url": f"http://site.example/{path}"} for path in ("short", "short", "counts")]
    with rendering(*urls) as program:
        program.wait(10)
    assert alive == [1]
    assert soon(lambda: not browsers())

    urls = [{"url": f"http://site.example/{path}"} for path in ("loop", "waits", "loop", "waits", "waits", "waits")]
    with rendering(*urls) as program:
        assert soon(lambda: len(browsers()) == 4)
        time.sleep(0.5)
        assert len(browsers()) == 4
        for process in browsers():
            # If a page takes all memory, the system ends its browser first.
            assert Path(f"/proc/{process}/oom_score_adj").read_text().strip() == "1000"
        program.kill()
        assert soon(lambda: not browsers()), browsers()


def test_a_page_reaches_the_network_only_through_katik(site: Site, render: Render) -> None:
    hosts = [
        *("127.0.0.1", "127.1", "localhost", "10.0.0.5", "169.254.169.254", "192.168.1.1", "inside.example"),
        *("inside-v6.example", "myself.example", "[::1]", "[fd00::5]", "[::ffff:127.0.0.1]", "[64:ff9b::a00:5]"),
    ]
    everything = """
        const tries = (base, socket) => {
          const attempt = action => { try { Promise.resolve(action()).catch(() => {}); } catch {} };
          attempt(() => fetch(base + "fetch"));
          attempt(() => fetch(base + "post", { method: "POST", body: "x", mode: "no-cors" }));
          attempt(() => { const r = new XMLHttpRequest(); r.open("GET", base + "xhr"); r.send(); });
          attempt(() => new EventSource(base + "events"));
          attempt(() => new WebSocket(socket + "socket"));
          attempt(() => import(base + "module.js"));
        };"""
    pages_only = """
        const tags = base => {
          navigator.sendBeacon(base + "beacon", "x");
          for (const [tag, key] of [["img", "src"], ["script", "src"], ["iframe", "src"], ["link", "href"],
                                    ["video", "src"], ["object", "data"]]) {
            const element = document.createElement(tag);
            if (tag === "link") element.rel = "stylesheet";
            element[key] = base + tag;
            document.body.append(element);
          }
          try { new Worker(base + "worker.js"); } catch {}
          try { window.open(base + "popup"); } catch {}
        };"""
    bases = [(f"{kind}://{host}/", f"ws{kind[4:]}://{host}/") for host in hosts for kind in ("http", "https")]
    # Even a public site hears only from Katik's client.
    bases += [(f"{kind}://site.example/direct-", f"ws{kind[4:]}://site.example/direct-") for kind in ("http", "https")]
    calls = "".join(f"tries({json.dumps(base)}, {json.dumps(socket)});" for base, socket in bases)
    tags = "".join(f"tags({json.dumps(base)});" for base, _ in bases)
    site.answers |= {
        "/tries": page(f"{everything}{pages_only}{calls}{tags} new Worker('/tries.js').onmessage = m => write(m.data)"),
        "/tries.js": Answer(f"{everything}{calls} setTimeout(() => postMessage('needle'), 500)".encode(), SCRIPT),
        "/hop": Answer(status=302, headers=[("Location", "http://10.0.0.5/secret")]),
        "/hops": page("fetch('/hop').then(() => write('reached'), () => write())"),
        "/goes": page("location.href = 'http://169.254.169.254/latest'", "<p>first"),
        "/goes-far": page("setTimeout(() => location.href = '/hop', 200)", "<p>first"),
        "/posts": page("document.forms[0].submit()", "<form method=post action='http://myself.example/admin'></form>"),
    }
    known = len(private(site))
    paths = ["tries", "hops", "goes", "goes-far", "posts"]
    tried, hops, *left = render(*({"url": f"http://site.example/{path}", "within": 8000} for path in paths))
    assert "needle" in tried["html"]
    assert "needle" in hops["html"]
    assert [(result["blocked"], result["address"]) for result in left] == [
        ("169.254.169.254", "http://169.254.169.254/latest"),
        ("10.0.0.5", "http://10.0.0.5/secret"),
        ("myself.example (127.0.0.1)", "http://myself.example/admin"),
    ]
    direct = [
        request
        for connection in site.connections
        for request in connection.requests
        if request.path.startswith("/direct-")
    ]
    assert not [request for request in direct if "Chrome/" not in (request.get("user-agent") or "")]
    # Chrome names it only over TLS.
    named = [request for request in direct if request.get("sec-fetch-dest")]
    purposes = {request.path.removeprefix("/direct-"): request.get("sec-fetch-dest") for request in named}
    data = dict.fromkeys(["fetch", "post", "xhr", "events"], "empty")
    assert purposes == data | {"module.js": "script", "script": "script", "worker.js": "worker"}

    # The same server records these, so it would have recorded any other connection before them.
    controls = ["127.0.0.1", "10.0.0.5", "169.254.169.254", "::1", "fd00::5"]
    for host in controls:
        with socket.create_connection((host, 80)) as control:
            control.sendall(b"GET / HTTP/1.1\r\n\r\n")
            assert control.recv(1)
    assert private(site)[known:] == controls


def private(site: Site) -> list[str]:
    return [connection.to for connection in site.connections if connection.to not in (SITE, SITE_V6, OTHER)]


def test_a_page_stays_where_chrome_stays(site: Site, render: Render) -> None:
    after = "setTimeout(() => write(), 700)"
    download = [("Content-Disposition", "attachment; filename=a.csv"), ("Content-Type", "text/csv")]
    site.answers |= {
        "/app": page(f"location.href = 'intent://open#Intent;end'; {after}"),
        "/mail": page(f"location.href = 'mailto:someone@site.example'; {after}"),
        "/download": page(f"location.href = '/file'; {after}"),
        "/file": Answer(b"a,b", download),
        "/ping": page(f"location.href = '/empty'; {after}"),
        "/empty": Answer(status=204),
        "/route": page(f"history.pushState(null, '', '/route/2?x=1'); {after}"),
        "/refused": page(f"location.href = '/denied'; {after}"),
        "/denied": page("write('go away')", status=403),
    }
    paths = ["app", "mail", "download", "ping", "route", "refused"]
    *stayed, refused = render(*({"url": f"http://site.example/{path}"} for path in paths))
    addresses = [f"http://site.example/{path}" for path in ("app", "mail", "download", "ping", "route/2?x=1")]
    assert [result["address"] for result in stayed] == addresses
    for result in stayed:
        assert "needle" in result["html"], result
    assert (refused["status"], refused["address"]) == (403, "http://site.example/denied")
    assert "go away" in refused["html"]


def test_a_page_that_keeps_leaving_is_followed_five_times(site: Site, render: Render) -> None:
    visits: list[str] = []

    def document(script: str) -> Callable[[Exchange], None]:
        def reply(exchange: Exchange) -> None:
            visits.append(exchange.request.path.partition("?")[0])
            answer = page(script, f"<p>visit {len(visits)}")
            exchange.reply(answer.body, headers=answer.headers)

        return reply

    def turn(exchange: Exchange) -> None:
        visits.append("/turn")
        exchange.reply(headers=[("Location", "/round")], status=302)

    site.answers |= {
        "/reloads": document("location.reload()"),
        "/changes": document("location.href = '/changes?' + Math.random()"),
        "/insists": document("setInterval(() => { location.href = '/insists?' + Math.random(); }, 20)"),
        "/round": document("location.href = '/turn?' + Math.random()"),
        "/turn": turn,
    }
    for path, expected in {
        "/reloads": ["/reloads"] * 6,
        "/changes": ["/changes"] * 6,
        "/insists": ["/insists"] * 6,
        # A redirect belongs to the step that led to it.
        "/round": ["/round", *["/turn", "/round"] * 5],
    }.items():
        visits.clear()
        [result] = render({"url": f"http://site.example{path}", "need": "something else", "within": 3000})
        assert visits == expected
        assert f"visit {len(visits)}" in result["html"]
        assert path == "/insists" or result["ms"] < 1000, result


def test_a_check_clears_with_its_cookies(site: Site, render: Render) -> None:
    """The page answers a riddle in a form, like the checks of some sites."""
    seen: list[str] = []
    order: list[str] = []

    def gate(exchange: Exchange) -> None:
        cookies = exchange.request.get("cookie") or ""
        if exchange.request.method == "POST":
            seen.append(exchange.request.body.decode())
            passed = [("Set-Cookie", "pass=yes; Path=/; HttpOnly; Max-Age=600"), ("Location", "/gate?in")]
            exchange.reply(headers=[*passed, ("Set-Cookie", "riddle=; Max-Age=0")], status=303)
        elif "pass=yes" in cookies:
            seen.append(cookies)
            order.extend(name.lower() for name, _ in exchange.request.headers)
            exchange.reply(b"<!doctype html><p>needle", headers=HTML)
        else:
            script = "document.cookie = 'mine=1; path=/'; answer.value = document.cookie; document.forms[0].submit()"
            form = "<form method=post><input name=answer id=answer></form>"
            answer = page(script, form, [("Set-Cookie", "riddle=7"), ("Set-Cookie", "hidden=2; HttpOnly")])
            exchange.reply(answer.body, headers=answer.headers)

    trail = [("Set-Cookie", "trail=0; Path=/"), ("Location", "/gate")]
    site.answers |= {"/gate": gate, "/start": Answer(status=302, headers=trail)}
    [result] = render({"url": "https://site.example:8443/start", "need": "needle"})
    assert result["address"] == "https://site.example:8443/gate?in"
    assert result["sent"] == "<!doctype html><p>needle"
    assert seen[0] == "answer=trail%3D0%3B+riddle%3D7%3B+mine%3D1"
    assert set(seen[1].split("; ")) == {"trail=0", "mine=1", "hidden=2", "pass=yes"}
    assert sorted(result["cookies"]) == [["hidden", "2"], ["mine", "1"], ["pass", "yes"], ["trail", "0"]]
    # Chrome's order after a redirect.
    assert order.index("sec-fetch-dest") < order.index("sec-ch-ua")


def test_data_goes_out_whole_and_refusals_are_noted(site: Site, render: Render) -> None:
    received: dict[str, bytes] = {}

    def keep(exchange: Exchange) -> None:
        received[exchange.request.path] = exchange.request.body
        exchange.reply(b"ok")

    site.answers |= {
        "/sends": page(
            "const all = Uint8Array.from({ length: 300000 }, (_, i) => i % 256);"
            "const status = (path, options) => fetch(path, options).then(answer => answer.status);"
            "Promise.all([status('/kept?bytes', { method: 'POST', body: all }),"
            "  status('/kept?text', { method: 'PUT', body: '\\u00e9\\ud83d\\ude00' }),"
            "  ...[401, 403, 404, 429, 451, 500].map(n => status('/status/' + n)),"
            "  status('http://other.example/status/403')]).then(all => write(all.join()))"
        ),
        "/kept": keep,
    }
    site.answers |= {f"/status/{status}": Answer(status=status) for status in (401, 403, 404, 429, 451, 500)}
    [result] = render({"url": "http://site.example/sends"})
    assert "200,200,401,403,404,429,451,500,403" in result["html"]
    assert received == {"/kept?bytes": bytes(range(256)) * 1171 + bytes(range(224)), "/kept?text": "é😀".encode()}
    refused = [[f"http://site.example/status/{status}", status] for status in (401, 403, 429, 451)]
    assert sorted(result["refused"]) == sorted([*refused, ["http://other.example/status/403", 403]])


def test_scripts_see_the_browser_that_the_site_sees(site: Site, render: Render) -> None:
    """Chrome on this computer is the reference. Only its own name differs, because it runs without a window."""
    probe = """
        const names = ["userAgent", "appVersion", "platform", "vendor", "webdriver", "language", "product"];
        const about = Object.fromEntries(names.map(name => [name, navigator[name]]));
        const details = ["architecture", "bitness", "formFactors", "fullVersionList", "model", "platformVersion",
                         "uaFullVersion", "wow64"];
        about.brands = navigator.userAgentData?.brands;
        about.own = Object.getOwnPropertyNames(navigator);
        about.native = String(Object.getOwnPropertyDescriptor(Navigator.prototype, "userAgent").get) + setTimeout;
        const all = navigator.userAgentData?.getHighEntropyValues(details);
        Promise.resolve(all).then(details => write(JSON.stringify({ ...about, details })));"""
    site.answers["/about"] = page(probe)
    url = "https://site.example/about"
    chrome, katik = render({"url": url}, {"url": url, "who": "katik"})
    program = ["google-chrome", "--headless=new", "--no-sandbox", "--disable-gpu", "--virtual-time-budget=3000"]
    command = [*program, "--ignore-certificate-errors", "--dump-dom", url]
    shown = subprocess.run(command, capture_output=True, text=True, timeout=30, check=True).stdout

    def told(page: str) -> dict:
        found = re.search(r"<p>(\{.*\})</p>", page)
        assert found, page
        return json.loads(html.unescape(found[1]))

    assert told(chrome["html"]) == told(shown.replace("HeadlessChrome", "Chrome"))
    assert told(chrome["html"])["details"]["fullVersionList"]
    assert told(katik["html"])["userAgent"] == "Katik/0.1"
