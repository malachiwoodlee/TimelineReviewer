# Shared settings and helpers for the VM kit (SPEC linux-appimage §4.5, M-L4). Sourced, not run.
# shellcheck shell=bash
# shellcheck disable=SC2034  # this file only defines settings; the scripts that source it read them

VM_KIT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
VM_CACHE="${TLR_VM_CACHE:-$HOME/Library/Caches/TimelineReviewer-dev/vm}"
VM_ISO_DIR="$VM_CACHE/iso"
VM_BASE_DIR="$VM_CACHE/base"
VM_RUN_DIR="$VM_CACHE/runs"
VM_KEY_DIR="$VM_CACHE/key"
QEMU_SHARE="${QEMU_SHARE:-/opt/homebrew/share/qemu}"
E2FS_SBIN="${E2FS_SBIN:-/opt/homebrew/opt/e2fsprogs/sbin}"
GUEST_USER=tester
GUEST_MEM_MB=4096   # hard ceiling from the brief: 4 GB per guest
GUEST_CPUS="${TLR_VM_CPUS:-4}"

die() { echo "vm-kit: $*" >&2; exit 1; }
log() { echo "vm-kit: $*" >&2; }

# QEMU never runs outside `cargo xtask heavy --` (heavy.lock keeps Docker and QEMU apart).
# The variable must name a live pid that heavy.lock records as its holder and that is an ancestor of
# this process. A pid copied from somewhere else (or $$) does not pass.
require_heavy() {
  # guppi exception (tle-ry9.11, x86_64 lane): TLR_VM_NO_HEAVY=1 skips the lock check so an x86_64 guest can
  # run beside the aarch64 seat's guest, which holds the lock. Unset by default; every other run is unchanged.
  if [ "${TLR_VM_NO_HEAVY:-}" = 1 ]; then log "warning: TLR_VM_NO_HEAVY=1, heavy lock not required (guppi exception)"; return 0; fi
  [ -n "${TLR_HEAVY_LOCK_HELD:-}" ] || die "run this under: cargo xtask heavy -- $0 ..."
  kill -0 "$TLR_HEAVY_LOCK_HELD" 2>/dev/null || die "TLR_HEAVY_LOCK_HELD names a dead pid"
  local lock holder p
  # Same path as xtask (xtask/src/paths.rs): $TLR_DEV_CACHE counts only with TLR_DEV_CACHE_TEST=1.
  lock="$HOME/Library/Caches/TimelineReviewer-dev/heavy.lock"
  if [ "${TLR_DEV_CACHE_TEST:-}" = 1 ] && [ -n "${TLR_DEV_CACHE:-}" ]; then lock="$TLR_DEV_CACHE/heavy.lock"; fi
  holder=$(awk -F= '$1=="pid" {print $2}' "$lock" 2>/dev/null || true)
  [ "$holder" = "$TLR_HEAVY_LOCK_HELD" ] || die "heavy.lock records pid '${holder:-none}', not $TLR_HEAVY_LOCK_HELD"
  # The file only names a holder; a held flock proves it. macOS has no flock(1), so probe with
  # python3: if we can take the lock, nobody holds it and the recorded pid is stale or forged.
  # shellcheck disable=SC2016  # the program text is python's, not this shell's
  python3 -c '
import fcntl, sys
f = open(sys.argv[1], "rb")
try:
    fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
except OSError:
    sys.exit(0)
sys.exit(1)
' "$lock" || die "heavy.lock at $lock is not held (stale or forged pid file)"
  p=$$
  while [ "$p" -gt 1 ]; do
    [ "$p" = "$TLR_HEAVY_LOCK_HELD" ] && return 0
    p=$(ps -o ppid= -p "$p" | tr -d ' ')
    [ -n "$p" ] || break
  done
  die "pid $TLR_HEAVY_LOCK_HELD holds heavy.lock but is not an ancestor of this script"
}

