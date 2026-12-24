# Google Workspace battery

This battery protects Google Drive. Before each call it asks Google who can open
the file. What the agent reads can go only to those people.

It works with personal and company Google accounts.

| Target | Use | Whose login |
|---|---|---|
| `single-user` | One person at their own computer | Their own |
| `multi-user` | One deployment for many people | One key for everyone, or each person's own |

Both targets cover Google's Drive MCP server,
`https://drivemcp.googleapis.com/mcp/v1`. `single-user` also covers the
claude.ai Google Drive connector.

## Credentials

| Variable | Whose | Use |
|---|---|---|
| `APPA_PROVIDER_GOOGLE_WORKSPACE_DIRECTORY` | One for everyone | Checks everyone's files, and recognizes colleagues |
| `APPA_PROVIDER_GOOGLE_WORKSPACE_TOKEN` | Each person's own | Says which Google account is theirs. Without a service account key, it also checks that person's files |

`single-user` uses your own Google login. `multi-user` needs at least one of the
two. If a service account key is set, the battery checks all files with it. A
person's own login checks files only if there is no such key.

With neither, `multi-user` refuses each call. `single-user` keeps each read
private and refuses each write.

The battery knows who works at a company only if one of them can read its
Directory. Otherwise it counts colleagues as outsiders. A personal account has
no company, so it needs no Directory.

### Your own Google login

1. In a Google Cloud project, enable the Google Drive API and the Google
   Docs API.
2. Configure the consent screen. For a personal account, select *External* and
   add yourself as a test user. For a company account, select *Internal*.
3. Create an OAuth client of the type *Desktop app* and download its JSON.
4. In the battery's folder, run:

   ```sh
   python3 sign_in.py client.json
   ```

5. In the browser, sign in with the account that your Drive tools use.

Access is read-only. `sign_in.py` saves the login in the password store of the
system: the Keychain on macOS, the Secret Service on Linux. On another system,
use `gcloud auth application-default login` with the `drive.readonly` scope, or
set the variable.

- Google ends the login of an *External* app in *Testing* after 7 days.
  Publish the app to prevent this.
- For a company account, `sign_in.py client.json --company` also reads the
  Directory. Google can require an administrator's account for this.
- `sign_in.py --forget` removes the login.

### Many people

**Each person's own Google login.** The runtime gives it only to the checks of that
person's sessions. The value is one of these:

- An access token with the `drive.readonly` scope. A host that refreshes tokens
  can supply this.
- The JSON of a login with a refresh token (`"type": "authorized_user"`).

A person can use a personal account whose address is not their work address.
With a Directory, a company account must be the person's own.

**Google service account key.** The value is the JSON key of a service account. Any
Google Cloud project can create it, also the project of a personal account.
Enable the Google Drive API and the Google Docs API in that project. The key
works in one of two ways. The battery tries the first, and Google's answer
decides:

| | It acts as each person | It acts as itself |
|---|---|---|
| Set up by | An administrator of the company's Google Workspace, with domain-wide delegation of `drive.readonly` | Anyone: share files or folders with the service account's address, as *Editor* |
| Works for | Accounts of that company | Any account, also a personal one |
| Checks | Each file that the person can open | Each file that is shared with it |

The service account's address is not counted as a reader. As *Viewer* it cannot
see who else can open a file. A file that it cannot check stays `self` when it
is read, and needs `public` data when it is written.

The key checks files for the Google account that the person connected. The
person's own login tells the battery which account that is, and does nothing
else. If the
company's Directory says that the account belongs to another person, the battery
blocks the call.

If a person has no login of their own, or Google refuses it, the key checks files
for their address in the deployment. The battery then does not know which account the
Drive tools use:

- It can be one that several people share. A new file or a copy without a named
  folder therefore needs `@google-workspace:full-members` data, or `public` data
  without a Directory. To save private data, name a folder that the key can
  check.
- If the key acts as itself and the person's Google address is another one, their
  private files count as shared with that account. Such a file enters as
  `@google-workspace:file/<file-id>`.

To let the key read a company's Directory, delegate
`admin.directory.user.readonly` and `admin.directory.group.member.readonly` too.
Add a `subject` to its JSON: the administrator that it acts as for this.

A key that is not a service account, such as an access token, reads only the
Directory. Each person's own login then checks their files.

A host can also answer the checks itself. Bind all four Annotators in the root,
each with a `url`. The root's binding replaces the battery's, and the host gets
none of the battery's credentials. If it answers
`@google-workspace:file/<file-id>` or `@google-workspace:full-members`, the
battery still lists those people, and needs its own credentials for that.

Add `except_tags = ["google-workspace"]` to each Authority that can waive
audience requirements. If your deployment gives the server another name, map it:

```toml
include = ["batteries/google-workspace/appa.toml"]
[policy]
version = 2
[aliases.mcp]
google-workspace = ["drive"]
```

## What a read returns

`read_file_content` and `download_file_content` enter at the audience that can
already open the file:

