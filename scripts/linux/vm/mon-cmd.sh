#!/usr/bin/env bash
# Send one command to a running guest's QEMU monitor.
# Usage: mon-cmd.sh <run-id> '<monitor command>'   e.g. mon-cmd.sh pull-1 'device_del stickdev'
# The socket path is in $VM_RUN_DIR/<run-id>/monitor.path while the guest runs.
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=lib.sh
. "$(dirname "$0")/lib.sh"
[ $# -eq 2 ] || die "usage: $0 <run-id> '<monitor command>'"
sock=$(cat "$VM_RUN_DIR/$1/monitor.path") || die "no monitor.path for run $1"
[ -S "$sock" ] || die "monitor socket $sock is gone (guest not running)"
{ printf '%s\n' "$2"; sleep 1; } | socat - "UNIX-CONNECT:$sock"
