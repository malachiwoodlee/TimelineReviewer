#!/usr/bin/env bash
# Build a test base from Ubuntu's official CLOUD IMAGE plus ubuntu-desktop-minimal (spec 12.16 item 1, E-1,
# amended 2026-11-22). Used for the x86_64 bases: the live-server installer's desktop step failed under TCG
# (curtin exit 100) and left the guest without network config, sudoers or autologin.
# Usage (under heavy, or TLR_VM_NO_HEAVY=1 for the guppi exception):
#   scripts/linux/vm/install-cloud-base.sh <x86_64|aarch64> <22.04|24.04>
# Output: $VM_BASE_DIR/ubuntu-<ver>-<arch>.{qcow2,vars.fd,image-sha256.txt, cloud-base.serial}.
# Steps: download the image from cloud-images.ubuntu.com, check SHA256SUMS against its signature (the UEC
# Image Automatic Signing Key, pinned by fingerprint; fail closed), convert to a 20 GB qcow2, build a NoCloud
# seed (label cidata) that creates `tester` with the kit ssh key, passwordless sudo, DHCP on every NIC, then
# installs ubuntu-desktop-minimal and writes the same settings install-base.sh's late-commands write (GDM
# autologin, dconf: no lock and no idle, apt timers off, no first-run wizard). The guest powers itself off
# when done. One boot under TCG; the watchdog (lib-watch.sh, tle-ry9.53) ends a stalled run.
# Knobs: TLR_VM_STALL_MIN (default 45 under TCG), TLR_VM_INSTALL_MAX_MIN (default 360), TLR_VM_NO_HEAVY=1.
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=lib.sh
. "$(dirname "$0")/lib.sh"
# shellcheck source-path=SCRIPTDIR source=lib-watch.sh
. "$VM_KIT_DIR/lib-watch.sh"
require_heavy
[ $# -eq 2 ] || die "usage: $0 <arch> <ver>"
arch=$1; ver=$2
case "$ver" in 22.04|24.04) ;; *) die "ver must be 22.04 or 24.04" ;; esac
case "$arch" in x86_64) img_arch=amd64 ;; aarch64) img_arch=arm64 ;; *) die "arch must be x86_64 or aarch64" ;; esac
arch_setup "$arch"; qemu_version_check
require_memory
free_gb=$(df -g "$VM_CACHE" 2>/dev/null | awk 'NR==2 {print $4}' || echo 0)
[ "${free_gb:-0}" -ge 16 ] || die "only ${free_gb:-0} GB free; the base needs room and the floor is 8 GB"
mkdir -p "$VM_BASE_DIR" "$VM_KEY_DIR" "$VM_ISO_DIR"
base="$VM_BASE_DIR/ubuntu-$ver-$arch"
[ ! -e "$base.qcow2" ] || die "$base.qcow2 exists; delete it first (one base at a time)"
[ -f "$VM_KEY_DIR/id_ed25519" ] || ssh-keygen -q -t ed25519 -N '' -C tlr-vm-kit -f "$VM_KEY_DIR/id_ed25519"
pub=$(cat "$VM_KEY_DIR/id_ed25519.pub")

# ---- download and verify ------------------------------------------------------------------------------
url="https://cloud-images.ubuntu.com/releases/$ver/release"
name="ubuntu-$ver-server-cloudimg-$img_arch.img"
PINNED_FPR=D2EB44626FDDC30B513D5BB71A5D6C4C7DB87C81   # "UEC Image Automatic Signing Key <cdimage@ubuntu.com>"
work=$(mktemp -d "$VM_CACHE/cloudbase.XXXXXX")
gh=$(mktemp -d /tmp/tlrgpg.XXXXXX); chmod 700 "$gh"
qpid=""
cleanup() {
  tlr_watch_cleanup
  if [ -n "$qpid" ] && kill -0 "$qpid" 2>/dev/null; then kill "$qpid" 2>/dev/null || true; fi
  GNUPGHOME=$gh gpgconf --kill all 2>/dev/null || true
  rm -rf "$work" "$gh"
}
trap cleanup EXIT
curl -fsSL "$url/SHA256SUMS" -o "$gh/SHA256SUMS" || die "cannot fetch $url/SHA256SUMS"
curl -fsSL "$url/SHA256SUMS.gpg" -o "$gh/SHA256SUMS.gpg" || die "cannot fetch $url/SHA256SUMS.gpg"
export GNUPGHOME=$gh
gpg --batch -q --keyserver hkps://keyserver.ubuntu.com --recv-keys "$PINNED_FPR" 2>/dev/null \
  || die "could not fetch the Ubuntu cloud image signing key $PINNED_FPR (fail closed)"
