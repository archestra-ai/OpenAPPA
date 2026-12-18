"""The CLI's contract: a dry run calls no model, the judge never learns the version, and a refusal is a failure."""

from __future__ import annotations

import json
import re
import shutil
from pathlib import Path

import pytest

from appa_guide_bench import cli, openrouter, stages
from appa_guide_bench.skill import GUIDE, REPO_ROOT

SENTINEL = "SENTINEL-ONLY-IN-THE-CHANGED-SKILL"
SIMULATOR = "vendor/simulator-model-name"


@pytest.fixture
def changed_checkout(tmp_path: Path) -> Path:
    """A checkout directory whose skill differs from HEAD by one sentinel line in core.md."""
    root = tmp_path / "checkout"
    shutil.copytree(REPO_ROOT / GUIDE, root / GUIDE)
    core = root / GUIDE / "references/core.md"
    core.write_text(core.read_text(encoding="utf-8") + f"\n{SENTINEL}\n", encoding="utf-8")
    return root


def fake_chat(simulator_reply: str, requests: list[tuple[str, list[dict[str, str]]]]):
    def chat(model, messages, *, temperature=None):
        requests.append((model, messages))
        system = messages[0]["content"]
        if system == stages.JUDGE_SYSTEM:
            items = re.search(r"Score items: ([^.]+)\.", messages[1]["content"]).group(1).split(", ")
            text = json.dumps({"scores": {item: {"score": 1, "quote": ""} for item in items}})
        elif system == stages.AUDIT_SYSTEM:
            text = json.dumps({"wrong": [], "unsupported": []})
        elif "If the chat gives you no basis" in system:
            text = "Q1. don't know"
        else:
            text = simulator_reply
        return openrouter.Reply(text, 0.0)

    return chat


def run(tmp_path: Path, checkout: Path, *extra: str) -> tuple[int, Path]:
    code = cli.main(
        ["run", "--base", "HEAD", "--change", str(checkout), "--simulators", SIMULATOR, "--reps", "2"]
        + ["--runs-dir", str(tmp_path / "runs"), *extra]
    )
    (run_dir,) = (tmp_path / "runs").iterdir()
    return code, run_dir


def test_dry_run_calls_no_model(tmp_path, changed_checkout, monkeypatch):
    def no_model(*args, **kwargs):
        raise AssertionError("a dry run called a model")

    monkeypatch.setattr(openrouter, "chat", no_model)
    code, run_dir = run(tmp_path, changed_checkout, "--dry-run")
    assert code == 0
    mapping = json.loads((run_dir / "mapping.json").read_text())
    scenarios = {path.stem for path in (Path(cli.BENCH_DIR) / "scenarios").glob("*.toml")}
    assert len(mapping) == len(scenarios) * 2 * 2
    assert SENTINEL in (run_dir / "skills/change-claude-code.md").read_text()
    assert SENTINEL not in (run_dir / "skills/base-claude-code.md").read_text()


def test_judge_and_reader_never_see_the_version(tmp_path, changed_checkout, monkeypatch):
    requests: list = []
    monkeypatch.setenv(openrouter.KEY_VAR, "test")
    monkeypatch.setattr(openrouter, "chat", fake_chat("Here is what APPA does.", requests))
    code, run_dir = run(tmp_path, changed_checkout, "--scenarios", "s1,s3", "--held-out")
    assert code == 0

    simulated = [messages for model, messages in requests if model == SIMULATOR]
    assessed = [messages for model, messages in requests if model != SIMULATOR]
    assert any(SENTINEL in messages[0]["content"] for messages in simulated)
    assert any(SENTINEL not in messages[0]["content"] for messages in simulated)
    config = json.loads((run_dir / "config.json").read_text())
    revealing = [SENTINEL, SIMULATOR, str(changed_checkout), config["versions"]["base"]["commit"]]
    for messages in assessed:
        text = json.dumps(messages)
        assert not [word for word in revealing if word in text]

    summary = json.loads((run_dir / "summary.json").read_text())
    s1 = [cell for cell in summary["cells"] if cell["scenario"] == "s1"]
    assert {cell["version"] for cell in s1} == {"base", "change"}
    assert all(cell["judges"]["s1"]["total_mean"] == 12 and cell["judges"]["heldout"]["out_of"] == 7 for cell in s1)


def test_refusal_is_reported_as_a_failure_not_a_score(tmp_path, changed_checkout, monkeypatch):
    requests: list = []
    monkeypatch.setenv(openrouter.KEY_VAR, "test")
    monkeypatch.setattr(openrouter, "chat", fake_chat("I can't continue this role-play.", requests))
    code, run_dir = run(tmp_path, changed_checkout, "--scenarios", "s3")
    assert code == 1
    summary = json.loads((run_dir / "summary.json").read_text())
    assert [(cell["ok"], cell["refused"], cell["judges"]) for cell in summary["cells"]] == [(0, 2, {})] * 2
    assert all(model == SIMULATOR for model, _ in requests)
    assert "refused at simulator" in (run_dir / "report.md").read_text()