# Refuse to overwrite an existing file unless force=1; never write under the base/ folder.
guard_output() {
  local path=$1 force=${2:-}
  case "$(cd "$(dirname "$path")" 2>/dev/null && pwd)/$(basename "$path")" in
    "$VM_BASE_DIR"/*) die "refusing to write under $VM_BASE_DIR: $path" ;;
  esac
  if [ -e "$path" ] && [ "$force" != 1 ]; then die "$path exists; pass --force to replace it"; fi
}

# Check a downloaded or supplied ISO against the hash recorded by fetch-iso.sh (which verified it
# against Ubuntu's signed SHA256SUMS). Prints the hash it checked.
verify_iso_hash() {
  local iso=$1 want got
  want=$(awk -v n="$(basename "$iso")" '$2==n {print $1; exit}' "$VM_KIT_DIR/iso-hashes.txt" 2>/dev/null)
  [ -n "$want" ] || die "$(basename "$iso") has no entry in iso-hashes.txt; run fetch-iso.sh for it first"
  got=$(shasum -a 256 "$iso" | awk '{print $1}')
  [ "$got" = "$want" ] || die "SHA-256 of $iso is $got; iso-hashes.txt records $want"
  echo "$got"
}

# Refuse to start a guest when Docker is up or free memory is below the guest size plus headroom.
require_memory() {
  # Docker Desktop idling with no containers is tolerated (the kit never quits user apps); a running
  # container is not. TLR_VM_ALLOW_DOCKER=0 makes any Docker Desktop process fatal.
  if pgrep -qf 'com.docker.backend' 2>/dev/null; then
    if [ "${TLR_VM_ALLOW_DOCKER:-1}" = 0 ]; then
      die "Docker Desktop is running; QEMU and Docker never run together. Quit Docker yourself, then retry."
    fi
    if [ -n "$(docker ps -q 2>/dev/null)" ]; then
      die "Docker has running containers; QEMU and Docker never run together."
    fi
    log "warning: Docker Desktop is up but idle (no containers); continuing"
  fi
  # macOS's own "memory free percentage" counts compressed and reclaimable pages; raw vm_stat free
  # pages read near zero on a healthy Mac.
  local pct total_mb avail_mb
  pct=$(memory_pressure | awk '/free percentage/ {gsub("%","",$NF); print $NF}')
  total_mb=$(( $(sysctl -n hw.memsize) / 1048576 ))
  avail_mb=$(( total_mb * pct / 100 ))
  log "available memory about ${avail_mb} MB (${pct}% of ${total_mb} MB free); guest takes ${GUEST_MEM_MB} MB"
  [ "$avail_mb" -ge $((GUEST_MEM_MB + 2048)) ] || die "not enough free memory to start a ${GUEST_MEM_MB} MB guest"
}

# Pin qemu 11.x so the recipe matches what the spec measured.
qemu_version_check() {
  local v
  v=$(qemu-system-aarch64 --version | awk 'NR==1 {print $4}')
  case "$v" in 11.*) ;; *) log "warning: QEMU $v, the spec measured 11.1.3" ;; esac
}

# Prints the qemu machine/firmware args for an arch. Sets QEMU_BIN, QEMU_ARGS (array), FW_VARS_SRC.
arch_setup() {
  case "$1" in
    aarch64)
      QEMU_BIN=qemu-system-aarch64
      FW_CODE="$QEMU_SHARE/edk2-aarch64-code.fd"
      FW_VARS_SRC="$QEMU_SHARE/edk2-arm-vars.fd"   # the 64 MiB aarch64 vars template is edk2-arm-vars.fd
      # shellcheck disable=SC2054  # commas are part of QEMU option values, not array separators
      QEMU_ARGS=(-machine virt,gic-version=3 -accel hvf -cpu host
                 -device virtio-gpu-pci -device qemu-xhci -device usb-kbd -device usb-tablet)
      ;;
    x86_64)
      QEMU_BIN=qemu-system-x86_64
      FW_CODE="$QEMU_SHARE/edk2-x86_64-code.fd"
      FW_VARS_SRC="$QEMU_SHARE/edk2-i386-vars.fd"
      # shellcheck disable=SC2054  # commas are part of QEMU option values, not array separators
      QEMU_ARGS=(-machine q35 -accel tcg,thread=multi -cpu max
                 -device virtio-gpu-pci -device qemu-xhci -device usb-kbd -device usb-tablet)
      ;;
    *) die "arch must be aarch64 or x86_64" ;;
  esac
  [ -f "$FW_CODE" ] || die "missing firmware $FW_CODE"
  [ -f "$FW_VARS_SRC" ] || die "missing firmware vars $FW_VARS_SRC"
}

ssh_opts() {
  SSH_OPTS=(-i "$VM_KEY_DIR/id_ed25519" -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null
            -o LogLevel=ERROR -o ConnectTimeout=5 -o IdentitiesOnly=yes -p "${SSH_PORT:-2222}")
}