status=$(gpg --batch --status-fd 1 --verify "$gh/SHA256SUMS.gpg" "$gh/SHA256SUMS" 2>/dev/null || true)
printf '%s\n' "$status" | grep -q "^\[GNUPG:\] VALIDSIG $PINNED_FPR " \
  || die "SHA256SUMS.gpg is not a valid signature by $PINNED_FPR (fail closed)"
log "SHA256SUMS signature verified against pinned key $PINNED_FPR"
want=$(awk -v n="*$name" '$2==n {print $1}' "$gh/SHA256SUMS")
[ -n "$want" ] || die "$name is not listed in $url/SHA256SUMS"
img="$VM_ISO_DIR/$name"
if [ -f "$img" ] && [ "$(shasum -a 256 "$img" | awk '{print $1}')" = "$want" ]; then
  log "cached $name matches"
else
  curl -fL -C - -o "$img" "$url/$name"
  got=$(shasum -a 256 "$img" | awk '{print $1}')
  [ "$got" = "$want" ] || { rm -f "$img"; die "SHA-256 mismatch for $name: got $got, Ubuntu lists $want (file deleted)"; }
fi
log "verified $name sha256=$want"

# ---- disk, vars, seed ---------------------------------------------------------------------------------
qemu-img convert -O qcow2 "$img" "$base.qcow2"
qemu-img resize -q "$base.qcow2" 20G
cp "$FW_VARS_SRC" "$base.vars.fd"
printf '%s  %s  %s/SHA256SUMS\n' "$want" "$name" "$url" > "$base.image-sha256.txt"

mkdir -p "$work/seed"
printf 'instance-id: tlr-cloudbase-%s-%s\nlocal-hostname: tlr-vm\n' "$ver" "$arch" > "$work/seed/meta-data"
cat > "$work/seed/network-config" <<'EOF'
version: 2
ethernets:
  alleths:
    match: {name: "e*"}
    dhcp4: true
    dhcp6: false
EOF
# user-data. The finish script runs last, as root, after the package install; its steps mirror
# seed/user-data.tmpl's late-commands, and the sudoers drop-in is the same text.
cat > "$work/seed/user-data" <<EOF
#cloud-config
hostname: tlr-vm
ssh_pwauth: false
disable_root: true
users:
  - name: tester
    gecos: tester
    shell: /bin/bash
    lock_passwd: true
    sudo: ALL=(ALL) NOPASSWD:ALL
    ssh_authorized_keys:
      - "$pub"
