---
title: Google Workspace battery
category: Batteries
order: 6.65
description: Prevents data leaks from files accessed by agents using Google Drive file permissions and sharing settings.
sidebar: false
breadcrumb: Google Workspace
---

This battery protects Google Drive and Google Docs. Before each call it asks Google who can open the file. What the agent reads can go only to those people.

It works with personal and company Google accounts, through Google's official Drive and Docs MCP servers. On your own computer it also covers the claude.ai Google Drive connector. It does not cover Google Sheets, Slides, Gmail or Calendar servers.

Connect both servers with the same Google account. What the agent reads through one server also decides what it can write through the other.

## Credentials

Use `single-user` for one person on their own computer. It needs that person's Google login: run `python3 sign_in.py client.json` in the battery's folder.

Use `multi-user` for a deployment that serves many people. It needs at least one of these:

| Credential | Whose | What it checks | Variable |
|---|---|---|---|
| Google login | Each person's own | Every file that the person can open | `APPA_PROVIDER_GOOGLE_WORKSPACE_TOKEN` |
| Google service account key | One for everyone | Files that are shared with the service account's address as *Editor* | `APPA_PROVIDER_GOOGLE_WORKSPACE_DIRECTORY` |

If a person has their own login, the battery uses it. The key serves everyone else.

The service account can belong to any Google Cloud project. In a company, a Google administrator can give it domain-wide delegation. It then checks everyone's files, and you do not share files with it.

