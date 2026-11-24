#!/usr/bin/env bash
# Mac-side reader: attach a stick image and print the AC-5.2 diff report.
# Usage: read-results.sh <stick.img> [--keep-copy DIR]
# FAT32 and exFAT attach read-only with hdiutil. ext4 cannot be mounted on macOS, so its results/
# folder is extracted with debugfs (e2fsprogs) without mounting. A read-only stick has no results
# folder; read its run folder under $VM_RUN_DIR/<run-id>/results instead:
#   report.py $VM_RUN_DIR/<run-id>/results
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=lib.sh
. "$(dirname "$0")/lib.sh"
[ $# -ge 1 ] || die "usage: $0 <stick.img> [--keep-copy DIR]"
img=$1; keep=${3:-}
tmp=$(mktemp -d "${TMPDIR:-/tmp}/tlr-read.XXXXXX")
out=$tmp
trap 'rm -rf "$tmp"' EXIT

# Filesystem sniff: ext4 magic at 0x438, exFAT name at 3, FAT32 name at 82.
magic=$(dd if="$img" bs=1 skip=1080 count=2 2>/dev/null | xxd -p)
oem=$(dd if="$img" bs=1 skip=3 count=8 2>/dev/null | LC_ALL=C tr -d '\0')
fat=$(dd if="$img" bs=1 skip=82 count=8 2>/dev/null | LC_ALL=C tr -d '\0')
if [ "$magic" = "53ef" ]; then
  fs=ext4
  "$E2FS_SBIN/debugfs" -R "rdump /results $out" "$img" >/dev/null 2>&1 || die "no results/ folder on $img"
elif [ "${oem%% *}" = "EXFAT" ] || [ "${fat%% *}" = "FAT32" ]; then
  fs=$([ "${oem%% *}" = "EXFAT" ] && echo exfat || echo fat32)
  mnt=$(hdiutil attach -readonly -imagekey diskimage-class=CRawDiskImage "$img" | awk -F'\t' 'NF>=3 {print $3}' | tail -1)
  [ -n "$mnt" ] || die "hdiutil could not attach $img"
  if [ -d "$mnt/results" ]; then cp -R "$mnt/results"/. "$out"/; fi
  hdiutil detach "$mnt" >/dev/null
else
  die "unrecognised filesystem in $img"
fi
# debugfs rdump nests the folder; normalise to <out>/<run-id>/env.txt.
[ -d "$out/results" ] && out="$out/results"
if [ -n "$keep" ]; then mkdir -p "$keep" && cp -R "$out"/. "$keep"/; fi
echo "stick $img ($fs): $(find "$out" -mindepth 1 -maxdepth 1 -type d | wc -l | tr -d ' ') run folder(s)"
python3 "$VM_KIT_DIR/report.py" "$out"
