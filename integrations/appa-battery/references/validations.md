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

If a script and a person can approve the same call, write the call with `declined` for the script, and
stop there. The battery does not know the person, so only the copy in `traces/` can show the person's
approval. "In an Archestra repository" below says how.

A validation runs with empty results, so it shows that the cleaning is offered, and not what is left. Prove
that in `test_<battery>.py`, with a real answer of the service. If the result is both suspicious and
private, one cleaning settles only one of them. The file must then end at that line: a further call
fails with "already outstanding".

Your scripts that approve or clean run for real. A stand-in approves in place of a person or a model,
and it never declines. If a script runs out of time, it is asked once more; if it still gives no answer, the line fails with "cannot run".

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
- **A link is not public.** Its text cannot go to the public or into another record. This needs the lookup:
  see "Lookups and models" below.
- **Suspicious text cannot start a change.** Read it, then show that each kind of change is blocked.
- **An approval.** The call waits for it. For a script, use the limit itself and a value just above it.
- **A tool that must never run.** `expect deny`.
- **Every rule with a selector.** One call that it matches, and one that it must not match.

A file with only `expect allow`, or only `expect deny`, proves little: a battery that blocks everything
passes the second kind.

## In an Archestra repository

Archestra runs only the files directly in `traces/` of its policy repository, and none in the
battery's folder. So copy each file that is directly in `validations/` there, as
`traces/<battery>-<name>.appa`, in the same change that adds the battery. Archestra refuses more than
32 files in `traces/`: ask the user which to leave out.

Archestra runs them with the whole policy, and not only the battery. Read the root `appa.toml` first.
If a person there may approve calls that break a data rule (`trust_below` or `audience_missing` in
`permits`), that person can still approve a call that the battery blocks. In the copy, write
`expect authority` for it, and not `expect deny`, and say so in the comment. A call with the mark
`blocked` stays `deny`.

If a person there may also approve a call that a script declines, write the call once more in the copy,
after the one with `declined`:

```text
mcp/payments/refund {
  payment: "P-1"
  amount: 100.01
  currency: "EUR"
}
expect authority payments.refund-limit declined

# A person can still approve it.
mcp/payments/refund {
  payment: "P-1"
  amount: 100.01
  currency: "EUR"
}
expect authority
```

Archestra runs these files after the merge, and its check on the pull request does not. `appa` cannot
load a root policy with parts that only Archestra has. So prove the copies first, in a temporary folder
outside the repository. Put a copy of the battery there, and a root config with only the parts that the
battery needs:

```toml
include = ["./batteries/taskboard/appa.toml"]

[policy]
version = 2

# From the repository's root `appa.toml`: each `[[policy.authority]]` with its
# `[externals.authorities]` entry, and any list that the battery's `lookup` names.
```

Archestra serves many people, so use that variant:

```sh
APPA_BATTERY_TARGET=multi-user appa replay --live-remedies=programs \
  --config <temporary folder>/appa.toml traces/taskboard-*.appa
```

`got authority ..., want deny` means that a person can approve the call there. Change that line in the
copy, and never in the battery's own validation. Each file stops at the first line that fails, so run
the command again until all files pass.

## Lookups and models

Files in `validations/` run for both variants, and without a key. A call that needs a lookup then
fails with "cannot run". So use calls here that need none. No lookup runs while the session holds nothing
private, or when the rule names the same lookup as everything that the session read.

A script that labels a call is different: it runs for every such call, also in an empty session. If it asks the
service, the call cannot run here at all. Prove it in the test below.

Prove the rules with a lookup in `test_<battery>.py`, against the stand-in for the service. A script's own
test shows the list of readers, and not what that list allows. `ThroughTheEngine` in
`examples/files/test_files.py` does it: it copies the battery to a temporary folder, writes a session into
`validations/multi-user/` there, and runs `appa battery check` on the copy with the stand-in's address and
key. If the service has one fixed address, keep it in one constant, and replace it in the copy.

Write a session for each kind of reader that the service has: a named person, a group, the company, a link,
and everyone. Read such a record, and then check where its text may go: back into the same record, into a
record with other readers, and to the public. If the text is suspicious, that alone blocks every write and
hides a wrong list of readers. So take `trust = "trusted"` out of every write rule in the copy, also where
the rule has an `audience` next to it. A write that returns the record limits the session like a read, so
start a new session for each write of that kind. The tests skip when `appa` is not on the PATH: say in
your report whether they ran.

If the user has a test account and wants more, write files for one variant into
`validations/single-user/` or `validations/multi-user/`. The user sets the key in their own terminal
and runs the check there. Say in the file which records must exist.

When each person has their own key, the check needs to know whose key is set:

```sh
appa battery check batteries/<name> --validations --target multi-user --principal ana@example.com
```

`appa replay` has `--principal` too. Set `APPA_BATTERY_TARGET=multi-user` for it, or it uses the files for one
person.

A model can answer differently each time, so do not write a validation for its answer. To see what it
answers, the user runs this with a root config that includes the battery:

```sh
echo '{"id":"1","tool":"mcp/warehouse/run_query","arguments":{"query":"select 1"}}' |
  appa runtime --config appa.toml annotate
```
