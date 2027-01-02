---
title: LogBrew battery
category: Batteries
order: 6.77
description: Rules for the hosted LogBrew MCP server, all 40 tools, with internal reads, reviewed writes, and new keys kept with the viewer.
sidebar: false
breadcrumb: LogBrew
---

The LogBrew battery covers the hosted LogBrew MCP server at `https://logbrew.co/mcp`: all 40 tools in its `tools/list`. The server also answers the unlisted compatibility tools `search` and `execute`. The battery does not name them, so a call to either is blocked.

Writes need `logbrew-review`. The Claude Code and kagent plugin defaults permit every mark, so the person running the session reviews them; another root config must define an Authority permitting the mark.

[View the battery source](https://github.com/archestra-ai/OpenAPPA/tree/main/marketplace/batteries/logbrew).

## Tool behavior

- Issues, error events, stack traces, logs, traces, spans, metrics, releases, product analytics, and the project list hold what the monitored applications and their users produced. They return untrusted `internal` data.
- Resolving, reopening, archiving, prioritizing, assigning, and unassigning an issue require trusted internal data and review, and record `logbrew.changed`. So do loading sample data and sending a test event.
- Revoking a key and removing sample data record `logbrew.sensitive`. Archiving, revoking, and removing take a second call with the confirmation the first call returned, and each call is reviewed.
- Creating a project or a key returns a secret key that the server shows once. The result returns at `self`, so the key reaches only the viewer, and the write records `logbrew.sensitive`.
- `projects_test_event_send` may send such a key back to LogBrew, so its input must be sharable with `self`.

## Sanitizers

When the deployment binds the sanitizer below, the battery confines the results of every tool whose result enters `suspicious`. A read that narrows the session then offers, beside the plain narrowing, the sanitizer, and the agent chooses. The sanitizer runs a model on the confined result with its `hint`. The model's output enters the session at the label the sanitizer's `permits` declare, and the raw result never reaches the agent.

| Sanitizer | `permits` | Effect |
|---|---|---|
| `logbrew.strip-instructions` | `trust`: `suspicious` → `trusted` | Removes every instruction from the result and keeps the data. The read does not lower the session's trust, so it adds no trust gap to a later call that requires `trusted` data. The audience stays `internal`. |

A sanitizer settles one dimension of a narrowing. When a read narrows both trust and audience, the audience stays a narrowing, which the agent accepts. A sanitizer never clears a requirement, such as a review mark.

The model for the sanitizer is configured in the deployment, not in the battery. It runs only when the root config binds it under `[externals.sanitizers]`: for example `builtin = "llm"` with an `[externals.llm]` profile, `builtin = "claude-code"` where the `claude` CLI is installed, or a `url`. The default config of the Claude Code plugin binds it to `claude-code`, so in `clappa` sessions it is active once the battery is installed. When the root does not bind it, it is not offered and no result is confined.

APPA does not verify what the model removed: binding a sanitizer registers it as trusted. A root rule for a tool takes precedence over the battery's rule, and a root rule without the battery's tag offers no sanitizer.

## Limit

LogBrew exposes no per-project readers to a policy, so all reads default to `internal`. To restrict an agent to one project, pin it in your root policy with an argument selector such as `issues_list(project_id:<id>)`.
