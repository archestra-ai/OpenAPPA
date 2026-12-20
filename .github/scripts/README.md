# OpenAPPA release automation

## Release Please PR authentication

`Release OpenAPPA` creates and updates release PRs, and creates release tags, as
`archestra-releaser[bot]`, the organization-owned **archestra-releaser** App.
Its installation includes `archestra-ai/OpenAPPA`. It is the only bypass actor
on the `v*` tag ruleset.

Release Please runs through the organization's shared workflow,
`archestra-ai/.github/.github/workflows/release-please.yml`, which always
authenticates as the App and never with `GITHUB_TOKEN`. `create-releases` creates
the draft release for a merged release PR, and `release-pr` then creates or
updates the next release PR. The shared workflow requests a token for the
calling repository only, with Contents and Pull requests write permissions, and
its job holds no `GITHUB_TOKEN` permissions. `sync-release-pr` pushes the
lockfile/marketplace synchronization with its own token for **OpenAPPA only**,
with Contents write. App-authenticated PR events start CI without the workflow
approval required for PR events generated with `GITHUB_TOKEN`. Checkout does not
persist credentials, and every token is revoked when its job completes. Asset
publication keeps its separate credentials.

The App's credentials are secrets of the **`releaser` environment**. Only `main`
can deploy to it, and admins cannot bypass that rule. Pull request workflows
therefore cannot read the key. The environment is defined in
`archestra-ai/infra` (`github/org/environments.tf`).

| Secret | Value |
| --- | --- |
| `APP_ID` | `5655681` |
| `APP_PRIVATE_KEY` | The complete PEM key for archestra-releaser |

App settings: `https://github.com/organizations/archestra-ai/settings/apps/archestra-releaser`.

An App private key can mint tokens for every repository in its installation;
the workflow's token restriction does not restrict the key itself. An
organization owner enters it directly with `gh secret set APP_PRIVATE_KEY --env
releaser -R archestra-ai/OpenAPPA`. Do not paste private keys into chat, files,
logs, or PRs.

## Runtime update automation

After `Release OpenAPPA` publishes a complete GitHub release, it calls
`Update OpenAPPA in Archestra`. For a release published any other way, dispatch
the updater on main with the release tag (see [Retry or backfill](#retry-or-backfill)).

Only canonical stable tags such as `v1.2.3` are supported. Drafts and prereleases
do not produce updates. The updater verifies the published release, resolves
lightweight or annotated tags to a full commit, checks that commit belongs to
OpenAPPA main, and checks the Cargo workspace version. The release workflow
also passes its source commit, which must match the tag.

Archestra embeds the Rust runtime.
The updater changes the four OpenAPPA Git revisions in
`platform/archestra-rs/openappa-rs/Cargo.toml`, regenerates
`platform/archestra-rs/Cargo.lock` with Cargo, and compiles `openappa_rs` with the
locked dependency graph. Release authenticity and lockfile validation failures
stop before opening a PR or closing older updates. A bridge compilation failure
appears in the draft PR with a link to the logs, and the updater workflow fails
after creating it. Humans can repair compatibility on that reproducible update.
Build jobs receive read-only access. A separate
publishing job receives the write token and runs no dependency build scripts.

Each release has one `chore/openappa-vX.Y.Z` branch and a draft PR identifying
its GitHub release ID, source commit, and previous revision. Retries preserve
reviewer edits and never reopen closed or merged PRs. Older releases cannot
downgrade a newer installed revision or overtake a newer open update. Runs are
serialized. If the manifest or lockfile changes during compilation, rerun the
workflow against the new main rather than overwriting that dependency work.

After opening a newer draft, the updater closes older open PRs created by the
same GitHub App with this updater's branch and release marker. Unrelated PRs
remain open, and superseded branches are retained. For example, `v1.2.4` replaces
a pending `v1.2.3` update. Closure failures can be repaired by retrying `v1.2.4`.

Every run also closes the same App's open update PRs whose release Archestra
main already contains, with a comment that names the installed revision. This
happens when a maintainer pins Archestra to a newer OpenAPPA main commit by
hand: the run has nothing to publish, and merging the older draft would
downgrade the pin. If Archestra pins a commit that is not on OpenAPPA main, the
updater closes no PR.

Archestra runs **OpenAPPA Native Tests** on these PRs, including the real native
addon and PostgreSQL ledger. A human reviews compatibility and dependency
changes, marks the draft ready, and merges through the normal repository process.
The updater never approves, enables auto-merge, queues, merges, or pushes to main.
Archestra currently requires zero approving reviews in its main ruleset, so
human review is a process expectation, not an enforced reviewer count. The App
has no ruleset or branch-protection bypass privileges.

## GitHub App setup

First inspect the organization's existing Apps for a suitable dedicated updater.
The registered configuration is:

| Setting | Value |
| --- | --- |
| Name | OpenAPPA Archestra Updater |
| App settings | `https://github.com/organizations/archestra-ai/settings/apps/openappa-archestra-updater` |
| App ID | `5165953` |
| Owner | `archestra-ai` organization |
| Homepage | `https://github.com/archestra-ai/OpenAPPA` |
| Installation availability | Only this account (private App) |
| Selected repositories | Only `archestra-ai/archestra` |
| Repository permissions | Contents: read/write; Pull requests: read/write; Metadata: read |
| Organization/account permissions | None |
| Webhooks/OAuth/callbacks | Disabled; no user authorization required |
| Ruleset/branch protection bypass | None |

The workflow requests an installation token for `archestra` only, with just
Contents and Pull requests write permissions. The pinned GitHub App token action
revokes it at job completion. No Actions, Workflows, Issues, Administration,
release publishing, or organization permission is required.

The App has no stored private key. The publishing job mints its token through
GitHub's workload federation: it requests an Actions OIDC token
(`id-token: write`) and trades it for an installation token. The App's
federation policies (App settings → Credentials → Workload federation; an
organization owner edits them) trust only:

- `openappa-update-archestra`: `.github/workflows/update-archestra.yml` on
  `main`, for `workflow_dispatch`.
- `openappa-release-finalize`: `.github/workflows/release-finalize.yml` on
  `main`, for `schedule` and `workflow_dispatch`. A policy matches the
  top-level workflow, so the call from release-finalize needs its own policy.

A run from any other workflow, branch or event, pull requests included, cannot
mint the token. The App's client ID is the `APPA_ARCHESTRA_UPDATER_CLIENT_ID`
variable of the `archestra-update` environment, which admits main only and
which only the publishing job names. Client IDs are public configuration.

## Retry or backfill

After the workflow is merged into OpenAPPA main and the App is configured,
choose **Update OpenAPPA in Archestra → Run workflow → main** and enter the exact
published stable tag. For example, `v0.30.0` backfills the current released runtime
if Archestra still has an older revision. Non-main manual runs are ignored.

Check the release's **Update OpenAPPA in Archestra** jobs and the linked draft PR.
When compilation fails because a runtime API changed, maintainers adapt the
Archestra bridge on the draft PR and use Archestra's native checks to verify it.
Retries preserve those edits. A rerun does not merge or publish either project.
