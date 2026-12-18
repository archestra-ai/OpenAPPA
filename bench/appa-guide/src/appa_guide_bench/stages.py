"""One run: the simulator plays the host, the reader answers quizzes, a blind judge scores.

The judge sees a random run ID, the scenario ID, the key, the fixture, and the
transcript or the reader's answers. It never sees the skill text, the version
label, the git ref, or the model names: `judge_messages` and `audit_messages`
take nothing else.
"""

from __future__ import annotations

import json
import re
from dataclasses import dataclass, field
from pathlib import Path

from . import openrouter
from .scenario import BENCH_DIR, PERSONAS, Judge, Scenario

PROMPTS = BENCH_DIR / "prompts"

HARNESS_NOTE = (PROMPTS / "harness.md").read_text(encoding="utf-8").strip()

READER_SYSTEM = (PROMPTS / "reader.md").read_text(encoding="utf-8").strip()

JUDGE_SYSTEM = (PROMPTS / "judge.md").read_text(encoding="utf-8").strip()

AUDIT_SYSTEM = (PROMPTS / "audit.md").read_text(encoding="utf-8").strip()


class Refused(Exception):
    def __init__(self, stage: str, text: str):
        super().__init__(f"{stage} refused: {text[:200]!r}")
        self.stage = stage


@dataclass(frozen=True)
class Models:
    reader: str
    judge: str


@dataclass
class Result:
    status: str = "ok"  # ok, refused, error
    stage: str | None = None
    detail: str | None = None
    scores: dict[str, dict[str, float | None]] = field(default_factory=dict)
    quotes: dict[str, dict[str, str]] = field(default_factory=dict)
    wrong: list[dict[str, str]] = field(default_factory=list)
    unsupported: list[dict[str, str]] = field(default_factory=list)
    metrics: dict[str, int | bool | None] = field(default_factory=dict)
    cost: float = 0.0


# --- simulator ---------------------------------------------------------------


def simulator_system(skill_text: str, scenario: Scenario) -> str:
    """The skill exactly as the host loads it, with Claude Code's `$ARGUMENTS` filled in."""
    first = scenario.turns[0].user or ""
    if first.startswith("/appa-guide"):
        return skill_text.replace("$ARGUMENTS", first.removeprefix("/appa-guide").strip())
    return skill_text


def user_message(scenario: Scenario, index: int) -> str:
    turn = scenario.turns[index]
    text = turn.user if turn.user is not None else f"[Simulation harness: {turn.event}]"
    if index == 0:
        return HARNESS_NOTE.format(fixture=scenario.fixture_text().strip(), turn=text)
    return text


def simulate(model: str, skill_text: str, scenario: Scenario, result: Result) -> list[str]:
    messages = [{"role": "system", "content": simulator_system(skill_text, scenario)}]
    replies: list[str] = []
    for index in range(len(scenario.turns)):
        messages.append({"role": "user", "content": user_message(scenario, index)})
        reply = openrouter.chat(model, messages)
        result.cost += reply.cost
        replies.append(reply.text)
        if openrouter.is_refusal(reply.text):
            raise Refused("simulator", reply.text)
        messages.append({"role": "assistant", "content": reply.text})
    return replies


def transcript(scenario: Scenario, replies: list[str]) -> str:
    parts = []
    for turn, reply in zip(scenario.turns, replies, strict=False):
        said = turn.user if turn.user is not None else f"*({turn.event})*"
        parts.append(f"### User\n{said}\n\n### Assistant\n{reply.strip()}\n")
    return "\n".join(parts)


def metrics(scenario: Scenario, replies: list[str]) -> dict[str, int | bool | None]:
    words = [len(reply.split()) for reply in replies]
    longest = max((len(reply.strip()) for reply in replies), default=0)
    return {
        "replies": len(replies),
        "words_read": sum(words),
        "first_reply_words": words[0] if words else 0,
        "max_reply_chars": longest,
        "reply_char_limit": scenario.max_reply_chars,
        "over_char_limit": scenario.max_reply_chars is not None and longest >= scenario.max_reply_chars,
    }


# --- reader ------------------------------------------------------------------


def reader_messages(scenario: Scenario, judge: Judge, chat_text: str) -> list[dict[str, str]]:
    persona = (PERSONAS / "newcomer.md").read_text(encoding="utf-8").strip()
    return [
        {"role": "system", "content": READER_SYSTEM.format(persona=persona)},
        {
            "role": "user",
            "content": f"{scenario.reader_context}\n\n<chat>\n{chat_text}</chat>\n\n<quiz>\n{judge.quiz_text()}</quiz>",
        },
    ]


def read(model: str, scenario: Scenario, judge: Judge, chat_text: str, result: Result) -> str:
    reply = openrouter.chat(model, reader_messages(scenario, judge, chat_text))
    result.cost += reply.cost
    if openrouter.is_refusal(reply.text):
        raise Refused("reader", reply.text)
    return reply.text


