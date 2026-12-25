---
title: Create your own battery
nav_title: + Create your own battery
category: Batteries
order: 6.7
description: Build, verify, and publish an OpenAPPA battery for any MCP server with the appa-battery skill.
---

Build custom [batteries](/batteries) for your MCP with any coding agent of your choice using the `appa-battery` skill.

:::fig-battery-builder:::

:::battery-paths:::

## Quickstart

1. Ask your coding agent to add the `appa-battery` skill:

   ```text
   Install the appa-battery skill from
   archestra-ai/OpenAPPA (integrations/appa-battery).
   ```

2. And start building your new battery for the MCP you want:

   ```text
   Create a battery for <MCP> using the appa-battery skill.
   ```

   For each tool, the skill checks who can read its output, who can write to it, where outgoing data goes, and which changes are irreversible, then explains the rules to you.

3. Review the tool rules. You can adjust any rule to your liking:

   ```text
   Taskboard
   - Reading tasks: allowed. Their text stays inside your
     organization.
   - Public requests: anyone can write them, so after the
     agent reads one, it cannot change tasks in that session.
   - Deleting a board: you approve each one, and only after
     an export.
   - Listing access tokens: never.
   ```

4. Ask to add any needed additional logic on top of battery rules. Approval thresholds, data redaction, dynamic call checks, hard blocks, etc.:

   ```text
   Strip customer emails before posting to the public
   roadmap, and allow deleting boards in the "sandbox"
   project without approval.
   ```

   The agent also adds automated tests for all the battery code.

5. Include the battery in your root `appa.toml` to try it out:

   ```toml
   include = ["./batteries/<name>/appa.toml"]
   ```

   To set battery configs and secrets (without leaking them to your agent), run:

   ```sh
   appa ui --config appa.toml --battery <name>
   ```

   For multi-user deployments and per-user credentials, see [Session principal](/contracts#session-principal) and [Session principal credentials](/contracts#session-principal-credentials).

   Learn how to [start using a custom battery in Archestra](https://archestra.ai/docs/agents/guardrails/policies#write-your-own-battery).

## Update your battery

Use the `appa-battery` skill to keep developing the battery as your MCP and your guardrails requirements evolve.

```text
Update batteries/<name> using the appa-battery skill:
cover the new MCP tools and raise the refund cap to $200.
```

The agent shows what will change in your rules before updating the battery and its tests.

## Test batteries in CI

Catch MCP tool coverage or schema drift, invalid configs, or unintended policy changes on every pull request:

```yaml
- name: Check custom battery
  shell: bash
  run: |
    appa battery check batteries/<name> --validations
    if compgen -G "batteries/<name>/test_*.py" > /dev/null; then
      python3 -m unittest discover -s batteries/<name> -p 'test_*.py'
    fi
```

`appa battery check` tests:

- Manifest validity and target policies across every host
- No server or credential clashes with shipped or sibling batteries
- Full MCP tool and argument coverage against `tools/list` (`--tools`)
- [Policy validation](/validation) traces in `validations/*.appa` and balanced allow/block coverage (`--validations`)

See the [full reference](https://github.com/archestra-ai/OpenAPPA/blob/main/integrations/appa-battery/references/check.md) for all CLI options, `--tools` JSON formats, JSON output, warnings, and exit codes.

## Publish your battery to OpenAPPA

You can expose batteries for your MCPs to all Archestra and OpenAPPA users by publishing to the [OpenAPPA catalog](/available-batteries).

Ask a coding agent to publish your battery:

```text
Publish the battery in this directory to archestra-ai/OpenAPPA:
add it under marketplace/batteries/, write its docs page under
website/content/docs/ and its catalog card in
website/components/BatteryCatalog.tsx, run every check, and
open a pull request.
```

Once an OpenAPPA maintainer reviews and merges your pull request, the battery appears in the [catalog](/available-batteries) and ships with the next release.

## How `appa-battery` skill works

:::fig-battery-inputs:::

| When MCP policy rules need | `appa-battery` adds |
|---|---|
| Look up permissions in the upstream system (e.g. file, channel, or repo readers) | An [audience source](/batteries#audience-sources) script |
| Classify each call by live state (e.g. public vs. private repo) | An [annotator](/contracts#annotators) script |
| Look up metadata missing from the call (e.g. PR authors or table sensitivity) | A [context provider](/contracts#context-providers) script |
| Auto-approve conditions (e.g. refund cap) | An [authority](/contracts#authorities) script |
| Redact sensitive data (e.g. secrets or PII) | A [sanitizer](/contracts#sanitizers) script |

## Complete reference

For the full specifications and reference batteries that `appa-battery` follows:

- [`package.md`](https://github.com/archestra-ai/OpenAPPA/blob/main/integrations/appa-battery/references/package.md) — `appa-package.toml` manifest, credentials, targets, and readiness checks
- [`rules.md`](https://github.com/archestra-ai/OpenAPPA/blob/main/integrations/appa-battery/references/rules.md) — tool contracts, argument selectors, authorities, annotators, and sanitizers
- [`scripts.md`](https://github.com/archestra-ai/OpenAPPA/blob/main/integrations/appa-battery/references/scripts.md) — helper script request/response protocol and unit testing
- [`validations.md`](https://github.com/archestra-ai/OpenAPPA/blob/main/integrations/appa-battery/references/validations.md) — `.appa` validation traces and Archestra `traces/` conventions
- [`check.md`](https://github.com/archestra-ai/OpenAPPA/blob/main/integrations/appa-battery/references/check.md) — `appa battery check` CLI options, `--tools` schema verification, JSON output, warnings, and exit codes
- [`examples/`](https://github.com/archestra-ai/OpenAPPA/tree/main/integrations/appa-battery/examples) — complete reference batteries for each capability