write_files:
  - path: /usr/local/sbin/tlr-finish.sh
    permissions: '0755'
    content: |
      #!/bin/bash
      exec > /dev/console 2>&1
      set -x
      export DEBIAN_FRONTEND=noninteractive
      apt-get update || exit 1
      apt-get install -y -o Dpkg::Options::=--force-confold -o Dpkg::Options::=--force-confdef ubuntu-desktop-minimal || exit 1
      # A virtual-only kernel has no DRM driver for the GNOME session; the cloud image may ship one.
      case "\$(uname -r)" in *kvm*|*virtual*) apt-get install -y linux-generic || exit 1 ;; esac
      echo "tester ALL=(ALL) NOPASSWD:ALL" > /etc/sudoers.d/90-tlr-vm && chmod 440 /etc/sudoers.d/90-tlr-vm
      mkdir -p /etc/gdm3 /etc/dconf/profile /etc/dconf/db/local.d /etc/apt/apt.conf.d
      printf "[daemon]\nAutomaticLoginEnable=true\nAutomaticLogin=tester\n" > /etc/gdm3/custom.conf
      printf "user-db:user\nsystem-db:local\n" > /etc/dconf/profile/user
      printf "[org/gnome/desktop/screensaver]\nlock-enabled=false\nidle-activation-enabled=false\n[org/gnome/desktop/session]\nidle-delay=uint32 0\n[org/gnome/desktop/notifications]\nshow-banners=false\n[org/gnome/settings-daemon/plugins/power]\nsleep-inactive-ac-type=\"nothing\"\n" > /etc/dconf/db/local.d/00-tlr-vm
      dconf update
      printf "APT::Periodic::Update-Package-Lists \"0\";\nAPT::Periodic::Unattended-Upgrade \"0\";\n" > /etc/apt/apt.conf.d/99-tlr-vm
      mkdir -p /home/tester/.config && touch /home/tester/.config/gnome-initial-setup-done && chown -R tester:tester /home/tester
      # DHCP on every NIC through networkd; the desktop package's NetworkManager catch-all would compete.
      rm -f /etc/netplan/01-network-manager-all.yaml
      printf "network:\n  version: 2\n  renderer: networkd\n  ethernets:\n    alleths:\n      match: {name: \"e*\"}\n      dhcp4: true\n" > /etc/netplan/60-tlr-dhcp.yaml
      chmod 600 /etc/netplan/60-tlr-dhcp.yaml
      systemctl set-default graphical.target
      # Later boots have no seed; keep cloud-init from re-running or rewriting the network config.
      touch /etc/cloud/cloud-init.disabled
      sync
      echo TLR-CLOUDBASE-DONE
      systemctl poweroff
runcmd:
  - [ bash, -c, "/usr/local/sbin/tlr-finish.sh || { echo TLR-CLOUDBASE-FAILED > /dev/console; systemctl poweroff; }" ]
EOF
hdiutil makehybrid -quiet -iso -joliet -default-volume-name cidata -o "$work/seed.iso" "$work/seed" >/dev/null
[ -s "$work/seed.iso" ] || die "hdiutil makehybrid made no seed.iso"

# ---- boot once ----------------------------------------------------------------------------------------
serial="$base.cloud-base.serial"; : > "$serial"
log "booting $(basename "$base").qcow2 once to run cloud-init and install ubuntu-desktop-minimal; serial log: $serial"
start=$(date +%s)
"$QEMU_BIN" "${QEMU_ARGS[@]}" -m "$GUEST_MEM_MB" -smp "$GUEST_CPUS" \
  -drive if=pflash,format=raw,readonly=on,file="$FW_CODE" \
  -drive if=pflash,format=raw,file="$base.vars.fd" \
  -drive if=none,id=disk0,file="$base.qcow2",format=qcow2 -device virtio-blk-pci,drive=disk0 \
  -drive if=none,id=seed0,file="$work/seed.iso",format=raw,readonly=on -device virtio-blk-pci,drive=seed0 \
  -netdev user,id=n0 -device virtio-net-pci,netdev=n0 \
  -display none -serial "file:$serial" 2> "$base.cloud-base.err" &
qpid=$!
tlr_watch_bg "$qpid" "$base.qcow2" "cloud-base $ver $arch" "$serial"
max_s=$(( ${TLR_VM_INSTALL_MAX_MIN:-360} * 60 ))
while kill -0 "$qpid" 2>/dev/null; do
  sleep 10
  if tlr_watch_tripped; then break; fi
  if [ $(( $(date +%s) - start )) -ge "$max_s" ]; then log "no finish after ${TLR_VM_INSTALL_MAX_MIN:-360} minutes; stopping qemu $qpid"; kill "$qpid" 2>/dev/null || true; break; fi
done
wait "$qpid" 2>/dev/null || true
tlr_watch_fail_if_tripped
grep -q 'TLR-CLOUDBASE-DONE' "$serial" || die "no TLR-CLOUDBASE-DONE in $serial (TLR-CLOUDBASE-FAILED: $(grep -c 'TLR-CLOUDBASE-FAILED' "$serial"))"
log "base built after $(( $(date +%s) - start )) s; disk $(du -h "$base.qcow2" | awk '{print $1}')"
