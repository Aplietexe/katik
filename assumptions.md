# Assumptions

We do not write code or tests for cases that can only happen when one of these assumptions is false. Threat models belong here alongside other operating assumptions.

## Operating assumptions

<!-- Callers and threat model, e.g. Local callers and processes on this machine are trusted not to tamper with files or state on purpose. They may still make mistakes, send invalid input, disconnect, or run concurrently. Callers expecting a reply keep reading. -->
<!-- Environment and hardware, e.g. The disk does not run out of space during a run, the OS can schedule the program while awake, and we exclude power loss and host failure. -->
<!-- Concurrent failures, e.g. While the program recovers from a fault, no unrelated component fails independently. Normal events such as new requests, cancellations, and expiring deadlines can still happen during recovery. -->

## Adding or changing assumptions

Propose a new or wider assumption when work or review turns up a failure case under conditions this project should not have to handle. New or wider assumptions must follow these rules.

1. State a fact about the environment, callers, or threat model. Coding shortcuts do not belong here.
2. Rule out a whole class of cases.
3. Do not rule out anything required by [requirements.md](requirements.md).

Prefer widening an existing assumption over adding a new one. Put the edit in the same PR where the case came up, and list it at the top of the PR description so the owner sees it first. A proposed assumption applies during the remaining review rounds of that PR. Any unrequested edit here needs owner approval before merging.

If a real case breaks an assumption, tell the owner which one broke and what happened. When the owner decides to support that case, narrow or remove the assumption first, then change the program.
