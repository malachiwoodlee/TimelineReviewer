#!/usr/bin/env bash
# Screenshot service for the guest scripts. run-vm.sh wires it to the guest address 10.0.2.100:4444
# with QEMU's `guestfwd=...-cmd:`: each guest connection starts one copy of this script, with the
# connection as stdin and stdout. The guest sends one line, the shot name ([A-Za-z0-9._-]+), and the
# script asks the QEMU monitor for a `screendump` of the guest's display, converts it to PNG, and
# answers `ok <file>` or `fail <reason>`. The picture comes from QEMU's virtual GPU, so it works on
# Xorg and Wayland alike and the guest writes nothing (AC-5.2). Environment from run-vm.sh:
# TLR_SHOT_DIR (where the PNGs go) and TLR_SHOT_MON (the monitor socket).
set -uo pipefail
read -r -t 20 name || { echo "fail no name"; exit 0; }
case "$name" in
  ''|*[!A-Za-z0-9._-]*) echo "fail bad name"; exit 0 ;;
esac
[ -d "${TLR_SHOT_DIR:-}" ] && [ -S "${TLR_SHOT_MON:-}" ] || { echo "fail no shot dir or monitor"; exit 0; }
ppm="$TLR_SHOT_DIR/$name.ppm"
png="$TLR_SHOT_DIR/$name.png"
{ printf 'screendump %s\n' "$ppm"; sleep 1.2; } | socat - "UNIX-CONNECT:$TLR_SHOT_MON" > /dev/null 2>&1
[ -s "$ppm" ] || { echo "fail no screendump"; exit 0; }
if sips -s format png "$ppm" --out "$png" > /dev/null 2>&1; then rm -f "$ppm"; echo "ok $png"; else echo "fail convert (kept $ppm)"; fi
