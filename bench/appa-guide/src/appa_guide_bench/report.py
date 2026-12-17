"""Join a run directory's results with its mapping into summary.json and report.md."""

from __future__ import annotations

import json
from collections import defaultdict
from pathlib import Path
from statistics import mean

from .scenario import Scenario


def summarize(run_dir: Path, scenarios: dict[str, Scenario]) -> dict:
    mapping = json.loads((run_dir / "mapping.json").read_text(encoding="utf-8"))
    config = json.loads((run_dir / "config.json").read_text(encoding="utf-8"))
    cells: dict[tuple[str, str, str], list[dict]] = defaultdict(list)
    for run_id, where in sorted(mapping.items()):
        path = run_dir / run_id / "result.json"
        result = json.loads(path.read_text(encoding="utf-8")) if path.exists() else {"status": "missing"}
        cells[(where["scenario"], where["version"], where["model"])].append({"run": run_id, **result})

    summary: dict = {"config": config, "cells": [], "cost": 0.0}
    for (scenario_id, version, model), runs in sorted(cells.items()):
        scenario = scenarios[scenario_id]
        ok = [run for run in runs if run["status"] == "ok"]
        cell: dict = {
            "scenario": scenario_id,
            "version": version,
            "model": model,
            "runs": len(runs),
            "ok": len(ok),
            "refused": sum(run["status"] == "refused" for run in runs),
            "errors": sum(run["status"] in ("error", "missing") for run in runs),
            "failures": [
                {"run": run["run"], "status": run["status"], "stage": run.get("stage"), "detail": run.get("detail")}
                for run in runs
                if run["status"] != "ok"
            ],
            "judges": {},
        }
        summary["cost"] += sum(run.get("cost", 0.0) for run in runs)
        for judge in scenario.judges:
            if not any(judge.name in run.get("scores", {}) for run in ok):
                continue
            items = {}
            for item in judge.items:
                values = [run["scores"][judge.name][item] for run in ok if run["scores"][judge.name][item] is not None]
                items[item] = round(mean(values), 2) if values else None
            totals = [sum(v for v in run["scores"][judge.name].values() if v is not None) for run in ok]
            scored = [sum(v is not None for v in run["scores"][judge.name].values()) for run in ok]
            cell["judges"][judge.name] = {
                "held_out": judge.held_out,
                "items": items,
                "totals": totals,
                "out_of": max(scored),
                "total_mean": round(mean(totals), 2),
            }
        if ok:
            cell["wrong_claims_mean"] = round(mean(len(run["wrong"]) for run in ok), 2)
            cell["unsupported_claims_mean"] = round(mean(len(run["unsupported"]) for run in ok), 2)
            cell["wrong_claims"] = [{"run": run["run"], **claim} for run in ok for claim in run["wrong"]]
            for name in ("words_read", "first_reply_words", "max_reply_chars"):
                cell[f"{name}_mean"] = round(mean(run["metrics"][name] for run in ok))
            cell["over_char_limit"] = sum(bool(run["metrics"]["over_char_limit"]) for run in ok)
            cell["reply_char_limit"] = ok[0]["metrics"]["reply_char_limit"]
        summary["cells"].append(cell)
    summary["cost"] = round(summary["cost"], 4)
    return summary


def markdown(summary: dict, scenarios: dict[str, Scenario]) -> str:
    config = summary["config"]
    lines = [
        "# appa-guide bench report",
        "",
        "Scores are model-judged: a model played the host, a model read the chat, and a blind model scored it.",
        "",
        "| Version | Spec | Commit |",
        "|---|---|---|",
    ]
    for label, version in config["versions"].items():
        lines.append(f"| {label} | `{version['spec']}` | {version['commit'] or 'working tree'} |")
    lines += [
        "",
        f"Reader `{config['reader_model']}`, judge `{config['judge_model']}`, {config['reps']} rep(s) per cell, "
        f"cost ${summary['cost']:.2f}.",
    ]
    by_scenario: dict[str, list[dict]] = defaultdict(list)
    for cell in summary["cells"]:
        by_scenario[cell["scenario"]].append(cell)
    for scenario_id, cells in by_scenario.items():
        scenario = scenarios[scenario_id]
        lines += ["", f"## {scenario_id.upper()}: {scenario.title}"]
        for judge in scenario.judges:
            rows = [cell for cell in cells if judge.name in cell["judges"]]
            if not rows:
                continue
            tag = " (held out)" if judge.held_out else ""
            lines += [
                "",
                f"**{judge.key}**{tag}",
                "",
                "| Version | Model | " + " | ".join(judge.items) + " | Total | Runs |",
            ]
            lines.append("|---|---|" + "---:|" * (len(judge.items) + 2))
            for cell in rows:
                scored = cell["judges"][judge.name]
                values = ["n/a" if scored["items"][i] is None else f"{scored['items'][i]:g}" for i in judge.items]
                runs = ", ".join(f"{t:g}" for t in scored["totals"])
                lines.append(
                    f"| {cell['version']} | `{cell['model']}` | "
                    + " | ".join(values)
                    + f" | {scored['total_mean']:g}/{scored['out_of']} | {runs} |"
                )
        lines += [
            "",
            "| Version | Model | OK | Refused | Errors | Wrong claims | Unsupported | Words read | First reply "
            "| Longest reply, chars |",
            "|---|---|---:|---:|---:|---:|---:|---:|---:|---:|",
        ]
        for cell in cells:
            if cell["ok"]:
                limit = cell["reply_char_limit"]
                longest = f"{cell['max_reply_chars_mean']:,}"
                if limit:
                    longest += f" (limit {limit:,}; {cell['over_char_limit']} over)"
                tail = (
                    f"{cell['wrong_claims_mean']:g} | {cell['unsupported_claims_mean']:g} | "
                    f"{cell['words_read_mean']:,} | {cell['first_reply_words_mean']:,} | {longest}"
                )
            else:
                tail = " | | | | "
            lines.append(
                f"| {cell['version']} | `{cell['model']}` | {cell['ok']} | {cell['refused']} | {cell['errors']} "
                f"| {tail} |"
            )
        claims = [(cell, claim) for cell in cells for claim in cell.get("wrong_claims", [])]
        failures = [(cell, failure) for cell in cells for failure in cell["failures"]]
        if claims or failures:
            lines.append("")
        for cell, claim in claims:
            lines.append(f'- Wrong, {cell["version"]} `{cell["model"]}` {claim["run"]}: "{claim.get("quote", "")}"')
        for cell, failure in failures:
            lines.append(
                f"- Failed, {cell['version']} `{cell['model']}` {failure['run']}: "
                f"{failure['status']} at {failure['stage']}: {failure['detail']}"
            )
    return "\n".join(lines) + "\n"


def write(run_dir: Path, scenarios: dict[str, Scenario]) -> dict:
    summary = summarize(run_dir, scenarios)
    (run_dir / "summary.json").write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
    (run_dir / "report.md").write_text(markdown(summary, scenarios), encoding="utf-8")
    return summary
