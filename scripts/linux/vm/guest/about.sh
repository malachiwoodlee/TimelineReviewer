#!/usr/bin/env bash
# Help > About link (tle-ry9.28, tle-ry9.39, spec 12.14). Usage: about.sh <run-id>
# Opens About, clicks "Eric Zimmerman's tools" (xdg-open starts the browser), closes About, exits the
# app through File > Exit > Yes, then reads /proc/<browser pid>/cwd for every process the click started:
# it must be $HOME, not a deleted .mount_* folder. Its own pass: the browser writes its profile under
# $HOME, and a browser that maps libwebkit would trip the maps check, so neither belongs in an AC-5.2
# or maps-check pass.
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
[ -n "$img" ] || { ck about_launch FAIL "no $ARCH AppImage on the stick"; exit 1; }

before=$(ps -u "$(id -u)" -o pid= | sort)
app_start about "$mnt" "./$(basename "$img")"
app_wait_window; maximize; nap 3
menu_help_about; shot about-box
in_click 545 508                       # the "Eric Zimmerman's tools" button
# The browser can take a while to start (snap Firefox on a cold VM).
newpids=""
list_new() { # pids started since `before` whose command line names a browser or the opener
  comm -13 <(printf '%s\n' "$before") <(ps -u "$(id -u)" -o pid= | sort) | while read -r p; do
    case "$(tr '\0' ' ' < "/proc/$p/cmdline" 2> /dev/null)" in *firefox*|*chrom*|*epiphany*|*xdg-open*) echo "$p" ;; esac
  done | tr '\n' ' '
}
for _ in $(seq 1 $((60 * SLOW))); do
  newpids=$(list_new)
  # A browser (not just xdg-open) is what the cwd check needs.
  for p in $newpids; do
    case "$(tr '\0' ' ' < "/proc/$p/cmdline" 2> /dev/null)" in *firefox*|*chrom*|*epiphany*) found=1 ;; esac
  done
  [ "${found:-0}" = 1 ] && break
  sleep 1
done
newpids=$(list_new)
nap 5; shot about-after-click
{
  echo "processes started after the click:"
  for p in $newpids; do
    echo "  $p cwd=$(readlink "/proc/$p/cwd" 2> /dev/null || echo '(gone)') cmd=$(tr '\0' ' ' < "/proc/$p/cmdline" 2> /dev/null | cut -c1-120)"
  done
} | tee "$res/about-before-exit.txt"
refocus_app                             # the browser now covers the app
in_click 865 508; sleep 1               # OK on the About box
exit_via_menu
nap 3
bad=0; n=0
{
  echo "after the app exited:"
  for p in $newpids; do
    [ -d "/proc/$p" ] || continue
    c=$(readlink "/proc/$p/cwd" 2> /dev/null || echo '(unreadable)')
    echo "  $p cwd=$c cmd=$(tr '\0' ' ' < "/proc/$p/cmdline" | cut -c1-100)"
    case "$(tr '\0' ' ' < "/proc/$p/cmdline")" in *firefox*|*chrom*|*epiphany*) n=$((n + 1)); [ "$c" = "$HOME" ] || bad=1 ;; esac
  done
} > "$res/about-after-exit.txt"      # not a pipeline: n and bad must survive the block
cat "$res/about-after-exit.txt"
if [ "$n" -eq 0 ]; then ck about_cwd FAIL "no browser process found after the click (see about-after-click screenshot)" "$LASTSHOT"
elif [ "$bad" -eq 0 ]; then ck about_cwd PASS "$n browser process(es), every cwd is $HOME" "$LASTSHOT"
else ck about_cwd FAIL "a browser process has a cwd other than $HOME (see about-after-exit.txt)" "$LASTSHOT"; fi
