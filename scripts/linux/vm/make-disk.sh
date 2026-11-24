#!/usr/bin/env bash
# Create an empty sparse raw disk image for run-vm.sh --data-disk, --nvme or --usb-disk.
# Usage: make-disk.sh <out.img> [size-MB] [--force]   (default 1024 MB). The guest formats it
# (guest/datadisk.sh), because macOS has no mkfs for btrfs or XFS. An existing <out.img> is an
# error unless --force; paths under base/ are always refused.
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=lib.sh
. "$(dirname "$0")/lib.sh"
out=""; size=1024; force=""
for a in "$@"; do
  case "$a" in
    --force) force=1 ;;
    *[!0-9]*) if [ -z "$out" ]; then out=$a; else die "unexpected argument $a"; fi ;;
    *) size=$a ;;
  esac
done
[ -n "$out" ] || die "usage: $0 <out.img> [size-MB] [--force]"
guard_output "$out" "$force"
rm -f "$out"
truncate -s "${size}M" "$out"
log "created sparse disk $out (${size} MB)"
