# Shared helpers for the in-guest scripts. Sourced. Runs as user "tester" over ssh.
# shellcheck shell=bash
# shellcheck disable=SC2034  # KIT_WORK and STICK_LABEL are read by the scripts that source this file
KIT_WORK=/run/tlr-kit            # tmpfs, outside every snapshotted tree
STICK_LABEL=TLRSTICK
log() { echo "[guest $(date +%T)] $*" >&2; }

# Directories whose contents the passes snapshot (AC-5.2: $HOME, plus /tmp and /var/tmp).
snapshot_roots() { printf '%s\n' "$HOME" /tmp /var/tmp "${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"; }

# snapshot <outfile>: one NUL-delimited record per entry (path, type, mode, inode, size, ctime, mtime),
# seven NUL-terminated fields, so tabs and newlines in a path survive. find's stderr goes to
# <outfile>.err and `snapdiff.py check` fails the snapshot on any error line, an empty file, a
# missing $HOME, or a missing canary file. The two FUSE mount points under $XDG_RUNTIME_DIR (gvfs,
# the document portal) deny even root, so they are pruned by path; nothing silences find's errors.
snapshot() {
  local out=$1 root child
  : > "$out"; : > "$out.err"
  # snap_find <maxdepth-args...>: one find run, errors to <out>.err. -xdev keeps the stick and other
  # mounts out, as in AC-5.2.
  snap_find() {
    # shellcheck disable=SC2024  # the redirections are meant to be written by this user, not root
    sudo find "$@" -printf '%p\0%y\0%m\0%i\0%s\0%C@\0%T@\0' >> "$out" 2>> "$out.err" || echo "find exit $? on $*" >> "$out.err"
  }
  while IFS= read -r root; do
    [ -d "$root" ] || continue
    case "$root" in
      /run/user/*)
        # gvfs and doc are FUSE mount points that deny even root, and find stats every entry, so
        # -prune would not avoid the error. List the directory itself, then each child but those two.
        snap_find "$root" -maxdepth 0
        for child in "$root"/* "$root"/.[!.]*; do
          [ -e "$child" ] || [ -L "$child" ] || continue
          case "$(basename "$child")" in gvfs|doc) continue ;; esac
          snap_find "$child" -xdev
        done
        ;;
      *) snap_find "$root" -xdev ;;
    esac
  done < <(snapshot_roots)
  python3 "$(dirname "${BASH_SOURCE[0]}")/snapdiff.py" check "$out" "$HOME" "$HOME/.tlr-canary" "$out.err"
}

# wait_quiet <max-seconds>: return once nothing under the snapshot roots changed for 30 s in a row
# (a fixed sleep missed shader-cache and gvfs writes from desktop startup). Prints one status line.
wait_quiet() {
  local max=$1 start now quiet_since=0 n root
  start=$(date +%s)
  while :; do
    n=0
    while IFS= read -r root; do
      [ -d "$root" ] || continue
      # find exits 1 on unreadable entries (FUSE dirs under /run/user); that must not trip set -e.
      c=$(sudo find "$root" -xdev -newermt '15 seconds ago' 2>/dev/null | wc -l || true)
      n=$(( n + c ))
    done < <(snapshot_roots)
    now=$(date +%s)
    if [ "$n" -eq 0 ]; then
      [ "$quiet_since" -ne 0 ] || quiet_since=$now
      [ $(( now - quiet_since )) -ge 30 ] && { echo "settle=quiet after $(( now - start ))s"; return 0; }
    else
      quiet_since=0
    fi
    if [ $(( now - start )) -ge "$max" ]; then echo "settle=timeout after ${max}s (desktop never went quiet)"; return 0; fi
    sleep 5
  done
}

# Find the stick's mount point (automounted by udisks2/gvfs in the desktop session).
find_stick_mount() {
  local m i
  for _ in $(seq 1 60); do
    m=$(findmnt -rn -S "LABEL=$STICK_LABEL" -o TARGET 2>/dev/null | head -1 || true)
    [ -n "$m" ] && { echo "$m"; return 0; }
    sleep 2
  done
  return 1
}

# If the desktop did not automount in time, ask the session's gvfs to do it, as a user click would.
mount_stick_via_session() {
  local dev
  dev=$(readlink -f "/dev/disk/by-label/$STICK_LABEL" 2>/dev/null) || return 1
  DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/$(id -u)/bus" gio mount -d "$dev" >&2 || return 1
}
