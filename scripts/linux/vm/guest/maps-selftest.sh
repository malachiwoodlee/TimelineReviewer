#!/usr/bin/env bash
# Prove maps_check.py works against stand-ins (SPEC §12.13). Usage: maps-selftest.sh <run-id>
# Builds a fake APPDIR under /var/tmp with copies of the three WebKit libraries and of the python3
# binary (as app, WebKitWebProcess and WebKitNetworkProcess), then runs eight launches and checks the
# verdict of each, and for a fail, that the reason lines name the intended cause:
#   host          the stand-in loads the system libwebkit by soname           expect fail
#   bundled       the stand-in loads the copies under APPDIR                  expect ok
#   none          no library loaded at all (an empty match)                   expect fail
#   badexe        libraries bundled, helper executables outside APPDIR        expect fail
#   appdir_usr    APPDIR=/usr with host libraries (APPDIR lies)               expect fail
#   appdir_plain  bundled libraries, APPDIR is an ordinary folder             expect fail
#   wrapper       the pid given is a non-exec wrapper, the app is its child   expect fail
#   groupw        bundled libraries, APPDIR mode 0775 (group-writable)        expect fail
# The fake APPDIR is mode 0700, like the runtime's extract folder; a 0775 folder fails the owner/mode rule.
# Exit status is non-zero when any launch gives an unexpected verdict.
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source-path=SCRIPTDIR source=common.sh
. "$here/common.sh"
runid=${1:?run id}
res="$KIT_WORK/results/$runid"; mkdir -p "$res"
# /run is mounted noexec, so the stand-ins live on the disk-backed /var/tmp (this pass takes no
# AC-5.2 snapshot).
# The fake APPDIR is named like an extract-and-run folder (appimage_extracted_*, directly under TMPDIR,
# which the stand-ins get as /var/tmp), the shape maps_check.py accepts besides a real FUSE mount.
work="/var/tmp/tlr-mapstest"; appdir="/var/tmp/appimage_extracted_tlrselftest"; outside="$work/outside"
notappdir="$work/plain-folder"
# The real runtime makes the extract folder with mkdir(..., 0700), and maps_check.py rejects one that a
# group or other can write. The guest's ssh umask is 002, so make the fake root 0700 explicitly (mkdir -p
# applies -m to the last component only, hence the separate first call).
rm -rf "$work" "$appdir"; mkdir -p "$work" "$outside" "$notappdir"; mkdir -m 700 "$appdir"
mkdir -p "$appdir/usr/lib" "$appdir/usr/bin"

py=$(readlink -f "$(command -v python3)")
# Stock Ubuntu 22.04 desktop has WebKitGTK 4.0 only: the 4.1 libraries (and libsoup 3) are not installed, and the
# self-test needs real system copies to stand in for a host that loads them. Install them for this pass only; the
# run's overlay is thrown away, and this pass is not an AC-5.2 or clean-host pass (24.04 ships them in the stock
# desktop, so nothing is installed there).
if ! ldconfig -p | grep -q 'libwebkit2gtk-4.1.so.0'; then
  echo "installing libwebkit2gtk-4.1-0 (not in the stock desktop of this release) for the self-test only" | tee -a "$res/maps-selftest.txt"
  # shellcheck disable=SC2024  # the log goes to $res, which this user owns
  sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq libwebkit2gtk-4.1-0 > "$res/maps-selftest-apt.txt" 2>&1 || true
fi
for so in libjavascriptcoregtk-4.1.so.0 libsoup-3.0.so.0 libwebkit2gtk-4.1.so.0; do
  src=$(ldconfig -p | awk -v s="$so" '$1==s {print $NF; exit}')
  [ -n "$src" ] || { echo "system copy of $so not found (ldconfig -p)" | tee -a "$res/maps-selftest.txt"; exit 2; }
  cp -L "$src" "$appdir/usr/lib/$so"
done
for n in app WebKitWebProcess WebKitNetworkProcess; do cp "$py" "$appdir/usr/bin/$n"; done
for n in WebKitWebProcess WebKitNetworkProcess; do cp "$py" "$outside/$n"; done
echo "fake APPDIR $appdir ($(du -sm "$appdir" | cut -f1) MB); python copy of $py" | tee "$res/maps-selftest.txt"