See the [setup steps](https://github.com/archestra-ai/OpenAPPA/tree/main/marketplace/batteries/google-workspace#credentials).

### With only the shared key

When a person has no login of their own, the battery blocks more actions:

| Case | What happens |
|---|---|
| The file is not shared with the key | The agent can read it, and the content stays private to the session. The agent can write only public data to it. |
| The agent creates or copies a file and names no folder | Private data is blocked. To save private data, name a folder that is shared with the key. |
| The person's Google address differs from their address in the deployment | The person's private files count as shared with someone else. |

With domain-wide delegation, only the second case applies.

### Colleagues

The battery recognizes colleagues only if it can read the company's Google Directory. Without that access, colleagues count as outsiders. A personal account does not need it.

## What a read returns

The content of a file gets the label of the people who can already open it:

| Who can already open the file | Label |
|---|---|
| Only the person | `self` |
| Named people, groups or other domains, or anyone with the link | `@google-workspace:file/<file-id>`, which names exactly those people |
| Everyone in the company's domain | `@google-workspace:full-members` |
| Anyone, and the file can be found in search | `public` |

Each result is `suspicious`, because anyone can share a file with the person.

These results are always `self`:

- Searches, metadata, and every read other than the content of one file.
- A file that the person can only view or comment on. Google shows who can open a file only to people who can edit it.

Viewers of a file do not count as its readers for comments, open suggestions, or content that the owner stops viewers from copying. A download of a Google Doc, Sheet or other Google format can hold comments, so viewers do not count for it either.

If the battery can read the company's Directory, the readers of a file that anyone with the link can open also include every active colleague.

## What a write needs

Before the agent creates, copies or changes a file, the battery checks who can read the target:

- A target that only the person can read accepts any data that the person can see.
- A target that only the company can read needs trusted `@google-workspace:full-members` data.
- A change to a file that is shared with other people needs trusted `@google-workspace:file/<file-id>` data.
- Any other target needs trusted `public` data.

For example, an agent reads a private launch plan. It can save a summary in a private folder. It cannot add the launch date to a file that is shared with a partner. If it reads only the partner's file and removes its instructions, it can change that file.

A copy or a move keeps all the text of its source, also any instructions in it. A session that reads the copy gets it as `suspicious`.

Some changes to a Google Doc reach further than its readers:

- An image needs trusted `public` data, because Google fetches it from an address that the agent gives. A mention of a person needs the same.
- An accepted suggestion counts as private or company data if somebody can only view the document. Viewers did not see it before.
- A smart link to another file works only in a document that the person alone can read, because it can show that file's title.
- The battery refuses comments, and each kind of change that it does not know.

On Google's servers, the battery blocks sharing, access requests, comments and moving files to the trash. On the claude.ai connector, sharing a file needs public data and the `google-workspace-review` mark.

## Follow sensitivity labels

The checks can follow your Google Drive labels. For each label, a rule can keep the content `self`, ask a person to review each call, or block the call. On the claude.ai connector, sharing a file and moving it to the trash do not check labels. A label only makes a check stricter. Write the rules in the `hint` of the battery's five Annotators. See the [rule format](https://github.com/archestra-ai/OpenAPPA/tree/main/marketplace/batteries/google-workspace#follow-sensitivity-labels).

## Sanitizers

The battery binds `google-workspace.one-file` to its own script. It needs no model and no setting. The deployment binds `google-workspace.strip-instructions`.

When a sanitizer below is bound, the battery confines the results of the Drive and Docs reads. A read that narrows the session then offers, beside the plain narrowing, each bound sanitizer that applies to the tool, and the agent chooses. `google-workspace.strip-instructions` runs a model on the confined result with the sanitizer's `hint`. The output of a sanitizer enters the session at the label the sanitizer's `permits` declare, and the raw result never reaches the agent.

| Sanitizer | `permits` | Effect |
|---|---|---|
| `google-workspace.strip-instructions` | `trust`: `suspicious` → `trusted` | Removes every instruction from the result and keeps the data. The read does not lower the session's trust, so it adds no trust gap to a later call that requires `trusted` data. The audience does not change. It does not apply to a download through Google's server, which is not text. |
| `google-workspace.one-file` | `audience`: `self` → `public` | Reduces a search for one full title, `title = 'Full title'`, to the ID of the file with exactly that title. Upper and lower case count. Google also finds files whose titles only start with these words, and the script leaves them out. Other searches cannot use it, also one for a part of a title, because their answers tell what private files say. The search then does not limit who can read what the agent writes later. It looks at one page of results and only at files that the person has opened. The result has no ID if none of these files has the title, or if more than one does. A file that the person never opened, or one on a later page, does not count, also if it has the same title. |

A sanitizer settles one dimension of a narrowing. When a read narrows both trust and audience, the agent accepts the other dimension or applies the other sanitizer to the result. A sanitizer never clears a requirement, such as a review mark.

The model is configured in the deployment, not in the battery. `google-workspace.strip-instructions` runs only when the root config binds it under `[externals.sanitizers]`: for example `builtin = "llm"` with an `[externals.llm]` profile, `builtin = "claude-code"` where the `claude` CLI is installed, or a `url`. The default config of the Claude Code plugin binds every battery sanitizer to `claude-code`, so in `clappa` sessions it is active once the battery is installed. A sanitizer that the root does not bind is not offered, and the results that only it covers are not confined. The battery then decides as it would without sanitizers.

APPA does not verify what the model removed: binding a sanitizer registers it as trusted. A root rule for a tool takes precedence over the battery's rule, and a root rule without the battery's tag offers no sanitizer. To change a sanitizer's hint, declare a `[[policy.sanitizer]]` with the same name in the root config. The root declaration replaces the battery's whole, so copy its `on`, `tags`, and `permits`.

## Limits

- A search that lists several files keeps the session `self`. To change a shared file, the agent must find it by its exact, full title.
- A copy or a change of a file returns its title and a part of its text. The session gets them as it gets a read of the file.
- An agent can test whether the person has a file with a given title.
- For a file that anyone with the link can open, the ID is enough to open the file. After `google-workspace.one-file`, the agent can write that ID where other people read.
- In a company account, an agent can save private data to an existing private file, but not to a new file. Google can open each new file to the whole company. If your company keeps new files private, write `new files: private` in the `hint` of the battery's Annotators.
- In a deployment for many people, the Google account that a person connects counts as that person, also when it is not their work account. An agent can then save private work data there. To allow only work accounts, set your Google sign-in app to *Internal*.
- Sharing that changes after a check does not affect that check.

[View the battery source](https://github.com/archestra-ai/OpenAPPA/tree/main/marketplace/batteries/google-workspace).
