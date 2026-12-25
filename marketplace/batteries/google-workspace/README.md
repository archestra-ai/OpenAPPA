# Google Workspace battery

This battery protects files in Google Drive, and the Google Docs, Sheets and
Slides among them. Before each call it asks Google who can open
the file. What the agent reads can go only to those people.

It works with personal and company Google accounts.

| Target | Use | Whose login |
|---|---|---|
| `single-user` | One person at their own computer | Their own |
| `multi-user` | One deployment for many people | One key for everyone, or each person's own |

Both targets cover four of Google's MCP servers. Use the ones you need:

| Server | URL |
|---|---|
| Drive | `https://drivemcp.googleapis.com/mcp/v1` |
| Docs | `https://docsmcp.googleapis.com/mcp/v1` |
| Sheets | `https://sheetsmcp.googleapis.com/mcp/v1` |
| Slides | `https://slidesmcp.googleapis.com/mcp/v1` |

The ID of a document, a spreadsheet or a presentation is its ID in Drive, so one
check serves all four. What the agent reads through one server decides what it
can change through another. `single-user` also covers the claude.ai Google Drive
connector.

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
else. If the company's Directory says that the account belongs to another
person, the battery blocks the call.

If a person has no login of their own, or Google refuses it, the key checks
files for their address in the deployment. The battery then does not know which
account the Drive tools use:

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

A host can also answer the checks itself. Bind all seven Annotators in the root,
each with a `url`. The root's binding replaces the battery's, and the host gets
none of the battery's credentials. If it answers
`@google-workspace:file/<file-id>` or `@google-workspace:full-members`, the
battery still lists those people, and needs its own credentials for that.

Name your deployment's servers in one alias:

```toml
include = ["batteries/google-workspace/appa.toml"]
[policy]
version = 2
[aliases.mcp]
google-workspace = ["drive", "docs", "sheets", "slides"]
```

## Who can approve a blocked call

An Authority in your root can approve sharing that these checks block, as for
every other tool. Each rule has the tag `google-workspace` and the tag of its
server: `google-drive`, `google-docs`, `google-sheets` or `google-slides`. Use
them to choose the calls that an Authority covers. For example, a person can
approve every call but those to Google Docs:

```toml
[[policy.authority]]
name = "human-approval"
except_tags = ["google-docs"]
permits = { trust_below = "trusted", audience_missing = ["public"] }

[externals.authorities.human-approval]
builtin = "hitl"
```

## What a read returns

These reads enter at the audience that can already open the file:

- Drive: `read_file_content` and `download_file_content`
- Docs: `read_doc`
- Sheets: `get_values` and `get_spreadsheet`
- Slides: `read_presentation`, `read_slide_page` and `read_slide_page_thumbnail`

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

### Whose text a read returns

Text that somebody outside the company can have written is `suspicious`. Such
text can tell the agent what to do. After the agent reads it, each change to a
file is blocked, and an Authority in your root can approve it. A read of the
content of one file is `suspicious` in these cases:

| Case | Why |
|---|---|
| Somebody outside the company can change the file | They write its text |
| Somebody outside the company can comment, and the read returns comments or suggestions | They wrote those |
| Google lists who can change the file, and somebody outside the company saved an earlier version, or Drive does not list the versions | A part of the text is theirs |
| The file is a Google Sheet | A form writes the answers of strangers into cells, and a formula loads web pages. Drive tells neither |
| Google does not list who can change the file, and its owner is not the person or a colleague | Nobody knows who wrote it. For such a file the owner alone decides: the script cannot see its other editors or its versions |
| Google does not list who can change the file, and the read returns comments, or suggestions that the person can see | Nobody knows who can comment |
| An earlier revision | Anybody wrote it who could change the file then |
| The read has an argument that the script does not know, or the person has not signed in yet | Nobody looked at who wrote the text |

- A colleague is an active user of the company's Directory. Without a
  Directory, a colleague counts as an outsider.
