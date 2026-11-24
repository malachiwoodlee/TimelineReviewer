#!/usr/bin/env bash
# Boot a clean base through a throwaway qcow2 overlay with a USB stick attached, run one in-guest
# pass over ssh, pull the results to the Mac, and power off. QEMU runs only under the heavy lock.
#
# Usage (from the repo root):
#   cargo xtask heavy -- scripts/linux/vm/run-vm.sh --arch aarch64 --base <base.qcow2> \
#       --stick <stick.img> --pass control|app|sysfs|ac62b|pull|mapscheck [options]
# Passes:
#   control, app   AC-5.2 snapshot passes (guest/pass.sh); app drives the whole GUI list (guest/appdrive.sh)
#   smoke          the x86_64 smoke set (spec 12.16 item 3) as an AC-5.2 app pass: pairs with a control pass
#   about          Help > About link: the browser's cwd must be $HOME (guest/about.sh); no AC-5.2 snapshot
#   fixes          the tle-ry9.47/.49/.48/.51 checks (sub-windows, dialog start folder, grid font, Ctrl+C order),
#                  in mount mode and in extract-and-run mode (guest/fixes.sh); no AC-5.2 snapshot
#                  (a browser writes its profile under $HOME). Screenshots land in <run>/results/<id>/screens/.
#   sysfs          record the block-device sysfs layout (guest/sysfs.sh) into --capture-dir
#   ac62b          AC-6.2b: format --data-disk as --data-fs, run guest/ac62b.sh (stub app step)
#   pull           AC-6.11: guest/pull.sh before, host `device_del` on the stick, guest/pull.sh after
#   mapscheck      SPEC §12.13: guest/maps-selftest.sh runs the maps check against stand-in launches
# Options:
#   --ro               attach the stick read-only (QEMU readonly=on); results come back over ssh only
#   --data-disk FILE   second virtio-blk disk (serial TLRDATA); make one with make-disk.sh
#   --data-fs FS       btrfs|xfs|ext4, for --pass ac62b
#   --nvme FILE        emulated NVMe disk (serial TLRNVME); the kernel may or may not make a multipath head
#   --nvme-multipath   with --nvme: a shared subsystem and two controllers, which forces a native
#                      multipath head (virtual/nvme-subsystem) in a kernel with nvme_core.multipath=Y
#   --usb-disk FILE    extra removable usb-storage disk (serial TLRUSB)
#   --capture-dir DIR  where --pass sysfs copies its files (default: $VM_RUN_DIR/sysfs-captures)
#   --capture-name N   subfolder name under it (default: the base name, e.g. ubuntu-24.04-aarch64)
#   --kernel PREFIX    boot an older kernel first (e.g. 6.8): installs linux-image-generic into the
#                      overlay, points GRUB at it, reboots, and checks `uname -r` (guest/boot-kernel.sh)
#   --run-id ID, --session xorg|wayland, --keep (keep overlay), --gui (QEMU window),
#   --shell            after boot and prep, skip the pass and leave the guest up until Enter
# The QEMU monitor listens on a unix socket (printed at start; mon-cmd.sh talks to it), so a test can
# run `device_del stickdev` or `info block`. Guest memory is capped at 4 GB (lib.sh). aarch64 uses
# HVF, x86_64 uses TCG (slow).
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=lib.sh
. "$(dirname "$0")/lib.sh"

arch=aarch64; base=""; stick=""; pass=""; ro=""; runid=""; session=xorg; keep=""; gui=""; shell=""
data_disk=""; data_fs=""; nvme=""; nvme_mp=""; usb_disk=""; capture_dir=""; capture_name=""; kernel=""
while [ $# -gt 0 ]; do
  case "$1" in
    --arch) arch=$2; shift 2 ;;
    --base) base=$2; shift 2 ;;
    --stick) stick=$2; shift 2 ;;
    --pass) pass=$2; shift 2 ;;
    --ro) ro=1; shift ;;
    --run-id) runid=$2; shift 2 ;;
    --session) session=$2; shift 2 ;;
    --keep) keep=1; shift ;;
    --gui) gui=1; shift ;;
    --shell) shell=1; shift ;;
    --data-disk) data_disk=$2; shift 2 ;;
    --data-fs) data_fs=$2; shift 2 ;;
    --nvme) nvme=$2; shift 2 ;;
    --nvme-multipath) nvme_mp=1; shift ;;
    --usb-disk) usb_disk=$2; shift 2 ;;
    --capture-dir) capture_dir=$2; shift 2 ;;
    --capture-name) capture_name=$2; shift 2 ;;
    --kernel) kernel=$2; shift 2 ;;
    *) die "unknown option $1" ;;
  esac
