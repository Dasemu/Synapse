#!/usr/bin/env bash
# Idempotent update of a Synapse server install: pull, build, install the binary atomically.
# Run as the service user (by hand or via POST /admin/update). Exit codes:
#   0  updated; the caller (the server) exits so systemd restarts the new binary
#   10 already up to date, nothing to restart
#   other: failed; the running binary is left untouched and the next run tries again
set -euo pipefail

log() { printf '%s %s\n' "$(date -u +%FT%TZ)" "$*"; }
trap 'log "update FAILED (line $LINENO)"' ERR

# The install calls this file through a symlink (/opt/synapse/scripts/update.sh): resolve it,
# so the repository is found next to the real file.
REPO_DIR="${SYNAPSE_REPO_DIR:-$(cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")/.." && pwd)}"
BIN_DIR="${SYNAPSE_BIN_DIR:-/opt/synapse/bin}"
BRANCH="${SYNAPSE_UPDATE_BRANCH:-main}"
# Revision the installed binary was built from. HEAD is not enough: it already points to the
# new revision when a build fails.
REV_FILE="$BIN_DIR/synapse-server.rev"

# `su`/`runuser`/a bare environment may leave HOME unset or pointing to another user's home,
# where neither the Rust toolchain nor the cargo cache are.
if [ -z "${HOME:-}" ] || [ ! -O "$HOME" ]; then
  HOME=$(getent passwd "$(id -u)" | cut -d: -f6)
  export HOME
fi
export PATH="$HOME/.cargo/bin:$PATH"

mkdir -p "$BIN_DIR"
exec 9>"$BIN_DIR/.update.lock"
if ! flock -n 9; then
  log "another update is running"
  exit 1
fi

cd "$REPO_DIR"
log "fetching $BRANCH"
git fetch --quiet origin "$BRANCH"
remote_rev=$(git rev-parse "origin/$BRANCH")
installed_rev=$(cat "$REV_FILE" 2>/dev/null || true)
if [ "$installed_rev" = "$remote_rev" ] && [ -x "$BIN_DIR/synapse-server" ]; then
  log "already up to date ($remote_rev)"
  exit 10
fi

log "updating ${installed_rev:-(unknown)} -> $remote_rev"
git checkout --quiet "$BRANCH"
git merge --quiet --ff-only "origin/$BRANCH"
if [ "$(git rev-parse HEAD)" != "$remote_rev" ]; then
  log "$REPO_DIR has local commits on $BRANCH; refusing to build them"
  exit 1
fi
log "building (release)"
cargo build --release --locked -p synapse-server

# Schema migrations run in synapse-core when each graph is opened; nothing to do here.
install -m 0755 target/release/synapse-server "$BIN_DIR/synapse-server.new"
mv -f "$BIN_DIR/synapse-server.new" "$BIN_DIR/synapse-server"   # atomic replace
printf '%s\n' "$remote_rev" >"$REV_FILE"
log "installed $remote_rev"
