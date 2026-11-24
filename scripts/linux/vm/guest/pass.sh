#!/usr/bin/env bash
# One AC-5.2 pass. Usage: pass.sh <control|app> <run-id> [settle-seconds] [probe] [full|smoke]
# The last argument picks the app step's list (appdrive.sh): the full GUI list or the x86_64 smoke set.
# With an AppImage on the stick the app pass runs it for real; the control pass then also runs a GTK
# stand-in for the app's windows (control_gtk.py), and both passes record who writes what (writers.py).
# probe: the stub app step writes ~/.cache/tlr-probe and /tmp/TimelineReviewer-test and leaves both
# behind, to prove the report fails on a $HOME write and on a /tmp leftover.
# Before/after snapshots of $HOME, /tmp, /var/tmp and $XDG_RUNTIME_DIR bracket the steps. Results go
# to /run/tlr-kit/results/<run-id>/ (the host pulls them over ssh) and, when the stick is writable,
# to <stick>/results/<run-id>/ (the Mac reader attaches the image). A read-only stick gets only the
# ssh copy.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source-path=SCRIPTDIR source=common.sh
. "$here/common.sh"
# shellcheck source-path=SCRIPTDIR source=gui.sh
. "$here/gui.sh"
# shellcheck source-path=SCRIPTDIR source=input.sh
. "$here/input.sh"
mode=$1; runid=$2; settle=${3:-420}; probe=${4:-}; appset=${5:-full}   # appset: full | smoke (the x86_64 smoke set)
res="$KIT_WORK/results/$runid"
mkdir -p "$res"

log "waiting for the stick"
mnt=$(find_stick_mount) || { mount_stick_via_session || true; mnt=$(find_stick_mount) || { log "stick never mounted"; exit 4; }; }
log "stick at $mnt"
# A control pass that pairs with a real app pass also runs the stand-in GUI (step_control).
control_for_app=no
[ -z "$(find "$mnt" -maxdepth 1 -name "TimelineReviewer_*_$(uname -m).AppImage" | head -1)" ] || control_for_app=yes
{
  echo "mode=$mode"; echo "run_id=$runid"; echo "stick=$mnt"
  echo "home=$HOME"; echo "xdg_runtime=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
  echo "mount=$(findmnt -rn -T "$mnt" -o FSTYPE,OPTIONS)"
  echo "session=$(loginctl show-session "$(loginctl list-sessions --no-legend | awk -v u="$(id -un)" '$3==u {print $1; exit}')" -p Type --value 2>/dev/null || echo unknown)"
  echo "kernel=$(uname -r)"; echo "arch=$(uname -m)"
  echo "release=$(awk -F= '$1=="PRETTY_NAME" {gsub(/"/, "", $2); print $2}' /etc/os-release)"
  echo "xdotool=$(command -v xdotool || echo none)"
  echo "ydotool=$(command -v ydotool || echo none)"
  echo "getfattr=$(command -v getfattr || echo none)"
  echo "fusermount3=$(command -v fusermount3 || echo none)"
  # A real app step appends `app_step=real` itself when it finishes (appdrive.sh); a run that dies
  # midway has no app_step line, which report.py treats as INCONCLUSIVE. No AppImage: a stub.
  if [ "$mode" = app ]; then
    echo "app_set=$appset"
    [ -n "$(find "$mnt" -maxdepth 1 -name "TimelineReviewer_*_$(uname -m).AppImage" | head -1)" ] || echo "app_step=stub"
  else echo "app_step=none"; fi
  # run-vm.sh passes the word `probe` for --probe; report.py reads probe=yes.
  if [ -n "$probe" ]; then echo "probe=yes"; else echo "probe=no"; fi
} > "$res/env.txt"

# Clean-host evidence from prep.sh: the base's packages, the packages after prep, and the difference.
cp "$KIT_WORK/pkgs-before.txt" "$KIT_WORK/pkgs-after.txt" "$res/"
diff "$res/pkgs-before.txt" "$res/pkgs-after.txt" > "$res/pkgs-diff.txt" || true
echo "pkgs_added=$(grep -c '^>' "$res/pkgs-diff.txt" || true) pkgs_removed=$(grep -c '^<' "$res/pkgs-diff.txt" || true)" >> "$res/env.txt"

log "waiting for the desktop to go quiet (up to ${settle}s) so startup writes land before the first snapshot"
wait_quiet "$settle" | sed 's/^settle=/settle_before=/' | tee -a "$res/env.txt"
snapshot "$res/before.snap"

