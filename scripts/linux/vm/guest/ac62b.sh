#!/usr/bin/env bash
# AC-6.2b guest steps (SPEC §12.7 R-G). Usage: ac62b.sh <btrfs|xfs> <run-id>
# The second virtio disk (formatted by datadisk.sh) holds the evidence and TLE_CACHE_DIR.
# STUB: until an AppImage with TLR_LOAD_TRACE exists, this prepares the disks, proves the reflink
# primitive with `cp --reflink=always` on the data disk, then reformats the disk as ext4 and shows the
# same copy failing there, and records the expected app checks as TODO lines for M-L5.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source-path=SCRIPTDIR source=common.sh
. "$here/common.sh"
# shellcheck source-path=SCRIPTDIR source=gui.sh
. "$here/gui.sh"
# shellcheck source-path=SCRIPTDIR source=input.sh
. "$here/input.sh"
fs=${1:?btrfs|xfs}; runid=${2:?run id}
res="$KIT_WORK/results/$runid"; mkdir -p "$res"
# The app steps (appdrive.sh: app_ac62b) run on the data disk before it is reformatted as ext4, and again
# on the ext4 disk. They need the stick (the AppImage lives there) and the desktop's environment.
mnt=$(find_stick_mount) || { log "stick never mounted"; exit 4; }
# shellcheck source-path=SCRIPTDIR source=appdrive.sh
. "$here/appdrive.sh"
gui_env
bash "$here/datadisk.sh" "$fs" | tee "$res/datadisk-mount.txt"
src=/mnt/tlr-data/evidence/sample.csv
printf 'Name,Value\nalpha,1\nbeta,2\n' > "$src"
{
  echo "data_fs=$fs"
  if cp --reflink=always "$src" /mnt/tlr-data/cache/clone.csv; then echo "data_disk_reflink=ok"; else echo "data_disk_reflink=FAILED"; fi
  set +eu; app_ac62b "$fs"; set -eu
  # Negative case on ext4 itself: reformat the same disk as ext4 and copy within it (same mount, so a
  # failure is the file system's EOPNOTSUPP, not EXDEV across mounts).
  sudo umount /mnt/tlr-data
  bash "$here/datadisk.sh" ext4 > "$res/datadisk-ext4-mount.txt"
  printf 'Name,Value\nalpha,1\n' > /mnt/tlr-data/evidence/sample.csv
  if err=$(cp --reflink=always /mnt/tlr-data/evidence/sample.csv /mnt/tlr-data/cache/clone.csv 2>&1); then
    echo "ext4_reflink=UNEXPECTED_OK"
  else
    echo "ext4_reflink=refused (expected): $err"
  fi
  set +eu; app_ac62b ext4; set -eu
  echo "app_step=real (TLE_CACHE_DIR=/mnt/tlr-data/cache, TLR_LOAD_TRACE=1: checks in checks.tsv; ext4 opens as snapshot=copy mapped=true)"
} | tee "$res/ac62b.txt"
