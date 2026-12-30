"""Installing, updating and diagnosing Katik, with stand-ins for the coding agents and for GitHub."""

import json
import os
import shutil
import subprocess
from collections.abc import Callable
from pathlib import Path, PureWindowsPath
from stat import S_IMODE

import pytest
from samples import PROSE
from test_visits import SHELL

from client import BRAVE_KEY, OPENAI_KEY, Katik
from web import CUT, Web, answer, redirect

RELEASE = "https://github.com/lightpanda-io/browser/releases/download/1.0.11/lightpanda-x86_64-linux"
DOWNLOAD = "https://release-assets.example.org/lightpanda"
PAGE = "https://spa.example.org/"
(PROGRAM,) = Path(os.environ["KATIK_VERSIONS"]).glob("*/katik")
BROWSER = (PROGRAM.parent / "lightpanda").read_bytes()
WHOLE = answer(BROWSER, kind="application/octet-stream")


class Computer:
    """A home directory with coding agents in it, none of them on the PATH."""

    def __init__(self, web: Web, home: Path) -> None:
        self.home = home
        self.command = home / ".local/bin/katik"
        self.versions = home / ".local/share/katik/versions"
        self.keys = home / ".config/katik/keys.env"
        self.environment = {"HOME": str(home), "PATH": "/usr/local/bin:/usr/bin:/bin", "LANG": "C.UTF-8"}
        folders = {"claude": ".local/bin", "codex": ".nvm/versions/node/v24.1.0/bin", "opencode": ".opencode/bin"}
        self.agents = [add_agent(home / folder, name) for name, folder in folders.items()]
        web[RELEASE] = redirect(DOWNLOAD)
        web[DOWNLOAD] = WHOLE
        text = "".join(f"<p>{p}</p>" for p in PROSE)
        web[PAGE] = answer(SHELL)
        web[f"{PAGE}app.js"] = answer(f"document.body.innerHTML = '{text}'", kind="text/javascript")

    def run(self, program: Path, *arguments: str) -> tuple[int, str]:
        command = [program, *arguments]
        done = subprocess.run(command, env=self.environment, cwd="/", capture_output=True, text=True, check=False)
        return done.returncode, done.stdout + done.stderr

    def newer(self) -> Path:
        """Another build, as an update brings it."""
        program = self.home / "downloads/katik"
        program.parent.mkdir(exist_ok=True)
        program.write_bytes((program if program.exists() else PROGRAM).read_bytes() + b"\n")
        program.chmod(0o755)
        return program


def add_agent(folder: Path, name: str) -> Path:
    folder.mkdir(parents=True, exist_ok=True)
    return Path(shutil.copy(Path(__file__).with_name("coding_agent.py"), folder / name))


def servers(agent: Path) -> dict[str, list[str]]:
    return json.loads(Path(f"{agent}.json").read_text())


def runs(katik: Katik) -> Path:
    return Path(f"/proc/{katik.process.pid}/exe").readlink()


def opens_a_page_with_scripts(katik: Katik) -> bool:
    return PROSE[0] in katik.open(PAGE, refresh=True).text


@pytest.fixture
def home(tmp_path: Path) -> Path:
    """Nothing is installed in it yet."""
    return tmp_path


@pytest.fixture
def computer(web: Web, home: Path) -> Computer:
    return Computer(web, home)