done
[ -f "$base" ] && [ -f "$stick" ] || die "need --base and --stick files"
case "$pass" in control|app|smoke|about|fixes|sysfs|ac62b|pull|mapscheck) ;; *) die "--pass must be control, app, smoke, about, fixes, sysfs, ac62b, pull or mapscheck" ;; esac
[ "$pass" != ac62b ] || { [ -f "$data_disk" ] && [ -n "$data_fs" ] || die "--pass ac62b needs --data-disk and --data-fs"; }
[ -z "$nvme" ] || [ -f "$nvme" ] || die "no such --nvme file"
[ -z "$usb_disk" ] || [ -f "$usb_disk" ] || die "no such --usb-disk file"
[ -z "$data_disk" ] || [ -f "$data_disk" ] || die "no such --data-disk file"
require_heavy
arch_setup "$arch"; qemu_version_check
require_memory
[ -f "$VM_KEY_DIR/id_ed25519" ] || die "no kit ssh key; run install-base.sh first"
runid=${runid:-$pass-$(date +%Y%m%d-%H%M%S)}
run="$VM_RUN_DIR/$runid"
mkdir -p "$run"
vars="${base%.qcow2}.vars.fd"
[ -f "$vars" ] || die "missing $vars (EFI vars saved by install-base.sh)"

# Fresh overlay and fresh EFI vars per run, so one run cannot contaminate the next.
qemu-img create -q -f qcow2 -b "$base" -F qcow2 "$run/overlay.qcow2"
cp "$vars" "$run/vars.fd"
SSH_PORT=${SSH_PORT:-2222}
ssh_opts

stick_drive="if=none,id=stick0,file=$stick,format=raw"
[ -z "$ro" ] || stick_drive="$stick_drive,readonly=on"
display=(-display none); [ -z "$gui" ] || display=(-display cocoa)

extra=()
[ -z "$data_disk" ] || extra+=(-drive "if=none,id=data0,file=$data_disk,format=raw" -device "virtio-blk-pci,drive=data0,serial=TLRDATA")
if [ -n "$nvme" ]; then
  extra+=(-drive "if=none,id=nvm0,file=$nvme,format=raw")
  if [ -n "$nvme_mp" ]; then
    extra+=(-device "nvme-subsys,id=subsys0,nqn=nqn.2026-11.tlr:subsys0"
            -device "nvme,id=ctrla,serial=TLRNVME,subsys=subsys0"
            -device "nvme,id=ctrlb,serial=TLRNVME,subsys=subsys0"
            -device "nvme-ns,drive=nvm0,bus=ctrla,nsid=1")
  else
    extra+=(-device "nvme,id=ctrla,serial=TLRNVME,drive=nvm0")
  fi
fi
[ -z "$usb_disk" ] || extra+=(-drive "if=none,id=usb1,file=$usb_disk,format=raw" -device "usb-storage,id=usbdisk,drive=usb1,removable=on,serial=TLRUSB")

# Monitor socket. A unix socket path must stay under 104 bytes on macOS, so it lives in a short
# private directory (removed on exit), not under the long cache path.
sockdir=$(mktemp -d "${TLR_VM_SOCK_DIR:-/tmp}/tlrvm.XXXXXX")
chmod 700 "$sockdir"
MON_SOCK="$sockdir/mon.sock"
echo "$MON_SOCK" > "$run/monitor.path"
mon() { # send one monitor command, print the reply
  { printf '%s\n' "$1"; sleep 1; } | socat - "UNIX-CONNECT:$MON_SOCK" 2>&1 | tee -a "$run/monitor.log"
}

# Screenshots: the guest asks 10.0.2.100:4444, QEMU runs shot-handler.sh per connection, and the handler
# takes a monitor screendump into <run>/results/<id>/screens/ (the guest writes no picture itself).
mkdir -p "$run/results/$runid/screens"
export TLR_SHOT_DIR="$run/results/$runid/screens" TLR_SHOT_MON="$MON_SOCK"
t0=$(date +%s)
"$QEMU_BIN" "${QEMU_ARGS[@]}" -m "$GUEST_MEM_MB" -smp "$GUEST_CPUS" \
  -drive if=pflash,format=raw,readonly=on,file="$FW_CODE" \
  -drive if=pflash,format=raw,file="$run/vars.fd" \
  -drive if=none,id=disk0,file="$run/overlay.qcow2",format=qcow2 -device virtio-blk-pci,drive=disk0 \
  -netdev "user,id=n0,hostfwd=tcp:127.0.0.1:$SSH_PORT-:22,guestfwd=tcp:10.0.2.100:4444-cmd:$VM_KIT_DIR/shot-handler.sh" -device virtio-net-pci,netdev=n0 \
  -drive "$stick_drive" -device usb-storage,id=stickdev,drive=stick0,removable=on \
  ${extra[@]+"${extra[@]}"} \
  "${display[@]}" -serial "file:$run/serial.log" -monitor "unix:$MON_SOCK,server,nowait" \
  2> "$run/qemu.err" &
