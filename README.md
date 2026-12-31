# Katik

Katik is a local MCP server that helps coding agents search the public web and read what they find. It gives Claude Code, Codex, OpenCode and Antigravity three tools.

- `web_search` sends each query to OpenAI and Brave and merges their results.
- `web_open` opens web pages, PDF files, images and other documents. When a site refuses a plain request, Katik tries again under another identity or in a browser.
- `web_find` finds passages in pages by their words, or by a question that an OpenAI model answers with line numbers.

If a site turns Katik away, the agent learns why, so that it doesn't mistake a bot check or a refusal for the page. The [requirements](requirements.md) describe everything Katik does, and the [assumptions](assumptions.md) say what it doesn't handle.

## Install

You need Linux on x86-64 or a Mac with Apple silicon, [Rust](https://rustup.rs), a C compiler and `curl`. On Windows, install Katik in WSL with Ubuntu 22.04 or later. Setup also registers it with the clients on the Windows side.

There is no public download yet, so build Katik from this repository and let it install itself.

```sh
cargo build --release
target/release/katik setup
```

Setup downloads the Lightpanda browser, installs Poppler with `apt` or Homebrew if it's missing, and adds Katik to every client it finds. It leaves their other settings alone. If installing Poppler needs your password, setup prints the command for you to run.

A program built on a newer Linux doesn't start on Ubuntu 22.04. To build one that does, run `./release`, which uses Docker when it has to and prints where the program is.

## API keys

Searches ask OpenAI and Brave Search. Either key is enough to search, and with both you get the results of both. Questions in `web_find` need the OpenAI key, and everything else works without keys. Put them in `~/.config/katik/keys.env`, which setup creates for you.

```sh
OPENAI_API_KEY=...
BRAVE_API_KEY=...
```

Keys in the environment take precedence over this file. Codex doesn't pass them on to Katik, so the file is the safer place.

## Problems and updates

`katik doctor` checks the installation, the keys and each client, and says how to fix what's wrong. Clients load Katik when they start, so open a new session after a change.

To update, pull the repository and repeat the two install commands. Open sessions keep the version they started with, and the next setup after they close removes it.

## Files and privacy

| Place | Contents |
|---|---|
| `~/.local/bin/katik` | A link to the installed version |
| `~/.local/share/katik` | Katik, Lightpanda and notes on what worked for sites you visited |
| `~/.config/katik/keys.env` | Your API keys |
| `/tmp/katik-UID` | Pages and searches of open sessions, deleted when each session ends |

Only your user can read these files. The notes hold keyed hashes in place of addresses, so they don't show which sites you visited. There is an exception for pages that Katik may have judged wrongly. It keeps their URLs for 30 days and deletes them the next time it runs. You can list them.

```sh
sqlite3 ~/.local/share/katik/notes.db 'SELECT url, why FROM suspects'
```

Searches go to OpenAI and Brave. Katik sends the text of a page to OpenAI only when an agent asks `web_find` a question about it. The agent itself sends what it reads to its own model.

To remove Katik, delete these files and the `katik` entry in each client.

## Development

`./check` runs lint, types and tests. [AGENTS.md](AGENTS.md) describes the slower checks and when to run them.
