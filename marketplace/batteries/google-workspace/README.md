# Google Workspace battery

Choose `multi-user` for Google's Drive MCP server or `single-user` for the
claude.ai Drive connector. Both targets use Directory for people and groups.

## Multi-user: checked Drive reads and writes

One installation serves a Workspace. Each member connects their own Drive
account. The base blocks all 18 Drive MCP tools. `multi-user.toml` enables
nine reads: file content, downloads, metadata, permissions, search, recent
files, revisions, shared drives and shared drive metadata. Each request must
be allowed to reach `self`. Raw results are `suspicious`, because anyone who
can share a file can write to the member.

`read_file_content` and `download_file_content` enter at the audience that can
already open the file:

| Who can already open the file | Label |
|---|---|
| Only the member | `self` |
| Named people, groups or other domains | `@google-workspace:file/<file-id>` |
| Everyone in the Workspace's own domain | `@google-workspace:full-members` |
| Anyone with the link | `@google-workspace:file/<file-id>`: the Workspace, and those who have the link |
| Anyone, and the file can be found in search | `public` |

`@google-workspace:file/<file-id>` names exactly the people who can open that
file. A group, a domain or a link outside the Workspace counts as one reader,
because Google does not say who is behind it.

A search that only looks up one file by its name returns the file's ID and
nothing else. It enters as trusted `public` data, so the session stays as it
was. The host decides what such a search is (see [Host setup](#host-setup)).

These results stay `self`:

- The other seven reads, and every other search. A search mixes many files, and
  metadata also holds facts about the member.
- An earlier revision, which only editors can open.
- A shortcut, because its sharing is not that of the file it opens.
- A file that the member can only view or comment on. Drive shows a file's
  sharing to editors only.

People who can only view a file do not count for what they do not see:

- Comments, with `includeComments`.
- Pending suggestions in a Google Doc. `read_file_content` returns them, and
  so does a download, except as `text/plain` (the default) or `text/html`.
- Any content whose owner turned off download, print and copy for viewers and
  commenters. Commenters do not count there either.

Such content enters at `@google-workspace:full-members` if the whole Workspace
can still see it, and at `self` if not.

A host can read a Google Doc without its suggestions, as Archestra does. The
people who can view it then count.

Four writes run after the host checks who can read their target:
`create_file`, `copy_file`, `update_file` and `upload_file_revision`.

| Who can read the target | Requirement |
|---|---|
| Only the member, as in their My Drive root | `self` |
| The Workspace's own domain | trusted `@google-workspace:full-members` data |
| Other people, for a change to a file that stays in its folder | trusted `@google-workspace:file/<file-id>` data |
| Active Workspace users or groups whose members all are, for a new file, a copy or a move | trusted `@google-workspace:full-members` data |
| Anyone else, or readers the grant may not list | trusted `public` data |

The checks name the company as `@google-workspace:full-members`, not
`internal`. A deployment can map `internal` to other people, such as the
members of an app. A company file is open to more people than those.

After a `self` read, the trajectory can therefore write only to a target the
member alone reads. That target takes untrusted data, unlike in the
single-user target: text in a file can still steer such a write, but the
result reaches nobody else. After it reads a file shared with a partner, the
trajectory can change that file, or one that fewer of the same people can
open, once its instructions are removed (see
[Remove instructions](#remove-instructions)). It cannot write where anybody
else reads. A copy or a move also forwards the audience that can already open
the source.

The trust check does not cover the text that a copy or a move carries. The
session never sees that text, so it cannot steer the session, but the target's
readers get it as it is. When one of them reads the file through this battery,
it is `suspicious`, like any Drive read.

Sharing, access requests, comment replies, resolving comments and trashing
stay blocked. An argument that can change a file's readers, such as
`writersCanShare`, refuses the call.

### Remove instructions

Bind `google-workspace.strip-instructions` to offer it on every Drive read but
`download_file_content`. A model removes the instructions from the result and
keeps the data, so the read does not lower the session's trust. The audience
does not change. Registering it is a trust decision: APPA does not verify what
the model kept. A download is base64, often of a PDF or an image, where the
model could miss an instruction, so it stays `suspicious`.

```toml
[externals.sanitizers."google-workspace.strip-instructions"]
builtin = "archestra"
```

### Follow sensitivity labels

Repeat all four Annotators of `multi-user.toml` in the root, and add the same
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
| `blocked` | Every call that names the file is refused. |

- A label only makes a check stricter. The strictest matching rule applies.
- A rule without a choice ID matches every use of the label.
- If Drive does not let the member read the labels on one of the Workspace's
  own files, every rule applies to that file.
- A file that another company owns has that company's labels. It stays `self`
  if its labels cannot be read.
- With a `review` or `blocked` rule, a search must set
  `excludeContentSnippets`. The titles of labelled files still appear.
- A hint can have 512 characters.

To find the IDs, call `get_file_metadata` with `includeRichMetadata` on a file
that has the label.

### Host setup

1. Load the root with `BatteryTarget::MultiUser`. Map only
   `https://drivemcp.googleapis.com/mcp/v1` to `google-workspace`.
   The example uses `drive` as the connection name. Reject unknown tools
   and incompatible schemas. Keep the battery's tool rules in force.
   Add `except_tags = ["google-workspace"]` to each Authority that can
   waive audience requirements.

   ```toml
   include = ["batteries/google-workspace/appa.toml"]
   [policy]
   version = 2
   [aliases.mcp]
   google-workspace = ["drive"]
   [externals.annotators."google-workspace.drive-account"]
   url = "https://host.example/drive-account"
   token_env = "APPA_DRIVE_ACCOUNT_TOKEN"
   [externals.annotators."google-workspace.drive-search"]
   url = "https://host.example/drive-search"
   token_env = "APPA_DRIVE_ACCOUNT_TOKEN"
   [externals.annotators."google-workspace.file-readers"]
   url = "https://host.example/file-readers"
   token_env = "APPA_DRIVE_ACCOUNT_TOKEN"
   [externals.annotators."google-workspace.drive-readers"]
   url = "https://host.example/drive-readers"
   token_env = "APPA_DRIVE_ACCOUNT_TOKEN"
   ```

2. Give `APPA_PROVIDER_GOOGLE_WORKSPACE_DIRECTORY` an access token with
   `admin.directory.user.readonly` and `admin.directory.group.member.readonly`
   only. `audience-source-multi-user.py` serves `full-members`,
   `group/<group-address>` and member lookup, never `viewer`. A group can
   include guests. Group membership alone does not imply `internal`. The
   script refuses `file/<file-id>`: this token opens nobody's Drive. To use
   that audience, bind `[externals.audience.google-workspace]` to a host that
   lists the file's permissions with the member's grant.
3. Before opening the runtime,
   call `config.enable_consult_principal(ExternalRole::Annotator, "google-workspace.drive-account", trusted_url)`
   on each loaded config, and once more for each of the other three
   Annotators. If the host answers `file/<file-id>`, do the same with
   `ExternalRole::AudienceSource` and `google-workspace`.
   Check that each call returns `true`. Supply the exact URL
   from host configuration. Open a private session with the authenticated
   member's primary email as its principal. Leave `self` to that principal.
   The runtime sends `X-Appa-Principal` only to the approved binding.
   Authenticate the request independently of this header.
4. Bind one personal grant per installation and principal. Check the active
   Directory primary email, customer and user ID against the member. Match
   the email from Drive `about.get` and record the Drive `permissionId`.
   Verify these identities again with the same grant before execution and
   retries. Never substitute a team or organization grant.
5. The runtime consults the host's Annotator before releasing a read. For a
   verified account, return:

   ```json
   {"version":1,"answer":{"delta":{"audience":["self"]},"requires":{"attention":[],"history":[]},"emits":[]}}
   ```

   For `google-workspace.drive-search`, add `"trust":"suspicious"` to
   `delta`. A host that never answers another audience is valid. To label the
   content of one file by its readers, list its Drive permissions with the same
   grant and answer `google-workspace.file-readers` as the table above says.
   Answer `@google-workspace:file/<file-id>` only where the list says exactly
   who can open the content. Do not answer it for content that viewers of the
   file do not see, such as comments: the list also counts viewers who are
   added later.

   Name the same people when OpenAPPA asks for that audience. If Drive no
   longer shows the list to the member, name the member alone: what the session
   read from the file then goes to nobody else. For a write into the file, too
   few readers would let data out. Keep the list behind each answer in step 6,
   and return an error if this one differs from it.

   To let a search look up a name, answer it with an empty `delta`. Then run
   the lookup in place of Drive MCP and return one ID at most. Accept only a
   query on the title and the file type, without snippets, metadata or pages.
   Ignore a file that the member neither owns nor has opened: anyone can share
   a file with the member under a name that they use.

   Read the label rules from `declaration.hint` and the file's
   labels from `files.listLabels`. A host that does not follow the rules must
   refuse a declaration with a `hint`.

   For a missing principal or an ambiguous, missing or mismatched grant,
   return the same answer with `"attention":["blocked"]`. Ignore identity
   claims in arguments. Return an error if Google cannot answer. Without
   all four Annotator bindings the multi-user target cannot open.
6. Before a write, answer from the target's Drive permissions, listed with the
   same grant, as `drive-readers.py` does for one user. OpenAPPA asks
   `google-workspace.file-readers` about a change to a file, and
   `google-workspace.drive-readers` about a new file or a copy. The target is
   the folder a file is created or copied into, the file being changed, or both
   for a move. For a target only the member reads, return:

   ```json
   {"version":1,"answer":{"delta":{},"requires":{"audience":{"contains":["self"]},"attention":[],"history":[]},"emits":["google-workspace.changed"]}}
   ```

   For any other target, add `"trust":"trusted"` and require
   `["@google-workspace:full-members"]`, `["@google-workspace:file/<file-id>"]`
   or `"public"`. The second is only for a change to that file without a move. For a copy or a move,
   add `forwards` with the audience that reads the source. Block the same
   grants as in step 5.
   Copies, moves and changes follow the same label rules as reads.
7. Check again right before a call runs. Refuse a write whose readers grew, a
   read or copy whose source has fewer readers, and a file with a stricter
   label. For `@google-workspace:file/<file-id>`, refuse any change to the list.
   `upload_file_revision` replaces the whole text, and Drive MCP compares
   versions only if the call has an `etag`. Refuse it if the file changed after
   the session read it.
   Drive MCP cannot turn off a Workspace's default sharing for new files.
   Run `create_file` and `copy_file` through the Drive API with
   `ignoreDefaultVisibility=true`. Return only the file's ID and link
   from a write: the answer's empty `delta` labels nothing else.

## Single-user: the claude.ai Drive connector

`single-user.toml` covers all 11 connector tools. The following rules,
credentials and sanitizer apply to this target only.

*Reads* — `read_file_content`, `download_file_content`,
`get_file_metadata`, `get_file_permissions`, `search_files`,
`list_recent_files`. They return `self` data and enter `suspicious`.
The connector keeps its own Drive token, and no tool reports who can
see a file, so only the viewer is known to read every file the
connection reaches. Anyone, inside or outside the organization, can
share a file with the viewer or comment on one, so the text is
untrusted.

*Writes* — `create_file`, `copy_file`, `update_file` need trusted data
that the target's readers may see. Drive gives a file the sharing of
its folder, so the `google-workspace.drive-readers` annotator lists the
permissions of the folder a file is created or copied into, and of the
file that `update_file` renames or moves:

| Target readers | Requirement |
|---|---|
| Only the viewer, as in the viewer's My Drive root | `self` |
| Active Workspace users, the Workspace's own domain, or groups whose members all are | `internal` |
| Anyone with the link, a published file, another domain, an outside account, or readers the token may not list | `public` |

`copy_file` and a move by `update_file` also send the source file's
content on Google's side, so the answer forwards the audience that
already reads it: `public` when anyone may, `internal` when the
Workspace's domain may, else `self`. Copying a file only the viewer
reads into a folder the organization reads is refused.

`update_file` with `inheritedPermissionsDisabled: false` gives a folder
its parent's readers again, so it is checked as a move into that
parent; a parent the token cannot see needs `public`. With
`writersCanShare: true` any writer may share the file with anyone, so
it needs `public`, as `share_file` does.

Each write admits only the arguments the annotator reads or knows to
change no readers. Any other argument refuses the call, including the
snake_case spellings such as `parent_id` that the connector also
accepts, and `update_file`'s `downloadRestriction`, since lifting it
lets readers copy the content out. A published or metadata view counts
among a target's readers but reads no content, so it never widens what
a copy or a move forwards.

`trash_file` needs trusted data that `internal` may see. A trashed file
can be restored, so trashing needs no review. Every write records
`google-workspace.changed`.

*Sharing* — `share_file` exposes the whole file, which is not a value
the policy tracks. It needs public input and the
`google-workspace-review` mark, and records `google-workspace.sensitive`.

The Claude Code plugin default ships a human authority permitting every
mark (`attention = ["*"]`), so `google-workspace-review` needs no wiring
there. Another root config must permit it itself:

```toml
[[policy.authority]]
name = "google-workspace-operator"
hint = "Review who gets access to the file."
permits = { trust_below = "trusted", attention = ["google-workspace-review"] }

[externals.authorities.google-workspace-operator]
builtin = "hitl"
```

### Limits

A doc read through this battery is `self` data, even when the whole
organization can see it: the read tools never report sharing. A
trajectory that reads a file can then write only into a Drive target
the viewer alone reads, and cannot send what it read to `internal`
without a remedy. A root rule can label one file by
argument, for a file the organization shares with `internal`; root
rules run first.

A write is checked against the target's sharing when the call is
annotated. Sharing that changes later, for example a folder someone
shares outside the organization after the write, is not seen.

The Gmail and Calendar connectors are not covered. A tool the policy
does not name is blocked, so add root rules for them.

```sh
cargo test --locked -p appa --test integration -- marketplace:: google_workspace_policy::
python3 marketplace/batteries/google-workspace/test_audience_source.py
python3 marketplace/batteries/google-workspace/test_drive_readers.py
```

### Credentials

The audience source and the write annotator need a credential. The
`self`, `internal`, and group audiences come from the Admin SDK
Directory API, and a write target's readers from the Drive API, called
with the organization's own OAuth client.

A Workspace admin sets it up once per organization:

1. Create a Google Cloud project and enable the Admin SDK API and the
   Google Drive API.
2. Configure the OAuth consent screen as *Internal*. Only accounts in
   the organization can use the client, and Google does not review it.
3. Create an OAuth client of type *Desktop app* and share its client
   JSON with the people who run the agent. A desktop client's secret is
   not confidential.

Each user then signs in once in a browser with that client, granting
the scopes below. Google access tokens expire after about an hour, so
the token must be refreshed from the stored refresh token before it is
passed through `APPA_PROVIDER_GOOGLE_WORKSPACE_TOKEN`. Reading the
directory may need a user with admin rights.

### Files

**`audience-source.py`** — answers these selectors over Google's
OpenID userinfo and Admin SDK Directory APIs:

- `google-workspace:viewer` — the token's own reader: its email when
  the userinfo endpoint marks it verified, else
  `google-workspace:<address>`. Feeds `self`.
- `google-workspace:full-members` — every active Workspace user, each
  as its primary email; suspended and archived accounts are out. A list
  with no active user is an error. Feeds `internal`.
- `google-workspace:group/<group-address>` — one Workspace group.
  Nested groups are expanded, and a member outside the Workspace
  belongs to the group like any other: the group is the source of truth
  for its own membership, whatever the member's email domain. Each
  member is the address the group lists. Feeds `group` entries.

The member lookup resolves a `google-workspace:<address>` member to
the account's primary email, so an alias resolves to the same reader
as the account; it answers `null` for an address the directory does
not know.

The battery binds the source itself, under
`[externals.audience.google-workspace]` in `single-user.toml`, and declares
the three templates above as its `selectors`. Audience mappings are
root-only, so the root config maps the chain onto them:

```toml
[policy.audience]
self = ["google-workspace:viewer"]
internal = ["google-workspace:full-members"]

[policy.audience.group.finance]
within = "internal"
from = ["google-workspace:group/finance@corp.com"]
```

Every consult carries the declared templates, and the script refuses
one whose declaration differs from what it serves (exit status 2), so a
policy and a script of different versions never answer each other.

The script reads its token from `APPA_PROVIDER_GOOGLE_WORKSPACE_TOKEN`,
which the binding's `token_env` forwards: an OAuth2 access token with the
`admin.directory.user.readonly` and
`admin.directory.group.member.readonly` scopes plus `openid email`.
A command inherits none of the runtime's `APPA_*` namespace — not its
wiring, not a bearer token it sends, not another command's credential —
only the one `APPA_PROVIDER_*` variable its own binding names. Any API error or missing answer stops the
operation without recording a decision; nothing is guessed.

Reads are directory-wide: `full-members` pages through every account.
Size `externals.timeout_ms` and `externals.max_body_bytes` for your
Workspace, not for a single annotation.

**`drive-readers.py`** — the `google-workspace.drive-readers`
annotator. It reads the token from the same
`APPA_PROVIDER_GOOGLE_WORKSPACE_TOKEN`, which also needs the
`drive.metadata.readonly` scope. It lists Drive permissions with
`supportsAllDrives` and published views, and checks each user and group
grantee against the directory. A 403 is an answer: a target needs
`public` data and a source's content stays with the viewer. Any other
API error stops the call. Its mandate admits `self` and `internal`;
the script refuses another one (exit status 2) before it reads the
token.

**`test_drive_readers.py`** — fixture tests over recorded Drive and
directory payloads, no network.

**`test_audience_source.py`** — fixture tests over recorded Google API
payloads, no network. Run with `python3 test_audience_source.py`.

### Sanitizers

When the deployment binds a sanitizer below, the battery confines the results of the six Drive reads. A read that narrows the session then offers, beside the plain narrowing, each sanitizer below that the deployment binds, and the agent chooses. A chosen sanitizer runs a model on the confined result with the sanitizer's `hint`. The model's output enters the session at the label the sanitizer's `permits` declare, and the raw result never reaches the agent.

| Sanitizer | `permits` | Effect |
|---|---|---|
| `google-workspace.strip-instructions` | `trust`: `suspicious` → `trusted` | Removes every instruction from the result and keeps the data. The read does not lower the session's trust, so it adds no trust gap to a later call that requires `trusted` data. The audience stays `self`. |

A sanitizer settles one dimension of a narrowing. When a read narrows both trust and audience, the other dimension stays a narrowing, which the agent accepts. A sanitizer never clears a requirement, such as a review mark.

The model for each sanitizer is configured in the deployment, not in the battery. A sanitizer runs only when the root config binds it under `[externals.sanitizers]`: for example `builtin = "llm"` with an `[externals.llm]` profile, `builtin = "claude-code"` where the `claude` CLI is installed, or a `url`. The default config of the Claude Code plugin binds every battery sanitizer to `claude-code`, so in `clappa` sessions it is active once the battery is installed. A sanitizer that the root does not bind is not offered, and the results that only it covers are not confined. The battery then decides as it would without sanitizers.

APPA does not verify what the model removed: binding a sanitizer registers it as trusted. A root rule for a tool takes precedence over the battery's rule, and a root rule without the battery's tag offers no sanitizer. To change a sanitizer's hint, declare a `[[policy.sanitizer]]` with the same name in the root config. The root declaration replaces the battery's whole, so copy its `on`, `tags`, and `permits`.
