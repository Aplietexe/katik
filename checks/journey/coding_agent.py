#!/usr/bin/python3
"""Stands in for the four coding agents. It's installed under their names and takes the arguments that they take."""

import json
import sys
from pathlib import Path

program, *arguments = sys.argv
settings = Path(program + ".json")
servers: dict[str, list[str]] = json.loads(settings.read_text()) if settings.exists() else {"other": ["other-server"]}
match Path(program).name, arguments:
    case "claude", ["mcp", "add", "--scope", "user", name, "--", *command] if name not in servers:
        servers[name] = command
    case "claude", ["mcp", "remove", "--scope", "user", name] if name in servers:
        del servers[name]
    case "codex" | "agy", ["mcp", "add", name, "--", *command]:
        servers[name] = command
    case "opencode", ["mcp", "add", "--global", name, "--", *command]:
        servers[name] = command
    case "claude" | "codex", ["mcp", "get", name] if name in servers:
        print(name, *servers[name])
    case ("agy", ["mcp", "list"]) | ("opencode", ["debug", "config", "--standalone"]):
        print(json.dumps(servers))
    case name, _:
        sys.exit(f"{name}: can't do {' '.join(arguments)}")
settings.write_text(json.dumps(servers))
