#!/usr/bin/env bash
# Boot the guest on an older kernel (for the pre-6.14 NVMe multipath capture, tle-ry9.30).
# Usage: boot-kernel.sh <version-prefix, e.g. 6.8>
# Installs the distro's GA kernel into the run's overlay (apt: linux-image-generic), points GRUB's
# default at that kernel, and schedules a reboot five seconds out so this ssh call returns.
# run-vm.sh --kernel waits for the guest to come back and checks `uname -r`.
set -euo pipefail
want=${1:?kernel prefix, e.g. 6.8}
export DEBIAN_FRONTEND=noninteractive
sudo apt-get update -qq
sudo apt-get install -y -qq linux-image-generic >/dev/null
ver=$(find /boot -maxdepth 1 -name "vmlinuz-${want}.*-generic" | sed 's|.*/vmlinuz-||' | sort -V | tail -1)
[ -n "$ver" ] || { echo "no installed kernel matching $want after installing linux-image-generic" >&2; exit 1; }
uuid=$(findmnt -no UUID /)
echo "booting $ver (root UUID $uuid)"
sudo sed -i "s|^GRUB_DEFAULT=.*|GRUB_DEFAULT=\"gnulinux-advanced-$uuid>gnulinux-$ver-advanced-$uuid\"|" /etc/default/grub
sudo update-grub >/dev/null 2>&1
grep '^GRUB_DEFAULT' /etc/default/grub
sudo systemd-run --on-active=5 --quiet systemctl reboot
