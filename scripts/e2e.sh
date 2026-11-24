#!/usr/bin/env bash
# Builds the app with the embedded WebDriver and runs the WebdriverIO tests (SPEC section 4.5).
#
# The whole run holds the heavy lock (SPEC section 4.7): the build, the app launch, and the wdio
# phase. The script re-runs itself under `cargo xtask heavy` so a second heavy step waits until the
# GUI run is over, not just until the build is.
#
# Exit codes: 0 pass, 1 fail, 2 refused to start (port or app already running),
# 3 PENDING (screen locked or the hard timeout hit: WebKit stops rendering, so GUI assertions
# cannot pass or fail meaningfully).
set -euo pipefail
SELF="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/$(basename "${BASH_SOURCE[0]}")"
cd "$(dirname "$SELF")/.."

# pnpm lives in the dev tools folder when it is not on PATH (offline setups).
TOOLS_BIN="${TLE_TOOLS_BIN:-$HOME/Library/Caches/TimelineReviewer-dev/tools/node_modules/.bin}"
if ! command -v pnpm >/dev/null 2>&1 && [ -x "$TOOLS_BIN/pnpm" ]; then
  export PATH="$TOOLS_BIN:$PATH"
fi

E2E_PORT="${TAURI_WEBDRIVER_PORT:-4445}"
E2E_TIMEOUT="${E2E_TIMEOUT:-900}" # seconds for the wdio phase

# ---- process identity helpers -----------------------------------------------------------------
# The installed app's executable is also called timeline-reviewer, so a name match (pgrep -x, kill
# by name) can hit the user's own app. Everything here goes by pid plus the full executable path
# of the binary in THIS checkout's cargo target dir.

# Path of the app this script builds: <cargo target dir>/debug/timeline-reviewer, symlinks resolved.
# TLE_E2E_TARGET_DIR overrides the lookup (the structural test uses a scratch dir).
target_app_bin() {
  local t="${TLE_E2E_TARGET_DIR:-}"
  if [ -z "$t" ]; then
    t="$(cargo metadata --format-version 1 --no-deps --offline | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')"
  fi
  real_path "$t/debug/timeline-reviewer"
}

# Symlinks resolved (the repo's target dir is a symlink, and wdio spawns the app through the
# unresolved path cargo metadata reports, while ps may show either spelling). Works for a path
# that does not exist yet.
real_path() {
  python3 -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$1"
}

# Prints the pids whose executable resolves to the same file as $1 (a path match, never a name
# match). Only processes named timeline-reviewer are resolved, to keep the scan cheap.
pids_running_path() {
  local want pid comm
  want="$(real_path "$1")"
  /bin/ps -axo pid=,comm= | awk '{ pid = $1; sub(/^[ ]*[0-9]+[ ]+/, ""); n = split($0, p, "/"); if (p[n] == "timeline-reviewer") print pid "\t" $0 }' |
    while IFS=$'\t' read -r pid comm; do
      [ "$(real_path "$comm")" = "$want" ] && echo "$pid"
    done
  return 0
}

# True when pid $1 is alive and its executable resolves to the same file as $2.
pid_is_app() {
  local comm
  comm="$(/bin/ps -o comm= -p "$1" 2>/dev/null | sed 's/^ *//')" || return 1
  [ -n "$comm" ] && [ "$(real_path "$comm")" = "$(real_path "$2")" ]
}

# Stops the app that wdio.conf.ts recorded in $1/app.pid, only when that pid still runs the binary
# $2. A stale or reused pid, an unreadable file, or a foreign process leaves everything untouched.
stop_recorded_app() {
  local dir="$1" bin="$2" pid
  [ -f "$dir/app.pid" ] || return 0
  pid="$(tr -d ' \n' < "$dir/app.pid" 2>/dev/null || true)"
  case "$pid" in ''|*[!0-9]*) return 0 ;; esac
  pid_is_app "$pid" "$bin" || return 0
  kill -TERM "$pid" 2>/dev/null || true
  for _ in 1 2 3 4 5 6 7 8 9 10; do
    pid_is_app "$pid" "$bin" || return 0
    sleep 0.5
  done
  pid_is_app "$pid" "$bin" && kill -KILL "$pid" 2>/dev/null || true
}

