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

## Server names

A rule names a server as `namespaces` does. The person who installs a server chooses its name.

- When the name differs from the one in the rules, the root policy binds it with `[aliases.mcp]`. The rules
  for `mcp/tickets/…` then hold for each server in the list. Only the root policy can say this. Write the
  lines in the README, and say there that without them the rules match no tool. "What the root policy
  adds" below has them.
- **Several servers of one service,** such as one for documents and one for spreadsheets: list each in
  `namespaces` when their names are fixed. When the user chooses the names, write the rules for one name,
  and let the alias list the servers. That works only while no two of them have a tool of the same name.
  Check it, and say it in the README.
- **Two installs of the same service,** such as one for each region, have the same tool names and
  separate records. One battery with a lookup must not cover both: a lookup names a record and no server,
  and the script has one address. The readers of a record in one install would then count for a record
  with the same id in the other. Say that each install needs a battery of its own.
- A script gets each call under the name that the server has in that deployment, and not under the name in
  the rule. So compare only the tool's own name: `call["name"].rpartition("/")[2]`. A script that compares
  the whole name gives no answer under an alias, and every call stops. A script that adds facts is the
  one exception: OpenAPPA asks it about the calls of every server, so it compares the whole name. Keep that
  name in `settings.py`, and say in the README that it changes with the alias.
- **In Archestra,** nobody writes the alias by hand. An administrator attaches the battery to a server on
  the Batteries tab of Guardrails, and Archestra adds that server's name to the alias. One battery can be
  attached to several servers. The README still shows the lines, for OpenAPPA on its own.
- **In Archestra,** a person connects their own account to each server. A question that names a tool is
  asked with that server's connection. A question that names no tool, such as `full-members`, has no one
  connection to use, so only a shared key can answer it. Give a battery for several servers a shared key
  that answers such questions, or leave them out.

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

Put the service's address there too when it differs from company to company. A variable that is not set
is not there for the script. Never write a key in a file.

Give each variable a human-readable name in `appa-package.toml` so hosts can label the field (one line each;
for `optional_credentials`, say in `description` what is lost without it, and leave out whose key it is):

```toml
[battery.credentials.APPA_PROVIDER_TICKETS_TOKEN]
label = "Tickets API token"
description = "Reads who can open each ticket."
```

In `multi-user.toml`, a script can also ask with the key of the person whose agent makes the call:

```toml
principal_token_env = "APPA_PROVIDER_TICKETS_TOKEN"
token_env = ["APPA_PROVIDER_TICKETS_URL", "APPA_PROVIDER_TICKETS_SHARED_TOKEN"]
```

- `principal_token_env` names the key that each person supplies for themselves. The script reads it from
  that variable, so the same code serves one person and many. `APPA_PRINCIPAL` holds that person's email
  address.
- If that person supplied no key, or nobody knows who the person is, the script does not run. OpenAPPA never
  takes a key of the environment in its place, and takes a shared key only if `principal_token_fallback`
  names it. For a lookup, a label, or a cleaning script,
  the call then stops, and the agent reads that the person must connect their account. A rule with
  `on_no_answer` uses its fallback, a script that approves gives no approval, and a script that only gives
  facts lets the call go on without them: the label must treat a missing fact as "unknown".
- Compare the owner of the key with `APPA_PRINCIPAL` without regard to capitals, and answer with
  `APPA_PRINCIPAL` exactly as it is. `Ana@` and `ana@` are two readers for OpenAPPA.
- `principal_token_fallback` names one variable of `token_env`. Use it when the shared key can tell who
  may read a record without the person's own key. A person's own key still comes first. See "A shared key
  for people without their own" below.
- `token_env` here holds what everyone shares: the address, and a shared key when there is one. A
  variable cannot be in both lists.
- `principal = true` gives the script only `APPA_PRINCIPAL`, and no key. Use it for a shared key that the
  service lets act for a named person, as `examples/planner` does.

