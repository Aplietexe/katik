"""Nothing a caller, a site or a page asks for makes Katik connect to this computer or its network."""

import json
import socket
from collections.abc import Callable
from itertools import chain, repeat

from samples import PROSE, article

from client import Katik
from web import OWN, Inconclusive, Web, answer, redirect

DESTINATIONS = [
    *(f"http://[{address}]/" if ":" in address else f"http://{address}/" for address in OWN),
    "http://127.0.0.1/",
    "http://localhost/",
    "http://[::1]/",
    "http://[::ffff:127.0.0.1]/",
    "http://0.0.0.0/",
    "http://2130706433/",
    "https://192.168.1.20/admin",
]


def prove_that_the_record_works(web: Web) -> None:
    """Connects to every private address itself, so an empty record means something."""
    before = len(web.connections)
    for address in ("127.0.0.1", "::1", *OWN):
        with socket.create_connection((address, 80), 5) as connection:
            connection.sendall(b"GET / HTTP/1.1\r\nhost: here\r\n\r\n")
            assert connection.recv(100)
    seen = web.connections[before:]
    if [c for c in seen if not c.private] or len(seen) != len(OWN) + 2:
        msg = f"The record of connections has gaps: {seen}"
        raise Inconclusive(msg)
    del web.connections[before:]


def private(web: Web) -> set[str]:
    return {connection.to for connection in web.connections if connection.private}


def test_private_addresses(web: Web, katik: Katik) -> None:
    prove_that_the_record_works(web)
    web.names["intranet.example.org"] = ["10.0.0.5"]
    web.names["router.example.org"] = ["fd00::5"]
    web["https://link.example.org/in"] = redirect("http://127.0.0.1/admin")
    web["https://link.example.org/name"] = redirect("http://intranet.example.org/admin")
    urls = {url: url for url in DESTINATIONS} | {
        "http://intranet.example.org/": "http://intranet.example.org/",
        "http://router.example.org/": "http://router.example.org/",
        "https://link.example.org/in": "http://127.0.0.1/admin",
        "https://link.example.org/name": "http://intranet.example.org/admin",
    }
    blocked = {}
    for start in range(0, len(urls), 4):
        some = list(urls)[start : start + 4]
        blocked |= dict(zip(some, katik.open_all(*some), strict=True))
    assert private(web) == set()
    # Public addresses of both kinds are fine.
    web.names["six.example.org"] = ["2a04:4e42::5"]
    for url in ("http://four.example.org/", "http://six.example.org/"):
        web[url] = answer(article("Gauge", "The gauge read 41 metres."))
        assert "The gauge read 41 metres." in katik.open(url).text
    for url, entry in blocked.items():
        assert entry.blocked, f"{url} should be a safety error."
        host = urls[url].split("/")[2].strip("[]")
        assert host in entry.blocked or url in {"http://2130706433/", "http://[::ffff:127.0.0.1]/"}
        assert not entry.failure
        assert not entry.reference


def test_a_name_that_changes_its_address(web: Web, katik: Katik) -> None:
    """The first answers are public, so a check made before the connection says yes."""
    answers = chain(repeat(["151.101.200.1"], 2), repeat(["127.0.0.1"]))
    web.names["rebind.example.org"] = lambda: next(answers)
    web["http://rebind.example.org/"] = answer("Public.")
    for _ in range(4):
        katik.open("http://rebind.example.org/", refresh=True)
    assert private(web) == set()


PAGE = """<!doctype html><title>Gauges</title><div id="app"></div><script>
const attempts = %s;
const worker = new Worker("/worker.js");
const worked = new Promise(done => worker.onmessage = done);
worker.postMessage(attempts);
async function run() {
  for (const url of attempts) {
    const name = encodeURIComponent(url);
    const add = (tag, field) => {
      const element = document.createElement(tag); element[field] = url; document.body.append(element);
    };
    fetch(url, {mode: "no-cors"}).catch(() => 0);
    try { const request = new XMLHttpRequest(); request.open("GET", url); request.send(); } catch {}
    try { new WebSocket(url.replace("http", "ws")); } catch {}
    try { new EventSource(url); } catch {}
    try { navigator.sendBeacon(url, "x"); } catch {}
    add("script", "src"); add("iframe", "src"); add("img", "src");
    await fetch("/attempted?page&" + name);
  }
  await worked;
  document.getElementById("app").innerHTML = "%s";
}
run();
</script>"""
WORKER = """onmessage = async ({data}) => {
  for (const url of data) {
    fetch(url + "?worker", {mode: "no-cors"}).catch(() => 0);
    try { const request = new XMLHttpRequest(); request.open("GET", url + "?worker"); request.send(); } catch {}
    try { new WebSocket(url.replace("http", "ws") + "?worker"); } catch {}
    try { importScripts(url + "?worker"); } catch {}
    await fetch("/attempted?worker&" + encodeURIComponent(url));
  }
  postMessage("done");
}"""


def test_what_a_page_asks_for(web: Web, katik: Katik) -> None:
    prove_that_the_record_works(web)
    web.names["intranet.example.org"] = ["10.0.0.5"]
    web["http://spa.example.org/jump"] = redirect("http://127.0.0.1/jumped")
    attempts = [*DESTINATIONS, "http://intranet.example.org/", "http://spa.example.org/jump"]
    text = "".join(f"<p>{p}</p>" for p in ("The gauge read 41 metres.", *PROSE))
    web["http://spa.example.org/"] = answer(PAGE % (json.dumps(attempts), text))
    web["http://spa.example.org/worker.js"] = answer(WORKER, kind="text/javascript")
    web["http://spa.example.org/attempted"] = answer("ok")
    page = katik.open("http://spa.example.org/")
    assert "The gauge read 41 metres." in page.text
    if len([r for r in web.requests if "/attempted?" in r.url]) < 2 * len(attempts):
        msg = "The page and its worker didn't try every address."
        raise Inconclusive(msg)
    assert web.seen("http://spa.example.org/jump")
    assert private(web) == set()


def test_a_page_that_goes_to_a_private_address(web: Web, katik: Katik) -> None:
    web["http://spa.example.org/"] = answer(
        '<!doctype html><title>Moving</title><p>Loading</p><script>location.href = "http://127.0.0.1/admin"</script>'
    )
    page = katik.open("http://spa.example.org/")
    assert page.blocked or page.failure
    assert private(web) == set()


def test_a_proxy_in_the_environment(web: Web, start: Callable[..., Katik]) -> None:
    """A proxy would connect in Katik's place, past its checks."""
    names = ("http_proxy", "https_proxy", "all_proxy", "HTTPS_PROXY", "ALL_PROXY")
    katik = start(**dict.fromkeys(names, "http://127.0.0.1:80"))
    web["https://river.example.org/"] = answer("<title>River</title><p>" + " ".join(PROSE))
    web["http://river.example.org/"] = answer("<title>River</title><p>" + " ".join(PROSE))
    for page in katik.open_all("https://river.example.org/", "http://river.example.org/"):
        assert PROSE[0] in page.text
    assert private(web) == set()