- A search, a list and the facts about a file keep the trust of the session.
- A copy of a file sends its text on, and so does a change that puts the
  content of another file into this one: slides, a chart, a link that shows a
  title, or an accepted suggestion. The person owns the result, so a later read
  of it does not tell who wrote that text. Where the text can be an outsider's,
  the call forwards it as `suspicious`, and is blocked as a change after such a
  read is. A chart shows the text of cells, so a chart from a Google Sheet
  counts. A chart that is refreshed counts also with `spreadsheets: trusted`,
  because the call does not name its spreadsheet. A copy of a Google Sheet that
  only the company changed passes: the copy is a Sheet, and each read of its
  cells is `suspicious` again. A copy carries no comments.
- Two sanitizers return a part of a spreadsheet as `trusted`. The battery binds
  them to its own scripts, and they need no model. The agent chooses between the
  whole result and the reduced one.

| Sanitizer | On | What stays |
|---|---|---|
| `google-workspace.cells-no-text` | `get_values` | Numbers, dates, times, and true or false. Each other cell becomes empty, and the name of the sheet is removed |
| `google-workspace.sheet-names` | `get_spreadsheet` | The ID of the spreadsheet, and the name, the ID and the size of each sheet. Only where nobody outside the company can change the spreadsheet, or did |

