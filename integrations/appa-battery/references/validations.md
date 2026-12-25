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

A script that labels a call can refuse it, with `revise` or `later`. The line then fails with "cannot
run", and no `expect` line matches that. Prove a refusal in `test_<battery>.py`: for the script alone, look
at the answer; through `appa`, look for "cannot run" in what the check prints.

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
- **Content that makes the service open an address.** After a private read, such a formula or picture is
  blocked, also in a record that only the user reads. In a session that read nothing, content with a
  fixed address passes. Content that can read the record is blocked in every record that is not open to
  everyone, a new one too. See "Content that makes the service open an address" in [rules.md](rules.md).
- **Ordinary work still runs.** For each kind of reader: read a record, then write its text back into the
  same record, and into a place with the same readers or fewer. Each must run without a person. A battery
  that stops these is safe and of no use, and the files with `expect deny` do not show it.
- **A risky call in a session that read nothing:** a share, a move into a place with more readers, a
  delete. The session holds no private data, so only the rule of that call can stop it.
- **Every rule with a selector.** One call that it matches, and one that it must not match.

A file with only `expect allow`, or only `expect deny`, proves little: a battery that blocks everything
passes the second kind.

## In an Archestra repository

Archestra runs only the files directly in `traces/` of its policy repository, and none in the
battery's folder. So copy each file that is directly in `validations/` there, as
`traces/<battery>-<name>.appa`, in the same change that adds the battery. Archestra refuses more than
32 files in `traces/`: ask the user which to leave out.

When the battery is made for Archestra and is not in that repository yet, make no `traces/` folder beside
it. Prove the copies as described below, with the root policy of the user, or with a person who may approve
every mark and every call that a data rule stops, as Archestra's first policy has. Then say in the README
which files to copy, and which lines change in the copy.

Archestra runs them with the whole policy, and not only the battery. Read the root `appa.toml` first.
If a person there may approve calls that break a data rule (`trust_below` or `audience_missing` in
`permits`), the root policy needs the line that keeps that person away from the battery: see "Who may
approve what a data rule stops" in [rules.md](rules.md). With the line, the copies keep `expect deny` for
the battery's own calls. `appa/do_something` stands for a tool of another server and has no tag, so write
`expect authority` for it in the copy, and say so in the comment. A call with the mark `blocked` stays
`deny`.

A copy that gets `authority` where it wants `deny`, for a call of the battery, means that the line is
missing. Do not change the copy to make it pass: add the line. Write `expect authority` there only when
the user chose that a person may approve such calls, and say that in the comment. A copy with
`expect deny` also guards the line: when somebody takes it out later, that file fails.

Prove both sides in `test_<battery>.py`, with a root policy that has such a person: without the line the
call waits for that person, and with the line it is refused. `examples/files/test_files.py` does this.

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

`got authority ..., want deny` means that a person can approve the call there. For a call of the battery,
add the line to the root policy, as described above. Change the copy only for `appa/do_something`, or
when the user chose that a person may approve such calls, and never change the battery's own validation.
Each file stops at the first line that fails, so run the command again until all files pass.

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
the rule has an `audience` next to it. That is for a battery where every read is suspicious. Where a script
decides it, leave the rules as they are, and read records that the script trusts. Where a setting decides
it, set it in the copy, so that each test names the setting that it proves, whatever the file says later.
A write that returns the record limits the session like a read, so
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
