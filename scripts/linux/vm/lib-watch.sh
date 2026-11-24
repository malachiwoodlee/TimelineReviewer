# Failure-marker detector and progress watchdog for the VM kit (tle-ry9.53). Sourced after lib.sh, not run.
# shellcheck shell=bash
# shellcheck disable=SC2034  # state variables are read by the functions and by the caller
#
# Why: a guest can fail and sit at a prompt for hours (subiquity "An error occurred. Press enter to start a
# shell"), and a wall-clock timeout is the only thing that ends the wait. Three checks run beside every long
# wait. Each one stops ONLY the qemu pid the caller passes in, and refuses a pid whose command line has no
# "qemu" in it (set TLR_WATCH_ANY_PID=1 in tests).
#   1. Failure markers (vm_watch.py markers): a known fatal line in a serial or install log.
#   2. Progress watchdog: the qcow2's allocated size, the count of non-noise log lines, and the subiquity
#      stage form one snapshot. No change for the stall limit trips it. Repeating "Network/_send_update:
#      CHANGE" lines are noise, not progress.
#   3. Idle guest: qemu's CPU (ps -o %cpu) under the idle threshold for the idle limit AND no progress for
#      that long. A guest that is busy, or one that is still downloading and writing logs, never trips it.
# Knobs (minutes unless noted):
#   TLR_VM_STALL_MIN   no-progress limit. Default 20 under HVF, 45 under TCG.
#   TLR_VM_IDLE_MIN    idle limit. Default 10. 0 turns the idle check off.
#   TLR_VM_IDLE_CPU    CPU percent counted as idle. Default 2.
#   TLR_VM_WATCH=0     turns every check off.
#   TLR_WATCH_POLL_S   seconds between checks (default 15). TLR_WATCH_STALL_S and TLR_WATCH_IDLE_S set the
#                      two limits in seconds instead of minutes (tests).
# Return codes of tlr_watch_check: 0 fine, 10 failure marker, 11 stalled, 12 idle.

VM_WATCH_PY="$VM_KIT_DIR/vm_watch.py"

tlr_watch_defaults() {
  local stall_min=20
  case " ${QEMU_ARGS[*]-} " in *" tcg"*) stall_min=45 ;; esac
  W_STALL_S=${TLR_WATCH_STALL_S:-$(( ${TLR_VM_STALL_MIN:-$stall_min} * 60 ))}
  W_IDLE_S=${TLR_WATCH_IDLE_S:-$(( ${TLR_VM_IDLE_MIN:-10} * 60 ))}
  W_IDLE_CPU=${TLR_VM_IDLE_CPU:-2}
  W_POLL_S=${TLR_WATCH_POLL_S:-15}
}

# tlr_watch_init: reset the state. Call once before the first tlr_watch_check.
tlr_watch_init() {
  tlr_watch_defaults
  W_LAST_SNAP=""
  W_LAST_MOVE=$(date +%s)
  W_REASON=""
}

# True when the pid is alive and looks like qemu (or TLR_WATCH_ANY_PID=1).
_watch_own_qemu() {
  local pid=$1 cmd
  kill -0 "$pid" 2>/dev/null || return 1
  [ "${TLR_WATCH_ANY_PID:-}" = 1 ] && return 0
  cmd=$(ps -o command= -p "$pid" 2>/dev/null) || return 1
  case "$cmd" in *qemu*) return 0 ;; esac
  return 1
}

