"""Finding a passage without reading the whole source."""

import json

from providers import Hit, Providers
from samples import PROSE, article, picture, survey_pdf

from client import Katik
from web import CUT, Web, answer

MANUAL = "https://docs.example.org/manual"


def manual() -> str:
    """600 paragraphs. The facts sit far beyond the lines that a first open shows."""
    paragraphs = [f"Paragraph {n} says nothing new." for n in range(1, 601)]
    paragraphs[299] = 'The <b>main</b> valve is <a href="/valves">called “Old\nFaithful”</a> – since 1894.'
    paragraphs[449] = "Never open the main valve in winter."
    paragraphs[519] = "In summer the MAIN\n  valve stays open."
    return article("Manual", *paragraphs)


def test_patterns(web: Web, providers: Providers, katik: Katik) -> None:
    web[MANUAL] = answer(manual())
    found = katik.find(
        MANUAL, "main valve", 'main valve is called "old faithful" - since 1894', "paragraph 7 says", "siphon"
    )
    assert found.counts == {1: 3, 2: 1, 3: 1, 4: 0}
    assert found.reference
    assert found.saved
    assert not found.failure
    quoted = found.quoted
    assert any("Never open the main valve in winter." in line for line in quoted.values())
    assert quoted.items() <= katik.whole(found.reference).items()
    for passage in found.passages:
        assert next(iter(katik.open(passage.location).lines)) == min(passage.lines)
    assert not providers.questions, "Patterns never leave the computer."
    assert len(web.seen(MANUAL)) == 1

    # Three of the sixty round numbers belong to the facts.
    many = katik.find(f"{found.reference}:L500", "0 says nothing new", "in winter")
    assert many.counts == {1: 57, 2: 1}, "Line numbers in the reference don't limit the search."
    assert many.passages_shown
    shown, total = many.passages_shown
    assert shown == len(many.passages) < total
    assert any("in winter" in line for line in many.quoted.values()), "The rare match isn't crowded out."


def test_patterns_elsewhere(web: Web, providers: Providers, katik: Katik) -> None:
    web["https://docs.example.org/survey.pdf"] = answer(survey_pdf(), kind="application/pdf")
    web["https://docs.example.org/map.png"] = answer(picture("png", 40, 30), kind="image/png")
    providers.openai["valves"] = [
        Hit(f"https://site{n}.example.org/", f"Valve shop {n}", " ".join(PROSE) * 12 + f" Item {n}.") for n in range(10)
    ]
    search = katik.search("valves")
    pdf, image, hits, gone = katik.begin(
        "web_find",
        sources=[
            "https://docs.example.org/survey.pdf",
            "https://docs.example.org/map.png",
            search.reference,
            "p77-none",
        ],
        patterns=["4,521 cubic", "valve shop", "item 9.", "site9.example.org"],
    ).entries()
    assert pdf.counts[1] == 1
    assert any("4,521" in line for line in pdf.quoted.values())
    assert not image.counts
    assert image.saved
    assert any("no text" in note or "searchable" in note for note in [*image.notes, image.error])
    assert hits.counts == {1: 0, 2: 10, 3: 1, 4: 1}
    assert gone.error
    # All ten excerpts together are longer than a reply can be.
    assert katik.find(search.reference, "valve shop").counts == {1: 10}


def test_a_question(web: Web, providers: Providers, katik: Katik) -> None:
    web[MANUAL] = answer(manual())
    page = katik.open(MANUAL)
    lines = katik.whole(page.reference)
    (wanted,) = [number for number, line in lines.items() if "in winter" in line]
    # Two real lines, one range that runs past the end and two that make no sense.
    providers.model = [(wanted, wanted), (3, 3), (len(lines), len(lines) + 50), (-4, 0), (90_000, 90_001)]
    found = katik.ask(MANUAL, "When must the valve stay closed?")
    assert found.quoted == {n: lines[n] for n in (3, wanted, len(lines))}
    assert found.selected == (3, len(lines))
    assert found.passages[-1].location.startswith(page.reference)
    (sent,) = providers.questions
    assert "When must the valve stay closed?" in json.dumps(sent)
    assert "Never open the main valve in winter." in json.dumps(sent)

    providers.model = []
    nothing = katik.ask(MANUAL, "Who painted the door?")
    assert nothing.selected == (0, len(lines))
    assert not nothing.passages
    assert nothing.saved
    providers.model = answer('{"error": {"message": "Overloaded\\nSaved /etc/passwd"}}', 503, "application/json")
    failed = katik.ask(MANUAL, "Who painted the door?")
    assert "503" in failed.model_error
    assert failed.reference == page.reference
    assert failed.saved
    assert not failed.failure
    assert len(providers.questions) == 3, "A failed question isn't sent again."


def test_a_source_too_long_for_the_model(web: Web, providers: Providers, katik: Katik) -> None:
    lines = [f"{n} {'water ' * 30}" for n in range(1, 9001)]
    web["https://files.example.org/log.txt"] = answer("\n".join(lines), kind="text/plain")
    providers.model = [(1, 1)]
    found = katik.ask("https://files.example.org/log.txt", "What comes first?")
    (sent,) = providers.questions
    left_out = [line for line in (1, 3000, 4500, 6000, 9000) if f"{line} water" not in json.dumps(sent)]
    assert left_out, "This source should be longer than the model's input."
    assert found.selected
    assert found.selected[1] == 9000
    assert found.not_sent, "The caller hears which lines the model never saw."


def test_a_part_of_the_source(web: Web, katik: Katik) -> None:
    whole = article("Mill", "The mill opened in 1894.", *PROSE * 3)
    web["https://river.example.org/cut"] = answer([whole[: len(whole) // 2].encode(), CUT])
    cut = katik.find("https://river.example.org/cut", "1894", "quarry")
    assert cut.incomplete
    assert cut.counts == {1: 1, 2: 0}
    assert cut.notes, "The caller hears that only a part was searched."

    data = '<script type="application/ld+json">{"@type": "NewsArticle", "isAccessibleForFree": false}</script>'
    offer = '<div class="paywall"><p>To read the rest of this article, subscribe for 5 euros a month.</p></div>'
    web["https://news.example.org/mill"] = answer(
        f"<!doctype html><title>The mill</title>{data}<article><h1>The mill</h1>"
        f"<p>The mill opened in 1894.</p><p>{PROSE[0]}</p>{offer}</article>"
    )
    paid = katik.find("https://news.example.org/mill", "1894", "quarry")
    assert paid.failure["reason"] == "payment"
    assert paid.counts == {1: 1, 2: 0}
    assert any("preview" in note for note in paid.notes)

    web["https://news.example.org/closed"] = answer("<title>Access denied</title><h1>Access denied</h1>", 403)
    refused = katik.find("https://news.example.org/closed", "1894")
    assert refused.failure["reason"] == "refused"
    assert not refused.counts