| Who can already open the file | Label |
|---|---|
| Only the person | `self` |
| Named people, groups or other domains | `@google-workspace:file/<file-id>` |
| Anyone with the link | `@google-workspace:file/<file-id>` |
| Everyone in the company's domain | `@google-workspace:full-members` |
| Anyone, and the file can be found in search | `public` |

`@google-workspace:file/<file-id>` names exactly the people who can open that
file. A link, and a group or a domain outside the company, count as one reader,
because Google does not say who is behind them. With a Directory, the readers of
a file that anyone with the link can open also include every active colleague.

Each result is `suspicious`, because anyone can share a file with the person.

These results stay `self`:

- Searches, metadata and the other reads. They mix many files, and they hold
  facts about the person.
- An earlier revision, which only editors can open.
- A shortcut, because its sharing is not that of the file it opens.
- A file that the person can only view or comment on. Google shows a file's
  sharing only to people who can change it.

People who can only view a file do not count for what they do not see:

- Comments, with `includeComments`.
- A download of a Google Doc, Sheet or other Google format. Google converts the
  file, and the result can hold its comments.
- Suggestions in a Google Doc. The script looks for open suggestions through
  the Docs API. If it cannot look, it assumes that there are some.
- Content whose owner turned off download, print and copy for viewers.

Such content is `@google-workspace:full-members` if the whole company can see
it, and `self` if not.

## What a write needs

The checked writes are `create_file`, `copy_file`, `update_file` and
`upload_file_revision`.

| Who can read the target | Requirement |
|---|---|
| Only the person | `self` |
| Everyone in the company's domain | trusted `@google-workspace:full-members` data |
| Other people, for a change to a file that stays in its folder | trusted `@google-workspace:file/<file-id>` data |
| Only colleagues, for a new file, a copy or a move | trusted `@google-workspace:full-members` data |
| Anyone else, or people that Google does not list | trusted `public` data |

For example, an agent reads a private plan. It can save a summary in a private
folder. It cannot add the plan's date to a file that is shared with a partner.
If the agent reads only the partner's file and removes its instructions, it can
change that file.

- A target that only the person can read takes untrusted data. Text in a file
  can steer such a write, but no other person can read the result.
- A copy and a move also forward the audience of the source file.
- The trust check does not cover the text that a copy or a move carries. The
  session does not see that text. A session that reads the copy gets it as
  `suspicious`.
- An argument that the script does not know refuses the write. It could change
  who can read the file.
- `writersCanShare` needs `public` data, because each writer can then share the
  file with anyone.

