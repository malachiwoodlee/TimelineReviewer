#!/usr/bin/env bash
# Maps check (SPEC §12.13). Usage: maps-check.sh <app-pid> <results-dir>
# Runs maps_check.py against the running app, writes <results-dir>/maps-check.txt, and appends one
# `maps_check=ok` or `maps_check=fail: ...` line to <results-dir>/env.txt. report.py refuses PASS
# without `maps_check=ok`. Call it from step_app after the app has opened a file, so the WebKit
# helper processes exist. Exit status: 0 ok, 1 fail.
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
pid=${1:?app pid}; res=${2:?results dir}
line=$(python3 "$here/maps_check.py" "$pid" "$res")
rc=$?
echo "$line" | tee -a "$res/env.txt"
exit "$rc"
