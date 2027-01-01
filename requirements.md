# Requirements

Katik gives Codex, Claude Code, Antigravity and OpenCode three local MCP tools to search the public web, open sources and find passages. These requirements apply under the [operating assumptions](assumptions.md). Katik must do everything up to the [optimization directions](#optimization-directions), which list what it should do as well as it can.

## Reading a source

Return what the site sends for an address, including sign-in forms, questions about cookies, paywalls, error pages and pages with little text. Give callers the source's own words and a way to read the whole response.

If a transfer stops partway or time runs out, return what arrived as a partial result. If nothing arrived, return an error for that source that says what happened.

If Katik takes a response for a [block](#optimization-directions), try [another way](#visits). If it takes every response for a block, return one of them and mark it as `Blocked`. From here to the optimization directions, a block is a response that Katik takes for one.

## Interface

Katik runs on Linux and macOS. Windows clients launch it through WSL on Ubuntu 22.04 or later. Return file paths the caller's shell can open, including from Windows.

| Command | Purpose |
|---|---|
| `katik` | Serve MCP over standard input and output. Write diagnostics to standard error. |
| `katik setup` | Install or update Katik and its dependencies and register it with the supported clients. Running sessions keep their version. |
| `katik doctor` | Diagnose installation and configuration problems. Show where to set `OPENAI_API_KEY` and `BRAVE_API_KEY`. |

Validate arguments before contacting sites or providers. Reject the call for invalid shared options or list sizes. Otherwise return a result or error per query or source and continue past individual failures.

To distinguish sources from Katik's instructions, mark each line from a site or provider with `|` after any line number. This includes URLs, excerpts, errors and raw text. Put each title on a single marked line.

### `web_search`

| Input | Meaning |
|---|---|
| `queries` | One to four nonempty strings. To fit Brave's limits, Katik rejects any query over 600 characters or 75 words. |
| `domains` | Optional list of domains to include, along with their subdomains. |
| `exclude_domains` | Optional list of domains to exclude, including subdomains. Can't be combined with `domains`. |
| `max_age_days` | Optional positive integer. Exclude results known to be older than this many days since publication or update. |

Filters apply to every query, and an empty list filters nothing. A `site:` restriction can narrow an individual query further.

Send each valid query to OpenAI and Brave in parallel. Report provider failures and return the available results without retries or substitutions. Open a hit only when asked.

Each query that finds something gets a ranked list with its own reference and a count of hits shown out of the total. List each URL once with its title, date and distinct excerpts quoted from the providers. Mark approximate or missing dates. When filtering by age, put undated hits last.

### References

Pass a reference to `web_open` or `web_find` in the same session. Results, lines and PDF pages start at one.

| Example | Opens |
|---|---|
| `s1-k7qm` | The full search, including omitted hits and excerpts |
| `s1-k7qm:L21` | The saved search starting at line 21 |
| `s1-k7qm:r3` | The URL of result 3 |
| `p4-k7qm` | The saved copy of a page |
| `p4-k7qm:L211` | That copy starting at line 211 |
| `p6-k7qm:p12` | PDF text starting at page 12, or an image of that page |

Each saved response gets its own reference, even if it's a block or the transfer stopped early. The reference opens that version offline, even after a refresh. Report an error for a missing copy or a reference from another session.

### `web_open`

| Input | Meaning |
|---|---|
| `sources` | One to four public HTTP(S) URLs or references. URLs with a user name or password are invalid. |
| `max_lines` | Optional positive integer, default 200. The same limit applies to each source. |
| `format` | `auto` (default), `raw` or `image`. Saved searches support only `auto`. `image` renders a PDF page (default page 1) and shows a picture as `auto` does. |
| `refresh` | Optional boolean, default `false`. Use `true` only with URLs and search hits to fetch a fresh copy. |

Save the original download and return its reference, plus the title and final URL when available. Return an error for a source that doesn't support the requested format, a PDF that needs a password or a download over 256 MiB.

For text, give the line range, total and next location in the chosen format. If a line won't fit, show its start and say how much is missing.

```text
p4-k7qm
|River survey
|https://example.org/survey
Lines 1-2 of 812. Next p4-k7qm:L3
Saved /tmp/katik-1000/3f9c/p4.md
1|# River survey
2|The upstream station opened in March.
```

Before the reference, put `Incomplete` on its own line for a partial result and `Blocked` if every attempt ended in a block. Give the HTTP status if it isn't 200.

#### Formats and files

| Source | Result with `auto` |
|---|---|
| HTML | Markdown. Links have their full URL, but ones that only change the part after the `#` may keep just their text. Say if Katik moves menus to the end. |
| JSON | The same data, indented. A file on GitHub that has several lines stays as it is. |
| Text, code, Markdown, CSV, XML, YAML | The original text. |
| PDF | Text by page. Suggest `image` for pages with little or no text. |
| PNG, JPEG, GIF, WebP | The image, with its original dimensions if reduced for display. |
| Jupyter notebook | Cells without outputs. Point to `raw` for the outputs. |
| Office files, archives, audio, video and other unsupported formats | File type, size and saved path. |

For a public GitHub file link, open the raw file at the requested line, such as `#L120`. For a link to a commit, a comparison or a pull request's changed files, open GitHub's plain diff. If GitHub doesn't have the plain text, try the original URL.

With `raw`, show the final document as the server sent it, without rewriting links. Flag any truncation or later changes by scripts. Tell callers to keep `raw` when continuing, because line numbers depend on the format. For binary files, return just the file details.

`Saved` points to the Markdown when `auto` converts HTML or to the rendered page when `image` renders a PDF. Otherwise give the path to the saved search or original download and explain any conversion or rendering failure.

#### Reopening a source

Reuse a copy for 15 minutes after its last open by URL, even if it's a block, unless it's incomplete. On reuse, say when Katik fetched the copy and how to refresh it. Opening the copy by reference doesn't depend on that window or extend it.

URLs that differ only after the `#` get separate copies. Links to several lines of a file on GitHub share one.

A refresh reports the new visit's result. It never extends the earlier copy's window.

| Refresh result | Copy to reuse on later opens by URL |
|---|---|
| Complete | Use the new copy. |
| Blocked | Keep an unexpired copy that isn't blocked if available. Otherwise use the new one. |
| Incomplete, or nothing arrived | Keep the previous copy if it hasn't expired. |

### `web_find`

| Input | Meaning |
|---|---|
| `sources` | One to four URLs or references, including searches. Open URLs as needed. |
| `patterns` | One to eight nonempty plain text strings. |
| `question` | A nonempty question in plain language. |

Pass exactly one of `patterns` and `question`. Both use the `auto` text and ignore line and page suffixes. If there's no searchable text, say so.

Katik matches `patterns` locally across the whole source, including all PDF pages or the full search with titles, URLs and omitted excerpts. Matching ignores case, line breaks, variations in quotes and dashes, and Markdown emphasis. A phrase can run through a link, as if its URL weren't there. Marks in the pattern itself count, such as the brackets in `a[0]`. In what the `auto` text marks as code and in files that aren't Markdown, so does every mark in the source. Show matches in context and give the total for each pattern in each source, including zero.

For `question`, send the question and source text to OpenAI. Quote the `auto` text at the valid line numbers the model selects. Report how many lines the model selected out of the source's total and which parts didn't fit in the model's input.

If the model selects nothing, say so without claiming the answer is absent. Report an OpenAI failure separately from any problem with the source.

Give each passage a location for `web_open` and say when some passages didn't fit. Even on a miss or model error, include any available reference and `Saved` path. Say if the source is `Incomplete` or `Blocked`.

## Visits

Fetch independent sources in parallel while limiting simultaneous visits to each host.

| Tier | How it visits |
|---|---|
| 1 | A plain HTTP request, as Chrome or under Katik's own name |
| 2 | A browser that runs the page's scripts |

Start with tier 1. If the response is a block or nothing arrives, try the other identity. Try each identity at most once per tier. In the browser, run the page's scripts once and return what's there.

Accept cookies or terms only on sites that Katik lists by name.

Remember what worked for a URL or host and start later visits from this computer with it. If that choice is blocked or brings nothing, try the remaining options and update the preference on success.

### Concurrent calls and deadlines

Each call has one deadline that includes waiting and delivery. By then, return what's ready and identify unfinished items.

Calls in the same session share a download when they need the same copy. On cancellation, stop work that nobody else needs. A late result can't replace a newer copy that isn't blocked or answer a call that didn't request it.

## Safety and privacy

- Connect only to public destinations. Block access to this computer and its local network, including through redirects and requests a page starts. If this prevents opening the requested page, return a safety error that names the destination.
- Leave personal profiles and logins alone. Cookies last one visit, except those a site sets while Katik passes a check that it recognized. Reuse those only on the same host until the session ends.
- Send each key only to its provider and keep credentials out of replies. Katik sends fetched text to an external model only for a `web_find` question.
- Keep files private to the owner. When a session holds more than 256 MiB after saving a copy, remove the least recently used ones that no call is showing, together with their references. Delete session files on exit and clean up abandoned sessions on the next start.
- Keep credentials, URLs, page text and searches out of logs. Remember what worked without keeping a browsing history.

## Optimization directions

These directions are ordered so earlier ones take priority when two conflict. Unlike the requirements above, they aren't pass-or-fail rules. Use them to weigh implementation trade-offs and proposals to change requirements or assumptions.

1. Maximize the pages whose content callers get.
   - Catch the blocks that visits often meet, without taking ordinary pages for blocks. A site blocks Katik if it denies access to content that someone somewhere would get by typing the same address into a fresh Chrome. It can do that with a bot check, a refusal, a limit on requests, a country block or a sign-in that only suspected bots see. A login or payment that the site asks of everyone isn't a block.
   - Use the browser when a page arrives with little text or a check may clear by itself.
2. Maximize how much of each page reaches the caller with its meaning intact, including numbers, dates, tables, code, links and an article that the site sent in full behind a paywall. In doubt, keep the text and its original order.
3. Minimize the time callers wait, including attempts that bring nothing and the wait for a page's scripts. Stop waiting once a page has gone quiet, even though a few sites, such as JetBrains, show their text later.
4. Minimize tokens and calls per correct answer, for example by putting the main content before menus.
5. Minimize memory and processor use while several agents work.

## Out of scope

We don't write code or tests for anything listed here.

- Judging whether a page is the one the caller wanted.
- Explaining why a site blocked a visit or why a page has little text.
- A third tier that looks less like automation, until the owner asks for it.
- Logging in, solving CAPTCHAs, accepting cookies or terms on sites that Katik doesn't list, or operating a page in any other way.
- Special support for Google documents and Google Drive, which a separate tool covers.
- Site-specific scrapers, generated summaries and website screenshots.
- Choosing a country or language, and specialized searches such as news or image search.
- Reading style sheets, what a page loads into frames or over WebSockets, files that a repository on GitHub keeps in Git LFS, notebooks older than format 4, and PNG, GIF and WebP images that arrive incomplete.
- Regular expressions, table calculations and archive extraction, which callers can do with the saved files.
