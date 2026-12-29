# Agents

Read [requirements.md](requirements.md) and [assumptions.md](assumptions.md) before changing code. Those two files are the owner's spec for Katik. Any other notes describing the codebase exist only to orient agents and are not authoritative, so you can edit or delete them without asking the owner.

The goal is high confidence that all requirements hold wherever the assumptions hold. This file, [requirements.md](requirements.md), and [assumptions.md](assumptions.md) take precedence over global skills.

## Handling failures and cleanup

Before adding defensive code or an edge-case test for a failure report, describe what the user did, what they got, and what they should have got. Do not mention internal symbols or modules. If the behavior already satisfies the requirements under the assumptions, skip the defensive change.

Work through these steps in order and stop at the first one that fits.

1. Check whether an assumption in [assumptions.md](assumptions.md) already excludes the case, or propose a new or wider assumption that does.
2. Remove or simplify code so the case cannot arise.
3. Fix the general rule in the single place responsible for it.
4. Add a narrow special case only when no simpler general rule can satisfy the requirement, and name the site or pattern it addresses.

Before adding code or a test for a failure or edge case, explain why the earlier steps do not fit. Removing code takes less justification, because it is enough to show that the code does not serve any requirement or optimization direction, or that an assumption rules the case out. The same applies to removing tests, and you can also delete a test when another one already catches the same failure mode. A real page that Katik mishandles joins the saved pages or listed sites instead of creating a one-off test.

Delete code, tests, internal limits, and compatibility layers that do not serve anything in `requirements.md`. Keep that cleanup to the area you are changing unless you are asked to clean up the whole repo.

## Code and simplicity

- Keep each invariant in one place, parse external input into typed values where it enters the program, and keep pure decision logic separate from I/O, clocks, and networking.
- Stick to behavior covered by `requirements.md`. When you add requested behavior, update `requirements.md` to match.
- Split files along domain or I/O boundaries. A line limit on its own is no reason to break a file apart.
- Internal limits or timeouts that stop valid work belong in the repo only when they come from a requirement or an outside constraint like an API cap or hardware ceiling.
- Keep untrusted remote text marked at one output boundary, restrict network access and unsafe code to the network layer, and route unexpected internal errors through one top-level boundary.
- Fix compiler, clippy, Ruff, and `ty` errors instead of hiding them behind inline ignores or unchecked casts.
- Do not write or keep custom scripts to enforce the rules in this file, because rules meant to keep code simple should not add tooling of their own.

## Verification, reviews, and shipping

- Follow the global `verification` skill to design checks, prune redundant tests, try what you built on real inputs, and keep feedback loops fast. Run checks with `./check` (plus `./check journey`, `./check pages`, `./check chrome`, and `./check reach` as applicable).
- Run heavy Linux builds, lint, and offline checks on Heaven with the global `heaven` skill and `hvn`. Keep editing, git, light checks, credentials, profiles, saved pages, search history, and private fixtures local. Use a Medium sandbox for parallel Rust builds or browser tests, and keep the Ubuntu 22.04 release target and local or macOS checks separate because a Linux sandbox cannot validate them.
- Use the global `council` skill for multi-model review when requested or before shipping substantial changes. If review rounds keep expanding the change or repeating similar findings, stop patching and reconsider the assumptions or design before continuing.
- Keep temporary implementation plans, review logs, and scratch notes out of git, and delete them once the PR merges. During cleanup, remove old tracked plans or notes after moving any owner decisions from them into `requirements.md`, `assumptions.md`, or `AGENTS.md`.
- The shipping mode defaults to `full-stop`. Under `full-stop`, finish the implementation, checks, and review, then open the PR and wait for the owner before merging. Under `full-send`, merge automatically once checks pass, reviewers approve, and there is no pending owner decision.

## When to ask the owner

- Ask before continuing only if you hit a blocker like missing credentials or an account out of credit, or if the next step is an unrequested action that rejecting the PR would not undo. That includes spending paid search or model API credit on live sweeps, uploading private saved corpora to a remote sandbox, modifying live MCP registrations or user config outside the repo, and charges beyond normal use of dev tools.
- Make routine engineering choices on your own, including adding a runtime dependency, updating check commands, and reorganizing code.
- Do not pause mid-task when you need to propose an assumption, change `requirements.md` beyond what was asked, edit policy rules in `AGENTS.md`, or settle a major ambiguity in user-visible behavior. Pick the approach that leaves the simplest codebase, and record any choice affecting user-visible behavior in `requirements.md`. Complete checks and review, put the pending owner decision at the top of the PR description with a direct question, and hold the merge for approval even under `full-send`.
