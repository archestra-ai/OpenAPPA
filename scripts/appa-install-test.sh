#!/bin/sh
# Exercise scripts/appa-install.sh against a local release.
#
# A python3 HTTP server plays GitHub: it serves a staged release tree and
# answers `releases/latest` with the same redirect GitHub sends. Every
# acceptance path of the installer runs against it, on this machine's own
# platform, with a stub `appa` in place of the real binary.
set -eu

repo=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
installer=$repo/scripts/appa-install.sh
tag=v0.0.0-smoke

work=$(mktemp -d)
server_pid=
cleanup() {
  if [ -n "$server_pid" ]; then
    kill "$server_pid" 2>/dev/null || true
    wait "$server_pid" 2>/dev/null || true
  fi
  rm -rf "$work"
}
trap cleanup EXIT

if command -v sha256sum >/dev/null 2>&1; then
  sums() { sha256sum "$@"; }
else
  sums() { shasum -a 256 "$@"; }
fi

# Stage the release: one stub archive per supported target, laid out exactly as
# GitHub serves release assets, plus a second "repository" whose latest
# redirect points at another host.
release=$work/site/good/releases/download/$tag
mkdir -p "$release" "$work/stage"
printf '#!/bin/sh\necho "appa 0.0.0-smoke"\n' > "$work/stage/appa"
chmod 755 "$work/stage/appa"
for target in x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu \
  x86_64-apple-darwin aarch64-apple-darwin; do
  tar -C "$work/stage" -czf "$release/appa-$target.tar.gz" .
done
(cd "$release" && sums appa-*.tar.gz > SHA256SUMS)

cat > "$work/server.py" <<'EOF'
import functools
import http.server
import socketserver
import sys

root, port_file, tag = sys.argv[1:4]


class Handler(http.server.SimpleHTTPRequestHandler):
    def do_GET(self):
        origin = f"http://127.0.0.1:{self.server.server_port}"
        match self.path:
            case "/good/releases/latest":
                self.redirect(f"{origin}/good/releases/tag/{tag}")
            case "/foreign/releases/latest":
                self.redirect(f"http://elsewhere.invalid/releases/tag/{tag}")
            case _:
                super().do_GET()

    def redirect(self, location):
        self.send_response(302)
        self.send_header("Location", location)
        self.end_headers()

    def log_message(self, *_args):
        pass


class Server(http.server.HTTPServer):
    # HTTPServer.server_bind resolves the bound host with getfqdn, which can
    # stall for a long time on macOS runners. The name is never used here.
    def server_bind(self):
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = self.server_address[:2]


server = Server(("127.0.0.1", 0), functools.partial(Handler, directory=root))
with open(port_file, "w") as handle:
    handle.write(str(server.server_port))
server.serve_forever()
EOF
python3 "$work/server.py" "$work/site" "$work/port" "$tag" &
server_pid=$!
for _ in 1 2 3 4 5 6 7 8 9 10; do
  [ -s "$work/port" ] && break
  kill -0 "$server_pid" 2>/dev/null || { echo "release server exited" >&2; exit 1; }
  sleep 1
done
[ -s "$work/port" ] || { echo "release server did not start within 10s" >&2; exit 1; }
origin=http://127.0.0.1:$(cat "$work/port")

# A stub gh: signed out unless FAKE_GH_AUTH=ok, and `attestation verify`
# succeeds only when FAKE_GH_VERIFY=ok (or, =release-yml, only for provenance
# signed in release.yml, as releases before the shared workflow were). It
# records its arguments. Every case
# runs with it first on PATH, so a real, signed-in gh on this machine never
# checks the stub release.
mkdir "$work/bin"
cat > "$work/bin/gh" <<'GH'
#!/bin/sh
printf '%s\n' "$*" >> "$FAKE_GH_LOG"
case $1 in
  auth) [ "${FAKE_GH_AUTH:-}" = ok ] ;;
  attestation)
    case "${FAKE_GH_VERIFY:-}:$*" in
      ok:*|release-yml:*"--signer-workflow archestra-ai/OpenAPPA/.github/workflows/release.yml "*) ;;
      *) echo "no attestations found" >&2; exit 1 ;;
    esac ;;
  *) exit 2 ;;
