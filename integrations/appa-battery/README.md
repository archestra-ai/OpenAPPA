# appa-battery

A skill that creates and changes custom batteries for any MCP server. It works in any agent
that has files and a shell. The agent needs no connection to OpenAPPA or Archestra.

`SKILL.md` is the procedure. The references hold what a battery can contain:

- `references/rules.md` — tool contracts, authorities, annotators, sanitizers, audience sources.
- `references/scripts.md` — what a script receives and answers.
- `references/package.md` — the manifest, credentials, targets, and the root policy's part.
- `references/validations.md` — the trace files that prove the rules.
- `references/check.md` — `appa battery check` options, `--tools` schema checks, JSON output, warnings, and exit codes.

`examples/` holds one complete reference battery for each kind of part so an agent can see the expected layout, rules, tests, and validations (and reuse the shared `consult.py` helper when writing Python scripts).
`appa-runtime/tests/battery_skill.rs` runs `appa battery check --validations` on all of them, and
CI runs their Python tests, so an example cannot teach what the current version refuses. The same
file proves the root policy lines that the skill gives: who may approve what a data rule stops. The
batteries that OpenAPPA ships are in `marketplace/batteries/`; see
[Create your own battery](https://openappa.com/write-a-battery) to add one there.

Each release has the skill as `appa-battery-skill.tar.gz`.

The skill describes only fields that every supported Archestra release reads. A deployment can run
an older OpenAPPA than the `appa` command that checks the battery, and it refuses a field it does
not know. Add a new field here after those releases are out of support.
