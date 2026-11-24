#!/usr/bin/env bash
# AC-6.11 guest steps. Usage: pull.sh <before|after> <run-id>
# The host runs `device_del` on the stick between the two phases (run-vm.sh --pass pull).
# Records stick presence, then runs the app steps (appdrive.sh): before = start through run-linux.sh
# and open the 400k-row big.csv from the stick; after = scroll, search, filter, then check the app is
# alive, no visible row is blank, and read Messages for the R-D error. Pass means no blank row; cached
# blocks can show correct rows with no error (spec 12.7 R-D, AC-6.11).
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source-path=SCRIPTDIR source=common.sh
. "$here/common.sh"
# shellcheck source-path=SCRIPTDIR source=gui.sh
. "$here/gui.sh"
# shellcheck source-path=SCRIPTDIR source=input.sh
. "$here/input.sh"
phase=${1:?before|after}; runid=${2:?run id}
res="$KIT_WORK/results/$runid"; mkdir -p "$res"
{
  echo "phase=$phase at $(date +%T)"
  echo "stick_block_present=$(lsblk -no NAME,LABEL 2>/dev/null | grep -c "$STICK_LABEL" || true)"
  echo "stick_mounted=$(findmnt -rn -S "LABEL=$STICK_LABEL" -o TARGET 2>/dev/null | head -1 || true)"
} | tee -a "$res/pull.txt"
# The app steps (appdrive.sh): before, start through run-linux.sh and open a 400k-row file from the
# stick; after the host pulls the stick, scroll, search and filter and read what the grid and Messages show.
mnt=$(findmnt -rn -S "LABEL=$STICK_LABEL" -o TARGET 2>/dev/null | head -1 || true)
[ -n "$mnt" ] || [ "$phase" = after ] || { log "stick not mounted"; exit 4; }
gui_env
# shellcheck source-path=SCRIPTDIR source=appdrive.sh
. "$here/appdrive.sh"
set +eu
case "$phase" in before) app_pull_before ;; after) app_pull_after ;; esac
set -eu
echo "app_step=real" | tee -a "$res/pull.txt"
