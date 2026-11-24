#!/usr/bin/env bash
# Unattended base-image install (autoinstall) for one arch and Ubuntu release.
# Usage (under heavy): cargo xtask heavy -- scripts/linux/vm/install-base.sh <aarch64|x86_64> <22.04|24.04> <iso> [--server]
#   --server  the ISO is a live-server image; ubuntu-desktop-minimal is added (no desktop ISO exists
#             for 22.04 arm64). Without it the ISO is the desktop image and nothing is added.
# Output: $VM_BASE_DIR/ubuntu-<ver>-<arch>.qcow2 plus its EFI vars file. Boots the ISO's kernel
# directly with "autoinstall", so there is no GRUB menu to drive.
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=lib.sh
. "$(dirname "$0")/lib.sh"
require_heavy
[ $# -ge 3 ] || die "usage: $0 <arch> <ver> <iso> [--server]"
arch=$1; ver=$2; iso=$3; server=${4:-}
arch_setup "$arch"; qemu_version_check
# The exact ISO this base is built from must match the hash fetch-iso.sh recorded after checking
# Ubuntu's signed SHA256SUMS. The hash goes into $base.iso-hashes.txt.
iso_sha=$(verify_iso_hash "$iso")
log "ISO sha256 $iso_sha matches iso-hashes.txt"
require_memory
mkdir -p "$VM_BASE_DIR" "$VM_KEY_DIR"
base="$VM_BASE_DIR/ubuntu-$ver-$arch"
[ ! -e "$base.qcow2" ] || die "$base.qcow2 exists; delete it first (one base at a time)"

# Harness ssh key, kept outside the repo.
[ -f "$VM_KEY_DIR/id_ed25519" ] || ssh-keygen -q -t ed25519 -N '' -C tlr-vm-kit -f "$VM_KEY_DIR/id_ed25519"
pub=$(cat "$VM_KEY_DIR/id_ed25519.pub")

work=$(mktemp -d "$VM_CACHE/install.XXXXXX")
qpid=""
# On any exit (including Ctrl-C and errors) stop the QEMU this script started, then clean up.
cleanup() {
  if [ -n "$qpid" ] && kill -0 "$qpid" 2>/dev/null; then kill "$qpid" 2>/dev/null || true; fi
  rm -rf "$work"
}
trap cleanup EXIT
# Seed: a small FAT image labeled CIDATA, which cloud-init's NoCloud source reads.
if [ -n "$server" ]; then pk="  packages:
    - ubuntu-desktop-minimal"; else pk=""; fi
mkdir -p "$work/seed"
{
  while IFS= read -r line; do
    case "$line" in
      *@SSH_PUBKEY@*) printf '%s\n' "${line%%@SSH_PUBKEY@*}$pub${line##*@SSH_PUBKEY@}" ;;
      *@EXTRA_PACKAGES@*) [ -z "$pk" ] || printf '%s\n' "$pk" ;;
      *) printf '%s\n' "$line" ;;
    esac
  done < "$VM_KIT_DIR/seed/user-data.tmpl"
} > "$work/seed/user-data"
printf 'instance-id: tlr-base-%s-%s\nlocal-hostname: tlr-vm\n' "$ver" "$arch" > "$work/seed/meta-data"
truncate -s 64M "$work/seed.img"
sdev=$(hdiutil attach -imagekey diskimage-class=CRawDiskImage -nomount "$work/seed.img" | awk 'NR==1 {print $1}')
newfs_msdos -F 32 -v CIDATA "$sdev" >/dev/null
hdiutil detach "$sdev" >/dev/null
smnt=$(hdiutil attach -imagekey diskimage-class=CRawDiskImage "$work/seed.img" | awk -F'\t' 'NF>=3 {print $3}' | tail -1)
cp "$work/seed/user-data" "$work/seed/meta-data" "$smnt"/
sync; hdiutil detach "$smnt" >/dev/null

# The ISO's kernel and initrd, so the command line can carry "autoinstall".
bsdtar -xf "$iso" -C "$work" casper/vmlinuz casper/initrd
qemu-img create -q -f qcow2 "$base.qcow2" 40G
cp "$FW_VARS_SRC" "$base.vars.fd"
printf '%s  %s\n' "$iso_sha" "$(basename "$iso")" > "$base.iso-hashes.txt"

log "installing $ver $arch from $(basename "$iso"); serial log: $base.install.log"
start=$(date +%s)
"$QEMU_BIN" "${QEMU_ARGS[@]}" -m "$GUEST_MEM_MB" -smp "$GUEST_CPUS" \
  -drive if=pflash,format=raw,readonly=on,file="$FW_CODE" \
  -drive if=pflash,format=raw,file="$base.vars.fd" \
  -drive if=none,id=disk0,file="$base.qcow2",format=qcow2 -device virtio-blk-pci,drive=disk0 \
  -device virtio-scsi-pci,id=scsi0 \
  -drive if=none,id=cd0,file="$iso",format=raw,media=cdrom,readonly=on -device scsi-cd,drive=cd0,bus=scsi0.0 \
  -drive if=none,id=seed0,file="$work/seed.img",format=raw -device virtio-blk-pci,drive=seed0 \
  -netdev user,id=n0 -device virtio-net-pci,netdev=n0 \
  -kernel "$work/casper/vmlinuz" -initrd "$work/casper/initrd" \
  -append "autoinstall quiet --- console=ttyAMA0 console=ttyS0" \
  -display none -serial "file:$base.install.log" -no-reboot 2> "$base.install.err" &
qpid=$!
echo "$qpid" > "$work/qemu.pid"
# Timeout: poll from this shell (no helper subshell that could outlive us and signal a reused pid)
# and stop only our own QEMU after 120 minutes.
waited=0
while kill -0 "$qpid" 2>/dev/null; do
  sleep 5; waited=$((waited + 5))
  if [ "$waited" -ge $(( ${TLR_VM_INSTALL_MAX_MIN:-120} * 60 )) ]; then log "installer timed out after ${TLR_VM_INSTALL_MAX_MIN:-120} minutes; stopping qemu $qpid"; kill "$qpid" 2>/dev/null || true; break; fi
done
wait "$qpid" 2>/dev/null || true
log "installer exited after $(( $(date +%s) - start )) s; disk $(du -h "$base.qcow2" | awk '{print $1}')"
