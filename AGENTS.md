# Agents

Read the [requirements](requirements.md) and [assumptions](assumptions.md) before changing code. Those two files and this one take precedence over global skills. Aim for high confidence that Katik meets each requirement wherever the assumptions hold.

## Handling failures and cleanup

For a reported failure, tell the owner what the caller did, what they got and what they should have got. Leave internal names out of the explanation. If Katik already meets the requirements under the assumptions, skip the change.

For failures and edge cases, use the first step that fits. Before adding code or tests, tell the owner in chat why the earlier steps don't fit, then continue without waiting for a reply.

1. Check whether an assumption excludes the case. If appropriate, [propose a change](assumptions.md#adding-or-changing-assumptions).
2. Remove or simplify code so the problem can't arise.
3. Fix the general rule where it's defined.
4. If an observed case breaks a requirement and no simpler rule covers it, add a narrow exception and name the site or pattern it covers.

No rule about how pages are built holds on every site. If the requirements hold, a page that comes out badly isn't a defect. Add or change a rule only if that clearly helps pages on many different sites and the gain is worth the code it adds. Handle a single site by name only if people often open it, the gain is large and someone has tried it by hand. In doubt, choose the simpler code.

When Katik misses a block or takes an ordinary page for one, add the page to the [known mistakes](#block-detection). If only a live visit shows the problem, add the address to the list for `./check reach`. Neither needs a one-off test or a fix.

In the area you're changing, remove code, tests, limits and compatibility layers that serve neither a requirement nor an [optimization direction](requirements.md#optimization-directions). This includes anything that handles only excluded cases. Drop a redundant check when the others independently cover everything it verifies.

## Code and simplicity

- Implement only the behavior in the requirements. Update them when the owner requests new behavior.
- Keep each invariant in one place. Separate decisions from I/O and clocks so tests can control the order and timing of events.
- Parse external input into typed values on arrival. Use a single formatter to mark remote text as it leaves Katik.
- Confine networking and unsafe code to the network layer. That keeps calls to the HTTP client's C API together for review.
- Handle unexpected errors at the top level so the caller gets an error and the session can continue.
- Split files along domain or I/O boundaries. Line count alone doesn't justify a split.
- Only a requirement, an optimization direction or an external constraint such as an API limit justifies a cutoff that stops valid work.
- Fix compiler, Clippy, Ruff and `ty` errors. Don't hide them with inline ignores or unchecked casts.
- Don't add or keep scripts to enforce these rules. They'd add more tooling to maintain.

## Verification

Follow the global `verification` skill to keep feedback fast and judge the shipped program independently on real inputs. Keep exploratory harnesses, planted bugs and scripts that recreate them out of Git.

Run Linux builds, lint and the checks below on Heaven with `hvn`. Follow the global `heaven` skill for uploads and sandbox management. Keep editing, Git and light checks local.

| Command | When to run | Checks |
|---|---|---|
| `./check` | While editing | Lint, types and program logic on controlled inputs |
| `./check journey` | Before merging | Installed program over MCP against controlled sites and providers on Linux |
| `./check blocks` | After changes to block detection, and before release | Which saved public pages Katik takes for [blocks](#block-detection), offline |
| `./check chrome` | After browser or HTTP client changes, and before release | What a site sees compared with real Chrome |
| `./check reach` | After changes affecting which pages open, and before release | Live visits through the owner's connection, under the [rules for sweeps](#when-to-ask-the-owner) |

Checks judge the current build by itself. None of them compares it with an older one.

GitHub runs `./check`, `./check journey` and `./check chrome` on every PR and on `main`.

Give each worker a fork of the stopped Medium sandbox `katik-linux` and reuse it across edits. Workers check the paths they change. One agent runs the slow suites on the combined changes.

Keep saved pages and research URL lists outside Git. They live in `/work/katik-checks` on Heaven and in `~/.local/share/katik-checks` on WSL.

Run `reach` on one of the owner's computers. A tunnel from Heaven adds about a second to each new connection. Of 60 pages, 47 opened directly and only 32 through the tunnel. For WSL, build the program on the fork with `./release` and copy it.

```sh
built="$sandbox.hvn:/work/katik/target" here=target/installed/versions/0.1.0
mkdir -p $here
scp -F ~/.config/heaven/ssh/config "$built/ubuntu-22.04/release/katik" "$built/installed/versions/0.1.0/lightpanda" $here
./check reach
```

Run one sweep at a time because the owner's computers share a connection.

### Block detection

Catching blocks is an [optimization direction](requirements.md#optimization-directions), so Katik doesn't have to get every page right. `./check blocks` compares its decision on each saved page with a label that says whether the page is a block. The collection has two groups.

- **Working pages** are those that Katik gets right. The check fails if one of them comes out wrong, so that regressions show.
- **Known mistakes** are those that Katik gets wrong, each with a note on what happens. The check lists them but never fails because of them, and they don't hold up a merge or a release.

When a known mistake comes out right, move it to the working pages. If a change clearly helps many sites but breaks a few working pages, move those to the known mistakes and say so in the PR.

### Release platforms

Try the installed tools in all four clients on the owner's computers. Measure latency there, and check native DNS and IPv6 too.

- Check Ubuntu 22.04 separately because builds from newer systems can fail to start there. Confirm that Windows can launch Katik in WSL and read the files it saves.
- On Linux and native macOS, verify that neither HTTP nor the browser can reach private destinations, including through redirects and requests a page starts. Confirm that the same listener records a known connection before trusting an empty log.

## Reviews and shipping

Use the global `council` skill when asked or before shipping substantial changes. If successive rounds expand the work or repeat similar findings, stop patching and reconsider the design or assumptions.

You can edit background notes freely, but they don't justify new behavior or tests. Before merging a PR, record any owner decisions it relies on in the requirements, assumptions or this file. Keep temporary plans, review logs and scratch notes out of Git and delete them once the last PR that needs them merges.

By default (`full-stop`), finish implementation, checks and review, then open the PR and wait for the owner before merging. If the owner requests `full-send`, merge once checks pass, reviewers approve and the owner has no pending decisions.

## When to ask the owner

Make routine choices yourself, including dependencies, check commands and code organization. If an action would still affect the owner after they reject the PR, ask first unless they requested it. Otherwise keep working until you're done or blocked.

A few visits to public pages are routine. Ask before an unrequested full sweep because sites may block the owner's connection. The same rule applies to spending search or model API credit, incurring charges beyond normal use of dev tools, uploading private collections to services other than Heaven or editing live MCP registrations or user settings.

Keep working when you need to propose an assumption, change requirements beyond the request, edit policy here or settle a major ambiguity. Choose the simplest design and record user-visible decisions in the requirements. Finish checks and review, put a direct question for each pending decision at the top of the PR description and wait for approval before merging, even under `full-send`.
