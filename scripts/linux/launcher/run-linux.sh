#!/bin/sh
# run-linux.sh: optional launcher for the TimelineReviewer AppImage.
#
# Start it with `sh run-linux.sh [files...]`. Reading the script through sh
# works even when the drive is mounted noexec or is FAT32.
#
# What it does:
#   1. Finds the AppImage for this CPU (x86_64 or aarch64) beside this script.
#   2. Copies it to a private folder in RAM ($XDG_RUNTIME_DIR, else /dev/shm)
#      and marks the copy executable.
#   3. Sets TLR_PORTABLE_DIR to this script's folder, so settings, layouts, and
#      temp files stay on the drive.
#   4. Adds --appimage-extract-and-run (unpacking into RAM) when FUSE is missing.
#   5. Deletes the RAM copy when the app exits.
# It writes nothing under $HOME.

set -u

say() { printf '%s\n' "run-linux.sh: $*" >&2; }
die() { say "error: $*"; exit 1; }

# Traps first, so a signal at any later point cleans up. The handlers cope with
# empty variables. Two windows can't be closed in POSIX sh: a signal between
# mktemp returning and the assignment to $work leaves an empty folder in the RAM
# directory, and SIGKILL can't be trapped at all.
work=
app_pid=
launching=0
pending=0
# shellcheck disable=SC2329 # called through trap
cleanup() {
    [ -n "$work" ] && rm -rf "$work"
}
# shellcheck disable=SC2329 # called through trap
on_signal() {
    if [ -n "$app_pid" ]; then
        # Pass the signal to the app so it can exit cleanly.
        kill -TERM "$app_pid" 2>/dev/null
    elif [ "$launching" -eq 1 ]; then
        # The app is starting but its PID isn't recorded yet. Kill it once it is.
        pending=1
    else
        # Nothing started. Exit so the EXIT trap deletes the RAM copy.
        exit 130
    fi
}
trap cleanup EXIT
trap on_signal INT TERM HUP QUIT

# Folder that holds this script (the portable root). $0 is the path sh was given.
script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" 2>/dev/null && pwd -P) || die "cannot resolve the script folder"
start_dir=$(pwd -P) || die "cannot resolve the current folder"

# 1. Pick the AppImage that matches this CPU.
arch=$(uname -m)
case $arch in
    x86_64 | amd64) arch=x86_64 ;;
    aarch64 | arm64) arch=aarch64 ;;
    *) die "unsupported CPU '$arch' (need x86_64 or aarch64)" ;;
esac

image=
count=0
for f in "$script_dir"/TimelineReviewer_*_"$arch".AppImage; do
    if [ -f "$f" ]; then
        image=$f
        count=$((count + 1))
    fi
done
[ "$count" -gt 0 ] || die "no TimelineReviewer_*_$arch.AppImage in $script_dir"
if [ "$count" -gt 1 ]; then
    say "error: $count $arch AppImages in $script_dir:"
    for f in "$script_dir"/TimelineReviewer_*_"$arch".AppImage; do
        [ -f "$f" ] && say "  $f"
    done
    die "keep one AppImage per CPU type in this folder, then run the launcher again"
fi

# 2. Choose the RAM folder.
ram=${XDG_RUNTIME_DIR:-}
if [ -z "$ram" ] || [ ! -d "$ram" ] || [ ! -w "$ram" ]; then
    ram=/dev/shm
    say "warning: XDG_RUNTIME_DIR is unset or not writable; using /dev/shm"
fi
[ -d "$ram" ] && [ -w "$ram" ] || die "no writable RAM folder ($ram)"

work=$(mktemp -d "$ram/timelinereviewer.XXXXXX") || die "cannot create a folder in $ram"
chmod 700 "$work"

copy="$work/$(basename "$image")"
say "copying $(basename "$image") to $work"
cp "$image" "$copy" || die "copy to RAM failed (is there enough free memory?)"
chmod +x "$copy" || die "chmod failed on the RAM copy"

# 3. Resolve relative file arguments against the folder the examiner ran this
#    from. The AppImage changes folders before the app starts, so a relative path
#    would otherwise point at the wrong place.
n=$#
while [ "$n" -gt 0 ]; do
    a=$1
    shift
    case $a in
        -*) ;; # an option, leave it
        /*) ;; # already absolute
        *)
            # An empty argument stays empty.
            if [ -n "$a" ] && [ -e "$start_dir/$a" ]; then
                a="$start_dir/$a"
            fi
            ;;
    esac
    set -- "$@" "$a"
    n=$((n - 1))
done

TLR_PORTABLE_DIR=$script_dir
export TLR_PORTABLE_DIR
OWD=$start_dir
export OWD

# 4. FUSE check: the runtime needs /dev/fuse and a fusermount helper.
fuse_ok=1
[ -r /dev/fuse ] && [ -w /dev/fuse ] || fuse_ok=0
# APPIMAGE_EXTRACT_AND_RUN forces extract mode when it is set at all, even when
# empty. The runtime checks only that the variable exists (getenv != NULL), so
# the launcher must agree: an empty value would otherwise start the app in
# extract mode through the runtime, with the host's TMPDIR instead of $work.
[ -n "${APPIMAGE_EXTRACT_AND_RUN+x}" ] && fuse_ok=0
if ! command -v fusermount3 >/dev/null 2>&1 && ! command -v fusermount >/dev/null 2>&1; then
    fuse_ok=0
fi

# Probe the RAM copy once. Status 126 means the kernel refused to run it, which
# is a noexec mount. (An app that exits 126 later is not this case.)
"$copy" --appimage-version >/dev/null 2>&1
if [ $? -eq 126 ]; then
    say "the RAM copy could not run; $ram may be mounted noexec"
    say "see the fallbacks in LINUX.md (in the release assets): remount with exec, or reformat the drive"
    exit 126
fi

launching=1
if [ "$fuse_ok" -eq 1 ]; then
    "$copy" "$@" &
else
    say "FUSE is not available; unpacking into $work instead"
    # Tell the app where the host's real temp folder is, so its read-only
    # store goes there and not into RAM.
    TLR_HOST_TMPDIR=${TMPDIR:-/tmp}
    export TLR_HOST_TMPDIR
    TMPDIR=$work
    export TMPDIR
    "$copy" --appimage-extract-and-run "$@" &
fi
app_pid=$!
launching=0
if [ "$pending" -eq 1 ]; then
    kill -TERM "$app_pid" 2>/dev/null
    sleep 1
    kill -TERM "$app_pid" 2>/dev/null
fi

# 5. Wait for the app. A trapped signal interrupts wait, so keep waiting until
#    the app is gone, then take its real exit status before the EXIT trap
#    deletes the RAM copy.
wait "$app_pid"
status=$?
while kill -0 "$app_pid" 2>/dev/null; do
    wait "$app_pid"
    status=$?
    # 127 means the PID is not our child (a reused PID). Stop waiting.
    [ "$status" -eq 127 ] && break
done
exit "$status"