esac
GH
chmod 755 "$work/bin/gh"
PATH=$work/bin:$PATH
FAKE_GH_LOG=$work/gh.log
export PATH FAKE_GH_LOG

failures=0
report() {
  printf '%s: %s\n' "$1" "$2" >&2
  if [ "$1" = FAIL ]; then failures=$((failures + 1)); fi
}

# Each case gets a fresh install directory, with a space in its name.
case_dir() {
  printf '%s\n' "$work/cases/$1/install dir"
}

expect_installed() {
  name=$1
  shift
  dir=$(case_dir "$name")
  if env APPA_REPOSITORY_URL="$origin/good" APPA_INSTALL_DIR="$dir" "$@" \
    sh "$installer" >"$work/$name.out" 2>"$work/$name.err" &&
    [ "$("$dir/appa" --version)" = "appa 0.0.0-smoke" ] &&
    grep -q "Installed appa 0.0.0-smoke" "$work/$name.out"; then
    report PASS "$name"
  else
    cat "$work/$name.out" "$work/$name.err" >&2
    report FAIL "$name"
  fi
}

expect_refused() {
  name=$1
  shift
  dir=$(case_dir "$name")
  if env APPA_INSTALL_DIR="$dir" "$@" sh "$installer" >"$work/$name.out" 2>"$work/$name.err"; then
    report FAIL "$name (installer succeeded)"
  elif [ -e "$dir/appa" ]; then
    report FAIL "$name (installed despite failing)"
  elif ! grep -q '^appa-install: ' "$work/$name.err"; then
    cat "$work/$name.err" >&2
    report FAIL "$name (no installer error message)"
  else
    report PASS "$name"
  fi
}

expect_installed latest-redirect
expect_installed pinned-version APPA_VERSION="$tag"

# Build provenance: checked whenever gh is signed in, and a failed check
# refuses the install.
: > "$FAKE_GH_LOG"
expect_installed provenance-verified FAKE_GH_AUTH=ok FAKE_GH_VERIFY=ok
if grep -q -- '--repo archestra-ai/OpenAPPA --signer-workflow archestra-ai/.github/.github/workflows/attest-provenance.yml --source-ref refs/heads/main --deny-self-hosted-runners' "$FAKE_GH_LOG" &&
  ! grep -q -- 'OpenAPPA/.github/workflows/release.yml' "$FAKE_GH_LOG"; then
  report PASS provenance-arguments
else
  cat "$FAKE_GH_LOG" >&2
  report FAIL provenance-arguments
fi

# A release from before the shared workflow: its provenance is release.yml's.
expect_installed provenance-release-yml FAKE_GH_AUTH=ok FAKE_GH_VERIFY=release-yml
expect_installed provenance-signed-out
expect_installed provenance-skipped FAKE_GH_AUTH=ok APPA_VERIFY_PROVENANCE=skip
expect_refused provenance-missing APPA_REPOSITORY_URL="$origin/good" FAKE_GH_AUTH=ok
expect_refused provenance-required APPA_REPOSITORY_URL="$origin/good" APPA_VERIFY_PROVENANCE=require
expect_refused provenance-invalid APPA_REPOSITORY_URL="$origin/good" APPA_VERIFY_PROVENANCE=maybe

