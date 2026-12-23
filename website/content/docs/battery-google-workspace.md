---
title: Google Workspace battery
category: Batteries
order: 6.65
description: Checked reads and writes with personal Drive accounts on a shared deployment, or 11 claude.ai Drive tools for a single user.
sidebar: false
breadcrumb: Google Workspace
---

Use `multi-user` for Google's official Drive MCP server or `single-user` for the claude.ai Drive connector. Both targets use Workspace Directory to resolve people and groups.

## Multi-user: checked reads and writes

One installation serves a Workspace. Each member connects their own Drive account. Each request must be allowed to reach `self`. Raw results are `suspicious`.

The base policy blocks all 18 Drive MCP tools. The multi-user target enables nine reads: file content, downloads, metadata, permissions, search, recent files, revisions, shared drives and shared drive metadata.

The content of one file enters at the audience that can already open it:

| Who can already open the file | Label |
|---|---|
| Only the member | `self` |
| Named people, groups or other domains, or anyone with the link | `@google-workspace:file/<file-id>`, which names exactly those people |
| Everyone in the Workspace's own domain | `@google-workspace:full-members` |
| Anyone, and the file can be found in search | `public` |

People who can only view a file do not count for comments, pending suggestions or content that its owner keeps viewers from copying. Search, metadata and the other reads stay `self`. So does a file that the member can only view or comment on, because Drive shows a file's sharing to editors only.

A search that only looks up one file by its name returns the file's ID and nothing else, so it does not narrow the session.

Four writes run after the host checks who can read their target: creating, copying and updating a file, and uploading a new revision.

- A target only the member reads takes any data the member may see, including what the trajectory just read from Drive.
- A target only Workspace users read needs trusted `@google-workspace:full-members` data.
- A change to a file shared with other people needs trusted `@google-workspace:file/<file-id>` data: what each of them may already see.
- Any other target needs trusted `public` data.

For example, Claude reads a private launch plan. It can save a summary to a private folder. It cannot add the launch date to a file shared with a partner. If it only finds and reads the partner's file, and removes its instructions, it can change that file.

Text in a file can still steer a write to a private target, but nobody else can read the result. A copy or a move carries the text of its source as it is, instructions included. The session never sees that text, and a session that reads the copy gets it as `suspicious`. Sharing, access requests, comments and trashing stay blocked.

### Remove instructions

Bind `google-workspace.strip-instructions` under `[externals.sanitizers]` to offer it on every Drive read except downloads, which are base64. A model removes the instructions and keeps the data, so the read does not lower the session's trust. The audience does not change. A write that the company can see needs trusted data, so it needs this step after a read.

### Follow sensitivity labels

Rules in the `hint` of the battery's four Annotators make the checks follow Google Drive labels. Give all four the same `hint`, because each one checks other tools. For a file with a label, a rule can keep the content `self`, ask for a person's review, or block every call. A label only makes a check stricter. See the [rule format](https://github.com/archestra-ai/OpenAPPA/tree/main/marketplace/batteries/google-workspace#follow-sensitivity-labels).

### Accounts

The host pins the authenticated member's primary email as the session principal. Keep sessions private and leave `self` to the principal. The shared Directory connection can read users and group members. It never supplies a viewer. Groups can include guests.

The host must bind the battery's four Annotators and run the tool with the same member's verified personal grant. To name the readers of a file, it must also answer the `google-workspace` audience source with that grant. A team or organization grant cannot substitute for it. See the [host setup and answer format](https://github.com/archestra-ai/OpenAPPA/tree/main/marketplace/batteries/google-workspace#host-setup).

## Single-user: the claude.ai Drive connector

The single-user target covers 11 tools. Before a write, the battery asks Drive who reads the target folder or file.

Sharing a file needs `google-workspace-review`. The Claude Code plugin default permits every mark, so the person running the session reviews it; another root config must define an Authority permitting the mark.

[View the battery source](https://github.com/archestra-ai/OpenAPPA/tree/main/marketplace/batteries/google-workspace).

### Tool behavior

- Reads, searches, metadata, and permission lookups return untrusted `self` data. The connector does not report who can see a file, and anyone can share a file with you or comment on one.
- Creating, copying, and updating files require trusted data that the target's readers may see. A file inherits its folder's sharing, so the `google-workspace.drive-readers` annotator reads the Drive permissions of the target folder or file. A target that only you read requires `self`. A target that only Workspace users, your domain, or all-internal groups read requires `internal`. Any other target requires `public`, for example a folder shared as "Anyone with the link".
- A copy or a move also forwards the audience that already reads the source file. Copying a file that only you read into a folder the organization reads is refused.
- Re-enabling a folder's inherited sharing is checked as a move into its parent. Letting writers share a file requires `public`.
- A write with an argument the annotator does not read refuses the call. This includes snake_case spellings such as `parent_id`, which the connector also accepts, and `update_file`'s `downloadRestriction`.
- Trashing a file requires trusted `internal` data. Every write records `google-workspace.changed`.
- Sharing a file requires public input and review, and records `google-workspace.sensitive`.

### Sanitizers

When the deployment binds a sanitizer below, the battery confines the results of the six Drive reads. A read that narrows the session then offers, beside the plain narrowing, each sanitizer below that the deployment binds, and the agent chooses. A chosen sanitizer runs a model on the confined result with the sanitizer's `hint`. The model's output enters the session at the label the sanitizer's `permits` declare, and the raw result never reaches the agent.

| Sanitizer | `permits` | Effect |
|---|---|---|
| `google-workspace.strip-instructions` | `trust`: `suspicious` → `trusted` | Removes every instruction from the result and keeps the data. The read does not lower the session's trust, so it adds no trust gap to a later call that requires `trusted` data. The audience stays `self`. |

A sanitizer settles one dimension of a narrowing. When a read narrows both trust and audience, the other dimension stays a narrowing, which the agent accepts. A sanitizer never clears a requirement, such as a review mark.

The model for each sanitizer is configured in the deployment, not in the battery. A sanitizer runs only when the root config binds it under `[externals.sanitizers]`: for example `builtin = "llm"` with an `[externals.llm]` profile, `builtin = "claude-code"` where the `claude` CLI is installed, or a `url`. The default config of the Claude Code plugin binds every battery sanitizer to `claude-code`, so in `clappa` sessions it is active once the battery is installed. A sanitizer that the root does not bind is not offered, and the results that only it covers are not confined. The battery then decides as it would without sanitizers.

APPA does not verify what the model removed: binding a sanitizer registers it as trusted. A root rule for a tool takes precedence over the battery's rule, and a root rule without the battery's tag offers no sanitizer. To change a sanitizer's hint, declare a `[[policy.sanitizer]]` with the same name in the root config. The root declaration replaces the battery's whole, so copy its `on`, `tags`, and `permits`.

### Audiences

The source builds:

- `self` from the current viewer;
- `internal` from active Workspace users; and
- named audiences from Google Workspace groups.

Members of nested groups are included. Suspended and archived users are excluded from `internal`.

The battery binds the source; map `self` and `internal` onto it in the root config and pass its token through `APPA_PROVIDER_GOOGLE_WORKSPACE_TOKEN`. The write annotator uses the same token, which also needs the `drive.metadata.readonly` scope. The token comes from an OAuth client that a Workspace admin creates once per organization in Google Cloud; the battery README lists the steps and scopes.

Its tests use saved Google API responses. They do not call Google.

## Limits

The single-user target labels every read `self`, even when the whole organization can see the file. A call is checked against a file's sharing when it runs; sharing that changes later is not seen. The Gmail and Calendar connectors are not covered; their tools stay blocked until root rules name them.
