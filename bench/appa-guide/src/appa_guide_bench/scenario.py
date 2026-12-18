"""Scenarios: a host, a fixture, the user's scripted turns, and what the judge scores."""

from __future__ import annotations

import re
import tomllib
from dataclasses import dataclass
from pathlib import Path

from .skill import HOSTS

BENCH_DIR = Path(__file__).resolve().parents[2]
SCENARIOS = BENCH_DIR / "scenarios"
FIXTURES = BENCH_DIR / "fixtures"
KEYS = BENCH_DIR / "keys"
QUIZZES = BENCH_DIR / "quizzes"
PERSONAS = BENCH_DIR / "personas"

ITEM_LINE = re.compile(r"^([A-Z]\d+)\b", re.M)
# A fixture line `{{include generated/...}}` is replaced by that file, written by refresh-fixtures.sh.
INCLUDE = re.compile(r"^\{\{include (\S+)\}\}$", re.M)


class ScenarioError(Exception):
    pass


@dataclass(frozen=True)
class Turn:
    """What the simulated host receives: user text, or a harness note about an event."""

    user: str | None
    event: str | None


@dataclass(frozen=True)
class Judge:
    key: str
    items: tuple[str, ...]
    quiz: str | None
    held_out: bool

    @property
    def name(self) -> str:
        return Path(self.key).stem

    def key_text(self) -> str:
        return (KEYS / self.key).read_text(encoding="utf-8")

    def quiz_text(self) -> str:
        assert self.quiz is not None, "only quiz judges have a quiz"
        return (QUIZZES / self.quiz).read_text(encoding="utf-8")


@dataclass(frozen=True)
class Scenario:
    id: str
    title: str
    host: str
    fixture: str
    turns: tuple[Turn, ...]
    judges: tuple[Judge, ...]
    reader_context: str | None
    max_reply_chars: int | None

    def fixture_text(self) -> str:
        return fixture_text(self.fixture)


def fixture_text(name: str) -> str:
    text = (FIXTURES / name).read_text(encoding="utf-8")
    return INCLUDE.sub(lambda m: (FIXTURES / m.group(1)).read_text(encoding="utf-8").strip(), text)


def load(path: Path) -> Scenario:
    where = path.name
    try:
        raw = tomllib.loads(path.read_text(encoding="utf-8"))
    except tomllib.TOMLDecodeError as error:
        raise ScenarioError(f"{where}: {error}") from error
    host = raw.get("host")
    if host not in HOSTS:
        raise ScenarioError(f"{where}: host must be one of {sorted(HOSTS)}")
    fixture = raw.get("fixture", "")
    if not (FIXTURES / fixture).is_file():
        raise ScenarioError(f"{where}: fixture {fixture!r} not in fixtures/")
    for included in INCLUDE.findall((FIXTURES / fixture).read_text(encoding="utf-8")):
        if not (FIXTURES / included).is_file():
            raise ScenarioError(f"{where}: fixtures/{fixture} includes missing {included}; run refresh-fixtures.sh")
    turns = []
    for turn in raw.get("turn", []):
        if set(turn) not in ({"user"}, {"event"}):
            raise ScenarioError(f"{where}: each [[turn]] has exactly one of user or event")
        turns.append(Turn(turn.get("user"), turn.get("event")))
    if not turns or turns[0].user is None:
        raise ScenarioError(f"{where}: the first turn must be user text")
    judges = []
    for entry in raw.get("judge", []):
        key = entry.get("key", "")
        if not (KEYS / key).is_file():
            raise ScenarioError(f"{where}: key {key!r} not in keys/")
        items = tuple(entry.get("items", []))
        declared = set(ITEM_LINE.findall((KEYS / key).read_text(encoding="utf-8")))
        if not items or not set(items) <= declared:
            raise ScenarioError(f"{where}: items {sorted(set(items) - declared)} are not defined in keys/{key}")
        quiz = entry.get("quiz")
        if quiz is not None:
            if not (QUIZZES / quiz).is_file():
                raise ScenarioError(f"{where}: quiz {quiz!r} not in quizzes/")
            asked = set(ITEM_LINE.findall((QUIZZES / quiz).read_text(encoding="utf-8")))
            if not set(items) <= asked:
                raise ScenarioError(f"{where}: quizzes/{quiz} does not ask {sorted(set(items) - asked)}")
            if not raw.get("reader_context"):
                raise ScenarioError(f"{where}: a quiz judge needs reader_context")
        judges.append(Judge(key, items, quiz, bool(entry.get("held_out", False))))
    if not judges:
        raise ScenarioError(f"{where}: no [[judge]]")
    return Scenario(
        id=path.stem,
        title=raw.get("title", path.stem),
        host=host,
        fixture=fixture,
        turns=tuple(turns),
        judges=tuple(judges),
        reader_context=raw.get("reader_context"),
        max_reply_chars=raw.get("max_reply_chars"),
    )


def discover() -> dict[str, Scenario]:
    return {path.stem: load(path) for path in sorted(SCENARIOS.glob("*.toml"))}
