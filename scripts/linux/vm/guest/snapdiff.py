#!/usr/bin/env python3
"""snapdiff.py: snapshot helpers for the AC-5.2 passes.

  snapdiff.py BEFORE AFTER
      Print created, deleted and changed paths between two snapshots. A snapshot is a stream of
      NUL-terminated records, seven fields each: path, type, mode, inode, size, ctime, mtime
      (guest/common.sh snapshot). Any difference in a field is a change, directories included: a
      file created and deleted under $HOME still moves its parent's mtime and ctime. Output is one
      line per path: KIND<TAB>path<TAB>detail, with backslash, tab and newline in a path escaped as
      \\\\, \\t and \\n so every record stays on one line.
  snapdiff.py check SNAPSHOT HOME CANARY ERRFILE
      Exit non-zero (and say why) when the snapshot is empty, malformed, lacks $HOME itself or the
      canary file, or find wrote anything to ERRFILE.
"""
import sys

FIELDS = 7


def esc(p):
    return p.replace("\\", "\\\\").replace("\t", "\\t").replace("\n", "\\n")


def load(p):
    with open(p, "rb") as f:
        raw = f.read()
    parts = raw.split(b"\0")
    if parts and parts[-1] == b"":
        parts.pop()
    if len(parts) % FIELDS:
        raise ValueError("%s: %d fields is not a multiple of %d" % (p, len(parts), FIELDS))
    d = {}
    for i in range(0, len(parts), FIELDS):
        rec = [x.decode("utf-8", errors="surrogateescape") for x in parts[i:i + FIELDS]]
        d[rec[0]] = tuple(rec[1:])
    return d


def check(snap, home, canary, errfile):
    problems = []
    try:
        d = load(snap)
    except (OSError, ValueError) as e:
        print("snapshot check FAILED: %s" % e, file=sys.stderr)
        return 1
    if not d:
        problems.append("snapshot is empty")
    if home not in d:
        problems.append("snapshot does not list $HOME (%s)" % home)
    if canary not in d:
        problems.append("snapshot does not list the canary file %s" % canary)
    try:
        err = open(errfile, encoding="utf-8", errors="replace").read().strip()
    except OSError:
        err = ""
    if err:
        problems.append("find reported errors: %s" % err[:400].replace("\n", " | "))
    for p in problems:
        print("snapshot check FAILED: %s" % p, file=sys.stderr)
    return 1 if problems else 0


def diff(b_path, a_path):
    before, after = load(b_path), load(a_path)
    for p in sorted(after.keys() - before.keys()):
        print("created\t%s\t%s" % (esc(p), "\t".join(after[p])))
    for p in sorted(before.keys() - after.keys()):
        print("deleted\t%s\t%s" % (esc(p), "\t".join(before[p])))
    for p in sorted(before.keys() & after.keys()):
        if before[p] != after[p]:
            print("changed\t%s\t%s -> %s" % (esc(p), "\t".join(before[p]), "\t".join(after[p])))


def main():
    # Paths are decoded with surrogateescape, so a non-UTF-8 name holds lone surrogates. Print them as
    # backslash escapes (\udcff) instead of crashing under a UTF-8 locale: the path still shows as a change.
    sys.stdout.reconfigure(errors="backslashreplace")
    sys.stderr.reconfigure(errors="backslashreplace")
    if sys.argv[1] == "check":
        return check(*sys.argv[2:6])
    diff(sys.argv[1], sys.argv[2])
    return 0


if __name__ == "__main__":
    sys.exit(main())
