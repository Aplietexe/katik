# Assumptions

We do not write code or tests for cases that can only happen when one of these assumptions is false. Threat models belong here alongside other operating assumptions.

## Operating assumptions

1. <!-- Threat model, e.g. Processes and agents running on this machine are trusted. -->
2. <!-- Local environment, e.g. The disk does not run out of space during a run. -->
3. <!-- Hardware and power, e.g. The machine stays powered on until a run finishes. -->

## Adding or changing assumptions

Propose a new or wider assumption when work or review turns up a failure case under conditions this project should not have to handle. New or wider assumptions must follow these rules.

1. State a fact about the environment, callers, or threat model. Coding shortcuts do not belong here.
2. Rule out a whole class of cases.
3. Do not rule out anything required by [requirements.md](requirements.md).

Prefer widening an existing assumption over adding a new one. Put the edit in the same PR where the case came up, and list it at the top of the PR description so the owner sees it first. A proposed assumption applies during the remaining review rounds of that PR. Any unrequested edit here needs owner approval before merging.

If a real case breaks an assumption, tell the owner which one broke. When the owner decides to support that case, narrow or remove the assumption first, then change the program.