fail=0
run_case() { # run_case <name> <mode> <helperdir> <expect ok|fail>
  # optional 5th argument: the APPDIR value to give the stand-in; 6th "wrapper": the pid handed to the
  # check is a bash wrapper that does not exec (the real "app" is its child); 7th: text that must appear
  # in the "reason:" lines of the case's maps-check.txt (a fail for any other reason is WRONG).
  local name=$1 mode=$2 helperdir=$3 expect=$4 envdir=${5:-$appdir} wrapper=${6:-} want=${7:-} ready="$work/ready-$1" pid out verdict
  rm -f "$ready"*
  if [ -n "$wrapper" ]; then
    env APPDIR="$envdir" TMPDIR=/var/tmp PYTHONHOME=/usr bash -c '"$@" & wait' wrapper \
      "$appdir/usr/bin/app" "$here/maps_stub.py" "$mode" "$appdir" "$helperdir" "$ready" > "$work/$name.log" 2>&1 &
  else
    env APPDIR="$envdir" TMPDIR=/var/tmp PYTHONHOME=/usr "$appdir/usr/bin/app" "$here/maps_stub.py" "$mode" "$appdir" "$helperdir" "$ready" \
      > "$work/$name.log" 2>&1 &
  fi
  pid=$!
  for _ in $(seq 1 100); do [ -e "$ready" ] && break; kill -0 "$pid" 2> /dev/null || break; sleep 0.2; done
  if [ ! -e "$ready" ]; then
    echo "case $name: stand-in never became ready: $(tail -3 "$work/$name.log" | tr '\n' ' ')" | tee -a "$res/maps-selftest.txt"
    kill "$pid" 2> /dev/null; fail=1; return
  fi
  mkdir -p "$res/case-$name"
  out=$(python3 "$here/maps_check.py" "$pid" "$res/case-$name")
  verdict=${out#maps_check=}; verdict=${verdict%%:*}
  # Stop the stand-in and its helpers (the processes this script started).
  stop_tree() { for c in $(pgrep -P "$1"); do kill "$c" 2> /dev/null; done; kill "$1" 2> /dev/null; }
  stop_tree "$pid"
  wait "$pid" 2> /dev/null
  if [ "$verdict" = "$expect" ] && [ -n "$want" ] && ! grep -F "reason: " "$res/case-$name/maps-check.txt" | grep -F -- "$want" >/dev/null; then
    echo "case $name: failed, but not for the intended reason ($want)  WRONG [$out]" | tee -a "$res/maps-selftest.txt"
    fail=1
  elif [ "$verdict" = "$expect" ]; then
    echo "case $name: expected $expect, got $verdict  OK   [$out]" | tee -a "$res/maps-selftest.txt"
  else
    echo "case $name: expected $expect, got $verdict  WRONG [$out]" | tee -a "$res/maps-selftest.txt"
    fail=1
  fi
}
run_case host    host    "$appdir/usr/bin" fail "$appdir" "" "outside APPDIR"
run_case bundled bundled "$appdir/usr/bin" ok
run_case none    none    "$appdir/usr/bin" fail "$appdir" "" "no mapping of"
run_case badexe  bundled "$outside"        fail "$appdir" "" "runs $outside/"
# APPDIR lies: /usr makes every host path look bundled; a plain folder is not an AppImage root.
run_case appdir_usr   host    "$appdir/usr/bin" fail /usr "" "a system location"
run_case appdir_plain bundled "$appdir/usr/bin" fail "$notappdir" "" "neither this process's AppImage FUSE mount"
run_case wrapper      bundled "$appdir/usr/bin" fail "$appdir" wrapper "the app's own exe"
# An extract folder a group can write is rejected (the folder is otherwise a good bundled root).
chmod 775 "$appdir"
run_case groupw bundled "$appdir/usr/bin" fail "$appdir" "" "writable by group or other"
chmod 700 "$appdir"
rm -rf "$work" "$appdir"
echo "maps_selftest=$([ "$fail" -eq 0 ] && echo ok || echo WRONG)" | tee -a "$res/maps-selftest.txt"
exit "$fail"
