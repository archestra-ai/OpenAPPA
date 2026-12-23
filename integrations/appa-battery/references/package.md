# The package

## appa-package.toml

```toml
schema = 1
name = "tickets"
description = "Rules for the Tickets MCP server: a ticket's text goes only to people who can already read it."

[battery]
policy = "appa.toml"
hosts = ["claude-code", "kagent", "opencode"]
namespaces = ["tickets"]
helpers = ["consult.py", "readers.py"]
benefit = "OpenAPPA asks Tickets who can read each ticket, so ticket text goes only to people who can already read it."
setup = [
  "In Tickets, open Settings, then API keys, and create a key with the scope `tickets:read`. It starts with `tk_`.",
]

[battery.readiness]
command = ["python3", "check.py"]
required_executables = ["python3"]

[battery.targets.single-user]
policy = "single-user.toml"

[battery.targets.multi-user]
policy = "multi-user.toml"
```

| Field | What to write |
|---|---|
| `name` | The battery's name. It must be the name of the folder. |
| `namespaces` | The server names that the rules cover. One battery can cover two servers that belong together. Leave it out when the battery has no tool rules. |
| `hosts` | Always `["claude-code", "kagent", "opencode"]`. Archestra accepts these too. |
| `helpers` | Every Python file that a script needs, `consult.py` and `check.py` included. Leave out the tests. |
| `benefit` | One line: what the user gets. Do not promise more than the rules do. |
| `setup` | One line for each step the user takes: which kind of key, where to make it, its scopes, and how it starts. Leave out the variable of the key: OpenAPPA shows it next to the steps. The battery's page in Archestra shows only the variables, so write the same steps in the README. |
| `readiness` | `required_executables = ["python3"]` when the battery has a script. Add `command` when a script uses a key. |

Name only the scopes that the scripts need, and only for reading.

A person who runs OpenAPPA alone may be signed in to the service's own command-line program. A script
can then use that program in place of a key. Declare it like this, and list the program in
`required_executables` too if it is always needed:

```toml
[[battery.readiness.cli_alternatives]]
executable = "tickets-cli"
credential = "APPA_PROVIDER_TICKETS_TOKEN"
login_hint = "tickets-cli login"
```

Such a login is one person's, so a script for many people never uses it. Archestra has only `python3`.

## Keys

A script gets only the variables in its `token_env`. Each name starts with `APPA_PROVIDER_`, then the
battery's name in capitals with `_` for `-`: `APPA_PROVIDER_TICKETS_TOKEN`. Use one name, or a list:

```toml
token_env = ["APPA_PROVIDER_TICKETS_URL", "APPA_PROVIDER_TICKETS_TOKEN"]
```

Put the service's address there too when it differs from company to company. Archestra passes a script
nothing else. Never write a key in a file.

## One person and many people

**No reader lookup.** Both variants use the same file, and scripts are bound in `appa.toml`:

```toml
[battery.targets.single-user]
policy = "appa.toml"

[battery.targets.multi-user]
policy = "appa.toml"
```

**A reader lookup.** Three files:

| File | Holds |
|---|---|
| `appa.toml` | A rule for every tool that is safe without a lookup. It binds no script and names no lookup. |
| `single-user.toml` | The lookup with the user's own key, with `viewer`. The rules that use the lookup. |
| `multi-user.toml` | The lookup with a service account's key, without `viewer`. The same rules. |

OpenAPPA puts the variant in front of `appa.toml`, so its rules decide first. From this follows:

- Everything that runs a script goes into both variants: lookups, approvals, labels, facts, and
  cleaning.
- `appa.toml` still has a rule without a selector for every tool, with the strict answer: `self` for a
  read, and `public` for a write that other people read.
- Do not declare the same name in `appa.toml` and in a variant.
- A variant's rule without a selector hides all rules for that tool in `appa.toml`. When `appa.toml`
  has rules with selectors for the tool, use a selector in the variant too: `get_ticket(id:*)`.

The script for many people must check that its key is a service account's, and refuse a person's key.
The deployment says who each session acts for, so there is no `viewer`.

A variant can have its own `setup` and its own check, `readiness = ["python3", "check-multi-user.py"]`.
Give it both when the two keys differ. Keep the code that both share in one file. `examples/tickets`
shows all of this.

Some services have no service accounts, or theirs cannot tell who may read a record. Many people then
get the strict rules. Write a `multi-user.toml` without a lookup:

```toml
# No shared key can tell who may read a record. The strict rules in `appa.toml` decide.
[policy]
version = 2
```

Name it in `appa-package.toml`. The check refuses the battery without this target. The two empty lists
replace the check and the setup steps in `[battery]`, which are about a key that this variant does not
have:

```toml
[battery.targets.multi-user]
policy = "multi-user.toml"
readiness = []
setup = []
```

- If a script in this file needs a key of its own, give the target its own `readiness` and `setup`.
- Scripts that need no key, such as one that approves small refunds, still go into this file.
- Never use a person's key here in place of the missing one.

Tell the user before you write it, and say it in the README: what a person reads stays with that person.
A write that other people can see takes only public data, unless the root policy lets a person approve
the call.

## The connection check

`check.py` tells the user if the key works. It makes the cheapest calls that the scripts make, and
prints one object:

```json
{"status": "ready", "authentication": "token", "reason": "verified"}
```

- `status`: `ready`, `needs_configuration`, or `unavailable`.
- `authentication`: `token`, `cli`, or `none`.
- `reason`: `verified` with `ready`, and only then. Else `missing_configuration`,
  `missing_credential`, `cli_not_authenticated`, `missing_executable`, `invalid_credential`,
  `insufficient_access`, `provider_unavailable`, or `check_failed`.

It prints nothing else, and ends with exit code 0. `examples/tickets/check.py` is a complete one.

## What the root policy adds

A battery leaves two things to the root policy. Check that they are there, and offer to add them.

A person who approves the battery's marks:

```toml
[[policy.authority]]
name = "person"
permits = { attention = ["taskboard-review"] }

[externals.authorities.person]
builtin = "hitl"
```

One entry with `attention = ["*"]` covers every battery. If the root policy has one, add nothing.

Where the members of the organization are listed, when the battery finds them:

```toml
[policy.audience]
self = ["tickets:viewer"]             # one person only
internal = ["tickets:full-members"]
```

A root policy can have this from another service already. Do not replace it without asking.

## README.md

Someone who reviews the battery reads this first. Write it in plain words:

```markdown
# Tickets battery

What it protects, in two or three sentences.

Written for Tickets MCP server 2.4 (commit 1a2b3c4).

## What happens to each tool

| Tool | What happens | Where I saw it |
|---|---|---|
| `get_ticket` | Its text goes only to people who can read that ticket. | `src/tools/ticket.ts:40` |

## Set up

The steps, the variables, and what the root policy must have.

## Not confirmed

- What I could not confirm, and the strict rule that I chose.
```

Every tool of the server is in the table. Add a short list of what each script asks the service.