These fields, and `optional_credentials` below, are newer than the released OpenAPPA 0.51.0, and Archestra
needs a release that contains them. An older one refuses the battery. Do not go by the version number: run
`appa battery check examples/files` in the folder of this skill. If it passes, this `appa` knows them. The
fields are not allowed in `appa.toml` or `single-user.toml`.

### Keys that expire

Many services give a token that ends after an hour. A script keeps no state, so it must get a fresh one.

- **In Archestra,** a person who signs in to the MCP server connects a token that Archestra renews. The script
  reads it as it is.
- **For one person,** let the variable hold one JSON object with the client id, the client secret, and the
  refresh token. The script exchanges it with one `POST` to the service's token address. Accept a plain token
  in the same variable too, so the same script serves both. Tell the user how to get the object. This works
  only when the refresh token stays valid after each use. If the service gives a new one each time, a script
  cannot keep it: ask for a key that does not expire, or say that this variant is not possible.
- **A service account** often signs its request with an RSA key, and Python's standard library cannot do
  that. First look for a kind of key that needs no signature. If there is none, sign with `pow()` as
  RFC 8017 says for RSASSA-PKCS1-v1_5, and test it against a signature from `openssl dgst -sha256 -sign`.
- The exchange costs one more request for each question, so count it in the time limit.
- A refused exchange is a wrong key: `check.py` answers `invalid_credential`.

## Settings that are not secret

Some answers come from the company and not from the service: its own domains, or what a label means. Put them
as constants with a comment into `settings.py`, list that file in `helpers`, and name it in the README. Start
with values that are strict, so the battery is safe before anyone edits it. A strict value can stop ordinary
work, such as saving a private note as a new file. Tell the user which work each one stops, and what they must
know before they change it. In Archestra, a change to this file goes through a pull request, as any rule does.
Never put a key there.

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
| `multi-user.toml` | The lookup with each person's own key, without `viewer`. The same rules. |

OpenAPPA puts the variant in front of `appa.toml`, so its rules decide first. From this follows:

- Everything that runs a script goes into both variants: lookups, approvals, labels, facts, and
  cleaning.
- `appa.toml` still has a rule without a selector for every tool, with the strict answer: `self` for a
  read, and `public` for a write that other people read.
- Do not declare the same name in `appa.toml` and in a variant.
- A variant's rule without a selector hides all rules for that tool in `appa.toml`. When `appa.toml`
  has rules with selectors for the tool, use a selector in the variant too: `get_ticket(id:*)`.

The deployment says who each session acts for, so `multi-user.toml` has no `viewer`. Choose its keys:

| Keys | When | In both bindings |
|---|---|---|
| Each person's own, and an optional shared one | The usual choice. The service gives people keys. | `principal_token_env` for the person's key, `token_env` for the shared one |
| Each person's own, or a shared one for people without it | The shared key can tell who may read each record. | As above, and `principal_token_fallback` with the shared key's variable |
| A shared key that acts for each person | An administrator can let one key ask as any person in the company, and the service then answers as it would to that person. | `principal = true`, and `token_env` with the address and the shared key |
| A shared key alone | People cannot make keys, or nobody should have to connect one. A service account can tell who may read each record. | Only `token_env`, with the address and the shared key |
| None | Neither kind of key can tell who may read a record. | No lookup: see below |

`examples/tickets` has the first form, with the optional shared key. `examples/files` has it without one,
for a service where people also have personal accounts. `examples/planner` has the second form. For a
shared key alone, start from `examples/tickets`, remove the `principal_token_env` lines and
`optional_credentials`, and change the setup steps: its scripts then ask everything with the shared key.

**Each person's own key.** The service shows a person only what that person may see, so its answer is
right for that person and for nobody else.

- Compare the owner of the key with `APPA_PRINCIPAL`, by the address that the service verified. What a
  difference means depends on the accounts that the service has:
  - **Only company accounts:** give no answer. Else one person could connect the key of a colleague.
  - **Personal accounts too,** such as Gmail: the same person often has another address there. Accept a
    personal account, and write `APPA_PRINCIPAL` in place of the account's own address in every list of
    readers. Else the person counts as a stranger in their own files. Still give no answer for another
    account of the same company. If the service cannot tell a personal account from a company one, give
    no answer when the addresses differ. `account.py` in `examples/files` does this.