expect_refused invalid-version APPA_REPOSITORY_URL="$origin/good" APPA_VERSION='../main'
expect_refused foreign-redirect APPA_REPOSITORY_URL="$origin/foreign"
# The same local release under a name other than the loopback address, which
# curl is told resolves to it: plain HTTP is refused.
port=${origin##*:}
mkdir "$work/curlrc"
printf 'resolve = "release.test:%s:127.0.0.1"\n' "$port" > "$work/curlrc/.curlrc"
expect_refused plain-http APPA_REPOSITORY_URL="http://release.test:$port/good" \
  APPA_VERSION="$tag" CURL_HOME="$work/curlrc"
expect_refused relative-install-dir APPA_REPOSITORY_URL="$origin/good" APPA_INSTALL_DIR=relative/bin

# The rest tamper with the release itself, so restore it after each case.
cp "$release/SHA256SUMS" "$work/SHA256SUMS.good"
restore() { cp "$work/SHA256SUMS.good" "$release/SHA256SUMS"; }

grep -Ev 'apple-darwin|linux-gnu' "$work/SHA256SUMS.good" > "$release/SHA256SUMS" || true
expect_refused unlisted-archive APPA_REPOSITORY_URL="$origin/good"
restore

cat "$work/SHA256SUMS.good" "$work/SHA256SUMS.good" > "$release/SHA256SUMS"
expect_refused duplicate-listing APPA_REPOSITORY_URL="$origin/good"
restore

# Rotating every hex digit changes every hash while keeping the names.
while read -r hash name; do
  printf '%s  %s\n' "$(printf '%s' "$hash" | tr '0123456789abcdef' '123456789abcdef0')" "$name"
done < "$work/SHA256SUMS.good" > "$release/SHA256SUMS"
expect_refused digest-mismatch APPA_REPOSITORY_URL="$origin/good"
restore

# The archive this machine will actually ask for, and a way to swap it for a
# hostile one while keeping SHA256SUMS honest -- so each case below is refused
# for its own reason and not for a checksum mismatch.
case $(uname -s) in
  Linux) host_platform=unknown-linux-gnu ;;
  Darwin) host_platform=apple-darwin ;;
  *) echo "unsupported test host: $(uname -s)" >&2; exit 1 ;;
esac
case $(uname -m) in
  x86_64 | amd64) host_arch=x86_64 ;;
  aarch64 | arm64) host_arch=aarch64 ;;
  *) echo "unsupported test host: $(uname -m)" >&2; exit 1 ;;
esac
host_archive=appa-$host_arch-$host_platform.tar.gz
cp "$release/$host_archive" "$work/host-archive.good"
replace_host_archive() {
  cp "$1" "$release/$host_archive"
  (cd "$release" && sums appa-*.tar.gz > SHA256SUMS)
}
restore_host_archive() {
  cp "$work/host-archive.good" "$release/$host_archive"
  restore
}

# A release whose archive is listed but absent: the download fails, not the
# checksum.
mv "$release/$host_archive" "$work/host-archive.hidden"
expect_refused missing-archive APPA_REPOSITORY_URL="$origin/good"
mv "$work/host-archive.hidden" "$release/$host_archive"

printf 'not a gzip stream' > "$work/corrupt.tar.gz"
replace_host_archive "$work/corrupt.tar.gz"
expect_refused corrupt-archive APPA_REPOSITORY_URL="$origin/good"
restore_host_archive

mkdir -p "$work/no-appa"
printf 'nothing to install here\n' > "$work/no-appa/README"
tar -C "$work/no-appa" -czf "$work/no-appa.tar.gz" .
replace_host_archive "$work/no-appa.tar.gz"
expect_refused archive-without-appa APPA_REPOSITORY_URL="$origin/good"
restore_host_archive

# An archive whose member climbs out of the directory it unpacks into. The
# digest matches, so only the entry check can refuse it. The member is written
# through python3 because GNU tar strips a leading `../` from what it is asked
# to archive, which would leave this case unable to test anything.
python3 - "$work/stage/appa" "$work/escaping.tar.gz" <<'BUILD'
import sys, tarfile

