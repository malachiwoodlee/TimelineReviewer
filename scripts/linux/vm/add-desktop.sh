#!/usr/bin/env bash
# Add ubuntu-desktop-minimal to a base that was installed from a live-server ISO (spec 12.16 item 1, E-1).
# Usage (under heavy): cargo xtask heavy -- scripts/linux/vm/add-desktop.sh <aarch64|x86_64> <22.04|24.04>
# Why: the autoinstall `packages: [ubuntu-desktop-minimal]` step failed on the 22.04 arm64 server ISO (curtin
# system-install, "unpacking", exit non-zero, no apt output kept), and the failure left the installer waiting for
# a keypress until its 120 minute timeout. Installing the desktop from the booted base keeps apt's own output.
# The base is modified in place (no overlay): this is the one step that writes to a base after install-base.sh.
# The seed's late-commands already wrote /etc/gdm3/custom.conf, the dconf profile and the sudoers drop-in, so
# dpkg is told to keep those files (--force-confold) and `dconf update` runs once the package is in.
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=lib.sh
. "$(dirname "$0")/lib.sh"
require_heavy
[ $# -eq 2 ] || die "usage: $0 <aarch64|x86_64> <22.04|24.04>"
arch=$1; ver=$2
arch_setup "$arch"; qemu_version_check; require_memory; ssh_opts
base="$VM_BASE_DIR/ubuntu-$ver-$arch"
[ -f "$base.qcow2" ] || die "$base.qcow2 does not exist"
sshp=${SSH_PORT:-2222}
logf="$base.add-desktop.log"
: > "$logf"
log "booting $base.qcow2 to add ubuntu-desktop-minimal (apt output: $logf)"
"$QEMU_BIN" "${QEMU_ARGS[@]}" -m "$GUEST_MEM_MB" -smp "$GUEST_CPUS" \
  -drive if=pflash,format=raw,readonly=on,file="$FW_CODE" \
  -drive if=pflash,format=raw,file="$base.vars.fd" \
  -drive if=none,id=disk0,file="$base.qcow2",format=qcow2 -device virtio-blk-pci,drive=disk0 \
  -netdev "user,id=n0,hostfwd=tcp:127.0.0.1:$sshp-:22" -device virtio-net-pci,netdev=n0 \
  -display none -serial "file:$base.add-desktop.serial" 2> "$base.add-desktop.err" &
qpid=$!
cleanup() { if kill -0 "$qpid" 2>/dev/null; then kill "$qpid" 2>/dev/null || true; fi; }
trap cleanup EXIT
g() { ssh "${SSH_OPTS[@]}" "tester@127.0.0.1" "$@"; }
for _ in $(seq 1 "${TLR_VM_SSH_TRIES:-90}"); do   # 5 s each; TCG guests set TLR_VM_SSH_TRIES higher
  kill -0 "$qpid" 2>/dev/null || die "qemu exited early; see $base.add-desktop.err"
  g true 2> /dev/null && break
  sleep 5
done
g true || die "ssh never came up"
log "ssh up; installing (this downloads about 1 GB)"
set +e
g 'export DEBIAN_FRONTEND=noninteractive; sudo apt-get update 2>&1 && sudo -E apt-get install -y -o Dpkg::Options::=--force-confold -o Dpkg::Options::=--force-confdef ubuntu-desktop-minimal 2>&1 && sudo dconf update 2>&1 && echo ADD_DESKTOP_DONE' > "$logf" 2>&1
rc=$?
set -e
tail -3 "$logf" | cut -c1-200 >&2
grep -q ADD_DESKTOP_DONE "$logf" || die "apt install failed (rc $rc); see $logf"
g 'sudo chown tester:tester /home/tester; sudo mkdir -p /home/tester/.config; sudo touch /home/tester/.config/gnome-initial-setup-done; sudo chown -R tester:tester /home/tester/.config; ls -ld /home/tester' >&2 || true
g 'sudo mkdir -p /etc/gdm3 /etc/dconf/profile /etc/dconf/db/local.d; grep -q AutomaticLoginEnable /etc/gdm3/custom.conf 2> /dev/null || printf "[daemon]\nAutomaticLoginEnable=true\nAutomaticLogin=tester\n" | sudo tee /etc/gdm3/custom.conf > /dev/null; ls /etc/dconf/db/local.d/00-tlr-vm /etc/dconf/profile/user' >&2 || true
g 'sudo systemctl set-default graphical.target; dpkg -l ubuntu-desktop-minimal | tail -1; command -v gdm3' >&2 || true
g 'sudo systemctl poweroff' 2> /dev/null || true
for _ in $(seq 1 60); do kill -0 "$qpid" 2>/dev/null || break; sleep 2; done
log "done: $base.qcow2 now has ubuntu-desktop-minimal ($(du -h "$base.qcow2" | awk '{print $1}'))"
