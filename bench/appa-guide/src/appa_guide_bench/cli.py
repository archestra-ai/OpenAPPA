"""``appa-guide-bench``: compare two appa-guide skill versions in simulated chats.

appa-guide-bench run --base origin/main --change ../worktree --dry-run
appa-guide-bench run --base origin/main --change my-branch --scenarios s1,k1 --reps 2
appa-guide-bench skill claude-code --version origin/main
appa-guide-bench report runs/<run>
"""

from __future__ import annotations

import argparse
import json
import os
import random
import secrets
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor, as_completed
from dataclasses import replace
from datetime import UTC, datetime
from pathlib import Path

from . import openrouter, report, stages
from .scenario import BENCH_DIR, ScenarioError, discover
from .skill import HOSTS, REPO_ROOT, SkillError, Version

DEFAULT_SIMULATORS = "anthropic/claude-opus-5.5,anthropic/claude-haiku-5.5"
DEFAULT_READER = "openai/gpt-6.1-sol"
DEFAULT_JUDGE = "anthropic/claude-opus-5.5"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="appa-guide-bench", description=__doc__.split("\n")[0])
    commands = parser.add_subparsers(dest="command", required=True)

    run = commands.add_parser("run", help="simulate, read and judge every scenario for both versions")
    run.add_argument("--base", default="origin/main", help="git ref or checkout directory (default: origin/main)")
    run.add_argument(
        "--change", default=str(REPO_ROOT), help="git ref or checkout directory (default: this working tree)"
    )
    run.add_argument(
        "--simulators", default=DEFAULT_SIMULATORS, help=f"comma-separated (default: {DEFAULT_SIMULATORS})"
    )
    run.add_argument("--reader", default=DEFAULT_READER, help=f"(default: {DEFAULT_READER})")
    run.add_argument("--judge", default=DEFAULT_JUDGE, help=f"(default: {DEFAULT_JUDGE})")
    run.add_argument("--scenarios", help="comma-separated scenario IDs (default: all)")
    run.add_argument("--reps", type=int, default=1, help="runs per version, scenario and simulator (default: 1)")
    run.add_argument("--held-out", action="store_true", help="also ask and score the held-out quizzes")
    run.add_argument("--jobs", type=int, default=4, help="runs in parallel (default: 4)")
    run.add_argument("--dry-run", action="store_true", help="build and check everything, call no model")
    run.add_argument("--runs-dir", type=Path, default=BENCH_DIR / "runs", help="(default: bench/appa-guide/runs)")

    skill = commands.add_parser("skill", help="print the skill text a host loads")
    skill.add_argument("host", choices=sorted(HOSTS))
    skill.add_argument("--version", default=str(REPO_ROOT), help="git ref or checkout directory")

    again = commands.add_parser("report", help="rebuild summary.json and report.md for a run directory")
    again.add_argument("run_dir", type=Path)

    args = parser.parse_args(argv)
    try:
        if args.command == "skill":
            sys.stdout.write(Version.resolve("version", args.version).skill_text(args.host))
            return 0
        if args.command == "report":
            report.write(args.run_dir, discover())
            sys.stdout.write((args.run_dir / "report.md").read_text(encoding="utf-8"))
            return 0
        return _run(args)
    except (SkillError, ScenarioError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 2


def _run(args: argparse.Namespace) -> int:
    scenarios = discover()
    chosen = list(scenarios) if args.scenarios is None else args.scenarios.split(",")
    unknown = [s for s in chosen if s not in scenarios]
    if unknown:
        raise ScenarioError(f"unknown scenarios {unknown}; have {sorted(scenarios)}")
    simulators = [m for m in args.simulators.split(",") if m]
    if args.reps < 1 or not simulators:
        raise ScenarioError("need --reps >= 1 and at least one simulator")
    versions = {label: Version.resolve(label, spec) for label, spec in (("base", args.base), ("change", args.change))}

    run_dir = args.runs_dir / f"{datetime.now(UTC):%Y%m%dT%H%M%SZ}-{secrets.token_hex(2)}"
    (run_dir / "skills").mkdir(parents=True)
    texts: dict[tuple[str, str], str] = {}
    for label, version in versions.items():
        for host in sorted({scenarios[s].host for s in chosen}):
            texts[label, host] = version.skill_text(host)
            (run_dir / "skills" / f"{label}-{host}.md").write_text(texts[label, host], encoding="utf-8")

    # Every run gets a random ID; only mapping.json ties it to a version and model.
    plan = [
        (s, label, model, rep) for s in chosen for label in versions for model in simulators for rep in range(args.reps)
    ]
    random.shuffle(plan)
    ids = set()
    while len(ids) < len(plan):
        ids.add("r" + secrets.token_hex(3))
    mapping = {
        run_id: {"scenario": s, "version": label, "model": model, "rep": rep}
        for run_id, (s, label, model, rep) in zip(sorted(ids), plan, strict=True)
    }
    config = {
        "dry_run": args.dry_run,
        "versions": {label: {"spec": v.spec, "commit": v.commit} for label, v in versions.items()},
        "simulators": simulators,
        "reader_model": args.reader,
        "judge_model": args.judge,
        "scenarios": chosen,
        "reps": args.reps,
        "held_out": args.held_out,
        "git_sha": _git("rev-parse", "HEAD"),
        "git_dirty": bool(_git("status", "--porcelain")),
    }
    (run_dir / "config.json").write_text(json.dumps(config, indent=2) + "\n", encoding="utf-8")
    (run_dir / "mapping.json").write_text(json.dumps(mapping, indent=2) + "\n", encoding="utf-8")

    for s in chosen:
        if not args.held_out:
            scenarios[s] = _without_held_out(scenarios[s])
    calls = sum(
        len(scenarios[w["scenario"]].turns) + sum(1 + (j.quiz is not None) for j in scenarios[w["scenario"]].judges) + 1
        for w in mapping.values()
    )
    for (label, host), text in sorted(texts.items()):
        print(f"{label:6} {host:12} {len(text.split()):,} words  {versions[label].commit or versions[label].spec}")
    grid = f"{len(chosen)} scenarios x 2 versions x {len(simulators)} simulators x {args.reps} reps"
    print(f"{len(mapping)} runs ({grid}), {calls} model calls")
    print(f"run directory: {run_dir}")

    if args.dry_run:
        for run_id, where in mapping.items():
            scenario = scenarios[where["scenario"]]
            system = stages.simulator_system(texts[where["version"], scenario.host], scenario)
            first = [
                {"role": "system", "content": system},
                {"role": "user", "content": stages.user_message(scenario, 0)},
            ]
            (run_dir / run_id).mkdir()
            (run_dir / run_id / "first-request.json").write_text(json.dumps(first, indent=2) + "\n", encoding="utf-8")
        key = "set" if os.environ.get(openrouter.KEY_VAR) else "NOT set: a real run will fail"
        print(f"dry run: no model called. {openrouter.KEY_VAR} is {key}.")
        return 0
    if not os.environ.get(openrouter.KEY_VAR):
        print(f"error: {openrouter.KEY_VAR} is not set", file=sys.stderr)
        return 2

    models = stages.Models(reader=args.reader, judge=args.judge)
    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        futures = {
            pool.submit(
                stages.execute,
                run_dir / run_id,
                run_id,
                scenarios[where["scenario"]],
                texts[where["version"], scenarios[where["scenario"]].host],
                where["model"],
                models,
            ): run_id
            for run_id, where in mapping.items()
        }
        for done, future in enumerate(as_completed(futures), 1):
            result = future.result()
            note = "" if result.status == "ok" else f" {result.status} at {result.stage}"
            print(f"[{done}/{len(futures)}] {futures[future]}{note}", flush=True)

    summary = report.write(run_dir, scenarios)
    sys.stdout.write((run_dir / "report.md").read_text(encoding="utf-8"))
    failed = sum(cell["runs"] - cell["ok"] for cell in summary["cells"])
    if failed:
        print(f"{failed} run(s) failed; see report.md", file=sys.stderr)
        return 1
    return 0


def _without_held_out(scenario):
    return replace(scenario, judges=tuple(j for j in scenario.judges if not j.held_out))


def _git(*args: str) -> str:
    return subprocess.run(
        ["git", "-C", str(REPO_ROOT), *args], capture_output=True, text=True, check=False
    ).stdout.strip()


if __name__ == "__main__":
    raise SystemExit(main())