source, archive = sys.argv[1], sys.argv[2]
with tarfile.open(archive, "w:gz") as bundle:
    bundle.add(source, arcname="appa")
    bundle.add(source, arcname="../escaped/appa")
BUILD
tar -tzf "$work/escaping.tar.gz" | grep -q '^\.\./escaped/appa$' ||
  { echo "the escaping-archive fixture holds no traversal member" >&2; exit 1; }
replace_host_archive "$work/escaping.tar.gz"
expect_refused escaping-archive APPA_REPOSITORY_URL="$origin/good"
restore_host_archive

# A binary that downloads and unpacks but cannot run here.
mkdir -p "$work/broken"
printf '#!/bin/sh\nexit 1\n' > "$work/broken/appa"
chmod 755 "$work/broken/appa"
tar -C "$work/broken" -czf "$work/broken.tar.gz" .
replace_host_archive "$work/broken.tar.gz"
expect_refused unrunnable-binary APPA_REPOSITORY_URL="$origin/good"
restore_host_archive

# The reason the installer stages beside the target and renames: a failed
# install must leave a working appa in place, and must not leave its own
# half-written one behind.
upgrade_dir=$(case_dir upgrade-preserves-previous)
mkdir -p "$upgrade_dir"
printf '#!/bin/sh\necho "appa 0.0.0-previous"\n' > "$upgrade_dir/appa"
chmod 755 "$upgrade_dir/appa"
# The release is good; only the final rename fails, after the new binary is
# already staged beside the old one.
mkdir "$work/failing-mv"
printf '#!/bin/sh\nexit 1\n' > "$work/failing-mv/mv"
chmod 755 "$work/failing-mv/mv"
if env APPA_REPOSITORY_URL="$origin/good" APPA_INSTALL_DIR="$upgrade_dir" \
  PATH="$work/failing-mv:$PATH" \
  sh "$installer" >"$work/upgrade.out" 2>"$work/upgrade.err"; then
  report FAIL "upgrade-preserves-previous (installer succeeded)"
elif [ "$("$upgrade_dir/appa" --version)" != "appa 0.0.0-previous" ]; then
  report FAIL "upgrade-preserves-previous (the previous binary did not survive)"
elif [ -n "$(find "$upgrade_dir" -name 'appa.*.new' 2>/dev/null)" ]; then
  report FAIL "upgrade-preserves-previous (a staged binary was left behind)"
else
  report PASS upgrade-preserves-previous
fi

# ...and a later good release replaces it.
if env APPA_REPOSITORY_URL="$origin/good" APPA_INSTALL_DIR="$upgrade_dir" \
  sh "$installer" >"$work/upgrade2.out" 2>"$work/upgrade2.err" &&
  [ "$("$upgrade_dir/appa" --version)" = "appa 0.0.0-smoke" ]; then
  report PASS upgrade-replaces-previous
else
  cat "$work/upgrade2.out" "$work/upgrade2.err" >&2
  report FAIL upgrade-replaces-previous
fi

# A directory where the binary belongs would swallow the rename: mv would move
# the new binary inside it and report success.
directory_dir=$(case_dir target-is-directory)
mkdir -p "$directory_dir/appa"
if env APPA_REPOSITORY_URL="$origin/good" APPA_INSTALL_DIR="$directory_dir" \
  sh "$installer" >"$work/directory.out" 2>"$work/directory.err"; then
  report FAIL "target-is-directory (installer succeeded)"
elif ! grep -q '^appa-install: ' "$work/directory.err"; then
  cat "$work/directory.err" >&2
  report FAIL "target-is-directory (no installer error message)"
elif [ ! -d "$directory_dir/appa" ] || [ -n "$(ls -A "$directory_dir/appa")" ]; then
  report FAIL "target-is-directory (the directory was changed)"
else
  report PASS target-is-directory
fi

