# `appa battery check`

`appa battery check` verifies one or more battery folders offline without a running OpenAPPA or
Archestra deployment.

```sh
appa battery check <path>... [--validations] [--tools <path>] [--target <target>] [--principal <address>] [--json]
```

## CLI options

| Option | Description |
|---|---|
| `--validations` | Replays `validations/*.appa` (and `validations/<target>/*.appa`) once for each checked target. Runs the battery's own authority and sanitizer scripts for real with credentials from the current environment; a stand-in answers for people, models, and builtins. |
| `--tools <path>` | Verifies full MCP tool coverage and argument names against an MCP `tools/list` JSON file (accepts one battery `<path>` at a time). |
| `--target <target>` | Checks only `single-user` or `multi-user` instead of every target the battery supports. |
| `--principal <address>` | Sets the acting user email (for example, `ana@example.com`) for `multi-user` validation replays whose scripts act with a personal credential (`principal = true` or `principal_token_env`). Requires `--validations`. |
| `--json` | Emits one JSON report object on `stdout` instead of human-readable text. |

## What it checks

1. **Manifest and folder naming** — Validates `appa-package.toml` (see [package.md](package.md)), confirms `package.role = "battery"`, verifies that the folder name matches `package.name`, and ensures the root policy entry file is `appa.toml`.
2. **Ownership clashes** — Verifies that no server namespace, audience prefix, authority, annotator, sanitizer, context provider, or credential clashes with OpenAPPA's bundled batteries or sibling battery folders next to `<path>`.
3. **Target and host policy composition** — Builds a synthetic root policy for each supported target (`single-user` and `multi-user`) and loads it under every host listed in `battery.hosts`.
4. **MCP schema coverage (`--tools <path>`)** — Verifies every tool and argument referenced by the battery against the MCP server's `tools/list` inventory (details below).
5. **Validation trace replays (`--validations`)** — Replays `.appa` files in `validations/` for every checked target and `validations/<target>/` for that target alone (see [validations.md](validations.md)).

## `--tools <path>` input formats

`--tools` accepts any of three JSON shapes:

- Full JSON-RPC `tools/list` response: `{"jsonrpc": "2.0", "id": 1, "result": {"tools": [...]}}`
- Unwrapped `tools/list` result object: `{"tools": [...]}`
- Bare JSON array of tool objects or tool name strings: `[...]`

Each tool object reads `name` and optional `inputSchema.properties` (or `input_schema.properties`).
For a single-namespace battery, `name` may be bare (`"get_task"`, mapped as
`mcp/<namespace>/get_task`) or canonical (`"mcp/taskboard/get_task"`). When a battery declares
multiple `namespaces`, each entry must use its canonical `mcp/<namespace>/<tool>` name so coverage
and stale-rule checks apply unambiguously.

Paginated `tools/list` files that contain a non-empty `nextCursor` are rejected; fetch every page
and merge the `tools` arrays before running `--tools`.

When `--tools` is passed, `appa battery check` validates every checked target (`single-user` and
`multi-user`, or the `--target` selected):

- **Fails** if any tool in the file has no `[[policy.tool]]` rule in a checked target.
- **Fails** if a rule's argument selector (`mcp/srv/tool(arg:val)`), `$arg` or
  `@provider:.../$arg` placeholder in `requires` or `delta`, or annotator `audiences` /
  `$tool_call.arguments.<arg>` input names an argument absent from that tool's
  `inputSchema.properties` (an object schema with `additionalProperties: false` and no `properties`
  is treated as accepting no arguments).
- **Warns** if a rule references arguments for a tool entry that omitted `inputSchema.properties`
  (so those arguments could not be verified), or if the battery rules a tool under a checked
  namespace that is absent from the file.

## Warnings

Warnings are printed on lines prefixed with `!` (and listed in `battery.warnings` under `--json`).
Warnings do not change the exit code, but every `appa-battery` example is expected to pass with zero
warnings:

- Missing `multi-user` target (required by multi-user deployments such as Archestra).
- Rules no MCP tool and declares no standalone annotator.
- Reaches beyond the battery's declared namespaces, prefixes, or component names.
- Uses per-user credentials (`principal_credentials`) without declaring a readiness check.
- Missing `validations/` folder, a supported target with no `.appa` files, or stray non-`.appa`
  files inside `validations/`.
- Validation traces for a target call a tool in the battery's own namespaces that has no rule for
  that target.
- One-sided validations for a target (never asserting `expect allow`, or never asserting a block or
  remedy).
- The battery defines narrowing reads (lowering `trust` or narrowing `audience`), but no validation
  checks that a later call is restricted after such a read.
- Rules under a `--tools` namespace that are absent from the server's tool list.

## JSON output (`--json`)

`--json` prints a single JSON object with one report entry per `<path>`:

```json
{
  "batteries": [
    {
      "path": "batteries/taskboard",
      "battery": {
        "name": "taskboard",
        "servers": ["taskboard"],
        "tools": [
          "mcp/taskboard/delete_board",
          "mcp/taskboard/get_task"
        ],
        "targets": [
          {
            "target": "single-user",
            "credentials": ["APPA_PROVIDER_TASKBOARD_TOKEN"],
            "validations": {
              "summary": { "ok": 3, "failed": 0, "cannot_run": 0 },
              "output": "..."
            }
          }
        ],
        "warnings": []
      }
    }
  ]
}
```

When a battery fails manifest, ownership, policy composition, or `--tools` verification, its entry
omits `battery` and sets `error`:

```json
{
  "batteries": [
    {
      "path": "batteries/taskboard",
      "error": "the server lists tools with no rule in this battery (single-user): mcp/taskboard/archive_board"
    }
  ]
}
```

## Exit codes

| Code | Meaning |
|---|---|
| `0` | Every checked battery passed and every replayed validation step succeeded. |
| `1` | A battery failed manifest, ownership, policy composition, or `--tools` checks, or at least one validation expectation failed. |
| `2` | Invalid command or input (for example, unreadable `--tools` JSON or `--tools` with multiple paths), or a validation step reported `cannot_run` (such as a missing credential or missing `--principal`). |
