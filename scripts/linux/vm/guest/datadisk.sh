#!/usr/bin/env bash
# Format and mount the second virtio-blk disk (serial TLRDATA) for AC-6.2b.
# Usage: datadisk.sh <btrfs|xfs|ext4>   Mounts at /mnt/tlr-data, owned by tester.
# The mkfs tools install into the run's overlay only (and for the ext4 case nothing is needed).
set -euo pipefail
fs=${1:?btrfs|xfs|ext4}
dev=/dev/disk/by-id/virtio-TLRDATA
[ -e "$dev" ] || { echo "no $dev (attach with run-vm.sh --data-disk)" >&2; exit 2; }
export DEBIAN_FRONTEND=noninteractive
case "$fs" in
  btrfs) command -v mkfs.btrfs >/dev/null || { sudo apt-get update -qq; sudo apt-get install -y -qq btrfs-progs >/dev/null; }
         sudo mkfs.btrfs -q -f -L TLRDATA "$dev" ;;
  xfs)   command -v mkfs.xfs >/dev/null || { sudo apt-get update -qq; sudo apt-get install -y -qq xfsprogs >/dev/null; }
         sudo mkfs.xfs -q -f -m reflink=1 -L TLRDATA "$dev" ;;
  ext4)  sudo mkfs.ext4 -q -F -L TLRDATA "$dev" ;;
  *) echo "fs must be btrfs, xfs or ext4" >&2; exit 2 ;;
esac
sudo mkdir -p /mnt/tlr-data
sudo mount "$dev" /mnt/tlr-data
sudo chown "$(id -u):$(id -g)" /mnt/tlr-data
mkdir -p /mnt/tlr-data/evidence /mnt/tlr-data/cache
findmnt -no FSTYPE,OPTIONS /mnt/tlr-data