# The next command is the same either way; what changes is whether the receipt
# asks for a PATH step first. On PATH there is nothing to add, so it must not.
path_dir=$(case_dir on-path-hint)
if env APPA_REPOSITORY_URL="$origin/good" APPA_INSTALL_DIR="$path_dir" \
  PATH="$path_dir:$PATH" sh "$installer" \
  >"$work/on-path.out" 2>"$work/on-path.err" &&
  grep -q '^ *appa plugin install claude-code$' "$work/on-path.out" &&
  ! grep -q 'export PATH=' "$work/on-path.out"; then
  report PASS on-path-hint
else
  cat "$work/on-path.out" "$work/on-path.err" >&2
  report FAIL on-path-hint
fi

# Off PATH, the receipt carries the PATH step before the next command, and the
# step names the profile the running shell actually reads, so it is one command
# to paste rather than an instruction to interpret.
off_dir=$(case_dir off-path-hint)
if env APPA_REPOSITORY_URL="$origin/good" APPA_INSTALL_DIR="$off_dir" SHELL=/bin/zsh \
  sh "$installer" >"$work/off-path.out" 2>"$work/off-path.err" &&
  grep -q "export PATH=\"$off_dir:\$PATH\"" "$work/off-path.out" &&
  grep -q '\.zshrc' "$work/off-path.out" &&
  grep -q '^ *appa plugin install claude-code$' "$work/off-path.out"; then
  report PASS off-path-hint
else
  cat "$work/off-path.out" "$work/off-path.err" >&2
  report FAIL off-path-hint
fi

# A shell with no known profile is told the line and left to place it, rather
# than being handed a command that appends to a file it does not read.
unknown_dir=$(case_dir unknown-shell-hint)
if env APPA_REPOSITORY_URL="$origin/good" APPA_INSTALL_DIR="$unknown_dir" SHELL=/bin/nosuchsh \
  sh "$installer" >"$work/unknown.out" 2>"$work/unknown.err" &&
  grep -q "^ *export PATH=\"$unknown_dir:\$PATH\"$" "$work/unknown.out" &&
  ! grep -q 'zshrc\|bashrc\|bash_profile\|fish_add_path' "$work/unknown.out"; then
  report PASS unknown-shell-hint
else
  cat "$work/unknown.out" "$work/unknown.err" >&2
  report FAIL unknown-shell-hint
fi

# Docker RUN, cron and systemd leave SHELL unset. The receipt comes after the
# install, so aborting there would report a finished install as a failure. Only
# an sh that does not fill SHELL in itself, such as dash, exercises this.
expect_installed unset-shell env -u SHELL

# An explicit install directory needs no HOME, and the receipt still names it.
no_home_dir=$(case_dir unset-home)
expect_installed unset-home env -u HOME SHELL=/bin/nosuchsh
if grep -Fq "Installed appa 0.0.0-smoke to $no_home_dir/appa" "$work/unset-home.out"; then
  report PASS unset-home-receipt
else
  cat "$work/unset-home.out" "$work/unset-home.err" >&2
  report FAIL unset-home-receipt
fi

# A PATH holding everything the installer needs except a digest tool.
mkdir "$work/nodigest"
for tool in sh curl tar gzip mktemp install uname grep cut mkdir rm cat env; do
  ln -s "$(command -v "$tool")" "$work/nodigest/$tool"
done
expect_refused no-digest-tool APPA_REPOSITORY_URL="$origin/good" PATH="$work/nodigest"

# curl is checked before anything else, so a PATH without it refuses early.
mkdir "$work/nocurl"
for tool in sh tar gzip mktemp install uname grep cut mkdir rm cat env; do
  ln -s "$(command -v "$tool")" "$work/nocurl/$tool"
done
expect_refused missing-curl APPA_REPOSITORY_URL="$origin/good" PATH="$work/nocurl"

if [ "$failures" -ne 0 ]; then
  echo "$failures installer case(s) failed" >&2
  exit 1
fi
echo "all installer cases passed" >&2
