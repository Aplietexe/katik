# Assumptions

We don't write code or tests for cases that can arise only outside these conditions.

## Local callers

One person controls the machine. Local programs and agents don't deliberately tamper with Katik or its files. They read saved files without changing them. They can still pass on hostile URLs, send invalid requests, run concurrently or disconnect. Callers expecting a reply keep reading so they don't block delivery. Plain numbers are good enough for them in lists that a page numbers with letters or Roman numerals.

## Sites and providers

When judging whether the requested page arrived, assume sites may resist automation but don't study Katik's rules to fool it. An ordinary site can still return a convincing substitute at the right URL.

For safety and privacy, treat all remote input as hostile, including redirects, scripts, downloads and provider replies. The exception is that nobody builds a page to use up this computer's memory or processor time.

Sites can take a few more visits at once when links to other hosts redirect to them. We exclude sites that leave out part of their certificate chain, addresses and provider errors longer than a few thousand characters, and pages that move on to another page more than five times in a visit.

Sites are built in more ways than we can check. Katik goes by common signs, and a page that uses others can come out less tidy.

- It doesn't load style sheets. It takes a part as hidden if an attribute, the part's own style or a class of Bootstrap, Tailwind or GitHub such as `d-none` says so. Above the main heading, it takes hidden parts for menus and notices.
- It takes `<pre>`, `<code>` and the markup of Doxygen, JetBrains and GitHub's gists for code. In code, it knows line numbers by their class or id, and explanations that open under the mouse by the classes of Doxygen, Shiki, Svelte and Vue sites.
- It takes a link such as `#usage` for one within the page, unless a `/` or `!` follows the `#`.

## The computer

There's room on disk, and the PDF pages that a session draws take up little of it. The clock is right, and the operating system can schedule Katik and its callers while the computer is awake. The machine can be busy or low on memory. We exclude power loss and host failure. In WSL, the Windows drive is mounted at `/mnt/c`.

Katik may lose what it remembers about sites, since that only slows down later visits.

Assume independent local faults come one at a time. A browser crash that interrupts several visits counts as one fault. During recovery, sites and providers can still fail together, callers can start or cancel requests and deadlines can expire.

## Adding or changing assumptions

If a case falls outside Katik's intended use, propose excluding that class of cases. Revise an existing assumption if possible. The change must describe the environment, callers or threats and leave every [requirement](requirements.md) intact.

Include the proposal in the PR where the case came up and use it for the rest of that review. Get [owner approval](AGENTS.md#when-to-ask-the-owner) for any unrequested change before merging.

If an assumption proves false in practice, tell the owner which one and what happened. If the owner wants to support that case, bring it into scope here before changing the program.