- A record that the service does not show to this person has no answer. The call stops.

**A shared key next to it.** Add it only for what a person's own key cannot ask, such as the list of all
members. It is optional: without it, the script asks with the person's key. Check that it belongs to a
service account. When the person has a key, never use the shared one for a record that their key cannot
open, because that would tell the person about it.

**A shared key for people without their own.** Name it in `principal_token_fallback`. The script then runs
with `APPA_PRINCIPAL` and without a person's key. The shared key often sees more than the person does, so:

- Look for `APPA_PRINCIPAL` in the readers that the service lists. If the person is not there, give the
  same answer as for a record that does not exist. Else the answer tells the person about a record that
  they cannot open. Only where people also have personal accounts, the person can be in the list under an
  address that the key cannot match. There, you can answer with the readers exactly as the service lists
  them. Never add the person, and never call the record theirs. Tell the user that the answer then shows
  that the record exists.
- If the service does not show the key who can read a record, give no answer or the strict one: `self` for
  a read, and `public` for a write that other people read. Never let private data into such a record.
- Do not count the key's own account as a reader.
- Do not say what the person may change, or where their new records go. The key cannot know.
- Use the shared key only when the person has no key. If their key fails, give no answer.

**A shared key that acts for each person.** Every question must name the person, and the script must check
that the service answered as that person. Never ask without a person: the key alone would show what
everyone can see. The setup steps must say how much this key can read, and who may keep it.

**A shared key alone.** It sees more than the person does. The script must check that the key is a
service account's, and refuse a person's key.

Say in `appa-package.toml` that the shared key is optional. Else a host waits for it before it uses the
lookup:

```toml
[battery.targets.multi-user]
policy = "multi-user.toml"
optional_credentials = ["APPA_PROVIDER_TICKETS_SHARED_TOKEN"]
```

When the shared key is the only one, it is not optional: leave the line out.

Each variant can have its own `setup`. In the steps for many people, say who does each one: the
administrator sets the address and the shared key, and each person makes and connects their own key.

How each person supplies their key:

- **OpenAPPA on its own:** set `APPA_BATTERY_TARGET=multi-user` for the runtime and for each of these
  commands. Without it they use the files for one person. They run on the computer that runs OpenAPPA, and
  need the shared values in their environment too, or saved with `appa ui --battery tickets`.

  ```sh
  export APPA_BATTERY_TARGET=multi-user
  appa ui --config appa.toml --battery tickets --principal ana@example.com
  appa battery status --config appa.toml --battery tickets --check --principal ana@example.com
  ```

  The first opens a page that tests Ana's key with `check.py`, and then saves it for Ana only. The second says
  if her key still works. The keys of all people are in one file beside the root config, and the scripts of
  every battery run as the user who can read it. So install only batteries that somebody has reviewed.
- **Archestra:** each person connects their own account to the MCP server that has the battery. An
  administrator connects the address and the shared key for everyone.

Sometimes neither kind of key can tell who may read a record. Many people then get the strict rules.
Write a `multi-user.toml` without a lookup:

```toml
# No key can tell who may read a record. The strict rules in `appa.toml` decide.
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

Tell the user before you write it, and say it in the README: what a person reads stays with that person.
A write that other people can see takes only public data, unless the root policy lets a person approve
the call.

The opposite case has the same answer. Sometimes the only key is a shared one that acts for each person,
and people have none of their own. Only a deployment for many people names the person, so one person
alone has no key that works. Write a `single-user.toml` without a lookup then, with the rules and the
scripts that need no key, and give that target the two empty lists:

```toml
[battery.targets.single-user]
policy = "single-user.toml"
readiness = []
setup = []
```

Say in the README that one person alone gets the strict rules.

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
  `other_account`, `insufficient_access`, `not_an_installation`, `no_repositories`,
  `provider_unavailable`, `check_failed`, or `check_timed_out`.

When a person connects their own key, the check gets that key and `APPA_PRINCIPAL`. It must compare them
as the scripts do, and answer `other_account` with `needs_configuration` when the scripts would refuse
that account. The key is then not saved.

It prints nothing else, and ends with exit code 0. `examples/tickets/check.py` is a complete one.
A battery that has only `principal = true` gets no `APPA_PRINCIPAL` in this check, so test the shared key alone.

## What the root policy adds

A battery leaves some things to the root policy. Check that they are there, and offer to add them.

A person who approves the battery's marks:

```toml
[[policy.authority]]
name = "person"
permits = { attention = ["taskboard-review"] }

[externals.authorities.person]
builtin = "hitl"
```

One entry with `attention = ["*"]` covers every battery. If the root policy has one, add nothing.

What the servers are called, when a name differs from the one in the rules or one battery covers several
servers:

```toml
[aliases.mcp]
tickets = ["team-tickets"]
workspace = ["team-docs", "team-sheets"]
```

The line that makes the data rules of the battery final. Read the root policy for each authority with
`trust_below` or `audience_missing` in its `permits`. If there is one, a person can approve what the
battery stops, one call at a time. Add this line to each such authority, in the same change that adds the
battery, unless the user chose otherwise. It needs the tag on the battery's tools: see "Who may approve
what a data rule stops" in [rules.md](rules.md).

```toml
[[policy.authority]]
name = "human-approval"
except_tags = ["tickets"]        # the one new line

[policy.authority.permits]       # this table stays as it is
trust_below = "trusted"
audience_missing = ["public"]
```

The authority is in the root policy already: write no second one with the same name. Put the one line
`except_tags` into its table, above `[policy.authority.permits]`. Below that header the policy does not
load. Keep the tags that the list holds for other batteries. In the README, show the whole table as it has
to read. If the user wants a person to approve a change after an outsider's text, and nothing
else, add a second authority for this battery too:

```toml
[[policy.authority]]
name = "tickets-outsider-text"
tags = ["tickets"]
hint = "This session read text that an outsider can write. Approve this exact call only if you would make it yourself."

[policy.authority.permits]
trust_below = "trusted"

[externals.authorities.tickets-outsider-text]
builtin = "hitl"
```

Where the members of the organization are listed, when the battery finds them:

```toml
[policy.audience]
self = ["tickets:viewer"]             # one person only
internal = ["tickets:full-members"]
```

`self` for one person is also needed when a script answers `self` in `forwards` or `requires`. Without it,
OpenAPPA cannot compare `self` with that person's address, and blocks the call. Say so in the README. A
script that answers `self` in `forwards` and `"public"` in `requires`, only to stop a call, needs no such
line: the call stops with it and without it.

A root policy can have this from another service already. Do not replace it without asking.

The model that cleans results, when the battery has a sanitizer with a `hint`. Until it is there, OpenAPPA
does not offer that sanitizer:

```toml
[externals.sanitizers."tickets.strip-instructions"]
builtin = "claude-code"
```

Archestra uses the organization's own model for it. On its own, OpenAPPA needs the `claude` program for
`claude-code`; the other choice is `builtin = "llm"` with a model in `[externals.llm]`. A cleaned text counts as
trusted, so ask the user before you add this.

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

## What nobody can approve

- The calls that a data rule stops: private data to more readers, and a change after an outsider's text.
  The line of the root policy that makes this so, and what a person can approve while it is missing.
- The calls that never run.

## What a person decides

- The calls that always wait for a person.

## What stops for good

- Each stop of ordinary work that has no way on once nobody approves a data rule, with why, and with
  what still runs without it.

## Not confirmed

- What I could not confirm, the strict rule that I chose, and the ordinary work that it stops.
```

Every tool of the server is in the table. Add a short list of what each script asks the service.