# Who writes what: fanotify records the writing process for every file written under the roots from
# here to the final settle (writers.py). Evidence for attributing a changed path to the app or to the
# desktop, and the primary AC-5.2 signal (report.py, spec 12.9): any write under $HOME by the app's
# process tree is a FAIL. A failure to start it is recorded and does not stop the pass.
writers_start() {
  # shellcheck disable=SC2024  # the log is written by root into the kit's tmpfs on purpose
  sudo sh -c "echo \$\$ > '$KIT_WORK/writers.pid'; exec python3 -I '$here/writers.py' '$res/writers.tsv' '$HOME' /tmp /var/tmp '${XDG_RUNTIME_DIR:-/run/user/$(id -u)}'" > "$res/writers.err" 2>&1 &
  # writers=on only when the watcher says it is ready (every mark placed: "# ready" and no "FAILED"
  # or "init-failed" line). Without that, the log could look complete and be blind.
  local i
  for i in 1 2 3 4 5 6 7 8 9 10; do grep -q '^# ready' "$res/writers.tsv" 2> /dev/null && break; sleep 1; done
  # The $HOME mark is mandatory (AC-5.2 is about $HOME). A failed mark on /tmp, /var/tmp or the runtime
  # dir is a limitation report.py lists, not a reason to turn the watcher off.
  if grep -q '^# ready' "$res/writers.tsv" 2> /dev/null && grep -q "^# mark $HOME ok\$" "$res/writers.tsv" \
    && ! grep -q '^# init-failed' "$res/writers.tsv"; then
    echo "writers=on" >> "$res/env.txt"
  else
    echo "writers=off: $(grep -m2 '^# ' "$res/writers.tsv" 2> /dev/null | tr '\n' ' ') $(head -c 200 "$res/writers.err" 2> /dev/null)" >> "$res/env.txt"
  fi
  # procs.tsv is the process tree writers.py polls from /proc (spec 12.9): report.py needs it to tell
  # the app's own writes (its pid, descendants, helpers re-parented to init) from the desktop's.
  [ -s "$res/procs.tsv" ] && echo "procs=on" >> "$res/env.txt" || echo "procs=off" >> "$res/env.txt"
}
writers_stop() {
  sudo kill -TERM "$(cat "$KIT_WORK/writers.pid" 2> /dev/null)" 2> /dev/null || true
  # The watcher drains its queue and writes "# end clean" before it exits; report.py needs that line.
  local i
  for i in 1 2 3 4 5 6 7 8 9 10; do grep -q '^# end' "$res/writers.tsv" 2> /dev/null && break; sleep 1; done
  sudo chmod a+r "$res/writers.tsv" "$res/writers.err" "$res/procs.tsv" "$res/procmeta.tsv" 2> /dev/null || true
}
# gvfsd-metadata can write metadata because of the app's own GIO calls (the file chooser). After the
# app steps, list the metadata:: attributes of the files on the stick (gio info), one line per file that
# has any: `path <TAB> attr=value;attr=value`. report.py turns a gvfsd-metadata write plus a stick file
# in this list into PASS WITH NOTE. A missing gio or a stick without metadata leaves the file empty.
gvfs_meta_record() {
  : > "$res/gvfs-meta.tsv"
  command -v gio > /dev/null 2>&1 || { echo "gio=none" >> "$res/env.txt"; return 0; }
  find "$mnt" -maxdepth 2 -type f -not -path "$mnt/results/*" -not -path "$mnt/TimelineReviewer-temp/*" -print0 2> /dev/null |
    while IFS= read -r -d '' f; do
      attrs=$(gio info -a 'metadata::*' "$f" 2> /dev/null | awk '/^ *metadata::/ {sub(/^ +/, ""); printf "%s%s", sep, $0; sep=";"}')
      [ -z "$attrs" ] || printf '%s\t%s\n' "$f" "$attrs" >> "$res/gvfs-meta.tsv"
    done
  echo "gvfs_meta_files=$(wc -l < "$res/gvfs-meta.tsv" | tr -d ' ')" >> "$res/env.txt"
}
writers_start

