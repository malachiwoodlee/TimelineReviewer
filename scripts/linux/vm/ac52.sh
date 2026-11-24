#!/usr/bin/env bash
# AC-5.2 driver: build a fresh stick, run the control pass and the app pass in separate clean
# overlays, then print the diff report from the stick image.
# Usage: cargo xtask heavy -- scripts/linux/vm/ac52.sh <aarch64|x86_64> <base.qcow2> <fat32|exfat|ext4> [--appimage FILE] [--session xorg|wayland] [--ro] [--smoke]
# --smoke runs the x86_64 smoke set (spec 12.16 item 3) as the app pass instead of the full GUI list.
# --ro attaches the stick read-only (AC-5.4); the report then reads the ssh copy, not the stick.
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=lib.sh
. "$(dirname "$0")/lib.sh"
arch=$1; base=$2; fs=$3; shift 3
appimage=(); session=xorg; ro=(); probe=""; smoke=""
while [ $# -gt 0 ]; do
  case "$1" in
    --appimage) appimage=(--appimage "$2"); shift 2 ;;
    --session) session=$2; shift 2 ;;
    --ro) ro=(--ro); shift ;;
    --probe) probe=1; shift ;;
    --smoke) smoke=1; shift ;;       # the x86_64 smoke set (spec 12.16 item 3) instead of the full app list
    *) die "unknown option $1" ;;
  esac
done
stamp=$(date +%Y%m%d-%H%M%S)
stick="$VM_RUN_DIR/stick-$fs-$stamp.img"
mkdir -p "$VM_RUN_DIR"
"$VM_KIT_DIR/make-stick.sh" "$fs" "$stick" ${appimage[@]+"${appimage[@]}"}
for p in control app; do
  # Only the app pass gets the probe: it writes ~/.cache/tlr-probe and /tmp/TimelineReviewer-test.
  pe=""; [ "$p" = app ] && [ -n "$probe" ] && pe=1
  rp=$p; [ "$p" = app ] && [ -n "$smoke" ] && rp=smoke
  TLR_STUB_PROBE=$pe "$VM_KIT_DIR/run-vm.sh" --arch "$arch" --base "$base" --stick "$stick" --pass "$rp" \
     --run-id "$p-$stamp" --session "$session" ${ro[@]+"${ro[@]}"}
done
# The report's exit status is this script's: 0 PASS or PASS WITH NOTE, 1 FAIL, 2 INCONCLUSIVE (repeat
# once, spec 12.9), 3 no app run, 4 STUB-OK. The verdict line says which of the two zero cases it was.
if [ ${#ro[@]} -eq 0 ]; then
  "$VM_KIT_DIR/read-results.sh" "$stick"
else
  mkdir -p "$VM_RUN_DIR/pair-$stamp"
  cp -R "$VM_RUN_DIR/control-$stamp/results/." "$VM_RUN_DIR/pair-$stamp/"
  cp -R "$VM_RUN_DIR/app-$stamp/results/." "$VM_RUN_DIR/pair-$stamp/"
  python3 "$VM_KIT_DIR/report.py" "$VM_RUN_DIR/pair-$stamp"
fi
