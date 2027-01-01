# Assumptions

We don't write code or tests for cases that can arise only outside these conditions.

## Local callers

One person controls the machine. Local programs and agents don't deliberately tamper with Katik or its files. They read saved files without changing them. They can still pass on hostile URLs, send invalid requests, run concurrently or disconnect. Callers expecting a reply keep reading so they don't block delivery.

## Sites and providers

Sites may resist automation, but they don't study Katik's rules to fool it.

For safety and privacy, treat all remote input as hostile, including redirects, scripts, downloads and provider replies. The exception is that nobody builds a page to use up this computer's memory or processor time.

Sites can take a few more visits at once when links to other hosts redirect to them. We exclude sites that leave out part of their certificate chain, addresses and provider errors longer than a few thousand characters, and pages that move on to another page more than five times in a visit.

Sites are built in more ways than we can check, and they change without notice. General rules about pages work on many sites and fall short on some. [AGENTS.md](AGENTS.md#handling-failures-and-cleanup) says when that's worth a change.

## The computer

There's room on disk, and the PDF pages that a session draws take up little of it. The clock is right, and the operating system can schedule Katik and its callers while the computer is awake. The machine can be busy or low on memory. We exclude power loss and host failure. In WSL, the Windows drive is mounted at `/mnt/c`.

Katik may lose what it remembers about sites, since that only slows down later visits.

Assume independent local faults come one at a time. A browser crash that interrupts several visits counts as one fault. During recovery, sites and providers can still fail together, callers can start or cancel requests and deadlines can expire.

## Adding or changing assumptions

If a case falls outside Katik's intended use, propose excluding that class of cases. Revise an existing assumption if possible. The change must describe the environment, callers or threats and leave every [requirement](requirements.md) intact.

Include the proposal in the PR where the case came up and use it for the rest of that review. Get [owner approval](AGENTS.md#when-to-ask-the-owner) for any unrequested change before merging.

If an assumption proves false in practice, tell the owner which one and what happened. If the owner wants to support that case, bring it into scope here before changing the program.
