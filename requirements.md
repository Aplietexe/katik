# Requirements

<!-- One sentence stating what this program does and who uses it. -->

Everything the program must satisfy belongs in this file. Contributors and tests should rely only on behavior stated here under the [operating assumptions](assumptions.md).

## Core requirements

1. <!-- e.g. Output stays valid JSON on stdout even when an input fails, with diagnostics on stderr. -->
2. <!-- e.g. Output files are written atomically so a failed run leaves any existing file untouched. -->

## Interface

- <!-- Commands or tool schemas, and their arguments -->
- <!-- Output format and error handling -->
- <!-- Config, cache, and state paths -->

## Optimization directions

These directions are ordered so earlier ones take priority when two conflict. Unlike the requirements above, they are not pass-or-fail rules. Use them to weigh implementation trade-offs and proposals to change requirements or assumptions.

1. <!-- e.g. Keep startup time and repeated-run latency low -->
2. <!-- e.g. Keep token counts low in prompts and tool output -->
3. <!-- e.g. Handle as many real sites or input formats as possible -->

## Out of scope

We do not write code or tests for anything listed below.

- <!-- e.g. GUI or web frontend -->
- <!-- e.g. Legacy file formats or backwards compatibility with v0 configs -->
