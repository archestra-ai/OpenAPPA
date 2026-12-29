---
title: Reporting (appa yell)
category: Operations
order: 9.2
description: Agents report confusing blocks and suspected policy misconfigurations through the yell tool, giving policy maintainers evidence for improvements.
---

When APPA blocks expected work or offers a confusing remedy, the agent can call the `yell` tool. The report explains the problem and includes filtered policy diagnostics.

These reports can feed a [policy-improvement workflow](/self-improving-policies). A maintenance agent investigates the report and proposes tested changes for review. A report does not change the policy or grant permission.

## Enable agent reporting

Agent reporting is off by default. `appa plugin install claude-code` asks whether to enable it at a terminal. Pass `--agent-yell` or `--no-agent-yell` to answer without the question. To enable it directly, set this in `appa.toml`:

```toml
[reporting]
agent_yell = true
```

When reporting is on, every block ends with a Report section that names the tool:

```text
Report:
  If a plan makes no sense, you keep getting blocked, the user keeps being asked to approve similar calls, or the user is frustrated, call mcp__appa__yell.
```

The agent reads this before it retries or asks the user to approve another call, so it can report instead. A host that embeds APPA sets its own reporting tool through `EmbeddedPresentationOptions::yell_tool`. When the tool is unset, blocks do not mention reporting.

The agent describes the problem in `message`. Set `with_trajectory = true` to include session decisions. Set it to `false` to include only policy information.

The normal tool proposal check still controls each agent report. An approved call sends directly and returns a reference for the report. It does not add a confirmation prompt or a local file.

To report manually, use the CLI:

```sh
appa yell "Cannot post a summary back to its source channel."
```

## What a report contains

Reports include filtered policy configuration. When requested and available, they also include decisions, remedies, and label changes. A host that embeds APPA can also attach another session that the caller may read, such as a failed session the agent investigated. That session goes in the `subject` field, beside the caller's own `trajectory`. `with_trajectory` controls only the caller's own trajectory; the named session is attached independently. The diagnostics exclude prompts, tool arguments, tool outputs, and file paths. Report-local tokens replace raw trajectory IDs.

The report message is included as written. Agents and users must not put secrets, customer data, or conversation content in it.

Example report excerpt, with build details, policy configuration, and decision records omitted:

```json
{
  "schema": "openappa.yell.v1",
  "report_id": "d6b5d455-b72c-487b-98ef-d52e47c41971",
  "created_at": "2026-09-24T10:00:00Z",
  "origin": { "kind": "agent", "pseudonymized": false },
  "message": "Cannot post a summary back to its source channel.",
  "trajectory": {
    "branches": [
      { "id": "trajectory-1", "parent": null, "yelling": true }
    ]
  }
}
```

## Choose where reports go

### What the OpenAPPA team receives

Release builds send reports to a Sentry project that the OpenAPPA team reads. APPA sends each report as one event. The event contains the report message and these labels from the report: the harness, the author kind, the build kind, the APPA version, the report ID, and the hostname that an embedding host supplies. The full filtered report is the event's `report.json.gz` attachment.

The event contains no user, no machine name, and no operating-system details. APPA instructs Sentry not to store the sender's IP address.

A gzipped report can be at most 16 MiB. APPA rebuilds a larger report with fewer decision records until it fits. If the receiver refuses a report, the CLI keeps the report file and prints its path.

### Send to your own Sentry project

To send reports to your own project, set its DSN in runtime and CLI environments:

```sh
export APPA_YELL_DSN="https://<public-key>@<sentry-host>/<project-id>"
```

A remote DSN MUST use HTTPS. The DSN MUST contain the public key and MUST NOT contain a secret key. This setting does not configure OpenTelemetry export.

`APPA_YELL_ENDPOINT` is deprecated. APPA still sends the signed report to that URL when `APPA_YELL_DSN` is unset, and prints a deprecation warning. A later release will not read it.

### Export a bounded report event to OpenTelemetry

Set the OTEL collector base URL on the APPA runtime process:

```sh
export OTEL_EXPORTER_OTLP_ENDPOINT="http://localhost:4318"
```

The [Observability guide](/observability#configuration) describes exporter settings and collector setup. Do not point `APPA_YELL_DSN` at an OTEL collector.

After APPA prepares an approved agent report, it exports one `appa.yell.report` event. The event contains the report message, report ID, source, and root trajectory ID. APPA exports it before receiver delivery, so the event remains if delivery fails.

The full filtered report goes only to the report receiver. APPA does not send that report body through OTLP. CLI previews and CLI reports are not exported.

OTEL export does not change report authorization. It does not enable agent reporting, bypass the tool proposal check, or add a confirmation bypass.

Enabling OTEL export is operator consent to export the bounded event. The message, report ID, and root trajectory ID can still contain sensitive information.

### Keep a CLI report on disk

Decline the CLI send prompt. Copy the report from the printed temporary path to a permanent location if you must retain it.