# tlr_watch_check <qemu-pid> <qcow2|-> <label> <log...>
# One poll. Sets W_REASON and prints it plus the last real progress lines to stderr when it trips.
tlr_watch_check() {
  local qpid=$1 qcow2=$2 label=$3; shift 3
  [ "${TLR_VM_WATCH:-1}" = 0 ] && return 0
  local logs=() f hits snap now cpu
  for f in "$@"; do [ -e "$f" ] && logs+=("$f"); done
  [ ${#logs[@]} -gt 0 ] || return 0
  if hits=$(python3 -I "$VM_WATCH_PY" markers "${logs[@]}"); then :; else
    W_REASON="$label: failure marker in the guest log"
    log "$W_REASON"; printf '%s\n' "$hits" | head -5 | sed 's/^/vm-kit:   /' >&2
    _watch_tail "${logs[@]}"
    return 10
  fi
  now=$(date +%s)
  if [ "$qcow2" != "-" ]; then snap=$(python3 -I "$VM_WATCH_PY" snapshot --qcow2 "$qcow2" "${logs[@]}")
  else snap=$(python3 -I "$VM_WATCH_PY" snapshot "${logs[@]}"); fi
  if [ "$snap" != "$W_LAST_SNAP" ]; then W_LAST_SNAP=$snap; W_LAST_MOVE=$now; return 0; fi
  if [ $(( now - W_LAST_MOVE )) -ge "$W_STALL_S" ]; then
    W_REASON="$label: no progress for $(( (now - W_LAST_MOVE) / 60 )) min (limit $(( W_STALL_S / 60 )) min); snapshot: $snap"
    log "$W_REASON"; _watch_tail "${logs[@]}"
    return 11
  fi
  if [ "$W_IDLE_S" -gt 0 ] && [ $(( now - W_LAST_MOVE )) -ge "$W_IDLE_S" ]; then
    cpu=$(ps -o %cpu= -p "$qpid" 2>/dev/null | tr -d ' ')
    if [ -n "$cpu" ] && awk -v c="$cpu" -v t="$W_IDLE_CPU" 'BEGIN { exit !(c + 0 < t + 0) }'; then
      W_REASON="$label: guest idle (qemu cpu ${cpu}%) and no progress for $(( (now - W_LAST_MOVE) / 60 )) min"
      log "$W_REASON"; _watch_tail "${logs[@]}"
      return 12
    fi
  fi
  return 0
}

_watch_tail() {
  log "last real progress lines:"
  python3 -I "$VM_WATCH_PY" progress-tail -n 6 "$@" | cut -c1-160 | sed 's/^/vm-kit:   /' >&2
}

# tlr_watch_stop_qemu <pid>: stop only that qemu.
tlr_watch_stop_qemu() {
  if _watch_own_qemu "$1"; then kill "$1" 2>/dev/null || true; else log "not stopping pid $1: not a live qemu"; fi
}

# tlr_watch_loop <qemu-pid> <qcow2|-> <label> <log...>
# Blocks while qemu runs. Returns 0 when qemu exits by itself, else the tlr_watch_check code after stopping qemu.
tlr_watch_loop() {
  local qpid=$1 rc
  tlr_watch_init
  while kill -0 "$qpid" 2>/dev/null; do
    sleep "$W_POLL_S"
    rc=0; tlr_watch_check "$@" || rc=$?
    if [ "$rc" -ne 0 ]; then tlr_watch_stop_qemu "$qpid"; return "$rc"; fi
  done
  return 0
}

# tlr_watch_bg <qemu-pid> <qcow2|-> <label> <log...>
# Starts a background watcher for a wait that blocks in the caller (an ssh command). On a trip it stops qemu
# and writes the reason to $TLR_WATCH_FLAG; the caller's blocked command then fails, and the caller reports
# tlr_watch_reason. Sets TLR_WATCH_PID and TLR_WATCH_FLAG. Pair with tlr_watch_stop.
tlr_watch_bg() {
  local qpid=$1
  TLR_WATCH_FLAG=$(mktemp "${TMPDIR:-/tmp}/tlr-watch.XXXXXX")
  : > "$TLR_WATCH_FLAG"
  (
    rc=0
    tlr_watch_loop "$@" || rc=$?
    [ "$rc" -eq 0 ] || printf '%s\n' "$W_REASON" > "$TLR_WATCH_FLAG"
  ) &
  TLR_WATCH_PID=$!
  : "$qpid"
}
tlr_watch_tripped() { [ -n "${TLR_WATCH_FLAG:-}" ] && [ -s "$TLR_WATCH_FLAG" ]; }
tlr_watch_reason() { cat "$TLR_WATCH_FLAG" 2>/dev/null || true; }
# tlr_watch_fail_if_tripped: die with the watcher's reason when the background watcher stopped qemu.
tlr_watch_fail_if_tripped() {
  if tlr_watch_tripped; then die "stopped by the watchdog: $(tlr_watch_reason)"; fi
}
tlr_watch_stop() {
  [ -n "${TLR_WATCH_PID:-}" ] && kill "$TLR_WATCH_PID" 2>/dev/null || true
  TLR_WATCH_PID=""
}
tlr_watch_cleanup() { tlr_watch_stop; [ -n "${TLR_WATCH_FLAG:-}" ] && rm -f "$TLR_WATCH_FLAG"; TLR_WATCH_FLAG=""; }
