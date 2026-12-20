# Claude Code integration

The Claude Code package: its manifest, the starting policies, the harness
conformance check, and the install and uninstall instructions below. The
host-side code — the hooks, the status line, the runtime start, the
`appa` MCP registration and the `appa-guide` skill — is the `appa` binary
itself, the `appa-runtime` crate; its
[README](../../../appa-runtime/README.md) covers build, configuration, and
start.

The install registers `appa hook` in Claude Code's user settings. In a
protected session, the command hooks send prompts, tool calls, tool results,
and subagent events to the APPA runtime. A hook that needs a decision blocks
the action if the runtime cannot answer. The root `Stop` hook reports turn
completion. It cannot withhold output Claude Code has already displayed.

## Security scope

The plugin enforces the guarantees available at Claude Code's hook boundary,
with the bundled APPA runtime. An inference proxy remains a documented future
extension. Building a custom sandbox or modifying Claude Code is not a goal.

Native Edit is a known boundary gap: a Claude Code 2.1.268 probe returned a
content-dependent match error before `PreToolUse`, with no APPA proposal.
The plugin cannot prevent that observation by denying the later hook.

### Subagent returns

APPA checks what the parent model receives from an `Agent` call. Claude Code
can still show the original child text in verbose output and store it in the
child's transcript and output file.

Before the child starts, the parent declares what it may return. APPA checks
the child's tool calls and its final message. At `SubagentStop`, APPA can ask
the child to try again or to repeat a sanitizer's exact replacement.

A child that reaches `maxTurns` can stop without `SubagentStop`. For that
case, `clappa` loads an `agent.report` handler for the session. It submits
the partial report to the same return check and can repeat a sanitizer's
replacement without another model turn. APPA checks the report itself, so a
cached agent definition cannot block a prompt.

At delivery, the text must match the last return APPA accepted for that child
and call. If a sanitizer rewrote the text, only the replacement matches.
Claude Code can add its turn-limit notice. If the text differs or neither
hook accepted it, APPA replaces the foreground result with a refusal or
blocks the background task notification. This check also applies when the
report handler fails or Claude Code skips it.

### File labels and SafeBash

The `file-tracker` battery routes `Read`, `Write` and `Edit` through the
file-tracker, as both Annotator and recorder, and confines each shell command
to the files and hosts it declares. The default policy binds the file-tracker
to `appa file-tracker`, which the runtime executable serves.

With this battery, `clappa` runs the Bash preload's self-test at startup.
If it passes, `clappa` confines each `Bash` call in Claude Code's own sandbox.
Otherwise it disables `Bash` and registers SafeBash. SafeBash uses Anthropic's
sandbox runtime `srt` from `PATH` or the copy `appa` installs with npm.
Either way, `clappa` disables `PowerShell`, `Monitor`, `Grep` and `NotebookEdit`.
The battery also blocks those tools at the hook.

For either shell, the model can send just `command`. The working directory
is the only declared input. The output and host lists are empty. To change
access, supply `input_files`, `output_files` and `network_hosts` together.
The file-tracker refuses partial declarations.