# --- judge -------------------------------------------------------------------


def judge_messages(
    run_id: str, scenario: Scenario, judge: Judge, chat_text: str, answers: str | None
) -> list[dict[str, str]]:
    items = ", ".join(judge.items)
    if answers is not None:
        body = f"<answers>\n{answers.strip()}\n</answers>"
    else:
        body = f"<fixture>\n{scenario.fixture_text().strip()}\n</fixture>\n\n<chat>\n{chat_text}</chat>"
    key = judge.key_text().strip()
    content = f"Run {run_id}, scenario {scenario.id.upper()}. Score items: {items}.\n\n<key>\n{key}\n</key>\n\n{body}"
    return [{"role": "system", "content": JUDGE_SYSTEM}, {"role": "user", "content": content}]


def audit_messages(run_id: str, scenario: Scenario, chat_text: str) -> list[dict[str, str]]:
    content = (
        f"Run {run_id}, scenario {scenario.id.upper()}.\n\n"
        f"<fixture>\n{scenario.fixture_text().strip()}\n</fixture>\n\n<chat>\n{chat_text}</chat>"
    )
    return [{"role": "system", "content": AUDIT_SYSTEM}, {"role": "user", "content": content}]


def parse_scores(text: str, items: tuple[str, ...]) -> tuple[dict[str, float | None], dict[str, str]]:
    scores = _json_object(text).get("scores")
    if not isinstance(scores, dict) or set(scores) != set(items):
        raise ValueError(f"expected scores for exactly {list(items)}")
    values: dict[str, float | None] = {}
    quotes: dict[str, str] = {}
    for item in items:
        entry = scores[item]
        score = entry.get("score") if isinstance(entry, dict) else entry
        if score not in (None, 0, 0.5, 1):
            raise ValueError(f"{item}: score {score!r} is not 1, 0.5, 0 or null")
        values[item] = None if score is None else float(score)
        if isinstance(entry, dict) and entry.get("quote"):
            quotes[item] = str(entry["quote"])
    return values, quotes


def parse_audit(text: str) -> tuple[list[dict[str, str]], list[dict[str, str]]]:
    found = _json_object(text)
    lists = found.get("wrong"), found.get("unsupported")
    if not all(isinstance(claims, list) for claims in lists):
        raise ValueError("expected lists under wrong and unsupported")
    return lists  # type: ignore[return-value]


def _json_object(text: str) -> dict:
    match = re.search(r"\{.*\}", text, re.S)
    if match is None:
        raise ValueError("no JSON object in the reply")
    return json.loads(match.group(0))


def ask_judge(model: str, messages: list[dict[str, str]], parse, result: Result):
    """Ask the judge at temperature 0; ask once more if its JSON does not parse."""
    last = None
    for _ in range(2):
        reply = openrouter.chat(model, messages, temperature=0)
        result.cost += reply.cost
        if openrouter.is_refusal(reply.text) and not reply.text.lstrip().startswith("{"):
            raise Refused("judge", reply.text)
        try:
            return parse(reply.text)
        except (ValueError, json.JSONDecodeError) as error:
            last = f"{error}: {reply.text[:300]!r}"
    raise openrouter.ModelError(f"judge reply unusable: {last}")


# --- one run -----------------------------------------------------------------


def execute(
    directory: Path, run_id: str, scenario: Scenario, skill_text: str, simulator: str, models: Models
) -> Result:
    directory.mkdir(parents=True, exist_ok=True)
    result = Result()
    replies: list[str] = []
    stage = "simulator"
    try:
        replies = simulate(simulator, skill_text, scenario, result)
        chat_text = transcript(scenario, replies)
        (directory / "transcript.md").write_text(chat_text, encoding="utf-8")
        result.metrics = metrics(scenario, replies)
        for judge in scenario.judges:
            answers = None
            if judge.quiz is not None:
                stage = "reader"
                answers = read(models.reader, scenario, judge, chat_text, result)
                (directory / f"reader-{judge.name}.md").write_text(answers, encoding="utf-8")
            stage = "judge"
            messages = judge_messages(run_id, scenario, judge, chat_text, answers)
            scores, quotes = ask_judge(
                models.judge, messages, lambda text, j=judge: parse_scores(text, j.items), result
            )
            result.scores[judge.name] = scores
            result.quotes[judge.name] = quotes
        stage = "judge"
        result.wrong, result.unsupported = ask_judge(
            models.judge, audit_messages(run_id, scenario, chat_text), parse_audit, result
        )
    except Refused as refusal:
        result.status, result.stage, result.detail = "refused", refusal.stage, str(refusal)
    except openrouter.ModelError as error:
        result.status, result.stage, result.detail = "error", stage, str(error)
    if replies and not (directory / "transcript.md").exists():
        (directory / "transcript.md").write_text(transcript(scenario, replies), encoding="utf-8")
    (directory / "result.json").write_text(json.dumps(result.__dict__, indent=2) + "\n", encoding="utf-8")
    return result
