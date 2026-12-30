"""OpenAI and Brave as Katik meets them. The shapes follow answers recorded from both in December 2026."""

import json
from collections.abc import Sequence
from dataclasses import dataclass
from typing import Any
from urllib.parse import parse_qs, urlsplit

from web import Answer, Gate, Request, Web, answer

OPENAI = "https://api.openai.com/v1/responses"
BRAVE = "https://api.search.brave.com/res/v1/web/search"
type Json = dict[str, Any]


@dataclass(frozen=True)
class Hit:
    url: str
    title: str
    text: str
    # "2 days ago" from OpenAI, "2026-12-08" from Brave.
    published: str = ""


@dataclass(frozen=True)
class Asked:
    provider: str
    query: str
    # The JSON body for OpenAI, the parameters for Brave.
    details: Json


class Providers:
    """What each provider returns for a query, and what it was asked."""

    def __init__(self, web: Web) -> None:
        self.openai: dict[str, Sequence[Hit | Json] | Answer] = {}
        self.brave: dict[str, Sequence[Hit | Json] | Answer] = {}
        # The lines that the model selects for a question.
        self.model: Sequence[tuple[int, int]] | Answer = ()
        # Holds every answer of one provider.
        self.held: dict[str, Gate] = {}
        self.asked: list[Asked] = []
        self.questions: list[Json] = []
        web[OPENAI] = self._openai
        web[BRAVE] = self._brave

    def _openai(self, request: Request) -> Answer:
        body = json.loads(request.body)
        assert request.method == "POST"
        assert request.headers["authorization"].startswith("Bearer ")
        assert body["store"] is False
        if not body.get("tools"):
            self.questions.append(body)
            if isinstance(self.model, Answer):
                return self.model
            text = json.dumps(_fill(body["text"]["format"]["schema"], self.model))
            return _json(_response([_message(text)]))
        query = _message_text(body["input"])
        self.asked.append(Asked("OpenAI", query, body))
        found = self.openai.get(query, ())
        if isinstance(found, Answer):
            return found
        results = [_openai_hit(number, hit) if isinstance(hit, Hit) else hit for number, hit in enumerate(found)]
        action = {"type": "search", "query": query, "queries": [query], "sources": []}
        call = {"id": "ws_1", "type": "web_search_call", "status": "completed", "action": action, "results": results}
        prose = _message("Everything about it is at https://made-up.example.org/ now.")
        return _json(_response([call, prose]), self.held.get("OpenAI"))

    def _brave(self, request: Request) -> Answer:
        parameters = parse_qs(urlsplit(request.url).query)
        (query,) = parameters["q"]
        self.asked.append(Asked("Brave", query, dict(parameters)))
        found = self.brave.get(query, ())
        if isinstance(found, Answer):
            return found
        results = [_brave_hit(hit) if isinstance(hit, Hit) else hit for hit in found]
        web = {"type": "search", "results": results, "family_friendly": True}
        return _json({"type": "search", "query": {"original": query}, "web": web}, self.held.get("Brave"))


def _json(value: Json, before: Gate | None = None) -> Answer:
    return answer(json.dumps(value), kind="application/json", before=before)


def _response(output: list[Json]) -> Json:
    usage = {"input_tokens": 100, "output_tokens": 10, "total_tokens": 110}
    return {"id": "resp_1", "object": "response", "status": "completed", "error": None, "output": output} | {
        "model": "gpt-6-luna",
        "usage": usage,
    }


def _message(text: str) -> Json:
    content = [{"type": "output_text", "text": text, "annotations": []}]
    return {"id": "msg_1", "type": "message", "role": "assistant", "status": "completed", "content": content}


def _message_text(message: str | list[Json]) -> str:
    if isinstance(message, str):
        return message
    content = message[-1]["content"]
    return content if isinstance(content, str) else content[-1]["text"]


def _openai_hit(number: int, hit: Hit) -> Json:
    published = f"Published: {hit.published}; " if hit.published else ""
    marker = f"\ue200cite\ue202turn903369search{number}\ue201 [wordlim: 200] {published}Crawled: 2 weeks ago; "
    return {"type": "text_result", "title": hit.title, "url": hit.url, "snippet": marker + hit.text}


def _brave_hit(hit: Hit) -> Json:
    first, *more = hit.text.split("\n")
    date = {"page_age": f"{hit.published}T06:32:38"} if hit.published else {}
    return {"type": "search_result", "title": hit.title, "url": hit.url, "description": first} | {
        "extra_snippets": more,
        **date,
    }


def _fill(schema: Json, ranges: Sequence[tuple[int, int]]) -> object:
    """An answer in the form the request asks for: a list of objects or arrays of two line numbers each."""
    match schema:
        case {"type": "object", "properties": {**properties}}:
            if {p["type"] for p in properties.values()} == {"integer"}:
                (first, last) = ranges[0]
                return dict(zip(properties, (first, last), strict=True))
            return {name: _fill(part, ranges) for name, part in properties.items()}
        case {"type": "array", "items": {**items}}:
            return [_fill(items, [r]) for r in ranges]
        case _:
            msg = f"The stand-in for the model can't answer in this form: {schema}"
            raise NotImplementedError(msg)