def test_setup_and_an_update(web: Web, computer: Computer, start: Callable[..., Katik]) -> None:
    code, said = computer.run(PROGRAM, "doctor")
    assert code == 1
    assert "setup" in said

    code, said = computer.run(PROGRAM, "setup")
    assert code == 0, said
    for agent in computer.agents:
        assert servers(agent) == {"other": ["other-server"], "katik": [str(computer.command)]}
    assert S_IMODE(computer.keys.stat().st_mode) == 0o600
    code, said = computer.run(computer.command, "doctor")
    assert code == 1
    for name in ("OPENAI_API_KEY", "BRAVE_API_KEY"):
        (line,) = [line for line in said.splitlines() if name in line]
        assert str(computer.keys) in line
    with computer.keys.open("a") as keys:
        keys.write(f"OPENAI_API_KEY={OPENAI_KEY}\nBRAVE_API_KEY='{BRAVE_KEY}'\n")
    code, said = computer.run(computer.command, "doctor")
    assert code == 0, said
    assert OPENAI_KEY not in said and BRAVE_KEY not in said

    old = start()
    assert opens_a_page_with_scripts(old)
    code, said = computer.run(computer.newer(), "setup")
    assert code == 0, said
    new = start()
    assert runs(new) != runs(old)
    assert opens_a_page_with_scripts(old), "A running session keeps its version, with the browser."
    assert opens_a_page_with_scripts(new)
    assert len(web.seen(DOWNLOAD)) == 1, "The browser is here already."
    assert BRAVE_KEY in computer.keys.read_text()
    for agent in computer.agents:
        assert servers(agent) == {"other": ["other-server"], "katik": [str(computer.command)]}

    old.leave()
    (computer.versions / ".DS_Store").touch()  # Finder leaves one in every folder that it shows.
    code, said = computer.run(computer.command, "setup")
    assert code == 0, said
    left = [version / "katik" for version in computer.versions.iterdir() if version.is_dir()]
    assert left == [runs(new)], "Old versions go."


HALF = len(BROWSER) // 2
DOWNLOADS = {
    "cut": answer([BROWSER[:HALF], CUT], kind="application/octet-stream"),
    "changed": answer(BROWSER[:HALF] + b"!" + BROWSER[HALF + 1 :], kind="application/octet-stream"),
    "gone": answer("<h1>Not found</h1>", 404),
}


def test_a_browser_that_does_not_arrive(web: Web, computer: Computer, start: Callable[..., Katik]) -> None:
    computer.run(PROGRAM, "setup")
    # The next version of Katik needs another browser than this one.
    (browser,) = computer.versions.glob("*/lightpanda")
    with browser.open("ab") as file:
        file.write(b"\n")
    installed = computer.command.resolve()
    newer = computer.newer()
    for name, download in DOWNLOADS.items():
        web[DOWNLOAD] = download
        code, said = computer.run(newer, "setup")
        assert code == 1, name
        assert "Lightpanda" in said, name
        assert computer.command.resolve() == installed, name
        assert opens_a_page_with_scripts(start()), name
    web[DOWNLOAD] = WHOLE
    code, said = computer.run(newer, "setup")
    assert code == 0, said
    assert computer.command.resolve() != installed
    assert opens_a_page_with_scripts(start())


def test_clients_on_windows(computer: Computer, start: Callable[..., Katik]) -> None:
    """In WSL, the agents of Windows start Katik too, and open its files by the names that Windows has for them."""
    windows = Path("/mnt/c/Windows/System32")
    agent = add_agent(windows / "agents", "claude")
    scripts = {
        windows / "cmd.exe": 'cd "${0%/*}/agents" && shift && [ "$1" = where ] && exec ls "$2"\nexec ./"$@"',
        computer.home / "bin/wslpath": r"""[ "$*" = '-w /' ] && printf '%s\n' '\\wsl.localhost\Ubuntu\'""",
    }
    for script, lines in scripts.items():
        script.parent.mkdir(parents=True, exist_ok=True)
        script.write_text(f"#!/bin/sh\n{lines}\n")
        script.chmod(0o755)
    computer.environment["PATH"] += f":{computer.home}/bin"
    code, said = computer.run(PROGRAM, "setup")
    assert code == 0, said
    wsl, options = ["wsl.exe", "-d", "Ubuntu", "-e", str(computer.command)], ["--windows-paths"]
    assert servers(agent) == {"other": ["other-server"], "katik": wsl + options}

    page = start(*options, PATH=computer.environment["PATH"]).open(PAGE)
    assert page.saved
    shown = PureWindowsPath(str(page.saved))
    assert shown.drive == r"\\wsl.localhost\Ubuntu"
    assert PROSE[0] in Path("/", *shown.parts[1:]).read_text()
