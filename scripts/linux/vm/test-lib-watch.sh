#!/usr/bin/env bash
# Tests for lib-watch.sh (tle-ry9.53): bash scripts/linux/vm/test-lib-watch.sh
# Uses throwaway `sleep` processes as the "qemu" (TLR_WATCH_ANY_PID=1) and the recorded fixtures. Starts no VM,
# touches no real qemu, kills only the sleeps it starts.
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source-path=SCRIPTDIR source=lib.sh
. "$here/lib.sh"
# shellcheck source-path=SCRIPTDIR source=lib-watch.sh
. "$here/lib-watch.sh"
FIX="$here/watch-fixtures"
export TLR_WATCH_ANY_PID=1
pass=0; fail=0
ok() { pass=$((pass + 1)); echo "ok   $1"; }
bad() { fail=$((fail + 1)); echo "FAIL $1"; }
expect() { # expect <name> <want-rc> <got-rc>
  if [ "$2" = "$3" ]; then ok "$1"; else bad "$1 (want $2, got $3)"; fi
}
work=$(mktemp -d); sleeps=()
trap 'for p in ${sleeps[@]+"${sleeps[@]}"}; do kill "$p" 2>/dev/null; done; rm -rf "$work"' EXIT
fake() { sleep 120 & sleeps+=("$!"); FAKE=$!; }
check() { local rc=0; tlr_watch_check "$@" > /dev/null 2>&1 || rc=$?; echo "$rc"; }

# 1. A marker trips at once; healthy logs do not.
fake; tlr_watch_init
expect "failed x86 install trips (10)" 10 "$(check "$FAKE" - t "$FIX/x86_64-22.04-install-FAILED.log")"
for f in aarch64-24.04-install-HEALTHY aarch64-22.04-install-HEALTHY aarch64-22.04-add-desktop-serial-HEALTHY \
         aarch64-22.04-add-desktop-apt-HEALTHY x86_64-22.04-add-desktop-serial-HEALTHY; do
  tlr_watch_init
  expect "healthy $f quiet (0)" 0 "$(check "$FAKE" - t "$FIX/$f.log")"
done
for f in SYNTHETIC-kernel-panic SYNTHETIC-emergency-mode SYNTHETIC-apt-error SYNTHETIC-oom; do
  tlr_watch_init
  expect "$f trips (10)" 10 "$(check "$FAKE" - t "$FIX/$f.log")"
done

# 2. Stall: the log stops moving. First poll records it; the limit passes; the next poll trips.
cp "$FIX/aarch64-24.04-install-HEALTHY.log" "$work/s.log"
TLR_WATCH_STALL_S=2 TLR_WATCH_IDLE_S=0 tlr_watch_init
# The checks run in this shell, not in $(...): the watchdog keeps its state in variables.
r1=0; tlr_watch_check "$FAKE" - t "$work/s.log" > /dev/null 2>&1 || r1=$?
sleep 3
r2=0; tlr_watch_check "$FAKE" - t "$work/s.log" > /dev/null 2>&1 || r2=$?
expect "stall: first poll fine (0)" 0 "$r1"; expect "stall: trips after the limit (11)" 11 "$r2"

# 3. Progress resets the stall clock.
TLR_WATCH_STALL_S=3 TLR_WATCH_IDLE_S=0 tlr_watch_init
tlr_watch_check "$FAKE" - t "$work/s.log" > /dev/null 2>&1; sleep 2
echo "start: subiquity/Install/x: step" >> "$work/s.log"
tlr_watch_check "$FAKE" - t "$work/s.log" > /dev/null 2>&1; sleep 2   # new line: clock restarts here
r1=0; tlr_watch_check "$FAKE" - t "$work/s.log" > /dev/null 2>&1 || r1=$?
expect "progress resets the clock: 2 s after it, still fine (0)" 0 "$r1"
sleep 2
r2=0; tlr_watch_check "$FAKE" - t "$work/s.log" > /dev/null 2>&1 || r2=$?
expect "then 4 s without progress trips (11)" 11 "$r2"

# 4. Network CHANGE spam is not progress: it stalls even while the log grows.
cp "$FIX/x86_64-22.04-add-desktop-serial-HEALTHY.log" "$work/n.log"
TLR_WATCH_STALL_S=2 TLR_WATCH_IDLE_S=0 tlr_watch_init
check "$FAKE" - t "$work/n.log" > /dev/null; sleep 1
echo "start: subiquity/Network/_send_update: CHANGE enp0s7" >> "$work/n.log"; sleep 2
expect "CHANGE spam does not count as progress (11)" 11 "$(check "$FAKE" - t "$work/n.log")"

# 5. Idle: a sleeping process uses about 0% CPU. Idle plus no progress trips before the stall limit.
TLR_WATCH_STALL_S=600 TLR_WATCH_IDLE_S=2 tlr_watch_init
check "$FAKE" - t "$work/s.log" > /dev/null; sleep 3
expect "idle guest, no progress (12)" 12 "$(check "$FAKE" - t "$work/s.log")"
TLR_WATCH_STALL_S=600 TLR_WATCH_IDLE_S=0 tlr_watch_init
check "$FAKE" - t "$work/s.log" > /dev/null; sleep 3
expect "idle check off (0)" 0 "$(check "$FAKE" - t "$work/s.log")"

# 6. TLR_VM_WATCH=0 turns everything off.
tlr_watch_init
expect "TLR_VM_WATCH=0 (0)" 0 "$(TLR_VM_WATCH=0 check "$FAKE" - t "$FIX/x86_64-22.04-install-FAILED.log")"

# 7. The loop stops the guest's qemu on a marker, and only that pid.
fake; victim=$FAKE; fake; bystander=$FAKE
cp "$FIX/x86_64-22.04-install-FAILED.log" "$work/f.log"
TLR_WATCH_POLL_S=1 tlr_watch_loop "$victim" - t "$work/f.log" > /dev/null 2>&1; rc=$?
expect "loop returns the marker code (10)" 10 "$rc"
sleep 0.5
kill -0 "$victim" 2> /dev/null && bad "loop stopped the victim" || ok "loop stopped the victim"
kill -0 "$bystander" 2> /dev/null && ok "loop left the other pid alone" || bad "loop left the other pid alone"

# 8. A pid that is not qemu is refused unless TLR_WATCH_ANY_PID=1.
fake; other=$FAKE
( unset TLR_WATCH_ANY_PID; tlr_watch_stop_qemu "$other" > /dev/null 2>&1 )
kill -0 "$other" 2> /dev/null && ok "non-qemu pid refused" || bad "non-qemu pid refused"

# 9. The background watcher stops qemu and leaves the reason for the caller.
fake; victim=$FAKE
cp "$FIX/x86_64-22.04-install-FAILED.log" "$work/b.log"
TLR_WATCH_POLL_S=1 tlr_watch_bg "$victim" - t "$work/b.log" > /dev/null 2>&1
sleep 3
tlr_watch_tripped && ok "background watcher flagged the failure" || bad "background watcher flagged the failure"
tlr_watch_reason | grep -q "failure marker" && ok "reason names the marker" || bad "reason names the marker"
kill -0 "$victim" 2> /dev/null && bad "background watcher stopped qemu" || ok "background watcher stopped qemu"
tlr_watch_cleanup

echo "$pass passed, $fail failed"
[ "$fail" -eq 0 ]
