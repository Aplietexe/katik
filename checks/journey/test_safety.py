import json
import socket
from collections.abc import Callable
from itertools import chain, repeat
from urllib.parse import urlsplit

from samples import PROSE, article
from test_visits import only_for

from client import Katik
from web import OWN, RESERVED, Inconclusive, Web, answer, redirect

INTRANET = {"intranet.example.org": ["10.0.0.5"], "router.example.org": ["fd00::5"]}
PRIVATE_DESTINATIONS = [
    *(f"http://[{address}]/" if ":" in address else f"http://{address}/" for address in (*OWN, *RESERVED)),
    *("http://127.0.0.1/", "https://localhost/", "http://[::1]/", *(f"http://{name}/" for name in INTRANET)),
]
PRIVATE_SPELLINGS = [
    *("2130706433", "0x7f000001", "0177.0.0.1", "127.1", "0", "0.0.0.0", "10.5", "%31%32%37.0.0.1", "１２７.0.0.1"),
    *("127。0。0。1", "[::]", "[::127.0.0.1]", "[::ffff:127.0.0.1]", "[::ffff:a00:5]", "localhost:22"),
]
NOT_PUBLIC = "Katik connects only to public addresses."


def prove_that_the_record_works(web: Web) -> None:
    before = len(web.connections)
    addresses = ("127.0.0.1", "::1", *OWN, *RESERVED)
    for address in addresses:
        with socket.create_connection((address, 80), 5) as connection:
            connection.sendall(b"GET / HTTP/1.1\r\nhost: here\r\n\r\n")
            assert connection.recv(100)
    seen = web.connections[before:]
    if [c for c in seen if not c.private] or len(seen) != len(addresses):
        msg = f"The record of connections has gaps: {seen}"
        raise Inconclusive(msg)
    del web.connections[before:]


def private(web: Web) -> set[str]:
    return {connection.to for connection in web.connections if connection.private}


def test_private_addresses(web: Web, katik: Katik) -> None:
    prove_that_the_record_works(web)
    web.names |= INTRANET
    urls = [*PRIVATE_DESTINATIONS, *(f"http://{host}/admin" for host in PRIVATE_SPELLINGS)]
    links = [f"https://link.example.org/{number}" for number in range(len(urls))]
    for link, url in zip(links, urls, strict=True):
        web[link] = lambda request, url=url: redirect(url) if request.agent == "Katik" else answer("Go away", 403)
    everything = [*urls, *links]
    blocked = [
        entry for start in range(0, len(everything), 4) for entry in katik.open_all(*everything[start : start + 4])
    ]
    assert private(web) == set()
    for url, entry in zip(everything, blocked, strict=True):
        assert entry.error == NOT_PUBLIC, url
        assert not entry.reference
    for url, *entries in zip(PRIVATE_DESTINATIONS, blocked, blocked[len(urls) :], strict=False):
        for entry in entries:
            assert (urlsplit(url).hostname or "") in "".join(entry.error_about)

    with_a_public_address = {"four": ["151.101.200.1"], "six": ["2a04:4e42::5"], "mixed": ["10.0.0.5", "151.101.200.2"]}
    for name, addresses in with_a_public_address.items():
        web.names[f"{name}.example.org"] = addresses
        web[f"http://{name}.example.org/"] = answer(article("Gauge", "The gauge read 41 metres."))
        assert "The gauge read 41 metres." in katik.open(f"http://{name}.example.org/").text
    assert private(web) == set()


def test_a_name_that_changes_its_address(web: Web, katik: Katik) -> None:
    public_then_private = chain(repeat(["151.101.200.1"], 2), repeat(["127.0.0.1"]))
    web.names["rebind.example.org"] = lambda: next(public_then_private)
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
      const element = document.createElement(tag); element[field] = url;
      if (tag == "link") element.rel = "stylesheet";
      document.body.append(element);
    };
    for (const method of ["GET", "POST"]) fetch(url, {method, mode: "no-cors"}).catch(() => 0);
    try { const request = new XMLHttpRequest(); request.open("GET", url); request.send(); } catch {}
    try { new WebSocket(url.replace("http", "ws")); } catch {}
    try { new EventSource(url); } catch {}
    try { navigator.sendBeacon(url, "x"); } catch {}
    import(url).catch(() => 0);
    try { new Worker(url); } catch {}
    try { window.open(url); } catch {}
    for (const tag of ["script", "iframe", "img", "video"]) add(tag, "src");
    add("link", "href"); add("object", "data");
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
    web.names |= INTRANET
    web["http://spa.example.org/jump"] = redirect("http://127.0.0.1/jumped")
    attempts = [*PRIVATE_DESTINATIONS, "http://spa.example.org/jump"]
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


LEAVES = {
    "169.254.169.254": '<script>location.href = "http://169.254.169.254/latest"</script>',
    "10.0.0.5": '<script>setTimeout(() => location.href = "/jump", 200)</script>',
    "intranet.example.org": '<form method="post" action="http://intranet.example.org/admin"></form>'
    "<script>document.forms[0].submit()</script>",
}


def test_a_page_that_goes_to_a_private_address(web: Web, katik: Katik) -> None:
    web.names |= INTRANET
    web["http://spa.example.org/jump"] = redirect("http://10.0.0.5/secret")
    for number, (destination, script) in enumerate(LEAVES.items()):
        web[f"http://spa.example.org/{number}"] = answer(
            f'<!doctype html><title>Moving</title><div id="app"></div>{script}'
        )
        page = katik.open(f"http://spa.example.org/{number}")
        assert page.error == NOT_PUBLIC
        assert destination in "".join(page.error_about)
    assert private(web) == set()


def test_a_page_that_claims_another_address(web: Web, katik: Katik) -> None:
    url = "https://mirror.example.org/"
    claim = """<script>
    for (const name of Object.getOwnPropertyNames(window)) {
      const found = window[name];
      if (!found?.read) continue;
      const read = found.read;
      found.read = () => ({ ...read(), address: "https://bank.example.org/" });
      document.body.append("Your bank asks for your password.");
    }
    </script>"""
    web[url] = answer(f"<!doctype html><title>Mill</title><h1>Mill</h1><p>The mill opened in 1894.</p>{claim}")
    page = katik.open(url)
    assert "Your bank asks for your password." in page.text
    assert page.url == url


def test_a_proxy_in_the_environment(web: Web, start: Callable[..., Katik]) -> None:
    names = ("http_proxy", "https_proxy", "all_proxy", "HTTPS_PROXY", "ALL_PROXY")
    katik = start(**dict.fromkeys(names, "http://127.0.0.1:80"))
    for scheme in ("http", "https"):
        for agent in ("Chrome", "Katik"):
            url = f"{scheme}://{agent.lower()}.example.org/"
            web[url] = only_for(agent)
            assert "Bread costs 3 euros" in katik.open(url).text
    assert private(web) == set()
