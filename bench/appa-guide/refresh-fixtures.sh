#!/usr/bin/env bash
# Regenerate fixtures/generated/claude-code/ from a real, throwaway Claude Code
# install: `appa describe` and `appa battery status --json` exactly as the skill
# would see them for the S1 to S3 session's tools.
#
#   bench/appa-guide/refresh-fixtures.sh [revision]    # default: HEAD
#
# Needs a built binary (cargo build --release -p appa --bin appa, or APPA=...).
# The install runs under a temporary HOME. GitHub is ready through your own
# `gh` sign-in (`gh auth login`), as in the fixture; `describe` checks it with
# one read-only GitHub call. Slack and Linear stay without a token. The temporary path is rewritten to
# the fixture's /home/dev/.config/appa/appa.toml, and the `Policy tools:` line,
# which lists every rule of every included battery, is dropped to keep the
# simulator's prompt short.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
appa="${APPA:-$repo/target/release/appa}"
revision="$(git -C "$repo" rev-parse "${1:-HEAD}")"
out="$here/fixtures/generated/claude-code"
live=/home/dev/.config/appa/appa.toml
tools=Read,Write,Edit,Glob,Bash,WebFetch,WebSearch,Agent,SendMessage
tools+=,mcp__github__get_file_contents,mcp__github__list_issues,mcp__github__issue_read,mcp__github__issue_write
tools+=,mcp__github__create_pull_request,mcp__github__search_code
tools+=,mcp__claude_ai_Slack__slack_read_channel,mcp__claude_ai_Slack__slack_send_message
tools+=,mcp__claude_ai_Slack__slack_search_public_and_private
tools+=,mcp__linear__list_issues,mcp__linear__get_issue,mcp__linear__create_issue,mcp__linear__create_comment
tools+=,mcp__weather__get_forecast,mcp__weather__get_alerts

# gh keeps its sign-in under HOME, which changes below.
export GH_TOKEN="${GH_TOKEN:-$(gh auth token)}"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/home" "$out"
# mise keeps its tool installs where the real HOME put them.
export MISE_DATA_DIR="${MISE_DATA_DIR:-$HOME/.local/share/mise}" MISE_YES=1
export HOME="$work/home" CLAUDE_CONFIG_DIR="$work/home/.claude"
export APPA_RUNTIME_URL=http://127.0.0.1:9
unset APPA_CONFIG APPA_CONFIG_DIR APPA_PROVIDER_GITHUB_TOKEN APPA_PROVIDER_SLACK_TOKEN APPA_PROVIDER_LINEAR_TOKEN

install() {
  "$appa" plugin install claude-code --config "$work/appa.toml" --revision "$revision" --no-agent-yell --json \
    >"$work/install.json" || true
}
# Under a fresh HOME the first activation can stop half way; the install says a
# rerun completes it.
install
jq -e '.error.recovery_required == true' "$work/install.json" >/dev/null && install
jq -e '.status == "ok"' "$work/install.json" >/dev/null || { cat "$work/install.json" >&2; exit 1; }

"$appa" describe --config "$work/appa.toml" --session-tools "$tools" \
  | grep -v '^Policy tools: ' | sed "s#$work/appa.toml#$live#g" >"$out/describe.txt"
"$appa" battery status --config "$work/appa.toml" --battery github,slack,linear,coding,claude-code,file-tracker --json --check \
  | jq '{batteries: [.batteries[] | select(.selected) | del(.included, .check.checked_at)]}' \
  | sed "s#$work#/home/dev/.config/appa#g" >"$out/battery-status.json"
printf '%s\n' "$revision" >"$out/REVISION"
echo "wrote $out from $revision"