- If your company's spreadsheets hold no text of strangers, write
  `spreadsheets: trusted` as one line of the `hint` (see
  [Follow sensitivity labels](#follow-sensitivity-labels)). The cells of a
  spreadsheet then count as the text of the people who can change it.
- A root that repeats an Annotator with `ranks = ["trusted"]` keeps the earlier
  behaviour for its tools: no read lowers trust, and a file that only the
  person can read takes untrusted data. Add `suspicious` to the `ranks` to get
  these rules.

A read of the content of a file that the person cannot open is refused, and so
is a change to such a file. The agent is told which argument to change, and the
session stays as it was. This applies to the file that the call reads or
changes, not to a folder or to another file that it names. It does not apply
where a service account key acts as itself: it sees only the files that are
shared with it.

These results stay `self`:

- Searches, metadata and the other reads. They mix many files, and they hold
  facts about the person.
- An earlier revision, which only editors can open.
- A shortcut, because its sharing is not that of the file it opens.
- A file that the person can only view or comment on. Google shows a file's
  sharing only to people who can change it. A service account key that acts as
  each person asks as the owner of the file, if the owner is a colleague. The
  file then gets the label of its readers.

People who can only view a file do not count for what they do not see:

- Comments, with `includeComments` or `commentsIncluded`.
- A download of a Google Doc, Sheet or other Google format. Google converts the
  file, and the result can hold its comments.
- Suggestions in a Google Doc. The script looks for open suggestions through
  the Docs API. If it cannot look, it assumes that there are some. `read_doc`
  with `suggestionsViewMode` set to `PREVIEW_WITHOUT_SUGGESTIONS` shows none.
- Content whose owner turned off download, print and copy for viewers.

Such content is `@google-workspace:full-members` if the whole company can see
it, and `self` if not.

## What a write needs

The checked writes are:

- Drive: `create_file`, `copy_file`, `update_file`, `upload_file_revision`,
  `add_comment_reply` and `resolve_comment_thread`
- Docs: `update_doc`
- Sheets: `update_spreadsheet`, `update_values`, `update_formulas`,
  `append_values`, `batch_clear_values`, `insert_dimension` and
  `copy_sheet_to_another_spreadsheet`
- Slides: `update_presentation`

| Who can read the target | Requirement |
|---|---|
| Only the person | trusted `self` data |
| Everyone in the company's domain | trusted `@google-workspace:full-members` data |
| Other people, for a change to a file that stays in its folder | trusted `@google-workspace:file/<file-id>` data |
| Only colleagues, for a new file, a copy or a move | trusted `@google-workspace:full-members` data |
| Anyone else, or people that Google does not list | trusted `public` data |

For example, an agent reads a private plan. It can save a summary in a private
folder. It cannot add the plan's date to a file that is shared with a partner.
If the agent reads only the partner's file, it can change that file.

- Each write needs trusted data, also where only the person can read the
  target. Untrusted data, such as text from a web page or from an outsider's
  file, can tell the agent to change or to overwrite the person's own files.
- A copy and a move also forward the audience of the source file.
- `copy_sheet_to_another_spreadsheet` counts as a copy into the other
  spreadsheet. If people outside the company can read that one, it needs
  `public` data.
- A reply to a comment is text in the file. If it names an address that cannot
  open the file, it needs `public` data: Google sends the reply to that address.
  The answer holds the comments of the file.
- An argument that the script does not know refuses the write. It could change
  who can read the file.
- `writersCanShare` needs `public` data, because each writer can then share the
  file with anyone.

### Content that makes Google open an address

Some content does more than hold text. Google acts on it without the agent and
without a person:

- a formula that loads a page or a picture, such as `=IMPORTDATA(…)` or
  `=IMAGE(…)`
- a picture that a document or a slide names by its address
- a web page or a table that Google converts, with its pictures and formulas

The agent wrote the address, so all that the session holds can be in it. Such a
write needs trusted `public` data, whoever can read its target.

| Content | Requirement |
|---|---|
| It opens an address that is fixed in the call | trusted `public` data |
| It can also read the file that it is in, as `=IMAGE("https://…" & A1)` does | trusted `public` data, and a file that anyone can find |

- A formula can use the functions that only calculate, such as `SUM` and
  `VLOOKUP`. `content.py` lists them. A function that is not in the list counts
  as one that loads an address and reads the file.
- `=HYPERLINK("https://…")` loads nothing, if its address is a fixed text.
- A text in quotes calls nothing, in a formula of plain characters. With another
  character, such as `ä`, nobody says where Google ends a text. The script then
  reads the whole formula, and `"bezahlt (spät)"` counts as a call of a function
  that is not listed.
- A name of the formula's own, in `LET` or `LAMBDA`, cannot be the name of a
  function that the formula calls. A call of what another call returns, as in
  `IF(TRUE, SUM)(1)`, counts as a function that is not listed.
- Google reads a cell that starts with `+`, `-` or `@` as a formula. A text
  such as `- call Ana (home)` then counts as a formula with an unknown
  function. An apostrophe in front of the text prevents this.
- A table is a CSV or TSV upload, or the `data` of a `pasteData` change in
  `update_spreadsheet`. The script splits it into cells in each way that Google
  can split it. The worst cell counts.
- In a table, a formula that calls a function that loads an address counts as
  content that reads the file. This applies also where its address is a fixed
  text. Google can split a table at a character that the script does not try,
  so the script cannot know what one cell holds. The functions are `IMAGE`,
  each function whose name starts with `IMPORT` or `GOOGLE`, and
  `DETECTLANGUAGE`, `AI` and `GEMINI`.
- `update_values`, `append_values` and `update_formulas` name each cell. There,
  a formula that loads a fixed address needs only trusted `public` data.
- An upload is checked when Google converts it: HTML, Markdown, CSV and TSV. An
  Office file is not read, so it counts as content that reads the file. With
  `disableConversionToGoogleType`, Google keeps the bytes as they are, and the
  check does not apply.
- An upload that replaces a Google Sheet can become cells, whatever its kind
  is. Only CSV and TSV are read. Each other kind counts as content that reads
  the file. So does an upload into a file that Drive does not show to the
  script, and an upload without a `contentMimeType`.
- In `update_doc`, `update_spreadsheet` and `update_presentation`, a change of
  a kind that the script does not know refuses the call. So does a field name
  with an underscore: Google reads `content_url` as `contentUrl`, and the script
  knows only the second.
- A change that puts the content of another file into this one, such as a
  chart from a spreadsheet, forwards the audience of that file, as a copy does.
  The label rules apply to that file too.
- A change that mentions a person who cannot open the file needs `public` data.
  Google sends the text to that person.
- A copy of a spreadsheet keeps its formulas. If an outsider can change the
  spreadsheet, or anyone can find it, the copy counts as content that reads the
  file. The same applies to `copy_sheet_to_another_spreadsheet`.

Google keeps a new file private to its owner. The administrator of a company
can change this, so that each new file is open to all its people, and Google's
server cannot turn that off for one file. If your company does this, write
`new files: company` as one line of the `hint` (see
[Follow sensitivity labels](#follow-sensitivity-labels)). A new file then needs
`@google-workspace:full-members` data.

### What a person decides

On Google's server, a share, an access request and a trashing need the
`google-workspace-review` mark. On the claude.ai connector, a share needs it:

| Tool | Requirement |
|---|---|
| `share_file` | Trusted `public` data and the mark. A share shows the whole content of a file, which the policy does not track. It records `google-workspace.sensitive` |
| `request_access` | Trusted `public` data and the mark. Its message goes to the owner of the file, who can be anyone. Only on Google's server |
| `trash_file` | Trusted data and the mark. A trashed file can be restored. On the claude.ai connector it needs trusted `internal` data and no mark |

- The default policy of the Claude Code plugin lets a person permit each mark.
  Another root must permit it:

  ```toml
  [[policy.authority]]
  name = "google-workspace-operator"
  hint = "Review who gets access to the file."
  permits = { trust_below = "trusted", attention = ["google-workspace-review"] }

  [externals.authorities.google-workspace-operator]
  builtin = "hitl"
  ```

## Follow sensitivity labels

Repeat all seven Annotators of the target's policy in the root, and add the same
`hint` to each, with one rule on each line. Each Annotator checks other tools
and sees only its own `hint`, so rules on one of them leave the others open.
For `review` rules, also add `google-workspace-review` to the `marks` of each,
and have an Authority permit it. Copy the other fields as they are. This is the
one that checks the content of a file:

```toml
[[policy.annotator]]
name = "google-workspace.file-readers"
ranks = ["suspicious", "trusted"]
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

- `share_file`, `request_access` and `trash_file` do not check labels. They need
  the data and the mark that [What a person decides](#what-a-person-decides)
  gives.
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

## Find one file by its title

A search shows many private files, so its result stays `self`, and the agent can then not change a shared file. `google-workspace.one-file` lets it find one file by its title instead. The battery binds it to its own script. It needs no model and no setting. A search for one full title offers it beside the plain result, and the agent chooses.

| Sanitizer | `permits` | Effect |
|---|---|---|
| `google-workspace.one-file` | `audience`: `self` → `public` | Reduces a search for one full title, `title = 'Full title'`, to the ID of the file with exactly that title. Upper and lower case count. Google also finds files whose titles only start with these words, and the script leaves them out. Other searches cannot use it, also one for a part of a title, because their answers tell what private files say. The search then does not limit who can read what the agent writes later. It looks at one page of results and only at files that the person has opened. The search cannot set `orderBy`, `pageToken`, or a `pageSize` below 100. The result has no ID if none of these files has the title, or if more than one does. A file that the person never opened, or one on a later page, does not count, also if it has the same title. |

A root rule for a tool takes precedence over the battery's rule, and a root rule without the battery's tag offers no sanitizer. To change the sanitizer's hint, declare a `[[policy.sanitizer]]` with the same name in the root config. The root declaration replaces the battery's whole, so copy its `on`, `tags`, and `permits`.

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
  session gets them for the readers of the file, and as `trusted`: a few words
  of an outsider can reach the agent in this way.
- An agent can test whether the person has a file with a given title. If it makes
  enough files to fill a page of results, it can also test how a title starts.
- For a file that anyone with the link can open, the ID is enough to open the
  file. After `google-workspace.one-file`, the agent can write that ID where
  other people read.
- Only the people who can comment now count for comments and suggestions. A
  comment stays in a file after its author loses access, and Drive does not
  say in a list of versions who wrote it.
- The scripts read no cell of a spreadsheet. A formula that another person
  wrote there can load an address, and it also reads what the agent writes
  later.
- The battery does not cover Gmail and Calendar servers.
- A company with many users needs a larger `externals.timeout_ms` and
  `externals.max_body_bytes`, because `full-members` lists each account.

## Tests

The tests use a stand-in for Google. They need no network and no credential.

```sh
python3 -m unittest discover -s marketplace/batteries/google-workspace -p 'test_*.py'
cargo test --locked -p appa --test integration -- marketplace:: google_workspace_policy::
```