# Sourced by the structural test (scripts/tests or a scratch harness): stop after the helpers.
if [ "${BASH_SOURCE[0]}" != "$0" ]; then return 0; fi

if [ -z "${TLE_E2E_LOCKED:-}" ]; then
  exec cargo xtask heavy -- env TLE_E2E_LOCKED=1 "$SELF" "$@"
fi

# Refuse to start on top of another run: the embedded WebDriver listens on 4445, and two apps
# would fight over it (or the test would drive someone else's window). The installed app does not
# count: it does not use the e2e port and has a different path.
APP_BIN="$(target_app_bin)"
holder=$(lsof -nP -iTCP:"$E2E_PORT" -sTCP:LISTEN -t 2>/dev/null | head -1 || true)
if [ -n "$holder" ]; then
  echo "e2e: port $E2E_PORT is already bound (pid $holder); refusing to start" >&2
  exit 2
fi
running=$(pids_running_path "$APP_BIN" | head -1 || true)
if [ -n "$running" ]; then
  echo "e2e: $APP_BIN is already running (pid $running); refusing to start" >&2
  exit 2
fi

cargo xtask disk-check --need 2
# Fixture and private data folders for the real-backend specs (open.e2e.ts): a generated
# 10,000-row MFTECmd CSV, and app data and cache folders that leave ~/Library alone.
E2E_TMP="$(mktemp -d)"
cargo xtask heavy -- cargo run --quiet -p timeline-reviewer-bench -- gen mft --rows 10000 --out "$E2E_TMP/MFT_10k.csv"
export TLE_E2E_TMP="$E2E_TMP" TLE_E2E_MFT="$E2E_TMP/MFT_10k.csv" TLE_APP_DATA_DIR="$E2E_TMP/data" TLE_CACHE_DIR="$E2E_TMP/cache"
# `app.withGlobalTauri` comes from an overlay merged at build time, never from the release config.
cargo xtask heavy -- pnpm tauri build --debug --no-bundle --features e2e --config src-tauri/tauri.e2e.conf.json

if ioreg -n Root -d1 2>/dev/null | grep -Eq '"CGSSessionScreenIsLocked"[ ]*=[ ]*Yes'; then
  echo "e2e: PENDING (screen is locked; WebKit does not render, GUI assertions cannot run)"
  exit 3
fi

# wdio.conf.ts onPrepare writes the pid of the app it launched to $TLE_E2E_TMP/app.pid. pnpm starts
# wdio in a process group of its own, so the group is no way to find the app. Cleanup kills that
# one pid, and only after confirming it still runs the target-dir binary: never a name match.
wdio=""
# shellcheck disable=SC2329  # invoked by the EXIT trap below
cleanup() {
  stop_recorded_app "$E2E_TMP" "$APP_BIN"
  rm -rf "$E2E_TMP"
}
trap cleanup EXIT

set -m # the wdio run gets its own process group, so the timeout can stop the whole tree
# E2E_SPEC (spec paths under ui/, space separated) runs those files, in that order, while debugging.
spec_args=()
for spec in ${E2E_SPEC:-}; do spec_args+=(--spec "$spec"); done
pnpm -C ui e2e ${spec_args[@]+"${spec_args[@]}"} &
wdio=$!
( sleep "$E2E_TIMEOUT"; kill -TERM -- "-$wdio" 2>/dev/null; touch "${TMPDIR:-/tmp}/tle-e2e-timeout.$wdio" ) &
watchdog=$!
set +e
wait "$wdio"
status=$?
set -e
kill "$watchdog" 2>/dev/null || true
if [ -e "${TMPDIR:-/tmp}/tle-e2e-timeout.$wdio" ]; then
  rm -f "${TMPDIR:-/tmp}/tle-e2e-timeout.$wdio"
  echo "e2e: PENDING (hit the ${E2E_TIMEOUT}s hard timeout; the screen may be locked or the display asleep)"
  exit 3
fi
exit "$status"
