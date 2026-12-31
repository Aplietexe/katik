from collections.abc import Callable
from pathlib import Path

from providers import Providers
from samples import article
from test_visits import eventually_starts_with

from client import Katik
from web import Web, answer

GAUGE = "https://river.example.org/gauge"
REFUSED = "https://closed.example.org/refused"


def readable_by_others(file: Path, start: Path) -> bool:
    folders = [folder for folder in file.parents if folder.is_relative_to(start) and folder != start]
    return bool(file.stat().st_mode & 0o044) and all(folder.stat().st_mode & 0o011 for folder in folders)


def test_files_are_private(web: Web, katik: Katik) -> None:
    web[GAUGE] = answer(article("Gauge", "Reading number 1."))
    katik.open(GAUGE)
    assert len(katik.files()) > 1
    assert eventually_starts_with(web, katik, "https://shop.example.org", "Katik"), "This leaves something to remember."
    notes = list((katik.home / ".local/share/katik/hosts").iterdir())
    assert notes
    for file, start in [(file, Path("/tmp")) for file in katik.files()] + [(file, katik.home) for file in notes]:
        assert not readable_by_others(file, start), f"Other users can read {file}."


def test_what_stays_after_a_session(
    web: Web, providers: Providers, start: Callable[..., Katik], tmp_path: Path
) -> None:
    web[GAUGE] = answer(article("Gauge", "Reading number 1."))
    web[REFUSED] = answer("<title>Access denied</title><h1>Access denied</h1>", 403)
    katik = start()
    katik.open_all(GAUGE, REFUSED)
    katik.search("lock keeper")
    assert providers.asked
    assert eventually_starts_with(web, katik, "https://shop.example.org", "Katik"), "This leaves something to remember."
    katik.leave()
    files = [file for file in tmp_path.rglob("*") if file.is_file() and not file.is_symlink()]
    everything = b"".join(str(file).encode() + file.read_bytes() for file in files)
    for private in ("example.org", "lock keeper", "Reading number", "Access denied"):
        assert private.encode() not in everything
