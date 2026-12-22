# Validations

A validation is a file with calls and what must happen to each. `appa battery check --validations`
runs them. No tool runs: every result is empty.

```text
# A ticket's text cannot reach the public roadmap.
mcp/taskboard/get_task {
  id: "T-1"
}
expect allow

mcp/taskboard/update_task {
  board: "roadmap"
  title: "Follow-up"
}
expect deny
```

- One file is one session. What an earlier call read still counts for the next call.
- Write each argument on its own line: `name: value`, with the value as JSON. With no arguments,
  write `{}`.
- A line that starts with `#` is a comment. Say in plain words what the file proves.
- Use the tool's real argument names.

| Line | The call must |
|---|---|
| `expect allow` | run |
| `expect deny` | be blocked, with no way to approve it |
| `expect authority` | wait for an approval, by anyone; it is given, and the call runs |
| `expect authority payments.refund-limit` | be approved by that authority |
| `expect authority payments.refund-limit declined` | be declined by that authority; the call does not run |
| `expect sanitizer crm.remove-customers` | be cleaned first, and then continue |

Your scripts that approve or clean run for real. A stand-in approves in place of a person or a model,
and it never declines. If a script gives no answer, the line fails with "cannot run".

To check a promise about data without naming a tool, use `appa/do_something`. It says what a tool
somewhere else would require:

```text
appa/do_something {
  requires: {"audience": {"contains": ["public"]}}
}
expect deny
```

## What to write

Write one file for each promise that you made to the user, with both sides of it:

- **Data stays inside.** Read it, then show that it cannot go to the public, and that it can still go
  where it belongs.
- **Suspicious text cannot start a change.** Read it, then show that each kind of change is blocked.
- **An approval.** The call waits for it. For a script, use the limit itself and a value just above it.
- **A tool that must never run.** `expect deny`.
- **Every rule with a selector.** One call that it matches, and one that it must not match.

A file with only `expect allow`, or only `expect deny`, proves little: a battery that blocks everything
passes the second kind.

## In an Archestra repository

Archestra runs the files in `traces/` of its policy repository, with the whole policy and not only the
battery. Offer to copy the battery's validations there, as `traces/<battery>-<name>.appa`. Read the
root `appa.toml` first. If a person there may approve calls that break a data rule (`trust_below` or
`audience_missing` in `permits`), a call that the battery blocks can still be approved. In the copy,
write `expect authority` for it, and not `expect deny`. A call with the mark `blocked` stays `deny`.

## Lookups and models

Files in `validations/` run for both variants, and without a key. A call that needs a lookup then
fails with "cannot run". So test lookups in `test_<battery>.py`, against the stand-in for the service,
and use calls here that need none.

If the user has a test account and wants more, write files for one variant into
`validations/single-user/` or `validations/multi-user/`. The user sets the key in their own terminal
and runs the check there. Say in the file which records must exist.

A model can answer differently each time, so do not write a validation for its answer. To see what it
answers, the user runs this with a root config that includes the battery:

```sh
echo '{"id":"1","tool":"mcp/warehouse/run_query","arguments":{"query":"select 1"}}' |
  appa runtime --config appa.toml annotate
```
