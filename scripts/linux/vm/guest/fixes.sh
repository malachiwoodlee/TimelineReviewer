#!/usr/bin/env bash
# The M-L5 checks for the Linux fixes of 2026-11-22 (tle-ry9.47 sub-window webviews, tle-ry9.49 dialog start
# folder, tle-ry9.48 grid font, tle-ry9.51 Wayland clipboard). Usage: fixes.sh <run-id>
# Its own pass, with no AC-5.2 snapshot (the same windows run inside the full app pass too, where the diff
# covers them): the mount-mode launch runs the sub-window checks, the dialog start folder, the grid font and
# the Ctrl+C order; then a second launch in --appimage-extract-and-run mode runs the maps check and the start
# folder again, because that mode has no $OWD (platform::dialog_start_dir falls back to the launch folder).
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source-path=SCRIPTDIR source=common.sh
. "$here/common.sh"
# shellcheck source-path=SCRIPTDIR source=gui.sh
. "$here/gui.sh"
# shellcheck source-path=SCRIPTDIR source=input.sh
. "$here/input.sh"
runid=${1:?run id}
res="$KIT_WORK/results/$runid"; mkdir -p "$res"
mnt=$(find_stick_mount) || { log "stick never mounted"; exit 4; }
# shellcheck source-path=SCRIPTDIR source=appdrive.sh
. "$here/appdrive.sh"
gui_env; in_wayland && ydotool_start
img=$(app_find_image)
[ -n "$img" ] || { ck fixes_launch FAIL "no $ARCH AppImage on the stick"; exit 1; }
check_sha "$img"; prepare_fixtures

# Mount mode.
launch_app_relative "$img" || exit 1
run_maps_check maps_check_mount
windows_check
copy_order                                 # on the tl.csv tab, before any other file is opened
startdir_check mount "$mnt/fixtures"
font_check
details_check
exit_via_menu

# Extract-and-run mode: the runtime unpacks into $TMPDIR and no $OWD is set.
app_start extract "$mnt/fixtures" env APPIMAGE_EXTRACT_AND_RUN=1 "../$(basename "$img")" tl.csv
app_wait_window
if [ -z "$APP_PID" ]; then ck extract_launch FAIL "no app process in extract-and-run mode"; exit 1; fi
maximize || true
wait_trace "materialize + append" 1 $((60 * SLOW)) || true
nap 2
run_maps_check maps_check_extract
startdir_check extract "$mnt/fixtures"
exit_via_menu