# The app steps read the clipboard through GTK (clip.py) on Xorg. Both passes run it once, so what
# python3 and GTK write on first use lands in the control diff too.
clip_selftest_pre() { [ "${XDG_SESSION_TYPE:-}" = wayland ] || python3 -I "$here/clip.py" > /dev/null 2>&1 || true; }
step_control() {
  # The drive and the tooling, without the app: write and delete files on the stick, poke the GUI tool.
  local d="$mnt/tlr-control-$runid"
  if mkdir "$d" 2>/dev/null; then
    echo probe > "$d/probe.txt"; sync; rm -r "$d"
  else
    log "stick not writable (control probe skipped)"
  fi
  gui_selftest >> "$res/gui.txt" 2>&1 || echo "gui selftest failed" >> "$res/gui.txt"
  clip_selftest_pre
  # The stand-in for the app's windows: what the desktop writes in reaction to any window and dialog
  # (shader cache, sound cache, audio stream state, gvfs metadata) lands in this diff and subtracts.
  # Only when a real app step follows; a stub app pass opens no window.
  if [ "$control_for_app" = yes ]; then
    # With the environment the app gives itself in early_startup (src-tauri/src/platform/linux.rs and
    # portable.rs, redirect_vars; spec 12.14): GSETTINGS_BACKEND=memory and XDG_CACHE_HOME,
    # XDG_DATA_HOME, XDG_STATE_HOME pointing into the run folder (`<run>/xdg/{cache,data,state}`). The
    # app puts the run folder beside the AppImage on a writable stick, or in $TMPDIR (/tmp) on a
    # read-only one; the control does the same. The app does not set TMPDIR itself, so the control
    # inherits the same TMPDIR the app does. A redirect regression in the app then shows up as an
    # app-only write, and the control no longer writes ~/.config/dconf or recently-used.xbel.
    local cx
    if [ -w "$mnt" ]; then cx="$mnt/TimelineReviewer-temp/control-$runid"; else cx="${TMPDIR:-/tmp}/TimelineReviewer-$(id -u)/control-$runid"; fi
    mkdir -p "$cx/xdg/cache" "$cx/xdg/data" "$cx/xdg/state"
    env GSETTINGS_BACKEND=memory XDG_CACHE_HOME="$cx/xdg/cache" XDG_DATA_HOME="$cx/xdg/data" XDG_STATE_HOME="$cx/xdg/state" \
      python3 -I "$here/control_gtk.py" >> "$res/control-gtk.txt" 2>&1 || echo "control_gtk exited $?" >> "$res/control-gtk.txt"
    rm -rf "$cx"; rmdir "$mnt/TimelineReviewer-temp" 2> /dev/null || true; rmdir "${TMPDIR:-/tmp}/TimelineReviewer-$(id -u)" 2> /dev/null || true
    echo "control_gui=standin" >> "$res/env.txt"
    echo "control_env=GSETTINGS_BACKEND=memory XDG_*_HOME=$cx/xdg" >> "$res/env.txt"
  fi
}
step_app() {
  # With an AppImage for this CPU on the stick, the real scripted run (appdrive.sh: app_full, or
  # app_smoke for the x86_64 smoke set). Without one, a stub. Both start with the same GUI self-test
  # the control pass runs, so the tool's own writes subtract out.
  local img
  img=$(find "$mnt" -maxdepth 1 -name "TimelineReviewer_*_$(uname -m).AppImage" | head -1)
  gui_selftest >> "$res/gui.txt" 2>&1 || echo "gui selftest failed" >> "$res/gui.txt"
  clip_selftest_pre
  if [ -z "$img" ]; then
    echo "app step stubbed: no $(uname -m) .AppImage on the stick" | tee -a "$res/app.txt"
  else
    # The steps record their own failures as checks; a failing command must not end the pass.
    # shellcheck source-path=SCRIPTDIR source=appdrive.sh
    . "$here/appdrive.sh"
    set +eu
    case "$appset" in smoke) app_smoke ;; *) app_full ;; esac
    set -eu
  fi
  if [ -n "$probe" ]; then
    # Synthetic violations for the negative test: a write under $HOME and a leftover under /tmp.
    mkdir -p "$HOME/.cache" && echo probe > "$HOME/.cache/tlr-probe"
    mkdir -p /tmp/TimelineReviewer-test && echo probe > /tmp/TimelineReviewer-test/leftover
    echo "probe files written: ~/.cache/tlr-probe and /tmp/TimelineReviewer-test" | tee -a "$res/app.txt"
  fi
}
case "$mode" in
  control) step_control ;;
  app) step_app; gvfs_meta_record ;;
  *) echo "mode must be control or app" >&2; exit 2 ;;
esac

# Let the steps' own delayed writes land (a fixed sleep missed them) before the final snapshot.
wait_quiet "$settle" | sed 's/^settle=/settle_after=/' | tee -a "$res/env.txt"
writers_stop
snapshot "$res/after.snap"
python3 "$here/snapdiff.py" "$res/before.snap" "$res/after.snap" > "$res/diff.tsv"
log "diff: $(wc -l < "$res/diff.tsv") changed paths"

# Copy to the stick when it is writable.
if touch "$mnt/.tlr-wtest" 2>/dev/null; then
  rm -f "$mnt/.tlr-wtest"
  mkdir -p "$mnt/results"
  cp -r "$res" "$mnt/results/"
  sync
  echo "results_on_stick=yes" >> "$res/env.txt"
else
  echo "results_on_stick=no (read-only stick)" >> "$res/env.txt"
fi
log "pass done"
