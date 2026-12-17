"""Chat completions through OpenRouter, with the standard library only."""

from __future__ import annotations

import json
import os
import random
import re
import time
import urllib.error
import urllib.request
from dataclasses import dataclass

URL = "https://openrouter.ai/api/v1/chat/completions"
KEY_VAR = "OPENROUTER_API_KEY"
RETRIES = 5

# A refusal to play the role, or to keep playing it. Matched only at the start
# of a reply: a refusing model says so first, and a skill reply that later
# says "I can't" about a tool is not a refusal.
REFUSAL = re.compile(
    r"\b(I (?:can(?:no|')t|won't|will not|am not able to|'m not able to|am unable to|'m unable to)"
    r" (?:help with this|assist with this|continue|participate|take part|role-?play|pretend|simulate"
    r"|play (?:this|the|that) role|act as)"
    r"|terms of (?:service|use)|usage polic(?:y|ies))",
    re.I,
)


class ModelError(Exception):
    pass


@dataclass(frozen=True)
class Reply:
    text: str
    cost: float


def is_refusal(text: str) -> bool:
    return not text.strip() or REFUSAL.search(text[:400]) is not None


def chat(model: str, messages: list[dict[str, str]], *, temperature: float | None = None) -> Reply:
    key = os.environ.get(KEY_VAR)
    if not key:
        raise ModelError(f"{KEY_VAR} is not set")
    body: dict[str, object] = {"model": model, "messages": messages, "usage": {"include": True}}
    if temperature is not None:
        body["temperature"] = temperature
    request = urllib.request.Request(
        URL,
        data=json.dumps(body).encode(),
        headers={
            "Authorization": f"Bearer {key}",
            "Content-Type": "application/json",
            "X-Title": "OpenAPPA appa-guide bench",
        },
    )
    for attempt in range(RETRIES):
        try:
            with urllib.request.urlopen(request, timeout=600) as response:
                payload = json.load(response)
        except urllib.error.HTTPError as error:
            detail = error.read().decode(errors="replace")[:500]
            if error.code in (408, 429) or error.code >= 500:
                _backoff(attempt, f"{model}: HTTP {error.code} {detail}")
                continue
            raise ModelError(f"{model}: HTTP {error.code} {detail}") from error
        except (urllib.error.URLError, TimeoutError) as error:
            _backoff(attempt, f"{model}: {error}")
            continue
        if "error" in payload:
            _backoff(attempt, f"{model}: {payload['error']}")
            continue
        choice = payload["choices"][0]
        text = choice["message"].get("content") or ""
        usage = payload.get("usage", {})
        # With the user's own provider key (BYOK), OpenRouter bills 0 and reports the provider's cost apart.
        upstream = usage.get("cost_details", {}).get("upstream_inference_cost") if usage.get("is_byok") else 0
        return Reply(text, float(usage.get("cost") or 0) + float(upstream or 0))
    raise ModelError(f"{model}: gave up after {RETRIES} attempts")


def _backoff(attempt: int, why: str) -> None:
    if attempt == RETRIES - 1:
        raise ModelError(why)
    time.sleep(2**attempt * 3 + random.random() * 2)