A company can open each new file to all its people, and Google's server cannot
turn this off for one file. For a company account, a new file therefore needs
`@google-workspace:full-members` data. If your company keeps new files private,
write `new files: private` as one line of the `hint` (see
[Follow sensitivity labels](#follow-sensitivity-labels)).

On Google's server, sharing, access requests, comments and trashing stay
blocked. On the claude.ai connector:

- `trash_file` needs trusted `internal` data. A trashed file can be restored.
- `share_file` needs `public` data and the `google-workspace-review` mark. It
  records `google-workspace.sensitive`. The default policy of the Claude Code
  plugin lets a person permit each mark. Another root must permit it:

  ```toml
  [[policy.authority]]
  name = "google-workspace-operator"
  hint = "Review who gets access to the file."
  permits = { trust_below = "trusted", attention = ["google-workspace-review"] }

  [externals.authorities.google-workspace-operator]
  builtin = "hitl"
  ```

## Follow sensitivity labels

Repeat all four Annotators of the target's policy in the root, and add the same
`hint` to each, with one rule on each line. Each Annotator checks other tools
and sees only its own `hint`, so rules on one of them leave the others open.
For `review` rules, also add `google-workspace-review` to the `marks` of each,
and have an Authority permit it. Copy the other fields as they are. This is the
one that checks the content of a file:

```toml
[[policy.annotator]]
name = "google-workspace.file-readers"
ranks = ["trusted"]
audiences = ["self", "@google-workspace:full-members", "@google-workspace:file/$fileId"]
effects = ["google-workspace.changed"]
marks = ["blocked", "google-workspace-review"]
hint = """
label <label ID>/<choice ID>: self
label <label ID>/<other choice ID>: review
label <other label ID>: blocked
"""
```

| Rule | Effect on a file with that label |
|---|---|
| `company` | The content stays in the Workspace: a public file counts as a company file, and a file with named readers as `self`. |
| `self` | The content stays `self`, even when the company can open the file. |
| `review` | As `self`, and each call needs `google-workspace-review`. |
| `blocked` | Every checked call that names the file is refused. |

- `share_file` and `trash_file` of the claude.ai connector do not check labels.
  They need the data and the mark that
  [What a write needs](#what-a-write-needs) gives.
- With a label rule, a call that names a file is refused if it has an argument
  that the script does not know. It could name another file.
- A label only makes a check stricter. The strictest matching rule applies.
- A rule without a choice ID matches every use of the label.
- If Drive does not let the member read the labels on one of the Workspace's
  own files, every rule applies to that file.
- A file that another company owns has that company's labels. It stays `self`
  if its labels cannot be read.
- A shortcut does not show the labels of the file it opens, so every rule
  applies to it.
- With a `review` or `blocked` rule, a search must set
  `excludeContentSnippets`. The titles of labelled files still appear, and a
  search for a word still shows which labelled files contain it.
- A hint can have 512 characters.

To find the IDs, call `get_file_metadata` with `includeRichMetadata` on a file
that has the label.

## Audiences

`audience-source.py` answers these selectors:

- `google-workspace:viewer`: the person who signed in. Feeds `self`. Only in
  `single-user`: a shared deployment says who each session acts for.
- `google-workspace:full-members`: each active user of the company. Feeds
  `internal`. It needs the Directory.
- `google-workspace:group/<group-address>`: one group with its nested groups.
  Outside members of the group belong to it. It needs the Directory.
- `google-workspace:file/<file-id>`: the people who can open one file.

Map them in the root:

```toml
[policy.audience]
self = ["google-workspace:viewer"]
internal = ["google-workspace:full-members"]
```

Without the Directory, leave out `internal`.

## Sanitizers

The battery binds `google-workspace.one-file` to its own script. It needs no model and no setting. The deployment binds `google-workspace.strip-instructions`.

When a sanitizer below is bound, the battery confines the results of the Drive reads. A read that narrows the session then offers, beside the plain narrowing, each bound sanitizer that applies to the tool, and the agent chooses. `google-workspace.strip-instructions` runs a model on the confined result with the sanitizer's `hint`. The output of a sanitizer enters the session at the label the sanitizer's `permits` declare, and the raw result never reaches the agent.

| Sanitizer | `permits` | Effect |
|---|---|---|
| `google-workspace.strip-instructions` | `trust`: `suspicious` → `trusted` | Removes every instruction from the result and keeps the data. The read does not lower the session's trust, so it adds no trust gap to a later call that requires `trusted` data. The audience does not change. It does not apply to a download through Google's server, which is not text. |
| `google-workspace.one-file` | `audience`: `self` → `public` | Reduces a search for one full title, `title = 'Full title'`, to the ID of the file with exactly that title. Upper and lower case count. Google also finds files whose titles only start with these words, and the script leaves them out. Other searches cannot use it, also one for a part of a title, because their answers tell what private files say. The search then does not limit who can read what the agent writes later. It looks at one page of results and only at files that the person has opened. The search cannot set `orderBy`, `pageToken`, or a `pageSize` below 100. The result has no ID if none of these files has the title, or if more than one does. A file that the person never opened, or one on a later page, does not count, also if it has the same title. |

A sanitizer settles one dimension of a narrowing. When a read narrows both trust and audience, the agent accepts the other dimension or applies the other sanitizer to the result. A sanitizer never clears a requirement, such as a review mark.

The model is configured in the deployment, not in the battery. `google-workspace.strip-instructions` runs only when the root config binds it under `[externals.sanitizers]`: for example `builtin = "llm"` with an `[externals.llm]` profile, `builtin = "claude-code"` where the `claude` CLI is installed, or a `url`. The default config of the Claude Code plugin binds every battery sanitizer to `claude-code`, so in `clappa` sessions it is active once the battery is installed. A sanitizer that the root does not bind is not offered, and the results that only it covers are not confined. The battery then decides as it would without sanitizers.

APPA does not verify what the model removed: binding a sanitizer registers it as trusted. A root rule for a tool takes precedence over the battery's rule, and a root rule without the battery's tag offers no sanitizer. To change a sanitizer's hint, declare a `[[policy.sanitizer]]` with the same name in the root config. The root declaration replaces the battery's whole, so copy its `on`, `tags`, and `permits`.

## Limits

- The scripts check a file when the call is annotated. They do not see sharing
  that changes later.
- If Google stops listing a file's readers to the person during a session, the
  session can go on. It can then write only public data into that file.
- In a deployment for many people, the Google account that a person connects
  counts as that person, also when it is not their work account. An agent can
  then save private work data there. To allow only work accounts, set your
  Google sign-in app to *Internal*.
- A search narrows the session to `self`, unless the agent uses
  `google-workspace.one-file`.
- A copy or a change of a file returns its title and a part of its text. The
  session gets them as it gets a read of the file.
- An agent can test whether the person has a file with a given title. If it makes
  enough files to fill a page of results, it can also test how a title starts.
- For a file that anyone with the link can open, the ID is enough to open the
  file. After `google-workspace.one-file`, the agent can write that ID where
  other people read.
- The battery does not cover Docs, Sheets, Slides, Gmail and Calendar servers.
  Their tools stay blocked until a root rule names them.
- A company with many users needs a larger `externals.timeout_ms` and
  `externals.max_body_bytes`, because `full-members` lists each account.

## Tests

The tests use a stand-in for Google. They need no network and no credential.

```sh
python3 -m unittest discover -s marketplace/batteries/google-workspace -p 'test_*.py'
cargo test --locked -p appa --test integration -- marketplace:: google_workspace_policy::
```
