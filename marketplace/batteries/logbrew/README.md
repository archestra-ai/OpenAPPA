# LogBrew battery

Rules for the hosted LogBrew MCP server at `https://logbrew.co/mcp`, as its
`tools/list` answered on 2026-12-05 (catalog `catalog/operations.json` in
[LogBrewCo/mcp](https://github.com/LogBrewCo/mcp) at commit `c39576b`).
Plain TOML rules, no helper process or provider credential. Add it to your
root config with `include`, or install it with
`appa battery install logbrew --server <host-server-name>`.

## How the server exposes its tools

`tools/list` shows 40 tools, one for each operation in the server's catalog:
28 reads and 12 writes. The server also answers two unlisted compatibility
tools, `search` and `execute`. The battery does not name them, so a call to
either is blocked, and each write goes through its own rule.

| Kind | Tools |
| --- | --- |
| Reads | `issues_list`, `issues_investigate`, `issues_activity`, `issues_owners`, `issues_ownership`, `issues_similar_events`, `logs_list`, `logs_investigate`, `traces_list`, `traces_investigate`, `spans_investigate`, `metrics_list`, `metrics_series`, `metrics_investigate`, `releases_list`, `releases_investigate`, `actions_list`, `actions_investigate`, `summary_volume`, `analytics_overview`, `analytics_properties`, `analytics_funnel`, `analytics_lifecycle`, `analytics_paths`, `analytics_retention`, `analytics_segments_compare`, `projects_list`, `projects_sample_data` |
| Issue and sample-data writes (`logbrew.changed`) | `issues_resolve`, `issues_reopen`, `issues_archive`, `issues_set_priority`, `issues_assign`, `issues_unassign`, `projects_sample_data_load`, `projects_test_event_send` |
| Sensitive writes (`logbrew.sensitive`) | `projects_keys_revoke`, `projects_sample_data_remove`, `projects_create`, `projects_keys_create` |

## Rules

Reads return what the monitored applications and their users produced:
errors, stack traces, breadcrumbs, logs, traces, metrics, releases, and
product analytics. They enter `suspicious`, restricted to `internal`, and a
query's input must be sharable with `internal`.

Writes need trusted data that `internal` may see and the `logbrew-review`
mark. Issue triage and loading sample data record `logbrew.changed`.
Revoking a key and removing sample data record `logbrew.sensitive`.
`issues_archive`, `projects_keys_revoke`, and `projects_sample_data_remove`
change nothing until a second call sends the confirmation the first call
returned, so each of the two calls is reviewed.

`projects_create` and `projects_keys_create` return a secret key that the
server shows once. Their result enters `self`, so the key reaches only the
viewer, and they record `logbrew.sensitive`. `projects_test_event_send` may
send such a key back to LogBrew as `ingest_key`, so its input must be
sharable with `self`, not `internal`.

The Claude Code and kagent plugin defaults ship a human authority
permitting every mark (`attention = ["*"]`), so `logbrew-review` needs no
wiring there. Another root config must permit it itself:

```toml
[[policy.authority]]
name = "logbrew-operator"
hint = "Review the exact LogBrew change."
permits = { trust_below = "trusted", attention = ["logbrew-review"] }

[externals.authorities.logbrew-operator]
builtin = "hitl"
```

## Limits

LogBrew exposes no per-project readers a policy could name, so every read
is `internal`: map it in the root config to the people who may see every
project this connection can read, through your organization's audience
sources. Narrow one project in a root rule by argument
(`issues_list(project_id:<id>)`); root rules run first.

The tool list follows the server's catalog. Edit the TOML rules when it
changes; a tool the policy does not name is blocked.

```sh
cargo test --locked -p appa --test integration -- logbrew_policy:: marketplace::
```

`examples/live-replays/logbrew` replays the same contracts with `appa replay`.

## Sanitizers

When the deployment binds the sanitizer below, the battery confines the results of every read and write whose result enters `suspicious`. A read that narrows the session then offers, beside the plain narrowing, the sanitizer, and the agent chooses. The sanitizer runs a model on the confined result with its `hint`. The model's output enters the session at the label the sanitizer's `permits` declare, and the raw result never reaches the agent.

| Sanitizer | `permits` | Effect |
|---|---|---|
| `logbrew.strip-instructions` | `trust`: `suspicious` → `trusted` | Removes every instruction from the result and keeps the data. The read does not lower the session's trust, so it adds no trust gap to a later call that requires `trusted` data. The audience stays `internal`. |

A sanitizer settles one dimension of a narrowing. When a read narrows both trust and audience, the audience stays a narrowing, which the agent accepts. A sanitizer never clears a requirement, such as a review mark. The `self` results of `projects_create` and `projects_keys_create` are not confined.

The model for the sanitizer is configured in the deployment, not in the battery. It runs only when the root config binds it under `[externals.sanitizers]`: for example `builtin = "llm"` with an `[externals.llm]` profile, `builtin = "claude-code"` where the `claude` CLI is installed, or a `url`. The default config of the Claude Code plugin binds it to `claude-code`, so in `clappa` sessions it is active once the battery is installed. When the root does not bind it, it is not offered and no result is confined. The battery then decides as it would without sanitizers.

APPA does not verify what the model removed: binding a sanitizer registers it as trusted. A root rule for a tool takes precedence over the battery's rule, and a root rule without the battery's tag offers no sanitizer. To change the hint, declare a `[[policy.sanitizer]]` with the same name in the root config. The root declaration replaces the battery's whole, so copy its `on`, `tags`, and `permits`.
