---
title: Google Workspace battery
category: Batteries
order: 6.65
description: Prevents data leaks from files accessed by agents using Google Drive file permissions and sharing settings.
sidebar: false
breadcrumb: Google Workspace
---

The Google Workspace battery covers Google's official Drive MCP server (`https://drivemcp.googleapis.com/mcp/v1`). Before each call, the battery queries Google with read-only credentials to check who can open the file or target folder, so data flows only to people who already have access. Covers Google Drive only.

[View the battery source](https://github.com/archestra-ai/OpenAPPA/tree/main/marketplace/batteries/google-workspace).

## Credentials

Supply at least one credential below; with neither, every call is refused.

### Shared service account (`APPA_PROVIDER_GOOGLE_WORKSPACE_DIRECTORY`)

This is the main option for a corporate Google Workspace: no per-user sign-in is required, and it recognizes colleagues and groups.

1. In a Google Cloud project, enable the **Google Drive API**, **Google Docs API**, and **Admin SDK API**, create a service account, and download its JSON key.
2. Add `"subject": "<admin-email>"` to the JSON key and set it as `APPA_PROVIDER_GOOGLE_WORKSPACE_DIRECTORY` in the OpenAPPA runtime environment (`token_env`).
3. In Google Workspace Admin, grant the service account domain-wide delegation for these read-only scopes:
   - `https://www.googleapis.com/auth/drive.readonly` — checks who can open each Drive file and folder (and checks Google Docs for open suggestions).
   - `https://www.googleapis.com/auth/admin.directory.user.readonly` — lists active Workspace members (`@google-workspace:full-members`) so colleagues are not treated as outsiders.
   - `https://www.googleapis.com/auth/admin.directory.group.member.readonly` — expands Workspace groups that have access to a file.

### Per-user Google login (`APPA_PROVIDER_GOOGLE_WORKSPACE_TOKEN`)

Alternative when you do not have Workspace admin access for domain-wide delegation. The host passes each user's OAuth token (`drive.readonly`) per session (`principal_token_env`); when both credentials are set, the service account checks the files, and the user's login only tells the battery which Google account they use.

## Tool behavior

- Reading a file's content enters `suspicious` with the audience of who can already open it: `self`, `@google-workspace:file/<file-id>`, `@google-workspace:full-members`, or `public`.
- Writes (`create_file`, `copy_file`, `update_file`, and `upload_file_revision`) require data the target's readers may see.
- Sharing, comments, access requests, and trashing are blocked.