qpid=$!
echo "$qpid" > "$run/qemu.pid"
cleanup() {
  # Only the QEMU this script started.
  if kill -0 "$qpid" 2>/dev/null; then kill "$qpid" 2>/dev/null || true; fi
  rm -rf "$sockdir"
  [ -n "$keep" ] || rm -f "$run/overlay.qcow2"
}
trap cleanup EXIT
# shellcheck disable=SC2029  # callers build the remote command on purpose; the client expands it
g() { ssh "${SSH_OPTS[@]}" "$GUEST_USER@127.0.0.1" "$@"; }
cp_to() { scp -q -i "$VM_KEY_DIR/id_ed25519" -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -P "$SSH_PORT" "$@"; }
# gpass <script args...>: run a guest script, fail loudly with its exit code, keep its log.
gpass() {
  local rc
  set +e
  g "bash ${TLR_VM_TRACE:+-x }/run/tlr-kit/bin/$*" 2>&1 | tee -a "$run/pass.log"
  rc=${PIPESTATUS[0]}
  set -e
  [ "$rc" -eq 0 ] || die "in-guest step '$*' exited $rc; see $run/pass.log"
}

log "run $runid: monitor socket $MON_SOCK; waiting for ssh (qemu pid $qpid)"
for _ in $(seq 1 "${TLR_VM_SSH_TRIES:-180}"); do   # 5 s each; TCG guests set TLR_VM_SSH_TRIES higher
  kill -0 "$qpid" 2>/dev/null || die "qemu exited early; see $run/serial.log and $run/qemu.err"
  g true 2>/dev/null && break
  sleep 5
done
g true || die "ssh never came up; see $run/serial.log"
log "ssh up after $(( $(date +%s) - t0 )) s"

g 'sudo install -d -o tester -g tester /run/tlr-kit/bin'
cp_to "$VM_KIT_DIR"/guest/*.sh "$VM_KIT_DIR"/guest/*.py "$GUEST_USER@127.0.0.1:/run/tlr-kit/bin/"
g "bash /run/tlr-kit/bin/prep.sh $session" 2>&1 | tee "$run/prep.log"
mkdir -p "$run/results"
if [ -n "$kernel" ]; then
  gpass "boot-kernel.sh $kernel"
  log "waiting for the guest to reboot onto kernel $kernel"
  sleep 20
  up=""
  for _ in $(seq 1 120); do
    kill -0 "$qpid" 2>/dev/null || die "qemu exited during the reboot; see $run/qemu.err"
    up=$(g 'uname -r' 2>/dev/null || true)
    case "$up" in "$kernel".*) break ;; esac
    sleep 5
  done
  case "$up" in "$kernel".*) log "guest is up on kernel $up" ;; *) die "guest did not come back on kernel $kernel (uname -r: '$up')" ;; esac
  # /run is a tmpfs, so the kit folder is gone after the reboot. Name /run/tlr-kit itself: install -d
  # makes missing parents owned by root, and the passes write results under it as tester.
  g 'sudo install -d -o tester -g tester /run/tlr-kit /run/tlr-kit/bin'
  cp_to "$VM_KIT_DIR"/guest/*.sh "$VM_KIT_DIR"/guest/*.py "$GUEST_USER@127.0.0.1:/run/tlr-kit/bin/"
fi
if [ -n "$shell" ]; then
  log "guest is up on ssh port $SSH_PORT; press Enter to continue"; read -r _
else
  case "$pass" in
    control|app) gpass "pass.sh $pass $runid ${SETTLE_SECONDS:-420} ${TLR_STUB_PROBE:+probe}" ;;
    smoke) gpass "pass.sh app $runid ${SETTLE_SECONDS:-420} '' smoke" ;;
    about) gpass "about.sh $runid" ;;
    fixes) gpass "fixes.sh $runid" ;;
    sysfs)
      gpass "sysfs.sh /run/tlr-kit/results/$runid/sysfs"
      ;;
    ac62b) gpass "ac62b.sh $data_fs $runid" ;;
    mapscheck) gpass "maps-selftest.sh $runid" ;;
    pull)
      gpass "pull.sh before $runid"
      log "device_del stickdev (the drive pull)"
      mon "device_del stickdev" > /dev/null
      sleep 3
      mon "info usb" > /dev/null || true
      gpass "pull.sh after $runid"
      ;;
  esac
  cp_to -r "$GUEST_USER@127.0.0.1:/run/tlr-kit/results/$runid" "$run/results/" || die "could not copy results out of the guest"
  case "$pass" in
    control|app|smoke) [ -s "$run/results/$runid/env.txt" ] && [ -f "$run/results/$runid/diff.tsv" ] \
                   || die "no $pass results came back (env.txt or diff.tsv missing)" ;;
  esac
  if [ "$pass" = sysfs ]; then
    dest="${capture_dir:-$VM_RUN_DIR/sysfs-captures}/${capture_name:-$(basename "${base%.qcow2}")}"
    mkdir -p "$dest"
    cp -R "$run/results/$runid/sysfs/." "$dest/"
    log "sysfs capture: $dest ($(find "$dest" -type f | wc -l | tr -d ' ') files)"
  fi
fi
log "powering off the guest"
g 'sudo systemctl poweroff' 2>/dev/null || true
for _ in $(seq 1 60); do kill -0 "$qpid" 2>/dev/null || break; sleep 2; done
log "run $runid done in $(( $(date +%s) - t0 )) s; results in $run/results/$runid"
