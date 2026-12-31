# Assumptions

We don't write code or tests for cases that can arise only outside these conditions.

## Local callers

One person controls the machine. Local programs and agents don't deliberately tamper with Katik or its files. They read saved files without changing them. They can still pass on hostile URLs, send invalid requests, run concurrently or disconnect. Callers expecting a reply keep reading so they don't block delivery. Plain numbers are good enough for them in lists that a page numbers with letters or Roman numerals.

## Sites and providers

When judging whether the requested page arrived, assume sites may resist automation but don't study Katik's rules to fool it. An ordinary site can still return a convincing substitute at the right URL. A notice in place of a page gives itself away by its address, status, headers, scripts or refused requests for data. Otherwise it stands in English near the top or in the main heading, under a title that doesn't name what the address asks for, except perhaps by a number. Search results mention at least half of the words searched for. If a page moved, the new page or its address mentions at least half of the words that named it in the old address. If its new address is shorter, that address or the title still names it. For the front page of a site the address does, as `ada.example.org` for `/@ada`. An address that carries the requested one, such as `/leaving?url=/log` or `/agecheck/app/220`, belongs to a page in front of it.

For safety and privacy, treat all remote input as hostile, including redirects, scripts, downloads and provider replies. The exception is that nobody builds a page to use up this computer's memory or processor time.

Sites send their full certificate chain. They can take a few more visits at once when links to other hosts redirect to them. Addresses and providers' error messages are at most a few thousand characters long. What follows the `#` in an address names a place on the page unless it starts with `/` or `!`, as in `#/docs`, or names a sheet on Google Sheets, as in `#gid=7`. A page that keeps moving on to other pages by itself, more than five times in a visit, never settles on one.

What a page hides on a wide screen has an attribute or a style of its own that says so, or a class of Bootstrap, Tailwind or GitHub such as `hidden`, `d-none` or `lg:hidden`. What's hidden above the main heading is a menu or a notice.

Code samples are in `<pre>` or `<code>`, apart from those of Doxygen, JetBrains and GitHub's gists. Line breaks, blocks or a class that says so separate their lines. Line numbers have such a class too, or are their own id. Explanations that open when the mouse is over a name come from the tools that Doxygen, Shiki, Svelte and Vue sites use.

## The computer

There's room on disk, and the PDF pages that a session draws take up little of it. The clock is right, and the operating system can schedule Katik and its callers while the computer is awake. The machine can be busy or low on memory. We exclude power loss and host failure. In WSL, the Windows drive is mounted at `/mnt/c`.

Katik may lose what it remembers about sites, since that only slows down later visits.

Assume independent local faults come one at a time. A browser crash that interrupts several visits counts as one fault. During recovery, sites and providers can still fail together, callers can start or cancel requests and deadlines can expire.

## Adding or changing assumptions

If a case falls outside Katik's intended use, propose excluding that class of cases. Revise an existing assumption if possible. The change must describe the environment, callers or threats and leave every [requirement](requirements.md) intact.

Include the proposal in the PR where the case came up and use it for the rest of that review. Get [owner approval](AGENTS.md#when-to-ask-the-owner) for any unrequested change before merging.

If an assumption proves false in practice, tell the owner which one and what happened. If the owner wants to support that case, bring it into scope here before changing the program.
