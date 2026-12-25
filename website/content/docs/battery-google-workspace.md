---
title: Google Workspace battery
category: Batteries
order: 6.65
description: Prevents data leaks from files accessed by agents using Google Drive file permissions and sharing settings.
sidebar: false
breadcrumb: Google Workspace
---

This battery protects files in Google Drive, and the Google Docs, Sheets and Slides among them. Before each call it asks Google who can open the file. What the agent reads can go only to those people.

It works with personal and company Google accounts, through Google's official Drive, Docs, Sheets and Slides MCP servers. One battery covers all four: what the agent reads through one server decides what it can change through another. On your own computer it also covers the claude.ai Google Drive connector. It does not cover Gmail or Calendar servers.

## Credentials

Use `single-user` for one person on their own computer. It needs that person's Google login: run `python3 sign_in.py client.json` in the battery's folder.

Use `multi-user` for a deployment that serves many people. It needs at least one of these:

| Credential | Whose | What it checks | Variable |
|---|---|---|---|
| Google service account key | One for everyone | With domain-wide delegation, every file that each person can open. Without it, files that are shared with the service account's address as *Editor* | `APPA_PROVIDER_GOOGLE_WORKSPACE_DIRECTORY` |
| Google login | Each person's own | Every file that the person can open, only if no service account key is set | `APPA_PROVIDER_GOOGLE_WORKSPACE_TOKEN` |

If a service account key is set, the battery checks all files with it. A person's own login then only tells the battery which Google account they use. The key acts as that account. If the company's Directory says that the account belongs to another person, the battery blocks the call.

The service account can belong to any Google Cloud project. In a company, a Google administrator can give it domain-wide delegation. You then do not share files with it.

