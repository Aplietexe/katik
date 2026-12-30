#!/usr/bin/python3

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
        command, *more = servers[name]
        print(f"{name}:\n  Command: {command}\n  Args: {' '.join(more)}")
    case ("agy", ["mcp", "list"]) | ("opencode", ["debug", "config", "--standalone"]):
        print(json.dumps(servers))
    case name, _:
        sys.exit(f"{name}: can't do {' '.join(arguments)}")
settings.write_text(json.dumps(servers))
