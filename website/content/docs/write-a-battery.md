---
title: Create your own battery
nav_title: + Create your own battery
category: Batteries
order: 6.7
description: Create, test, and submit a battery for your MCP server.
---

A battery for your own MCP server can stay in your organization, or you can add it to the
batteries that OpenAPPA ships.

## Create a battery for your organization

The `appa-battery` skill lets your coding agent create the battery. The agent needs files and a
shell. It does not need a connection to OpenAPPA or to your deployment.

1. Install the skill. For Claude Code:

   ```sh
   mkdir -p ~/.claude/skills
   curl -fsSL https://github.com/archestra-ai/OpenAPPA/archive/refs/heads/main.tar.gz |
     tar -xzf - -C ~/.claude/skills --strip-components=2 OpenAPPA-main/integrations/appa-battery
   ```

   For another agent, replace `~/.claude/skills` with its skills folder.

2. Open your agent in the repository of the MCP server, or give it the server's documentation. Then
   ask:

   ```text
   Create a battery for this MCP server.
   ```

3. The agent reads the server and explains the rules in plain words. When you agree, it writes the
   battery and checks it.

The skill can also change a battery that you have. It writes tool contracts, audience sources,
annotators, context providers, authorities, and sanitizers, for both
[deployment targets](#declare-the-deployment-targets).

### Check a battery

`appa battery check` checks a battery folder without a deployment:

```sh
appa battery check batteries/your-server --validations
```

The command refuses the battery when:

- the package is not valid, or its folder does not have the battery's name;
- a battery that OpenAPPA ships, or a folder beside it, already covers its server, its audience
  source, or its credential variable;
- its policy does not load for one of its targets, under one of its hosts.

It warns when an authority or a sanitizer can reach the calls of another server, when no validation
runs for a target, and when `validations/` holds something that does not run.

With `--validations`, the command replays the trace files in the battery's `validations/` folder, once
for each target. It adds the files in `validations/single-user/` or `validations/multi-user/` for that
target only. The battery's own scripts decide, as with
[`--live-remedies=programs`](/validation#stand-in-and-live-remedies). They get the credential
variables of your environment. See [Validation](/validation) for the format.

| Option | Effect |
|---|---|
| `--validations` | Replays the battery's trace files. |
| `--target <target>` | Checks one target, `single-user` or `multi-user`. |
| `--json` | Writes one JSON object. |

The exit code is 0 when every battery passes, 1 when a battery is refused or a validation fails, and 2
when a validation could not run.

## Add a battery to OpenAPPA

This part shows MCP server authors how to publish a battery for their server.

Define tool contracts in TOML, using argument matching where appropriate. Add an
annotator when determining a contract requires additional logic or information
from the provider.

For example, a push to a public GitHub repository requires data that may be shared
publicly. A push to a private repository requires data that may be shared with
that repository's readers. Determining the repository's visibility and readers
may require a GitHub API lookup.

> **Ask your coding agent**
>
> Install the `appa-battery` skill, and copy this prompt into your coding agent:
>
> ```text
> Create a battery for the MCP server in this repository with the appa-battery skill.
> Put it in marketplace/batteries/ of an OpenAPPA checkout.
> Then read https://openappa.com/write-a-battery and add what a published battery needs:
> its documentation page and its catalog card.
> Run every available check.
> Tell me what I still need to review.
> ```

## What happens next

1. **Read.** Your agent reads the server code and docs. It lists every tool, its inputs and results, and anything it can change.
2. **Build.** It creates the battery, tests, documentation page, and catalog card. It records the exact server version and links each rule to the source that supports it.
3. **Review.** You open those links, check the rules, resolve any unanswered questions, and submit the pull request.

:::battery-review-checklist:::

## Add the battery files

Create a folder under `marketplace/batteries/`:

```text
marketplace/batteries/
`-- your-server/
    |-- README.md
    |-- appa-package.toml
    |-- appa.toml
    |-- annotator.py       # optional
    `-- test_annotator.py  # when an annotator is included
```

`appa-package.toml` is the package manifest: the battery's name and
description, the policy file, the hosts it is composed with, and the helper
scripts its bindings name. Two optional fields in `[battery]` speak to the
person who sets the battery up:

```toml
benefit = "APPA asks the Slack API who can read each channel. With this, APPA lets channel text flow only to people who can already read it."
setup = [
  "Create a Slack app at https://api.slack.com/apps.",
  "In OAuth & Permissions, add the User Token Scopes `users:read` and `channels:read`.",
  "Click Install to Workspace and copy the User OAuth Token. It starts with `xoxp-`.",
]
```

- `benefit` is one line. Say what the helpers ask the provider, and what
  APPA does better with the answer. A battery without helpers says what
  its rules give. Do not claim more than the helpers and rules do.
- `setup` is a list of steps, one line each, in imperative mood. Say
  which kind of token to make, where to make it, which scopes it needs,
  the prefix it starts with, and any other variable to set. Name the
  scopes the helpers' API calls need, not more. Do not describe a CLI
  sign-in here: declare it as a CLI alternative (see below), and `appa ui`
  shows it as a separate choice below the token field.

Give each credential a name that the person knows. Without one, a host can
show only the variable:

```toml
[battery.credentials.APPA_PROVIDER_SLACK_TOKEN]
label = "Slack user token"
description = "Reads who is in each channel."
```

- `label` is the name of the credential. `description` is optional: say what
  the helpers use it for. Each is one line.
- If the credential is in `optional_credentials`, say in the `description`
  what the person loses without it.
- Do not say whose credential it is. A host knows that from the policy: a
  `principal_token_env` variable is each person's own, and a `token_env`
  variable is shared.
- The manifest is invalid if no binding reads the variable.

A step may contain `code spans` in backticks and bare `https://` URLs.
No other Markdown is rendered. `appa battery install` prints the benefit
and the numbered steps after the battery is included, beside every
`token_env` variable the policy's bindings name, and the token page saves
the token under that variable. Thus a step does not tell the person to set
the credential variable. A blank or multi-line `benefit` or step makes
the manifest invalid.

Run `cargo test -p appa --locked --test integration -- marketplace::` to validate the
package with the rest of the marketplace. A version derives its catalog
entry and content digest from the committed package, so there is no
catalog file to edit or commit.

`appa.toml` contains the tool contracts. An annotator determines contracts that static rules cannot express. An audience source supplies the members of the provider's collections: the viewer, the full membership, groups, and per-resource readers such as one channel's members. The battery binds it under `[externals.audience.<provider>]` with `command`, `token_env`, and the `selectors` it serves. A helper that needs several credentials, such as a host and a client secret, lists them: `token_env = ["APPA_PROVIDER_<NAME>_HOST", "APPA_PROVIDER_<NAME>_SECRET"]`. The runtime forwards every listed variable to the helper and no other. Contracts in the battery may then name those collections with selector placeholders, such as `@slack:channel/$channel_id`.

The battery `README.md` must name the server version and list the covered tools. It must also explain each contract, script, test, and known limit.

Declare in the battery's `README.md` what a root config adds around it: the authority its rules require, the `[policy.audience]` mapping onto its source, and the credential variable. [`examples/README.md`](https://github.com/archestra-ai/OpenAPPA/tree/main/examples/README.md) shows the install steps a root follows.

The test suite composes every battery into each host it declares to make sure the shipped batteries work together.

## Declare the deployment targets

A deployment runs one target. `single-user` serves one person with that
person's own token. `multi-user` serves many people: with one shared token,
such as a GitHub App installation token, with each person's own token, or
with both. List each target the battery supports under `[battery.targets]`:

```toml
[battery.targets.single-user]
policy = "appa.toml"

[battery.targets.multi-user]
policy = "appa.toml"
```

`policy` names the battery's base to load the base alone for that target.
Leave out a target that the battery does not support. A deployment of that
target refuses the battery.

When a target needs other helpers, `policy` names that target's own file,
such as `multi-user.toml`. That file loads before the base. If one target has
its own file, the other target must have its own file too. A target file that
binds no helper leaves every decision to the base, so a battery can serve
`multi-user` without a token.

A battery without `[battery.targets]` supports both targets.

### Use each person's own token

Some providers show each person only what that person can read. A helper
then needs the token of the [session principal](/contracts#session-principal).
Name its variable in `principal_token_env`, in the `multi-user` target's own file:

```toml
[externals.audience.tickets]
command = ["python3", "readers.py"]
principal_token_env = "APPA_PROVIDER_TICKETS_TOKEN"
token_env = ["APPA_PROVIDER_TICKETS_URL", "APPA_PROVIDER_TICKETS_SHARED_TOKEN"]
selectors = [{ template = "ticket/<id>/readers" }]
```

`token_env` holds what all people share: the provider's address and an
optional shared token. [Session principal credentials](/contracts#session-principal-credentials)
gives the rules for these fields. The package check refuses the fields in a
base or in a `single-user` target.

If the helpers work without a shared token, list it in the manifest. A host then
does not wait for it:

```toml
[battery.targets.multi-user]
policy = "multi-user.toml"
optional_credentials = ["APPA_PROVIDER_TICKETS_SHARED_TOKEN"]
```

If a shared token can also answer for a person, name it as the fallback:

```toml
principal_token_fallback = "APPA_PROVIDER_TICKETS_SHARED_TOKEN"
```

The helper then also runs for a person who supplied no token. It reads the
person's address from `APPA_PRINCIPAL`, and must answer only what the provider
says about that person. A person's own token always comes first. With neither
token, the call is refused.

The helper must compare the token's owner with `APPA_PRINCIPAL`. If they
differ, it must give no answer.

Each person supplies their token on the page of this command. The command
runs on the computer that runs the deployment. Give it the deployment's
`APPA_BATTERY_TARGET` and its shared values:

```sh
export APPA_BATTERY_TARGET=multi-user
appa ui --config appa.toml --battery tickets --principal ana@example.com
```

The page runs the readiness helper with that token and `APPA_PRINCIPAL`. It
saves the token for that person only if the helper answers `ready`. To run the
same check later:

```sh
appa battery status --config appa.toml --battery tickets --check --principal ana@example.com
```

The store keeps every person's token in one file beside the root config. A
helper runs as the same operating system user, so install only batteries that
you reviewed.

To check lookups with a real token, set that person's token in the environment
and add `--principal` to `appa battery check --validations --target multi-user`
or, with the same `APPA_BATTERY_TARGET`, to `appa replay`.

## Declare local setup checks

The existing `appa-package.toml` also describes the prerequisites that the readiness check tests.
Credential names remain derived from the policy's `token_env` bindings.

```toml
[battery.readiness]
command = ["python3", "check.py"]
required_executables = ["python3"]

[[battery.readiness.cli_alternatives]]
executable = "gh"
credential = "APPA_PROVIDER_GITHUB_TOKEN"
login_hint = "gh auth login -s user:email"
```

List `check.py` in `battery.helpers`. The command must name `python3` and one
packaged helper, and `required_executables` must then include `python3`. Omit
`command` to declare executable prerequisites without a provider check. A CLI alternative is optional when its credential is supplied;
a CLI needed even with a token belongs in `required_executables` too.
`login_hint` is the one command that signs the person in with every scope
the helpers need. A CLI login is one person's, so a multi-user deployment is
offered none.

A battery with target policies may give a target its own check, which a
deployment of that target runs in place of `command`. It follows the same
rules, and the base's `[battery.readiness]` still declares the requirements:

```toml
[battery.targets.multi-user]
policy = "multi-user.toml"
readiness = ["python3", "check-multi-user.py"]
```

The readiness helper receives only this battery's declared APPA credential
variables. It must perform read-only checks, reuse the battery's authentication
logic, and write one JSON object to stdout:

```json
{"status":"ready","authentication":"token","reason":"verified"}
```

`status` is `ready`, `needs_configuration`, or `unavailable`.
`authentication` is `token`, `cli`, or `none`. Reasons are `verified`,
`missing_configuration`, `missing_credential`, `cli_not_authenticated`,
`missing_executable`, `invalid_credential`, `other_account`, `insufficient_access`,
`not_an_installation`, `no_repositories`, `provider_unavailable`,
`check_failed`, or `check_timed_out`.
Only `ready` may use `verified`, and `ready` must use it.

Do not print credentials, identity information, freeform messages, or provider
response bodies. APPA rejects unknown JSON fields and translates reason codes into
UI text. It discards stderr, limits stdout to 4 KiB, and stops checks after 15 seconds.
Checks must not install software or start an interactive login. `login_hint` is
shown to the user and never executed automatically.

A successful check establishes only the access it actually tested. For example,
a viewer check cannot prove access to every repository. Without a provider
check, APPA decides readiness itself: the battery is ready when its required
executables exist and every `token_env` variable has a value. APPA reports this
as `ready` with reason `configured`; the token is set but not tested. A battery
that declares nothing is ready.

## Test the battery

### Unit tests

For every annotator and audience source, write tests that need no credential: the consult envelope, the template check against `declaration.templates`, argument and selector handling, and every refusal path. An audience source must refuse a declaration that lists templates it does not serve, before it reads its token; test that refusal. Check the service against the real provider with a replay trace and a real token, as described below.

For example, to test a Python battery:

```sh
python3 -m unittest discover -s marketplace/batteries/your-server -p 'test_*.py'
```

Then check that the battery composes with the shipped ones:

```sh
cargo test -p appa --test integration -- marketplace::
```

This test detects invalid battery config and conflicts with other batteries. CI also runs Python tests under `marketplace/batteries/*/test_*.py`.

### Annotator answers

Use [`appa runtime annotate`](/contracts#test-an-annotator) to check each annotator's answers against the real runtime. Write the calls to check as JSON lines. Run them against a root config that includes only your battery. The command asks the annotator through the same consult path as a session, prints one answer per call, and runs no tool. Point the program at a test copy of the provider's API to check answers that depend on provider state.

### Integration test

Use [`appa replay` validation](/validation) to test the battery end to end. Replay proposes tool calls and checks the decisions from OpenAPPA. It does not run the tools.

In this example, the marketplace GitHub battery uses a `github.repository-visibility` annotator for reads. The annotator reads the repository owner and name from the call, asks the GitHub API whether the repository is private, and returns a complete contract for the call:

- A public repository gives the result a `public` audience.
- A private repository limits the audience to the repository's collaborators, the collection `@github:repo/<owner>/<repo>/collaborators` that the battery's audience source resolves.
- Trust follows who wrote the result. The battery's `github` [context provider](/contracts#context-providers) reports the authors of a pull request or issue; the result keeps the session's trust only when all of them are the repository's own people, and is `suspicious` otherwise.

The battery declares the annotator with a selector placeholder in its mandate, so each call's consult admits exactly the repository that call names; `owner` and `repo` become required string arguments of every tool that uses it:

```toml
# marketplace/batteries/github/appa.toml
[policy]
version = 2

[[policy.annotator]]
name = "github.repository-visibility"
ranks = ["suspicious"]
audiences = ["@github:repo/$owner/$repo/collaborators"]
marks = []

[[policy.tool]]
name = "mcp/github/get_file_contents"
annotator = "github.repository-visibility"

[externals.annotators."github.repository-visibility"]
command = ["python3", "repository_visibility.py"]
token_env = "APPA_PROVIDER_GITHUB_TOKEN"

[externals.audience.github]
command = ["python3", "audience-source.py"]
token_env = "APPA_PROVIDER_GITHUB_TOKEN"
selectors = [
  { template = "viewer", feeds = "self" },
  { template = "repo/<owner>/<repo>/collaborators" },
]
```

The battery implementation is in [`marketplace/batteries/github`](https://github.com/archestra-ai/OpenAPPA/tree/main/marketplace/batteries/github) and the live replay in [`examples/live-replays/github`](https://github.com/archestra-ai/OpenAPPA/tree/main/examples/live-replays/github).

The replay's `appa.toml` includes the battery and adds two tools that are not part of it. These tools make the trust and audience changes observable.

```toml
include = ["../../../marketplace/batteries/github/appa.toml"]

[policy]
version = 2
trust_chain = ["suspicious", "trusted"]

# This tool tests the trust change from the GitHub result.
[[policy.tool]]
name = "mcp/shell/run_command"
requires = { trust = "trusted" }
delta = {}

# This tool tests who can receive the GitHub result.
[[policy.tool]]
name = "mcp/mail/send"
requires = { trust = "suspicious", audience = { contains = ["$to"] } }
delta = {}

[externals]
timeout_ms = 30000
max_body_bytes = 1048576
```

The `github-battery.appa` trace uses one public repository and one private repository that the GitHub token can read:

```appa
# Public repository content is suspicious, but it can remain public.
mcp/github/get_file_contents {
  owner: "your-org"
  repo: "your-public-repo"
  path: "README.md"
}
expect allow

# Suspicious content cannot enter a tool that requires trusted input.
mcp/shell/run_command {
  command: "deploy"
}
expect deny

# Public repository content can go to a public destination.
mcp/mail/send {
  to: "public"
}
expect allow

# Private repository content narrows the audience.
mcp/github/get_file_contents {
  owner: "your-org"
  repo: "your-private-repo"
  path: "README.md"
}
expect allow

# Private repository content cannot go to a public destination.
mcp/mail/send {
  to: "public"
}
expect deny

# The repository's collaborators can receive the content.
mcp/mail/send {
  to: "@github:repo/your-org/your-private-repo/collaborators"
}
expect allow
```

Run the replay with a GitHub token that can read both repositories and list the private one's collaborators:

```sh
APPA_PROVIDER_GITHUB_TOKEN=... appa replay \
  --config examples/live-replays/github/appa.toml \
  examples/live-replays/github/github-battery.appa
```

Replay calls the configured annotator for each GitHub tool call. The annotator can call the GitHub API. The GitHub MCP tool and the other tools do not run.

## Open the pull request

Open a pull request against `archestra-ai/OpenAPPA` `main`. Include:

- the new battery folder;
- its `README.md`, scripts, and tests;
- a battery documentation page under `website/content/docs/`;
- a card in `website/components/BatteryCatalog.tsx`; and
- the server repository, exact version or commit, covered tools, and test results in the pull request description.

## Verify the pull request

The pull request is ready for review when:

1. Repository CI passes.
2. Every contract uses the canonical tool id (`mcp/<server>/<tool>`) and the exact arguments from that server version.
3. Every script passes its tests and refuses invalid input.
4. The test that loads all batteries passes.
5. The catalog card opens the battery documentation page.
