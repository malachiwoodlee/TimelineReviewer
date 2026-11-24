#!/usr/bin/env bash
# Build a raw "USB stick" image on the Mac, formatted and populated with the in-guest scripts.
# Usage: make-stick.sh <fat32|exfat|ext4> <out.img> [--size-mb N] [--appimage FILE] [--force]
# An existing <out.img> is an error unless --force; paths under base/ are always refused.
# Read-only sticks are not a format: attach any image with run-vm.sh --ro (QEMU readonly=on).
# The image has no partition table (filesystem starts at sector 0); the guest still sees /dev/sdX
# and udisks2 automounts it with its default options, which is what AC-3.1/AC-4.1 test.
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=lib.sh
. "$(dirname "$0")/lib.sh"
[ $# -ge 2 ] || die "usage: $0 <fat32|exfat|ext4> <out.img> [--size-mb N] [--appimage FILE]"
fs=$1; out=$2; shift 2
size_mb=512; appimage=""; force=""
while [ $# -gt 0 ]; do
  case "$1" in
    --force) force=1; shift ;;
    --size-mb) size_mb=$2; shift 2 ;;
    --appimage) appimage=$2; shift 2 ;;
    *) die "unknown option $1" ;;
  esac
done
LABEL=TLRSTICK
guard_output "$out" "$force"
rm -f "$out"
stage=$(mktemp -d "${TMPDIR:-/tmp}/tlr-stick.XXXXXX")
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/vmkit"
cp "$VM_KIT_DIR"/guest/*.sh "$stage/vmkit/"
[ -z "$appimage" ] || cp "$appimage" "$stage/"
# The build's own hash file rides along as expected.sha256; the app steps (guest/appdrive.sh) hash the
# AppImage on the stick and compare. Match that against BUILD-RECORD.txt too, on the Mac, after the run.
[ -z "$appimage" ] || [ ! -f "$appimage.sha256" ] || cp "$appimage.sha256" "$stage/expected.sha256"
mkdir -p "$stage/fixtures"
printf 'Name,Value\nalpha,1\nbeta,2\ngamma,3\n' > "$stage/fixtures/sample.csv"
# The launcher (AC-6.11 pull pass starts the app through it) and the app steps' fixtures: tl.csv is a
# 4000-row timeline with a distinctive search term (needle) in a few rows; big.csv has 400000 rows, so
# a scroll to the end reads blocks the first screen never touched (R-D, AC-6.11).
cp "$VM_KIT_DIR/../launcher/run-linux.sh" "$stage/"
awk 'BEGIN { print "Timestamp,Host,Event,Detail,Count"
  for (i = 1; i <= 4000; i++) printf "2026-01-%02d 10:%02d:%02d,host%d,%s,%s,%d\n", (i % 28) + 1, (i / 60) % 60, i % 60, i % 7, (i % 5 == 0 ? "logon" : "process"), (i % 997 == 0 ? "needle-" i : "row-" i), i }' > "$stage/fixtures/tl.csv"
awk 'BEGIN { print "Timestamp,Host,Event,Detail,Count"
  for (i = 1; i <= 400000; i++) printf "2026-02-%02d 11:%02d:%02d,host%d,evt%d,detail-%d-padding-padding-padding,%d\n", (i % 28) + 1, (i / 60) % 60, i % 60, i % 13, i % 9, i, i }' > "$stage/fixtures/big.csv"

case "$fs" in
  ext4)
    # mke2fs -d fills the image without mounting (macOS cannot mount ext4). tester is uid 1000.
    truncate -s "${size_mb}M" "$out"
    "$E2FS_SBIN/mke2fs" -q -t ext4 -L "$LABEL" -E root_owner=1000:1000 -d "$stage" "$out"
    ;;
  fat32|exfat)
    truncate -s "${size_mb}M" "$out"
    dev=$(hdiutil attach -imagekey diskimage-class=CRawDiskImage -nomount "$out" | awk 'NR==1 {print $1}')
    case "$fs" in
      fat32) newfs_msdos -F 32 -v "$LABEL" "$dev" >/dev/null ;;
      exfat) newfs_exfat -v "$LABEL" "$dev" >/dev/null ;;
    esac
    hdiutil detach "$dev" >/dev/null
    mnt=$(hdiutil attach -imagekey diskimage-class=CRawDiskImage "$out" | awk -F'\t' 'NF>=3 {print $3}' | tail -1)
    [ -n "$mnt" ] || die "could not mount $out"
    cp -R "$stage"/. "$mnt"/
    sync
    hdiutil detach "$mnt" >/dev/null
    ;;
  *) die "format must be fat32, exfat or ext4" ;;
esac
log "built $fs stick $out (${size_mb} MB, label $LABEL)"