See the [setup steps](https://github.com/archestra-ai/OpenAPPA/tree/main/marketplace/batteries/google-workspace#credentials).

### What the key cannot check

In these cases, the battery blocks more actions:

| Case | What happens |
|---|---|
| The key has no domain-wide delegation for the person's account, and the file is not shared with the key | The agent can read it, and the content stays private to the session. The agent can write only public data to it. |
| The person has no login of their own, and the agent creates or copies a file and names no folder | Private data is blocked. To save private data, name a folder that the key can check. |
| The person has no login of their own, the key has no domain-wide delegation, and their Google address differs from their address in the deployment | The person's private files count as shared with someone else. |

A personal account belongs to no company, so domain-wide delegation does not cover it.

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

These results are always `self`:

- Searches, metadata, and every read other than the content of one file.
- A file that the person can only view or comment on. Google shows who can open a file only to people who can edit it. A service account key with domain-wide delegation asks as the owner of the file, if the owner is a colleague. The file then gets the label of its readers.

A read of the content of a file that the person cannot open is refused, and so is a change to such a file. The agent is told which argument to change.

Viewers of a file do not count as its readers for comments, open suggestions, or content that the owner stops viewers from copying. A download of a Google Doc, Sheet or other Google format can hold comments, so viewers do not count for it either.

If the battery can read the company's Directory, the readers of a file that anyone with the link can open also include every active colleague.

### Whose text a read returns

Text that somebody outside the company can have written is `suspicious`. Such text can tell the agent what to do. After the agent reads it, each change to a file is blocked, and an Authority in your root can approve it. The content of a file is `suspicious` in these cases:

- Somebody outside the company can change the file, or saved an earlier version of it.
- Somebody outside the company can comment on the file, and the read returns comments or suggestions.
- The file is a Google Sheet. A form writes the answers of strangers into cells, and a formula loads web pages. Drive tells neither.
- Google does not list who can change the file, and its owner is not the person or a colleague.

A copy of a file whose text can be an outsider's, and a change that puts such text into another file, are blocked in the same way. The person owns the result, so a later read of it does not tell who wrote the text. A copy of a Google Sheet that only the company changed passes: the copy is a Sheet, and each read of its cells is `suspicious` again.

Searches, lists and the facts about a file keep the trust of the session. Two sanitizers return a part of a spreadsheet as `trusted`. The battery binds them to its own scripts, and they need no model:

| Sanitizer | On | What stays |
|---|---|---|
| `google-workspace.cells-no-text` | `get_values` | Numbers, dates, times, and true or false |
| `google-workspace.sheet-names` | `get_spreadsheet` | The name, the ID and the size of each sheet, only where nobody outside the company can change the spreadsheet |

If your company's spreadsheets hold no text of strangers, write `spreadsheets: trusted` in the `hint` of the battery's Annotators.

## What a write needs

Before the agent creates, copies or changes a file, the battery checks who can read the target:

- A target that only the person can read needs trusted data that the person can see.
- A target that only the company can read needs trusted `@google-workspace:full-members` data.
- A change to a file that is shared with other people needs trusted `@google-workspace:file/<file-id>` data.
- Any other target needs trusted `public` data.

For example, an agent reads a private launch plan. It can save a summary in a private folder. It cannot add the launch date to a file that is shared with a partner. If it reads only the partner's file, it can change that file.

A reply to a comment is checked as a change to its file.

### Content that makes Google open an address

Some content does more than hold text: a formula that loads a page or a picture, such as `=IMPORTDATA(…)` or `=IMAGE(…)`, a picture that a document or a slide names by its address, and a web page or a table that Google converts. Google opens the address without the agent and without a person. The agent wrote the address, so all that the session holds can be in it.

| Content | Requirement |
|---|---|
| It opens an address that is fixed in the call | Trusted `public` data |
| It can also read the file that it is in, as `=IMAGE("https://…" & A1)` does | Trusted `public` data, and a file that anyone can find |

A formula can use the functions that only calculate. A function that the battery does not list counts as one that loads an address and reads the file. In a table, such as a CSV upload, a formula that loads an address counts as content that reads the file. This applies also where its address is fixed. See the [details](https://github.com/archestra-ai/OpenAPPA/tree/main/marketplace/batteries/google-workspace#content-that-makes-google-open-an-address).

### What a person decides

On Google's server, sharing a file, asking for access to one, and moving one to the trash need the `google-workspace-review` mark, which an Authority in your root permits. Sharing and asking for access also need trusted `public` data. On the claude.ai connector, sharing needs the mark and `public` data, and moving a file to the trash needs trusted `internal` data and no mark. The connector has no tool that asks for access.

## Follow sensitivity labels

The checks can follow your Google Drive labels. For each label, a rule can keep the content `self`, ask a person to review each call, or block the call. Sharing a file, asking for access to one, and moving one to the trash do not check labels. A label only makes a check stricter. Write the rules in the `hint` of the battery's seven Annotators. See the [rule format](https://github.com/archestra-ai/OpenAPPA/tree/main/marketplace/batteries/google-workspace#follow-sensitivity-labels).

## Find one file by its title

A search shows many private files, so its result stays `self`, and the agent can then not change a shared file. `google-workspace.one-file` lets it find one file by its title instead. The battery binds it to its own script. It needs no model and no setting. A search for one full title offers it beside the plain result, and the agent chooses.

| Sanitizer | `permits` | Effect |
|---|---|---|
| `google-workspace.one-file` | `audience`: `self` → `public` | Reduces a search for one full title, `title = 'Full title'`, to the ID of the file with exactly that title. Upper and lower case count. Google also finds files whose titles only start with these words, and the script leaves them out. Other searches cannot use it, also one for a part of a title, because their answers tell what private files say. The search then does not limit who can read what the agent writes later. It looks at one page of results and only at files that the person has opened. The result has no ID if none of these files has the title, or if more than one does. A file that the person never opened, or one on a later page, does not count, also if it has the same title. |

A root rule for a tool takes precedence over the battery's rule, and a root rule without the battery's tag offers no sanitizer. To change the sanitizer's hint, declare a `[[policy.sanitizer]]` with the same name in the root config. The root declaration replaces the battery's whole, so copy its `on`, `tags`, and `permits`.

## Limits

- A search that lists several files keeps the session `self`. To change a shared file, the agent must find it by its exact, full title.
- A copy or a change of a file returns its title and a part of its text. The session gets them for the readers of the file, and as `trusted`: a few words of an outsider can reach the agent in this way.
- The scripts read no cell of a spreadsheet. A formula that another person wrote there can load an address, and it also reads what the agent writes later.
- Only the people who can comment now count for comments and suggestions. A comment stays in a file after its author loses access.
- An agent can test whether the person has a file with a given title.
- For a file that anyone with the link can open, the ID is enough to open the file. After `google-workspace.one-file`, the agent can write that ID where other people read.
- Google keeps a new file private to its owner, and the battery counts on that. If your company's administrator opens each new file to the whole company, write `new files: company` in the `hint` of the battery's Annotators. A new file then needs data that the whole company may see.
- In a deployment for many people, the Google account that a person connects counts as that person, also when it is not their work account. An agent can then save private work data there. To allow only work accounts, set your Google sign-in app to *Internal*.
- Sharing that changes after a check does not affect that check.

[View the battery source](https://github.com/archestra-ai/OpenAPPA/tree/main/marketplace/batteries/google-workspace).
