#!/usr/bin/env bash
# Record how the kernel names every block device, for the is_local allowlist (SPEC §12.7 R-F, AC-6.1).
# Usage: sysfs.sh <out-dir>   (writes plain text, one file per device plus a few global files)
# Per device: readlink -f /sys/dev/block/M:m, the `removable` attribute up the whole ancestor chain,
# multipath/slaves/holders listings, and the device's mountinfo lines. Global: ls -l /sys/block/*/,
# /proc/self/mountinfo, lsblk, and whether nvme0n1 resolves under virtual/nvme-subsystem.
# shellcheck disable=SC2012,SC1091  # ls output is the captured evidence; /etc/os-release is a guest file
set -uo pipefail
out=${1:?out dir}
mkdir -p "$out"

{
  echo "# captured $(date -u +%FT%TZ)"
  echo "kernel=$(uname -r)"; echo "arch=$(uname -m)"
  . /etc/os-release; echo "release=$PRETTY_NAME"
  echo "nvme_core.multipath=$(cat /sys/module/nvme_core/parameters/multipath 2>/dev/null || echo absent)"
  echo "cmdline=$(cat /proc/cmdline)"
} > "$out/_system.txt"

uname -a > "$out/_uname.txt"
ls -l /sys/block/*/ > "$out/_ls-sys-block.txt" 2>&1
ls -l /sys/block/ > "$out/_ls-sys-block-top.txt" 2>&1
cat /proc/self/mountinfo > "$out/_mountinfo.txt"
lsblk -o NAME,MAJ:MIN,TYPE,SIZE,RM,RO,FSTYPE,LABEL,SERIAL,MOUNTPOINT,TRAN,MODEL > "$out/_lsblk.txt" 2>&1
{
  for n in /sys/block/nvme*; do
    [ -e "$n" ] || continue
    echo "$(basename "$n") -> $(readlink -f "$n")"
    case "$(readlink -f "$n")" in
      */virtual/nvme-subsystem/*) echo "  RESOLVES UNDER virtual/nvme-subsystem (native multipath head)" ;;
      *) echo "  does not resolve under virtual/nvme-subsystem" ;;
    esac
  done
  ls -lR /sys/class/nvme-subsystem/ 2>&1 | head -80
} > "$out/_nvme-multipath.txt"

# chain <resolved sysfs path>: each ancestor from the leaf up to /sys/devices, with its removable value.
chain() {
  local p=$1
  while [ "$p" != "/sys" ] && [ "$p" != "/" ] && [ -n "$p" ]; do
    printf '%s' "$p"
    [ -r "$p/removable" ] && printf '  removable=%s' "$(cat "$p/removable")"
    printf '\n'
    p=$(dirname "$p")
  done
}

# Every entry of /sys/dev/block plus every /sys/block entry: NVMe multipath path nodes (nvme0c0n1)
# are hidden from /sys/dev/block but present in /sys/block.
for blk in /sys/dev/block/* /sys/block/*; do
  real=$(readlink -f "$blk")
  name=$(basename "$real")
  [ -e "$out/$name.txt" ] && continue
  mm=$(cat "$real/dev" 2>/dev/null || basename "$blk")
  f="$out/$name.txt"
  {
    echo "== $name ($mm)"
    echo "\$ readlink -f /sys/dev/block/$mm"
    echo "$real"
    echo
    echo "\$ ancestor chain with removable"
    chain "$real"
    echo
    echo "\$ ls -l (device dir)"
    ls -l "$real/" 2>&1
    for sub in multipath slaves holders; do
      if [ -d "$real/$sub" ]; then
        echo; echo "\$ ls -l $sub/"; ls -l "$real/$sub/" 2>&1
      fi
    done
    # An NVMe multipath head lives in virtual/nvme-subsystem/nvme-subsysN/, whose entries link to the
    # controllers (nvmeM). Kernels before 6.14 have no multipath/ folder under the head, so this
    # listing is the only record of which paths the head has.
    case "$real" in
      */virtual/nvme-subsystem/*)
        echo; echo "\$ ls -l subsystem folder $(dirname "$real")/"; ls -l "$(dirname "$real")/" 2>&1 ;;
    esac
    # A partition has its parent disk's dir one level up; list those too.
    parent=$(dirname "$real")
    if [ -f "$real/partition" ]; then
      echo; echo "\$ parent disk $(basename "$parent")"; ls -l "$parent/" 2>&1 | head -40
      for sub in multipath slaves holders; do
        [ -d "$parent/$sub" ] && { echo "\$ ls -l parent $sub/"; ls -l "$parent/$sub/" 2>&1; }
      done
    fi
    echo; echo "\$ mountinfo lines for $mm"
    awk -v mm="$mm" '$3==mm' /proc/self/mountinfo
  } > "$f"
done
echo "captured $(ls "$out" | wc -l) files in $out"
