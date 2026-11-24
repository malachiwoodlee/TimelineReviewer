#!/usr/bin/env python3
"""vm_watch.py: failure markers and progress snapshots for VM kit installs and waits (tle-ry9.53).

  vm_watch.py markers FILE...            exit 1 and print each hit when a log holds a failure marker
  vm_watch.py snapshot [--qcow2 F] FILE...   print one line that changes only when something real moved
  vm_watch.py progress-tail [-n N] FILE...   print the last N lines that are not noise

Used through lib-watch.sh. Tests: `python3 -I scripts/linux/vm/test_vm_watch.py`.

A marker is a line that means the guest cannot finish: the subiquity "An error occurred" prompt, a
crash report, a curtin or subiquity command that returned non-zero, a kernel panic, an emergency-mode
prompt, an apt or dpkg error, or the kernel OOM killer. Lines that merely contain "Failed" or "Error"
are not markers. Healthy firmware, shutdown, and service output holds many of them (UEFI "Image ... start
failed", "Failed unmounting /cdrom", "Dependency failed for sssd", "GRUB failed boot detection").
"""
import hashlib
import os
import re
import sys

ANSI = re.compile(r"\x1b\[[0-9;?=]*[A-Za-z]")

# (name, regex). A line is stripped of terminal escapes before matching.
MARKERS = [
    ("subiquity-error-prompt", re.compile(r"^An error occurred\. Press enter to start a shell")),
    ("crash-report", re.compile(r"written to /var/crash/\S+\.crash")),
    ("command-failed", re.compile(r"^finish:.*Command '.*' returned non-zero exit status \d+")),
    ("kernel-panic", re.compile(r"Kernel panic - not syncing")),
    ("emergency-mode", re.compile(r"You are in emergency mode|Entering emergency mode|Give root password for maintenance|Press Enter for maintenance")),
    ("apt-error", re.compile(r"^E: |^dpkg: error processing|Sub-process /usr/bin/dpkg returned an error code")),
    ("oom-kill", re.compile(r"Out of memory: Killed process")),
]

# Lines that repeat while the guest is stuck or idle. They never count as progress.
NOISE = [
    re.compile(r"subiquity/Network/_send_update: CHANGE"),
    re.compile(r"^\s*$"),
]
STAGE = re.compile(r"^start:\s+(subiquity/\S+)")


def _lines(path):
    try:
        with open(path, "r", errors="replace") as f:
            for n, line in enumerate(f, 1):
                yield n, ANSI.sub("", line.rstrip("\n"))
    except OSError:
        return


def find_markers(paths):
    """Return [(file, line_no, marker_name, text)] for every marker line in the files."""
    hits = []
    for p in paths:
        for n, line in _lines(p):
            for name, rx in MARKERS:
                if rx.search(line):
                    hits.append((p, n, name, line[:200]))
                    break
    return hits


def is_noise(line):
    return any(rx.search(line) for rx in NOISE)


def real_lines(path):
    return [(n, line) for n, line in _lines(path) if not is_noise(line)]


def snapshot(paths, qcow2=None):
    """One string. It changes when the qcow2 grows, a log gains a non-noise line, or the stage moves."""
    parts = []
    if qcow2:
        try:
            parts.append("disk=%d" % (os.stat(qcow2).st_blocks * 512))
        except OSError:
            parts.append("disk=?")
    count = 0
    stage = ""
    h = hashlib.sha1()
    for p in paths:
        for _, line in real_lines(p):
            count += 1
            m = STAGE.match(line)
            if m:
                stage = m.group(1)
            h.update(line.encode("utf-8", "replace"))
    parts.append("lines=%d" % count)
    parts.append("stage=%s" % stage)
    parts.append("sum=%s" % h.hexdigest()[:12])
    return " ".join(parts)


def progress_tail(paths, n=8):
    out = []
    for p in paths:
        out.extend(line[:200] for _, line in real_lines(p))
    return out[-n:]


def main(argv):
    if len(argv) < 2:
        print(__doc__, file=sys.stderr)
        return 2
    cmd, rest = argv[1], argv[2:]
    if cmd == "markers":
        hits = find_markers(rest)
        for p, n, name, text in hits:
            print("MARKER %s %s:%d: %s" % (name, os.path.basename(p), n, text))
        return 1 if hits else 0
    if cmd == "snapshot":
        qcow2 = None
        if rest[:1] == ["--qcow2"]:
            qcow2, rest = rest[1], rest[2:]
        print(snapshot(rest, qcow2))
        return 0
    if cmd == "progress-tail":
        n = 8
        if rest[:1] == ["-n"]:
            n, rest = int(rest[1]), rest[2:]
        for line in progress_tail(rest, n):
            print(line)
        return 0
    print("unknown command %s" % cmd, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
