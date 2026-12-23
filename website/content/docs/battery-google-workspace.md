---
title: Google Workspace battery
category: Batteries
order: 6.65
description: Checks who can open each Google Drive file, with a person's own Google login or one shared key, for personal and company accounts.
sidebar: false
breadcrumb: Google Workspace
---

This battery checks Google Drive files for an agent. It does not cover the Docs, Sheets, Slides, Gmail and Calendar servers. Their tools stay blocked until root rules name them. Before each call it asks Google who can open the file. What the agent reads can then go only to those people.

It works with personal Google accounts and company accounts. Use `single-user` for one person at their own computer. Use `multi-user` for a deployment that serves many people. Both cover Google's official Drive MCP server, and `single-user` also covers the claude.ai Google Drive connector.

## Credentials

| Variable | Whose | Use |
|---|---|---|
| `APPA_PROVIDER_GOOGLE_WORKSPACE_TOKEN` | Each person's own | Checks that person's files |
| `APPA_PROVIDER_GOOGLE_WORKSPACE_DIRECTORY` | One for everyone | Checks files for people without a login, and reads who works at a company |

For one person, `python3 sign_in.py client.json` signs in with a browser and keeps the read-only sign-in in the system's password store.

A shared deployment needs at least one of the two. A person's own login is used first when it is set, and lets the battery do more. The key for everyone is the JSON key of a service account, from any Google Cloud project. It checks the files that are shared with its address as *Editor*. In a company, an administrator can let it act as each person instead, and then nobody shares files with it.

### With only the shared key

Without a person's own login, the battery knows less, so it is stricter:

- **Files that the key cannot see.** A file that is not shared with the key's address stays private to the session when the agent reads it. The agent can change that file only with public data.
- **New files.** The battery does not know whose Drive a new file goes to. To save private data, the agent names a folder that is shared with the key. Without a folder, the new file takes only data that the whole company, or everyone, can read.
- **Another address.** The key knows people by their address in the deployment. If someone uses a Google account with another address, their private files count as shared with that account.

If a company lets the key act as each person, only the limit on new files applies.

### Colleagues

Without access to a company's Directory, colleagues count as outsiders. See the [setup steps](https://github.com/archestra-ai/OpenAPPA/tree/main/marketplace/batteries/google-workspace#credentials).

## What a read returns

The content of one file enters at the audience that can already open it:

| Who can already open the file | Label |
|---|---|
| Only the person | `self` |
| Named people, groups or other domains, or anyone with the link | `@google-workspace:file/<file-id>`, which names exactly those people |
| Everyone in the company's domain | `@google-workspace:full-members` |
| Anyone, and the file can be found in search | `public` |

Each result is `suspicious`, because anyone can share a file with the person. Searches, metadata and the other reads stay `self`. So does a file that the person can only view or comment on, because Google shows a file's sharing only to people who can change it.

People who can only view a file do not count for comments, open suggestions, or content that its owner keeps viewers from copying.

## What a write needs

Before the agent creates, copies or changes a file, the battery checks who can read the target:

- A target that only the person can read takes any data that the person can see.
- A target that only the company can read needs trusted `@google-workspace:full-members` data.
- A change to a file that is shared with other people needs trusted `@google-workspace:file/<file-id>` data.
- Any other target needs trusted `public` data.

For example, an agent reads a private launch plan. It can save a summary in a private folder. It cannot add the launch date to a file that is shared with a partner. If it reads only the partner's file and removes its instructions, it can change that file.

A copy or a move carries the text of its source as it is, instructions included. A session that reads the copy gets it as `suspicious`.

On Google's server, sharing, access requests, comments and trashing stay blocked. On the claude.ai connector, sharing a file needs public data and the `google-workspace-review` mark.

## Follow sensitivity labels

Rules in the `hint` of the battery's four Annotators make the checks follow Google Drive labels. For a file with a label, a rule can keep the content `self`, ask for a person's review, or block every call. A label only makes a check stricter. See the [rule format](https://github.com/archestra-ai/OpenAPPA/tree/main/marketplace/batteries/google-workspace#follow-sensitivity-labels).

## Sanitizers

When the deployment binds a sanitizer below, the battery confines the results of the Drive reads. A read that narrows the session then offers, beside the plain narrowing, each sanitizer below that the deployment binds, and the agent chooses. A chosen sanitizer runs a model on the confined result with the sanitizer's `hint`. The model's output enters the session at the label the sanitizer's `permits` declare, and the raw result never reaches the agent.

| Sanitizer | `permits` | Effect |
|---|---|---|
| `google-workspace.strip-instructions` | `trust`: `suspicious` → `trusted` | Removes every instruction from the result and keeps the data. The read does not lower the session's trust, so it adds no trust gap to a later call that requires `trusted` data. The audience does not change. |

A sanitizer settles one dimension of a narrowing. When a read narrows both trust and audience, the other dimension stays a narrowing, which the agent accepts. A sanitizer never clears a requirement, such as a review mark.

The model for each sanitizer is configured in the deployment, not in the battery. A sanitizer runs only when the root config binds it under `[externals.sanitizers]`: for example `builtin = "llm"` with an `[externals.llm]` profile, `builtin = "claude-code"` where the `claude` CLI is installed, or a `url`. The default config of the Claude Code plugin binds every battery sanitizer to `claude-code`, so in `clappa` sessions it is active once the battery is installed. A sanitizer that the root does not bind is not offered, and the results that only it covers are not confined. The battery then decides as it would without sanitizers.

APPA does not verify what the model removed: binding a sanitizer registers it as trusted. A root rule for a tool takes precedence over the battery's rule, and a root rule without the battery's tag offers no sanitizer. To change a sanitizer's hint, declare a `[[policy.sanitizer]]` with the same name in the root config. The root declaration replaces the battery's whole, so copy its `on`, `tags`, and `permits`.

## Limits

A search narrows the session to `self`, so the agent can then write only where the person alone can read. The battery does not see sharing that changes after a check.

[View the battery source](https://github.com/archestra-ai/OpenAPPA/tree/main/marketplace/batteries/google-workspace).
