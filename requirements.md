# Requirements

Katik gives Codex, Claude Code, Antigravity and OpenCode three local MCP tools to search the public web, open sources and find passages. These requirements apply under the [operating assumptions](assumptions.md).

## Reading a source

Call a page readable only if it answers the request. A sign-in form is the right answer for a sign-in URL but a [failed visit](#failed-visits) in place of a public post. When in doubt, report the failure so the caller won't cite a substitute.

Give callers the source's words and a way to read anything omitted for space. Preserve the meaning of numbers, dates, tables, code and links. Include text that opens within the page, such as the answer under a question, but leave out closed menus, forms and notices. If the transfer stops partway through the content, return what arrived as a partial result.

A site's own "not found" page is a readable answer about that address. Return it with its HTTP `status`. If a paywall covers an article the site sent in full, return the article and mention the paywall.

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

Each query that finds something gets a ranked list with its own reference and a count of hits shown out of the total. List each page once with its title, date and distinct excerpts quoted from the providers. Addresses lead to the same page if they differ only in the scheme, `www.`, `.html`, `index.html`, a final slash or tracking parameters. Mark approximate or missing dates. When filtering by age, put undated hits last.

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

Each saved response gets its own reference, even if the visit failed or the transfer stopped early. The reference opens that version offline, even after a refresh. Report an error for a missing copy or a reference from another session.

### `web_open`

| Input | Meaning |
|---|---|
| `sources` | One to four public HTTP(S) URLs or references. |
| `max_lines` | Optional positive integer, default 200. The same limit applies to each source. |
| `format` | `auto` (default), `raw` or `image`. Saved searches support only `auto`. `image` renders a PDF page (default page 1) and shows a picture as `auto` does. |
| `refresh` | Optional boolean, default `false`. Use `true` only with URLs and search hits to fetch a fresh copy. |

Save the original download and return its reference, plus the title and final URL when available. If a source doesn't support the requested format, return a format error for that source.

For text, give the line range, total and next location in the chosen format. Line numbers can differ from those in the file on disk. If a line won't fit, show its start and say how much is missing.

```text
p4-k7qm
|River survey
|https://example.org/survey
Lines 1-2 of 812. Next p4-k7qm:L3
Saved /tmp/katik-1000/3f9c/p4.md
1|# River survey
2|The upstream station opened in March.
```

For a partial result, put `Incomplete` on its own line before the reference and omit the [failure fields](#failed-visits).

#### Formats and files

| Source | Result with `auto` |
|---|---|
| HTML | Markdown with full link URLs and the main content first. Links within the page keep only their text. Leave out links that add nothing, such as one to a larger version of a picture. Say if Katik moves menus to the end. Keep the original order if rearranging the page would lose text or its context. |
| JSON | The same data, indented. A file on GitHub that has several lines stays as it is. |
| Text, code, Markdown, CSV, XML, YAML | The original text. |
| PDF | Text by page. Suggest `image` for pages with little or no text. |
| PNG, JPEG, GIF, WebP | The image, with its original dimensions if reduced for display. |
| Jupyter notebook | Cells without outputs. Point to `raw` for the outputs. |
| Office files, archives, audio, video and other unsupported formats | File type, size and saved path. |

For a public GitHub file link, open the raw file at the requested line, such as `#L120`. For a link to a commit, a comparison or a pull request's changed files, open GitHub's plain diff, because the page shows only part of a large one. Say where to find the messages that a diff leaves out. If GitHub doesn't have the plain text, try the original URL.

For a link to a Google document, open the content that Google exports, because the page itself holds only the toolbar. That's the text of a document, of its linked tab or of slides, the linked sheet as CSV and the file behind a link to Google Drive. Say where to find the pictures of slides and the other tabs and sheets.

With `raw`, show the final document as the server sent it, without rewriting links. Flag any truncation or later changes by scripts. Since line numbers depend on the format, tell callers to keep `raw` when continuing. For binary files, return just the file details.

`Saved` points to the Markdown when `auto` converts HTML or to the rendered page when `image` renders a PDF. Otherwise give the path to the saved search or original download and explain any conversion or rendering failure.

#### Reopening a source

Reuse a complete response, including one from a failed visit, for 15 minutes after its last open by URL. Failures for `cut`, `timeout` and `katik` don't count as complete, since another visit may succeed. On reuse, say when Katik fetched the copy and how to refresh it. Opening the copy by reference doesn't depend on that window or extend it.

A refresh reports the new visit's result. It never extends the earlier copy's window.

| Refresh result | Copy to reuse on later opens by URL |
|---|---|
| Readable | Use the new copy. |
| Failed visit with a complete response | Keep an unexpired readable copy if available. Otherwise use the new response. |
| Partial result or no complete response | Keep the previous copy if it hasn't expired. |

### `web_find`

| Input | Meaning |
|---|---|
| `sources` | One to four URLs or references, including searches. Open URLs as needed. |
| `patterns` | One to eight nonempty plain text strings. |
| `question` | A nonempty question in plain language. |

Pass exactly one of `patterns` and `question`. Both use the `auto` text and ignore line and page suffixes. If there's no searchable text, explain why.

Katik matches `patterns` locally across the whole source, including all PDF pages or the full search with titles, URLs and omitted excerpts. Matching ignores case, line breaks, variations in quotes and dashes, and Markdown emphasis. A phrase can run through a link, as if its URL weren't there. Marks in the pattern itself count, such as the brackets in `a[0]`. In code and in files that aren't Markdown, so does every mark in the source. If the pattern is nowhere, say how often it's there without any marks and show the first place. Show matches in context and give the total for each pattern in each source, including zero.

For `question`, send the question and source text to OpenAI. Quote the `auto` text at the valid line numbers the model selects. Report how many lines the model selected out of the source's total and which parts didn't fit in the model's input.

If the model selects nothing, say so without claiming the answer is absent. Report an OpenAI failure separately from the visit result.

Give each passage a location for `web_open` and say when some passages didn't fit. Even on a miss or model error, include any available reference and `Saved` path. Warn callers when only a free preview or an `Incomplete` download was available to search.

### Failed visits

Report the `reason` and `evidence`, including the stage of the visit that revealed the problem. By default, `web_open` shows the explanation. For `payment`, it also shows any free preview and marks where it ends.

Callers can inspect the original response with `raw`. If a browser visit failed after rendering, Katik also gives the path to the rendered HTML it judged.

| `reason` | Meaning |
|---|---|
| `check` | A bot check or CAPTCHA replaced the page. |
| `refused` | The site denied access. |
| `rate_limit` | The site limited requests or reported an exhausted quota. |
| `cut` | The site accepted the connection but closed it before any requested content arrived. |
| `timeout` | Time ran out before any requested content arrived. |
| `empty` | The requested content didn't appear and no more specific reason fits. |
| `login` | The site asked for an account or API key. |
| `payment` | The site withholds some or all of the content until the reader pays. |
| `country` | The site restricted access by country. |
| `site_error` | The site reported an error or maintenance. |
| `unreachable` | Katik couldn't connect to the site. |
| `katik` | Katik itself failed. Explain what went wrong. |

For site failures, `cause` tells the caller what might help. Use `client` if the site rejected this visitor, `place` if it restricted the visitor's country, `page` if everyone faces the same obstacle and `unclear` if the evidence doesn't tell us. A `katik` error has no site cause.

Report `tier` (1 for HTTP, 2 for a browser), HTTP `status`, `final_url` and `retry_after` when available. Identify a known check provider in `by` and any country the site says it serves in `open_from`.

## Visits

Fetch independent sources in parallel while limiting simultaneous visits to each host. If a site rejects one HTTP identity, try another. Some sites accept Katik under its own name after refusing a request it made as Chrome. Use a browser when the page needs JavaScript or sends visitors on to another address, when scripts could add to a page with little text, or when a check can clear automatically.

Try each identity at most once per tier. Stop when the content arrives or there's strong evidence that further attempts won't help.

A site may redirect an old link to an address without the page's name or number. Then ask the site for a made-up address next to the requested one too. If both lead to the same page, the site sends everyone there, so the visit failed.

Remember what worked for a URL or host so later visits from this computer can skip failed attempts. If that choice fails, try the remaining options and update the preference on success.

### Concurrent calls and deadlines

Each call has one deadline that includes waiting and delivery. By then, return what's ready and identify unfinished items.

Calls in the same session share a download when they need the same copy. On cancellation, stop work that nobody else needs. A late result can't replace a newer readable copy or answer a call that didn't request it.

## Safety and privacy

- Connect only to public destinations. Block access to this computer and its local network, including through redirects and requests a page starts. If this prevents opening the requested page, return a safety error for that input. Explain which destination Katik blocked and omit the [failure fields](#failed-visits).
- Leave personal profiles and logins alone. Cookies last one visit, except those a site sets while Katik passes its check, since nothing tells which of them the check needs. Reuse those only on the same host until the session ends.
- Send each key only to its provider and keep credentials out of replies. Katik sends fetched text to an external model only for a `web_find` question.
- Keep files private to the owner. When a session holds more than 256 MiB after saving a copy, remove the least recently used ones that no call is showing, together with their references. Delete session files on exit and clean up abandoned sessions on the next start.
- Keep credentials, URLs, page text and searches out of logs. Remember what worked without keeping a browsing history.

### Investigating possible mistakes

For `check`, `refused`, `rate_limit`, `login`, `payment` and `country`, Katik may keep the URL only in these two cases, locally and for up to 30 days.

- The caller inspects a blocked page with `raw`. Katik may have missed the requested content.
- The browser reveals a block that Katik mistook for a page needing JavaScript. Recognizing the block earlier could save a browser visit.

## Reach and performance

First, help callers reach more sources sooner, accounting for time spent on failures and extra attempts. Then reduce tokens and calls per correct answer, followed by memory and processor use while several agents work.

## Out of scope

Katik doesn't log in, solve CAPTCHAs, operate a page for the caller or take website screenshots. It doesn't offer country or language selection, specialized searches such as news or image search, site-specific scrapers or generated summaries. It rejects URLs with a user name or password, PDFs that need a password and downloads over 256 MiB. It doesn't read what a page loads into frames or over WebSockets, files that a repository on GitHub keeps in Git LFS, notebooks older than format 4, or PNG, GIF and WebP images that arrive incomplete.

Callers can use the saved files for tasks such as regular expressions, table calculations and archive extraction.
