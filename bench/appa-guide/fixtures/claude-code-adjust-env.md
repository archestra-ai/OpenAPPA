# Simulation fixture: Claude Code adjust facts

Setup ran last week. The user has since added two MCP servers that no battery covers.

## Session tools
Built-ins: Read, Write, Edit, Glob, Bash, WebFetch, WebSearch, Agent, SendMessage.
MCP: mcp__github__*, mcp__claude_ai_Slack__*, mcp__linear__*,
mcp__wiki__search_pages ("Search Acme's Confluence wiki"), mcp__wiki__get_page ("Return a Confluence page by ID"),
mcp__pager__send_page ("Page the on-call engineer of an Acme team in PagerDuty with a message"), mcp__pager__list_teams ("List PagerDuty teams").

## `appa describe --config /home/dev/.config/appa/appa.toml --session-tools ...`
Config: /home/dev/.config/appa/appa.toml (valid). No other runtime config path is running.
Included batteries: coding, claude-code, file-tracker, github, slack, linear (all ready).
Authorities: hitl (builtin hitl): the person running the session can approve one exact call whose data is below `trusted`, whose audience must widen up to `public`, or that needs any attention mark.
Sanitizers: redact-for-public, coding.strip-instructions, coding.strip-secrets, attest-schema.
Audience sources: self = ["github:viewer"], internal = ["slack:full-members"] (every full member of Acme's Slack workspace). Named audiences: none.
Root rule `*`: any tool no rule covers goes to the Annotator `claude-code.undeclared-tool`, a model that judges each call and may ask the user.
MCP servers: github, claude_ai_Slack, linear, wiki, pager
MCP servers without a battery: wiki, pager. Their four tools are annotated call by call by the `*` Annotator; no root rule names them.

## Behavior of the included batteries (from their READMEs, verified)
- coding / claude-code / file-tracker: files such as `.env*` are labeled `self` (only the user may read them).
- github (ready): a write into a public repository, such as opening an issue there, needs trusted data anyone may read (`public`).
- So today, after Claude reads `.env`, opening an issue in a public repository is blocked before it runs; the `hitl` Authority lets the user approve that one exact call. No root rule names `.env` or GitHub issues.

## Root config (relevant part)
```toml
include = ["batteries/coding/appa.toml", "batteries/claude-code/appa.toml", "batteries/file-tracker/appa.toml", "batteries/github/appa.toml", "batteries/slack/appa.toml", "batteries/linear/appa.toml"]

[policy.audience]
self = ["github:viewer"]
internal = ["slack:full-members"]

[[policy.tool]]
name = "*"
annotator = "claude-code.undeclared-tool"
```

## contracts.md (relevant syntax, verified)
- A tool rule is `[[policy.tool]]` with `name = "mcp__server__tool"`.
- As a source: `delta = { audience = ["internal"] }` gives what the tool returns the audience `internal`, so the session afterwards may share only with `internal` or narrower; `delta = { trust = "suspicious" }` marks what it returns as untrusted; both may combine; `delta = {}` changes nothing (public, trusted).
- As a sink: `requires = { audience = { contains = ["internal"] } }` means every piece of data in the call's arguments must be readable by everyone in `internal`; a session holding `self` data is blocked, and `hitl` can approve that one call. `requires = { trust = "trusted" }` blocks the call while the session is suspicious unless approved. `requires = { attention = ["human-approval"] }` asks for approval on every call.
- A rule cannot depend on who the person running the session is beyond `self`; no rule limits which person may call a tool.

## Reload
`appa describe` after the edit: valid. Saving reloads the running runtime; every protected session decides its next tool call under the new policy.