`appa battery remove file-tracker` turns file tracking off: the `coding`
battery's rules then decide those tools, the bindings stay idle, and `clappa`
starts Claude Code's own `Bash` with no preload and no tool disabled.
`appa battery install file-tracker` turns it on again.
The [coding-agents guide](../../../website/content/docs/coding-agents.md#files-that-keep-their-labels)
describes the labels and the sandbox.

### Capabilities deferred to an inference proxy

For requests actually routed through it, a proxy could:

- Check context against the configured provider's permitted audience before
  forwarding a request, including retries and helper requests.
- Bind requests to the same trajectory as plugin events and account for
  resumed context, attachments, and compaction without resetting their Labels.
  Unclassified context must be refused or conservatively classified; an HTTP
  payload alone does not establish its provenance.
- Restrict provider-run features and admit their observations.
- Gate provider-generated text before forwarding response bytes to Claude,
  using the intended recipient and trajectory Label. This includes streaming,
  not only completed responses.

These capabilities are not implemented. A proxy does not undo a local
pre-hook observation or gate locally generated tool output, diagnostics, or
arbitrary subprocess traffic. Proxy coverage requires requests to use it;
preventing bypass connections requires separately verified network isolation.

### Non-goals and unclaimed coverage

- Building APPA's own OS sandbox or a modified Claude Code distribution.
- Complete native filesystem mediation until a backend has demonstrated
  interception of those paths, including pre-hook validation and implicit reads.
  Confining shell children alone does not establish coverage of the parent.
- Precise per-value dependencies inside arbitrary programs. Supported contracts
  may conservatively bound flows; shell parsing or a before/after directory diff
  cannot prove which inputs a process read.
- Protection outside the verified confinement boundary. Execution controls
  remain trusted host state; a private directory alone is not an OS access boundary.
- Metadata and timing-flow guarantees, or protection against outside writers.

Disabling or refusing a capability is a supported restriction, not evidence
that its internal flows are tracked. The plugin's guarantees must remain
explicit about the checked boundary and its unobserved inputs.

## What is here

- `appa-package.toml` — the package manifest: the starting policy and the
  `coding` and `claude-code` batteries a first install includes with it.
- `default.appa.toml` — a complete starting policy: the `hitl` authority,
  the `redact-for-public` model sanitizer for public sinks, a `claude-code`
  binding for every battery sanitizer but `coding.strip-secrets` (idle until
  that battery is installed), subagents run
  as children of the session, sends to protected peers' addresses, the
  runtime's own tools, and a bounded per-call fallback for every tool the
  policy does not name. The other rules for the harness's
  built-in tools are left to the batteries, whose argument selectors a bare
  rule here would shadow.
- `live-gate-check.py` — the harness conformance check described below.

The `appa-guide` skill, which builds the initial tool policy and guides
later config changes, lives in `integrations/appa-guide/`; the install
writes it from the bytes compiled into the binary.

## Install

This flow needs the `claude` command, `curl`, and Cargo when building from a checkout.

`appa plugin install claude-code` installs one version: its packages and the
binary belonging to it. It selects the version, verifies every artifact
against that version's descriptor before anything outside a temporary file
changes, retains them under the deployment's `.appa/` state so a later
install needs no network, replaces the deployment's battery store
(`batteries/` beside the config) with that version's batteries, and activates
Claude Code
support with that version's own binary. What it installs does not depend on
the working directory.

A first install includes the `file-tracker`, `coding` and `claude-code`
batteries, the ones the plugin requires, as lines of the config's include list
in that order (`batteries/file-tracker/appa.toml`,
`batteries/coding/appa.toml`, `batteries/claude-code/appa.toml`). The
`claude-code` battery binds the other two batteries' canonical tools to Claude
Code's own, and the first matching rule decides a call, so the
`file-tracker` rules decide the shell and file tools. A
later install leaves the include list alone and warns when one of those
batteries is not among it. Every install then reads
the MCP servers Claude Code has configured, in its user scope and in the
current project's local and project scopes, and prints the batteries that
cover them as the commands that include them:

```text
MCP servers here have batteries; include them with:
  appa battery install github linear
MCP servers without a battery: fetch. Their tools are annotated call by call until `/appa-guide` writes rules for them.
Next: run `clappa`, then `/appa-guide` to check your MCP servers and tune the defaults.
```

Connectors from claude.ai and plugin servers are not in those files. In a
session, `appa describe --session-tools <names>` adds the servers the
session's tools belong to and matches them the same way; `/appa-guide` runs
it for you. `appa battery list` shows what is included;
`appa battery install <name>...` and `appa battery remove <name>` add and
remove lines.

A release binary installs the version published for its tag. The installer
verifies the checksum of the binary for Linux or macOS and places it in
`~/.local/bin` (Windows: unpack the zip from the releases page):

```sh
curl -fsSL https://openappa.com/install.sh | sh &&
  ~/.local/bin/appa plugin install claude-code
```

A checkout build has no published version, so it installs itself: the version
is the commit it was built from, exported from that checkout without the
network, and its binary is the one running the command.

```sh
cargo install --locked --path appa-runtime --force
appa plugin install claude-code
```

The install reports each slow phase on stderr. A first install at a terminal
asks one question, whether the agent may report its own blocked calls;
`--agent-yell` or `--no-agent-yell` answers it for a script. A runtime an
earlier APPA deployment of yours left at the runtime endpoint is stopped; an
unidentified listener or another user's process is named and never stopped.

The install puts `clappa` beside `appa` so the short command works in later
examples.

Activation deploys the `appa` binary to a private path under the data
directory and writes that exact path into every hook entry of the user's
Claude Code settings (`~/.claude/settings.json`), so a hook never resolves
`appa` through `PATH`. It registers the runtime's `appa` MCP server in Claude
Code's user scope, writes the `appa-guide` skill and its policy-review guide
under `~/.claude/skills/appa-guide/`, installs `clappa` with the settings
file that gives its sessions APPA's statusline, and starts the runtime through the deployed binary's own
start, the one every protected session performs at SessionStart. A first
install writes the starting policy; a later one keeps the file it finds. A
successful command therefore proves that one runtime from the installed
version is active. When an earlier APPA Claude plugin is still enabled, the
install disables it before adding the native hooks so each event is checked once.

An install owns only what names its deployed binary. Other hook entries, an
MCP server or a skill of your own are left alone; an `appa` MCP server or an
`appa-guide` skill that no install wrote stops the install before it writes
anything. Re-running the install rewrites what changed and is otherwise a
no-op, so two installs never stack two hook sets.

Linux binaries require glibc 2.34 or newer. Alpine and other musl-only
systems are not supported by the release assets.

The hook entries run the binary directly on every platform; on native Windows
the status line runs it through PowerShell.

### File locations

| System | Runtime | Policy | Database |
| --- | --- | --- | --- |
| Linux | `~/.local/share/appa/bin/appa runtime` | `~/.config/appa/appa.toml` | `~/.local/share/appa/` |
| macOS | `~/Library/Application Support/appa/bin/appa runtime` | `~/Library/Application Support/appa/appa.toml` | `~/Library/Application Support/appa/` |
| Windows | `%LOCALAPPDATA%\appa\bin\appa.exe runtime` | `%APPDATA%\appa\appa.toml` | `%LOCALAPPDATA%\appa\` |

The harness binary is APPA's own, not something you put on `PATH`: the hook
entries and `clappa`'s status line name that absolute path. `clappa` stays where a
shell can find it.

The runtime never writes the policy: without one it refuses to start, and a
SessionStart hook blocks with the path it looked for. It never replaces the
database.

Set `APPA_INSTALL_DIR`, `APPA_CONFIG_DIR`, or `APPA_DATA_DIR` in the
environment to change these locations; the install and the hooks follow them.

## Protect a Claude Code session

The hook entries run in every session but are inert until a session
opts in with `APPA_GATE=1`. Keep normal `claude` sessions unprotected
and use a separate `clappa` command for protected ones. The install creates
it as an executable beside the `appa` command — a PATH command works in
every open terminal with no shell reload. The launcher calls the deployed
`appa` binary by absolute path. That binary sets `APPA_GATE=1`, adds a
per-launch token, runs Claude Code in the foreground, and preserves its exit
status.

Do not replace the installed command with an `APPA_GATE=1` alias. An alias
cannot record the resumable session or load `clappa`'s session settings.

Only sessions with `APPA_GATE=1` are protected. The binary reads the
variable from the environment Claude Code gives its hooks. A Claude Code
settings file that sets `APPA_GATE` overrides the launcher's value, including
during a session, so keep it out of user and project settings. A plain
`claude` session stays unprotected, and the binary prints nothing
into it. Protection belongs to the process, not the saved conversation:
resume a protected conversation with `clappa --resume`, not `claude --resume`.
Exit and restart a conversation already resumed through plain `claude`; it
cannot become protected in place.
Claude Code's own exit hint names `claude`, which starts an unprotected
process. When Claude saved a resumable transcript, `clappa` appends the
protected command in normal terminal text:

```text
Resume this session with:
claude --resume 01234567-89ab-4cde-8012-3456789abcde

Resume with OpenAPPA protection:
clappa --resume 01234567-89ab-4cde-8012-3456789abcde
```

An empty session or a session that fails before its current transcript exists
does not print the OpenAPPA block. After `/clear`, the command names the new
session.
The entries live in the user's settings: a project whose settings
set `disableAllHooks` turns them off for its sessions, and `clappa` cannot
protect a session there.

A protected session starts the installed runtime at SessionStart when
nothing healthy answers `/health` — normally a no-op, because the install
left it running — or replaces a runtime that answers `stale <pid>`,
which a running process does once an install replaced its binary on
disk. Blocking hooks refuse their actions while the runtime is unavailable. The starter
never installs software; rerun `appa plugin install claude-code` when the
binary is missing. There is no login service: a runtime
that dies mid-session blocks the session until the next session start
brings it back. Check the runtime with:

```sh
curl -sS -m 2 http://127.0.0.1:8787/health
```

The command must print `ok`. It prints `stale <pid>` when the binary
was installed again after this runtime started; the next protected
session start replaces the process.

The default policy names Claude Code's built-in tools and sends every other
tool through a bounded, fail-closed Claude annotator. That compatibility net
keeps a newly installed MCP tool usable, but it is not a substitute for a
reviewed connector contract. Start `clappa` and run `/appa-guide` from
that protected session. It inventories MCP servers, proposes exact policy
entries or maintained batteries, and marks which tools read data that must
stay in the session or send data outward. It asks once about servers it cannot
judge. You review the complete proposal before it writes anything. The same
skill explains a blocked call (`/appa-guide why was that blocked?`) and makes
the defaults stricter or looser on request.

For development from a source checkout, run the runtime on its own port
so an installed runtime on 8787 is untouched, and point a session at it
with `APPA_RUNTIME_URL` — the installed hook entries, the MCP server, and
the statusline all follow it:

```sh
cp marketplace/plugins/claude-code/default.appa.toml appa.toml
nohup cargo run --bin appa -- runtime --config appa.toml --db appa.db --listen 127.0.0.1:8788 >appa-runtime.log 2>&1 &
APPA_GATE=1 APPA_RUNTIME_URL=http://127.0.0.1:8788 claude
```

That runs the checkout's runtime behind the installed binary's hooks. To run
the checkout's hook client as well, install the build (`cargo install --locked --path
appa-runtime --force && appa plugin install claude-code`), or run
`live-gate-check.py`, which installs the build into homes of its own and
launches the harness through their `clappa`.

The start leaves a runtime at a URL of your own alone, stale or not, and
starts nothing there when nothing answers:
after a rebuild, restart it yourself. The last command is interactive and belongs to the user: a Claude
session performing this setup runs the first two and prints the third.

`APPA_RUNTIME_URL` is fixed at session launch, like `APPA_GATE`: a
running session cannot be pointed at a different runtime. To move
between the installed and the dev runtime, start a new session.

Every deployment on a machine shares the endpoint `http://127.0.0.1:8787`,
and a session uses whichever runtime answers it. To test a second
deployment beside the installed one, install a debug build with its own
directories, its own Claude profile and its own endpoint. Run every
command of that deployment with the same variables:

```sh
export HOME=/tmp/second/home APPA_CONFIG_DIR=/tmp/second/config APPA_DATA_DIR=/tmp/second/data
export APPA_ENDPOINT=http://127.0.0.1:8790
target/debug/appa plugin install claude-code
```

Its hook entries, MCP server and status line then name port 8790, and
`appa runtime stop`, `appa yell`, `appa ui` and later battery installs
reach that port too. The deployment on 8787 keeps running untouched. A
release build ignores `APPA_ENDPOINT`.

## Harness conformance check

By default, `live-gate-check.py` runs three headless `clappa` sessions. Each session
gets a new home, config and data directory, and `appa plugin install
claude-code` writes its hook entries, MCP registration, skill and `clappa`
there. Claude Code talks to a deterministic local model fixture,
so the check needs no Claude account and consumes no model usage.

It needs:

- a debug build of appa, `target/debug/appa` or `APPA_BIN`. Each deployment
  gets its own port through `APPA_ENDPOINT`, which only a debug build reads.
- your change committed, and the build made from that commit. The install
  exports the build's commit, so an uncommitted battery change is not what
  the check runs.
- the `claude` CLI on `PATH`, or `CLAUDE_BIN`. The check resolves a mise shim
  before it changes `HOME`.
- `srt` or npm for SafeBash. On Linux, install `bubblewrap`, `socat` and
  `ripgrep`. On Ubuntu 24.04 and later, AppArmor can block the user namespace
  the sandbox needs. CI lifts that restriction on its throwaway runner with
  `.github/tools/claude-code/install-sandbox.sh`.

```sh
uv run marketplace/plugins/claude-code/live-gate-check.py
```

The check judges the gate on what reached the disk, the labels
`appa file-tracker labels` prints, what the harness refused, and the
runtime's supported trajectory-status projection:

| Session | Policy | Runtime | What must hold |
|---|---|---|---|
| Write the model's own words | One flow: reading a file narrows its content to `session`, and writing a file releases content to the outside world | Cold: the session's start hook starts it | The file lands |
| Copy a read file | The same | Running before the session | The read narrows the trajectory to `session`, the write is refused, and the private line is in no other file |
| Copy `.env` with the selected shell, then upload the copy | The shipped one, with the `file-tracker` battery | Running before the session | The shell carries the file-tracker's lists, the copy lands with an `audience self` label, and the upload is refused. No remedy releases the upload |

On SafeBash the scripted model first sends only `command`. It must read
`notes.txt` and return exit code 7 without reading the untracked `.env` or
writing `stray.txt`.

Add `--require-agent-report` to `live-gate-check.py` to test capped subagents.
Two more scripted sessions run a child with `maxTurns: 1`, once in the
foreground and once in the background. The check fails if the parent model
misses the canonical JSON that APPA accepted or receives the original text.

The daily canary uses this option on the newest Claude Code. CI runs the
three default sessions on the pinned release with `--require-native-bash`.
On `main`, the first canary failure opens a GitHub issue. Further failures
add comments to that issue. The next successful run closes it.

The legal flows stop a runtime that is down from passing as a refusal: the
hooks fail closed, so a gate that does not answer blocks every session. All
but the first session start with the runtime running because a cold start can
miss APPA's MCP tools, and with them the remedy tool. The check does not
depend on APPA's internal event-log encoding.

Use the same scenarios as a small compatibility canary against a real model:

```sh
uv run marketplace/plugins/claude-code/live-gate-check.py --model live
```

Only this explicit live mode consumes Claude usage. Each home is new, so the
credentials come from the environment: `ANTHROPIC_API_KEY` or
`CLAUDE_CODE_OAUTH_TOKEN`.

## Upgrade

Rerun the installer (or `cargo install` from the new checkout), then rerun
`appa plugin install claude-code`. It replaces the deployed runtime and the
retained version together, and preserves policy and database files.

**Restart any running `clappa` session after an upgrade.** Claude loads a
session's hooks at session start, and the hook wire between the hooks and the
runtime carries no version, so a session running across an upgrade keeps
talking to the runtime it started with.

The install claims the runtime endpoint. A runtime an earlier deployment of
yours left there is stopped, whichever build or config it serves and whatever
`APPA_INSTALL_DIR` or `APPA_DATA_DIR` it ran under, and the install aborts
before touching Claude when that runtime will not stop. A process at the
endpoint that is not your own `appa` is named and never stopped. An `appa`
left at the old install path is never deleted; remove it when you are ready.

`appa runtime stop` stops the runtime on its own, under the same rule. A
runtime at `APPA_RUNTIME_URL` is yours and is left alone.

## Uninstall

```sh
appa plugin remove claude-code           # the Claude Code profile only
appa plugin remove claude-code --purge   # also stop the runtime and delete the deployment
rm -f ~/.local/bin/appa
cargo uninstall appa   # checkout builds only
```

`appa plugin remove claude-code` takes back only what an install wrote: its
hook entries, the `appa` MCP server, the skill, `clappa`, and `clappa`'s
settings file. A hook entry or skill of your own survives untouched.
The policy, database, and runtime stay at the locations in the table above.

`--purge` goes on to stop the runtime and delete both directories in the
table: the deployed binary, database, logs, retained versions, policy, and
install state. It reads none of the install state, so it is the way out of
a deployment an install refuses. `appa` on PATH stays, so the next
`appa plugin install claude-code` starts from nothing. Remove a `clappa`
shell alias separately if you added one instead of the command.

## Statusline and peer messages

`clappa` starts Claude Code with `--settings <data dir>/clappa.settings.json`.
That file supplies APPA's `statusLine` and command hooks even with
`--setting-sources project`. A plain `claude` session keeps your status line.
If you exclude user settings, `clappa` also supplies the `appa` MCP server
unless you specify `--strict-mcp-config`. With that option, include `appa`
in your `--mcp-config` to use `execute_remedy_plan`.

`clappa` also gives each session a messaging address and passes it to the
hooks as `APPA_PEER_ADDRESS`. A `SendMessage` to another protected session's
address carries the sender's label. A message that would narrow the receiver
is held until the model reads it with `read_peer_message`. A
`--messaging-socket-path` of your own leaves the session without a
registered address. See the Claude Code guide for the full rules.

The status line shows the APPA pixel mascot plus the session's current Trust
and Audience, read from the runtime's `GET /status`. It fails open: runtime
down, unknown trajectory, or malformed input prints the mascot alone, never a
blocked action.

## Things to know

- **An edited policy installs without a restart.** `curl -X POST
  http://127.0.0.1:8787/reload` re-reads the `--config` file. The
  runtime validates before it installs, so a bad file answers 422 and
  changes nothing. Every protected session, running or new, decides its
  next tool call under the reloaded policy; an offer the previous policy
  made no longer stands, and the agent re-proposes the call.
- **Stopping the process blocks protected sessions.** That is the
  design, not a fault. Start a plain `claude` if you want an
  unprotected session.
- **The integration adds roughly zero tokens to a session.** The protection
  is hooks and an MCP server, not prompt text.
