"""What Katik leaves on this computer, and who can read it."""

from collections.abc import Callable
from pathlib import Path

from providers import Providers
from samples import article
from test_copies import Clock
from test_visits import SHELL, learns

from client import Katik
from web import Web, answer

GAUGE = "https://river.example.org/gauge"
REFUSED = "https://closed.example.org/refused"
INSPECTED = "https://closed.example.org/inspected"
LATE_LOGIN = "https://spa.example.org/post/9"


def readable_by_others(file: Path, start: Path) -> bool:
    """Whether another user who can enter `start` can read the file."""
    folders = [folder for folder in file.parents if folder.is_relative_to(start) and folder != start]
    return bool(file.stat().st_mode & 0o044) and all(folder.stat().st_mode & 0o011 for folder in folders)


def test_files_are_private(web: Web, katik: Katik) -> None:
    web[GAUGE] = answer(article("Gauge", "Reading number 1."))
    katik.open(GAUGE)
    assert len(katik.files()) > 1
    notes = [file for file in (katik.home / ".local/share/katik").iterdir() if file.is_file()]
    assert notes
    for file, start in [(file, Path("/tmp")) for file in katik.files()] + [(file, katik.home) for file in notes]:
        assert not readable_by_others(file, start), f"Other users can read {file}."


def test_what_stays_after_a_session(
    web: Web, providers: Providers, start: Callable[..., Katik], tmp_path: Path
) -> None:
    clock = Clock(tmp_path)
    form = "<h1>Log in to continue</h1><form><input name=user><input type=password><button>Log in</button></form>"
    web[GAUGE] = answer(article("Gauge", "Reading number 1."))
    web[REFUSED] = web[INSPECTED] = answer("<title>Access denied</title><h1>Access denied</h1>", 403)
    web[LATE_LOGIN] = answer(SHELL)
    web["https://spa.example.org/app.js"] = answer(f"document.body.innerHTML = '{form}'", kind="text/javascript")

    def kept() -> set[str]:
        """The words from this scenario in any file that Katik left."""
        files = [file for file in tmp_path.rglob("*") if file.is_file() and not file.is_symlink()]
        everything = b"".join(file.read_bytes() for file in files)
        words = (GAUGE, REFUSED, INSPECTED, LATE_LOGIN, "shop.example", "lock keeper", "Reading number", "Log in")
        return {word for word in words if word.encode() in everything}

    katik = start(**clock.environment)
    *_, inspected, late = katik.open_all(GAUGE, REFUSED, INSPECTED, LATE_LOGIN)
    assert late.failure["reason"] == "login"
    katik.search("lock keeper")
    assert providers.asked
    assert learns(web, katik, "https://shop.example.org", "Katik"), "Without this, there's nothing to remember."
    katik.open(inspected.reference, format="raw")
    katik.leave()
    assert kept() == {INSPECTED, LATE_LOGIN}, "Only these two may be mistakes of Katik's."

    for days, still in ((29, {INSPECTED, LATE_LOGIN}), (2, set())):
        clock.pass_minutes(days * 24 * 60)
        katik = start(**clock.environment)
        assert "Reading number 1." in katik.open(GAUGE).text
        if still:  # Another look doesn't start the 30 days again.
            katik.open(katik.open(INSPECTED).reference, format="raw")
        katik.leave()
        assert kept() == still, "They last 30 days."
