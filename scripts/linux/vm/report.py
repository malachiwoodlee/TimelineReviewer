#!/usr/bin/env python3
"""report.py RESULTS_DIR: print the AC-5.2 diff report and verdict from a folder of run results.

RESULTS_DIR holds one subfolder per run (each with env.txt and diff.tsv, as written by
guest/pass.sh). Every mode=control run is the noise baseline; every mode=app run is judged
against the union of the controls. A path counts as changed when any recorded field differs
(type, mode, inode, size, ctime, mtime), directories included.

The primary signal is writer attribution (spec 12.9, ruling 2026-11-22, tle-ry9.50). A real GNOME
desktop writes under $HOME when windows open (gnome-shell's Mesa shader cache, wireplumber state,
gvfs metadata), so a bare diff cannot PASS. guest/writers.py records, by fanotify, which process
wrote each path (writers.tsv) and the process tree while the app ran (procs.tsv). Each app-only diff
path is credited to its writers, and each writer is the app, a known session service, or neither.

Verdict per app run, in this order:
  FAIL          any write under $HOME by the app's process tree (the app pid, its descendants, any
                process whose exe is inside APPDIR, even one re-parented to init); or a write by the
                app tree that left a path under /tmp, /var/tmp or $XDG_RUNTIME_DIR; or a real app
                step with maps_check=fail.
  INCONCLUSIVE  no FAIL, but: a changed path has no writer (a changed directory needs a create, delete
                or move event on that directory itself, a file needs an event on its own path); a
                known session service wrote a path class it is not expected to write; a writer is
                neither the app nor a known service, or its exe is gone (comm alone is never trusted);
                the writer log is incomplete (not v2, no end marker, a root without a fanotify mark, a
                queue overflow, a watcher error); the app step's checks.tsv is missing, has a FAIL
                row, or has no exit_clean row; a real run has no process tree; a run never settled;
                there is no control run; app_step or maps_check is missing. Repeat once; the matrix
                needs PASS. The control run never excuses a path by itself (spec 12.9, 2026-11-22).
  STUB-OK       no FAIL or INCONCLUSIVE, but the app step was a stub (app_step=stub). The kit works;
                this is not an AC-5.2 result.
  PASS WITH NOTE  as PASS, and gvfsd-metadata wrote metadata files while gvfs-meta.tsv names files on
                the stick (the desktop recorded metadata about stick files through its own service);
                or an existing file changed with no event (an mmap write) inside a known service's
                path class under an XDG base, while every app process had that base's variable
                redirected away from $HOME and none ever mapped the file (redirect-proven noise,
                procmeta.tsv). Exit 0. docs/LINUX.md carries the examiner note.
  PASS          none of the above, with app_step=real and maps_check=ok in env.txt (the app and its
                WebKit helpers loaded the bundled libraries, guest/maps_check.py). Known-service
                writes are host noise and are only listed.
The GTK stand-in control (control_gtk.py, run with the app's own XDG and GSETTINGS redirects) stays
as the secondary, informational signal: the report counts how many changed paths it also changed.
A real run with no process tree (procs=off in env.txt, or no procs.tsv) is INCONCLUSIVE; `--legacy`
(report.py [--legacy] RESULTS_DIR) re-reads a pre-procs, pre-v2 run: the tree comes from exe paths and
pids, and a directory is credited to the writers of anything below it (an old log has no entry events).
Exit status: 0 for PASS and PASS WITH NOTE, 1 for FAIL, 2 for INCONCLUSIVE, 3 for no app run, 4 for
STUB-OK (so no matrix step can mistake a stub run for a PASS).
"""
import fnmatch
import os
import posixpath
import sys

# Known session services (spec 12.9). Host noise: recorded, never a FAIL. A service counts only when
# its process name (exe basename, or comm when the exe is gone) matches AND the path it wrote matches
# one of ITS path classes. A known service on any other path is INCONCLUSIVE. Classes are fnmatch
# patterns (`*` crosses `/`); `$HOME` and `$XDG_RUNTIME_DIR` are filled in from env.txt.
DCONF = "$XDG_RUNTIME_DIR/dconf*"
PRIVATE_TMP_CLASSES = ("/tmp/systemd-private-*", "/var/tmp/systemd-private-*")  # `*` crosses `/`: the inner tmp/ too
SERVICES = [
    # (process names, path classes, why this service writes there)
    (("gnome-shell", "mutter*"), ("$HOME/.cache/mesa_shader_cache*", "$HOME/.cache/gnome-shell*",
                                  "$HOME/.cache/event-sound-cache.tdb.*", "$HOME/.local/share/gnome-shell*"),
     "the compositor caches shaders for every new window; libcanberra runs inside it and keeps the event-sound cache"),
    (("wireplumber", "pipewire", "pipewire-pulse"), ("$HOME/.local/state/wireplumber*", "$HOME/.local/state/pipewire*",
                                                     "$XDG_RUNTIME_DIR/pipewire*", "$XDG_RUNTIME_DIR/pulse*"),
     "the audio session saves stream state when a client window opens or closes"),
    (("gvfsd-metadata",), ("$HOME/.local/share/gvfs-metadata*",),
     "gvfs keeps per-file metadata for GIO clients, the file chooser included (PASS WITH NOTE when it names stick files)"),
    (("xdg-desktop-portal*",), ("$HOME/.cache/xdg-desktop-portal*", "$HOME/.local/share/xdg-desktop-portal*", DCONF,
                                "$XDG_RUNTIME_DIR/doc*"),
     "the portal backs file choosers and settings lookups; it reads and writes dconf's runtime file"),
    (("tracker-miner*", "localsearch*"), ("$HOME/.cache/tracker3*", "$HOME/.local/share/tracker3*", "$HOME/.cache/localsearch*",
                                          "$HOME/.local/share/localsearch*"),
     "the file indexer keeps its own database"),
    (("at-spi*",), ("$XDG_RUNTIME_DIR/at-spi*", "$HOME/.cache/at-spi*"), "the accessibility bus keeps its sockets and cache"),
    (("ibus*",), ("$HOME/.config/ibus*", "$HOME/.cache/ibus*", "$XDG_RUNTIME_DIR/ibus*"), "the input method framework"),
    (("gnome-keyring*",), ("$HOME/.local/share/keyrings*", "$XDG_RUNTIME_DIR/keyring*"), "the secret store"),
    (("evolution-*",), ("$HOME/.cache/evolution*", "$HOME/.local/share/evolution*", "$HOME/.config/evolution*"),
     "the calendar and address-book services"),
    (("gsd-*",), (DCONF, "$HOME/.cache/gsd-*"), "the settings daemons write dconf's runtime file"),
    # No entry for dconf-service (ruling 2026-11-22, tle-ry9.50): a write to ~/.config/dconf means the app's
    # GSETTINGS_BACKEND=memory redirect failed, so it must not be excused as host noise.
    # Seen in the saved runs (tle-ry9.43), not in the ruling's list; each needs an eye at the next VM run:
    (("anacron",), ("/tmp/file*",), "cron's catch-up job makes and unlinks a temp file in /tmp"),
    # Seen in the first VM runs (ruling 2026-11-22, tle-ry9.50). pid 1 makes and removes these folders for
    # D-Bus-activated services (hostnamed, timedated); the entry events on /tmp and /var/tmp name them.
    (("systemd",), PRIVATE_TMP_CLASSES, "systemd's PrivateTmp: per-service /tmp and /var/tmp folders, created and removed"),
    (("python3*",), (DCONF,), "the kit's own GTK helpers (gui self-test, clip.py) write dconf's runtime file; python3 is never the app's exe"),
]
# A service name that also needs its argv (from procs.tsv) to name one of these scripts. python3 is only
# the kit's own GTK helper when its argv says so (ruling 2026-11-22, tle-ry9.50).
ARGV_MARKERS = {"python3*": ("control_gtk.py", "clip.py")}
# Only a system exe can be a known service: a binary named gnome-shell under /tmp or the stick is not.
SYSTEM_EXE_PREFIXES = ("/usr/", "/bin/", "/sbin/", "/lib/", "/opt/")


def read_env(path):
    env = {}
    with open(path, encoding="utf-8", errors="replace") as f:
        for line in f:
            line = line.rstrip("\n")
            if "=" in line:
                k, v = line.split("=", 1)
                env[k] = v
                # A key can repeat (maps-check.sh run twice). Keep every value: the last one alone
                # could hide an earlier maps_check=fail.
                env.setdefault("__all__", {}).setdefault(k, []).append(v)
    return env


def read_diff(path):
    rows = []
    with open(path, encoding="utf-8", errors="replace") as f:
        for line in f:
            parts = line.rstrip("\n").split("\t")
            if len(parts) >= 2:
                rows.append((parts[0], parts[1], parts[2:]))
    return rows


def under(path, root):
    return path == root or path.startswith(root.rstrip("/") + "/")


def classify(path, home, xdg):
    for label, root in (("$HOME", home), ("/tmp", "/tmp"), ("/var/tmp", "/var/tmp"),
                        ("$XDG_RUNTIME_DIR", xdg)):
        if root and under(path, root):
            return label
    return "other"


def counts(paths, home, xdg):
    c = {}
    for p in paths:
        k = classify(p, home, xdg)
        c[k] = c.get(k, 0) + 1
    return c


def fmt_counts(c):
    if not c:
        return "none"
    return ", ".join("%s %d" % (k, c[k]) for k in sorted(c))


def settle_problems(run):
    out = []
    for key in ("settle_before", "settle_after"):
        v = run["env"].get(key)
        if v is None:
            out.append("%s missing" % key)
        elif v.startswith("timeout"):
            out.append("%s: %s" % (key, v))
    return out


def is_app_exe(exe):
    """True for the app's own processes: its exe or a WebKit helper inside the AppImage mount or extract folder."""
    return "/.mount_Timeli" in exe or "/appimage_extracted_" in exe or exe.endswith("TimelineReviewer.AppImage") or "TimelineReviewer_" in exe


DELETED = " (deleted)"


ENTRY_EVENTS = {"create", "delete", "moved_from", "moved_to"}  # events that change a directory's own entries


def read_writers(run_dir):
    """(rows, meta) from writers.tsv, or (None, None) when the file is missing. A row is a dict (path,
    pid, exe, comm, chain, events, kind). `events` is a set for a v2 log (comma-separated names in
    column 6) and None for an older kit's log (path, pid, exe[, comm, chain] only). `meta` is the
    header and trailer: v2 (bool), marked (roots that got a fanotify mark), failed marks, ended,
    overflow, errors (lines)."""
    wfile = os.path.join(run_dir, "writers.tsv")
    if not os.path.isfile(wfile):
        return None, None
    rows = []
    meta = {"v2": False, "marked": set(), "failed": [], "failed_marks": {}, "ended": False, "overflow": False,
            "errors": [], "unresolved_n": 0, "unresolved_names": []}
    with open(wfile, encoding="utf-8", errors="replace") as f:
        for line in f:
            if line.startswith("#"):
                t = line[1:].strip()
                if t.startswith("tlr-writers v2"):
                    meta["v2"] = True
                elif t.startswith("marked:"):
                    meta["marked"] = set(t[len("marked:"):].split())
                elif t.startswith("mark ") and " failed" in t:
                    root = t[len("mark "):].rsplit(" failed", 1)[0].strip()
                    meta["failed_marks"][root] = t
                elif t.startswith("init-failed"):
                    meta["failed"].append(t)
                elif t.startswith("end clean"):
                    meta["ended"] = True
                    for tok in t.split():
                        if tok.startswith("unresolved=") and tok[11:].isdigit():
                            meta["unresolved_n"] = int(tok[11:])
                elif t.startswith("unresolved"):
                    meta["unresolved_names"].append(t.split("\t")[1] if "\t" in t and len(t.split("\t")) > 1 else "")
                elif t.startswith("OVERFLOW"):
                    meta["overflow"] = True
                elif t.startswith("error"):
                    meta["errors"].append(t)
                continue
            if "\t" not in line:
                continue
            c = line.rstrip("\n").split("\t") + ["", "", "", "", "", "", ""]
            path = c[0]
            deleted = path.endswith(DELETED)
            if deleted:
                path = path[:-len(DELETED)]
            try:
                pid = int(c[1])
            except ValueError:
                pid = -1
            chain = []
            for part in c[4].split(">"):
                head = part.split(":", 1)[0]
                if head.isdigit():
                    chain.append(int(head))
            events = set(c[5].split(",")) if meta["v2"] and c[5] else (set() if meta["v2"] else None)
            rows.append({"path": path, "deleted": deleted, "pid": pid, "exe": c[2], "comm": c[3], "chain": chain,
                         "events": events, "kind": c[6], "t": to_float(c[7])})
    return rows, meta


def read_procs(run_dir):
    """procs.tsv (pid, ppid, starttime, comm, exe) as a list of tuples, or None when the file is missing."""
    pfile = os.path.join(run_dir, "procs.tsv")
    if not os.path.isfile(pfile):
        return None
    rows = []
    with open(pfile, encoding="utf-8", errors="replace") as f:
        for line in f:
            if line.startswith("#"):
                continue
            c = line.rstrip("\n").split("\t") + ["", "", "", "", ""]
            try:
                rows.append((int(c[0]), int(c[1]), c[2], c[3], c[4], c[5]))
            except ValueError:
                continue
    return rows


def to_float(s):
    try:
        return float(s)
    except ValueError:
        return None


def read_proc_seen(run_dir):
    """pid -> {"starts": set of start times, "first": earliest first-seen time or None}, from procs.tsv
    (column 3 is the start time, column 7 the monotonic time the row was first written). {} when the
    file is missing."""
    pfile = os.path.join(run_dir, "procs.tsv")
    out = {}
    if not os.path.isfile(pfile):
        return out
    with open(pfile, encoding="utf-8", errors="replace") as f:
        for line in f:
            c = line.rstrip("\n").split("\t") + [""] * 7
            if line.startswith("#") or not c[0].isdigit():
                continue
            rec = out.setdefault(int(c[0]), {"starts": set(), "first": None})
            rec["starts"].add(c[2])
            t = to_float(c[6])
            if t is not None and (rec["first"] is None or t < rec["first"]):
                rec["first"] = t
    return out


def read_procmeta(run_dir):
    """procmeta.tsv (guest/writers.py): per app-tree pid, `env` (XDG and GSETTINGS variables, or None
    when unreadable), `mapsok` (its maps were read at least once), and `maps` (a file under $HOME it
    had mapped). None when the file is missing."""
    path = os.path.join(run_dir, "procmeta.tsv")
    if not os.path.isfile(path):
        return None
    meta = {"env": {}, "mapsok": set(), "maps": {}}
    with open(path, encoding="utf-8", errors="replace") as f:
        for line in f:
            c = line.rstrip("\n").split("\t") + ["", "", ""]
            if line.startswith("#") or not c[1].isdigit():
                continue
            pid = int(c[1])
            if c[0] == "env":
                if c[2] == "(unreadable)":
                    meta["env"][pid] = None
                else:
                    meta["env"][pid] = dict(kv.split("=", 1) for kv in c[2].split(";") if "=" in kv)
            elif c[0] == "mapsok":
                meta["mapsok"].add(pid)
            elif c[0] == "maps":
                meta["maps"].setdefault(pid, set()).add(c[2])
    return meta


# XDG bases under $HOME and the variable that moves each one (the app redirects cache, data and state
# in early_startup, never config).
XDG_BASES = (("/.cache", "XDG_CACHE_HOME"), ("/.config", "XDG_CONFIG_HOME"),
             ("/.local/share", "XDG_DATA_HOME"), ("/.local/state", "XDG_STATE_HOME"))


def in_service_class(path, home, xdg):
    """True when some known service has a path class that matches `path`."""
    for _names, classes, _why in SERVICES:
        for c in classes:
            if fnmatch.fnmatchcase(path, c.replace("$HOME", home).replace("$XDG_RUNTIME_DIR", xdg or "/nonexistent-runtime-dir")):
                return True
    return False


def content_changed(rest):
    """True when a `changed` diff row's size or mtime differs (rest is the split detail after the path:
    `type mode inode size ctime mtime -> type mode inode size ctime mtime`)."""
    try:
        before, after = "\t".join(rest).split(" -> ", 1)
        b, a = before.split("\t"), after.split("\t")
        return b[3] != a[3] or b[5] != a[5]
    except (ValueError, IndexError):
        return False


def redirected(env, var, home):
    """True when a captured environment has `var` set to an absolute path outside $HOME."""
    val = env.get(var, "") if env else ""
    return val.startswith("/") and not under(val, home)


def is_runtime_exe(exe):
    """The AppImage runtime: the .AppImage file itself (or its extract-mode copy), not a binary inside APPDIR."""
    return exe.endswith(".AppImage") or (os.path.basename(exe).startswith("TimelineReviewer_") and "/.mount_" not in exe)


def is_main_app_exe(exe):
    """The app binary inside APPDIR (not a WebKit helper, which also lives there)."""
    return is_app_exe(exe) and os.path.basename(exe) == "timeline-reviewer"


def redirect_proven(path, tree, pmeta, home, xdg, procs=None):
    """Spec 12.9 'redirect-proven noise'. An unattributed content change to an existing file inside an
    allowlisted service path class under an XDG base counts as host noise only when (a) every app-tree
    process had that base's XDG variable redirected away from $HOME (its environ was captured; a process
    that exited first is unknown and fails the rule) and (b) no app-tree process ever had that file in
    its maps (and every one's maps were read at least once).
    /proc/<pid>/environ shows only the exec-time environment, and the app redirects with set_var
    in-process, so two processes are exempt from (a): the AppImage runtime, and the main app process
    when at least one of its descendants (the WebKit processes, spawned after set_var) shows the
    redirect. Both stay subject to (b)."""
    var = next((v for base, v in XDG_BASES if under(path, home + base)), None)
    if var is None or pmeta is None or not tree or not in_service_class(path, home, xdg):
        return False
    exes, kids = {}, {}
    for pid, ppid, _st, _comm, exe, _argv in procs or []:
        exes.setdefault(pid, set()).add(exe)
        kids.setdefault(ppid, set()).add(pid)

    def descendants(root):
        seen, todo = set(), [root]
        while todo:
            for k in kids.get(todo.pop(), ()):
                if k not in seen:
                    seen.add(k)
                    todo.append(k)
        return seen

    for pid in tree:
        if pid not in pmeta["mapsok"] or path in pmeta["maps"].get(pid, ()):
            return False
        pexes = exes.get(pid, set())
        if any(is_runtime_exe(e) for e in pexes):
            continue  # the runtime's own environ says nothing about the app's redirect
        if redirected(pmeta["env"].get(pid), var, home):
            continue
        if any(is_main_app_exe(e) for e in pexes) and any(
                redirected(pmeta["env"].get(k), var, home) for k in descendants(pid) if k in tree):
            continue  # a child spawned after set_var shows the parent's effective environment
        return False  # no capture, a missing variable, or one still pointing under $HOME
    return True


def app_pid_set(procs, writers):
    """Every pid that belongs to the app: processes whose exe is inside APPDIR (wherever their parent
    is now, so a helper re-parented to init still counts), plus every descendant of one, followed
    through every parent link seen while the app ran (a helper can exit before the final snapshot)."""
    roots, children = set(), {}
    for pid, ppid, _st, _comm, exe, _argv in procs or []:
        children.setdefault(ppid, set()).add(pid)
        if is_app_exe(exe):
            roots.add(pid)
    for w in writers or []:  # a writer log from a kit without procs.tsv still names the app by exe
        if is_app_exe(w["exe"]):
            roots.add(w["pid"])
    tree, todo = set(roots), list(roots)
    while todo:
        for kid in children.get(todo.pop(), ()):
            if kid not in tree:
                tree.add(kid)
                todo.append(kid)
    return tree


def is_app_writer(w, tree):
    return w["pid"] in tree or is_app_exe(w["exe"]) or any(p in tree for p in w["chain"])


def writer_name(w):
    """The process name used for the service table: the exe basename, else comm for an exe that is gone."""
    exe = w["exe"]
    if exe.startswith("/"):
        return os.path.basename(exe), exe.startswith(SYSTEM_EXE_PREFIXES)
    if exe.startswith("(gone) "):
        # Only comm survives: no exe path to check, so it is never a system exe (spec 12.9 item 2).
        return exe[len("(gone) "):].strip(), False
    return w["comm"], False


PRIVATE_TMP = PRIVATE_TMP_CLASSES


def sd_rmrf_ok(w, path):
    """A gone writer that is systemd's short-lived `(sd-rmrf)` cleanup helper (PrivateTmp, spec 12.9).
    Its exe is gone, so only comm is left (`(sd-rmrf)`, or `?` when even that was unreadable). Accepted
    only for a path under systemd-private-*, and only when its parent is pid 1 (from procs.tsv or the
    ancestor chain) or was never seen. Anything else gone stays unknown."""
    exe = w["exe"]
    if not exe.startswith("(gone) ") or exe[len("(gone) "):].strip() not in ("(sd-rmrf)", "?"):
        return False
    if not any(fnmatch.fnmatchcase(path, pat) for pat in PRIVATE_TMP):
        return False
    parents = set(w.get("ppids", ())) | set(w["chain"][1:2])
    return not parents or parents == {1}


def service_verdict(w, path, home, xdg):
    """('ok', label) for a known service on an expected path class, ('unexpected', label) for a known
    service anywhere else, ('unknown', name) for a process that is not in the table."""
    name, system = writer_name(w)
    if not system and sd_rmrf_ok(w, path):
        return "ok", "systemd (sd-rmrf)"
    if system:
        for names, classes, _why in SERVICES:
            if any(fnmatch.fnmatchcase(name, n) for n in names):
                needs = [m for n in names if fnmatch.fnmatchcase(name, n) for m in ARGV_MARKERS.get(n, ())]
                if needs and not any(m in w.get("argv", "") for m in needs):
                    continue  # a system python that is not one of the kit's helpers is just an unknown writer
                for c in classes:
                    pat = c.replace("$HOME", home).replace("$XDG_RUNTIME_DIR", xdg or "/nonexistent-runtime-dir")
                    if fnmatch.fnmatchcase(path, pat):
                        return "ok", name
                return "unexpected", name
    return "unknown", name


def log_problems(meta, env, roots, legacy):
    """Reasons the writer log cannot be trusted to be complete (each makes the run INCONCLUSIVE).
    A pre-v2 log is accepted only with --legacy."""
    out = []
    if legacy and not meta["v2"]:
        return out
    if not meta["v2"]:
        out.append("writers.tsv is not a v2 log (an older kit, or the watcher never started)")
        return out
    if str(env.get("writers", "")).startswith("off"):
        out.append("pass.sh recorded %s" % env.get("writers"))
    # $HOME (the first root) must be watched; a failed mark on another root is a recorded limitation
    # (see unwatched_roots), not a reason to refuse the verdict for $HOME.
    if roots and roots[0] not in meta["marked"]:
        out.append("fanotify mark missing for $HOME (%s)" % meta["failed_marks"].get(roots[0], "no mark line"))
    for f in meta["failed"]:
        out.append("watcher: %s" % f)
    if not meta["ended"]:
        out.append("no end marker (the watcher did not stop cleanly)")
    if meta["overflow"]:
        out.append("fanotify queue overflow (events were lost)")
    for e in meta["errors"][:3]:
        out.append("watcher %s" % e)
    return out


def unwatched_roots(meta, roots):
    """Roots other than $HOME with no fanotify mark (best effort: a tmpfs can refuse a filesystem mark)."""
    if not meta["v2"]:
        return []
    return [r for r in roots[1:] if r not in meta["marked"]]


def direct_writers(p, ptype, rows, legacy):
    """Writer rows that explain a change to `p`. A directory is credited only to the writer of an
    entry event on that directory itself (create, delete, or move of a direct child) or of an event on
    the directory itself: never to writes deeper down, which do not move its mtime. A file is credited
    to events on its own path. Rows from a pre-v2 kit have no event names; only --legacy credits those,
    to anything below a directory."""
    out = []
    for w in rows:
        if w["events"] is None:
            if legacy and (w["path"] == p or (ptype == "d" and w["path"].startswith(p.rstrip("/") + "/"))):
                out.append(w)
        elif ptype == "d":
            if (posixpath.dirname(w["path"]) == p and w["events"] & ENTRY_EVENTS) or (w["path"] == p and w["kind"] == "d"):
                out.append(w)
        elif w["path"] == p:
            out.append(w)
    return out


def evaluate(run_dir, env, diff, cpaths, home, xdg, legacy=False):
    """Credit every path the app pass changed to its writers and sort the paths into verdict buckets.
    `diff` is the app run's diff rows (kind, path, detail); `cpaths` is what the controls changed. The
    control no longer excuses a path: only an attributed, allowlisted writer does (spec 12.9).
    Returns a dict; a None 'writers' means there was no writer log."""
    only = diff
    writers, meta = read_writers(run_dir)
    procs = read_procs(run_dir)
    roots = [r for r in (home, "/tmp", "/var/tmp", xdg) if r]
    res = {"writers": writers, "procs": procs, "app_writes": [], "app_transient": [], "service_noise": {},
           "control_noise": [], "unexpected": [], "unknown_writer": [], "unattributed": [], "gvfs_paths": [],
           "transient_dirs": [], "tree": set(), "log_problems": [], "also_in_control": 0, "redirect_noise": [],
           "unwatched": [], "unwatched_paths": [], "unresolved_note": ""}
    res["also_in_control"] = sum(1 for _k, p, _d in only if p in cpaths)
    if writers is None:
        res["unattributed"] = [p for _k, p, _d in only]  # (no log: the verdict also says so)
        return res
    res["log_problems"] = log_problems(meta, env, roots, legacy)
    res["unwatched"] = unwatched_roots(meta, roots)
    argv_by_pid = {}
    for pid, _pp, _st, _comm, _exe, argv in procs or []:
        argv_by_pid[pid] = (argv_by_pid.get(pid, "") + " " + argv).strip()
    ppids_by_pid, exes_by_pid = {}, {}
    pid_seen = read_proc_seen(run_dir)
    for pid, ppid, _st, _comm, exe, _argv in procs or []:
        ppids_by_pid.setdefault(pid, set()).add(ppid)
        if exe:
            exes_by_pid.setdefault(pid, set()).add(exe)
    for w in writers:
        w["argv"] = argv_by_pid.get(w["pid"], "")
        w["ppids"] = ppids_by_pid.get(w["pid"], set())
        # A later event from a process that has exited has exe `(gone) ...`. When the poller saw that
        # pid with exactly one exe, that exe is its identity (the same pid, seen alive). Pid reuse
        # guard: the poller must have seen the pid with one start time only, and first seen at or
        # before the event's time (a row written after the event could be a different process that
        # took the number). Ambiguous, never-seen, or unordered pids stay gone, and gone stays unknown.
        seen = pid_seen.get(w["pid"])
        if (w["exe"].startswith("(gone) ") and len(exes_by_pid.get(w["pid"], ())) == 1 and seen
                and len(seen["starts"]) == 1 and seen["first"] is not None and w["t"] is not None
                and seen["first"] <= w["t"]):
            w["exe"] = next(iter(exes_by_pid[w["pid"]]))
    pmeta = read_procmeta(run_dir)
    tree = app_pid_set(procs, writers)
    res["tree"] = tree
    probe = env.get("probe") == "yes"  # the stub app step's synthetic violations stand in for the app
    # Primary signal: any write by the app tree.
    for w in writers:
        if not is_app_writer(w, tree):
            continue
        in_home = under(w["path"], home)
        if in_home:
            res["app_writes"].append((w["path"], w["exe"] or w["comm"], w["pid"]))
        elif w["deleted"]:
            res["app_transient"].append((w["path"], w["exe"] or w["comm"], w["pid"]))
        # A surviving app write outside $HOME shows up as an app-only diff path below.
    for kind, p, rest in only:
        ptype = rest[0] if rest else "f"
        if probe and (p.endswith("/tlr-probe") or p.startswith("/tmp/TimelineReviewer-test")):
            res["app_writes"].append((p, "stub app step (probe)", -1))
            continue
        if any(under(p, r) for r in res["unwatched"]):
            res["unwatched_paths"].append(p)  # no mark on this root: nobody could be credited (a recorded limitation)
            continue
        ws = direct_writers(p, ptype, writers, legacy)
        # An app write that left this very path behind. Entries below a directory are judged as
        # their own paths, and an unlinked file leaves nothing.
        mine = [w for w in writers if w["path"] == p and is_app_writer(w, tree)]
        if mine:
            if not under(p, home):  # under $HOME the scan above already recorded it
                res["app_writes"].append((p, mine[0]["exe"] or mine[0]["comm"], mine[0]["pid"]))
            continue
        gone = [w for w in ws if is_app_writer(w, tree)]
        ws = [w for w in ws if not is_app_writer(w, tree)]
        if not ws:
            if gone and not under(p, home):
                # A directory whose only change is app entries created and removed (the AppImage
                # runtime's mount folder, an anonymous temp file): the app credited it, and no
                # path of theirs is in the diff.
                res["transient_dirs"].append(p)
            elif (not gone and ptype == "f" and kind == "changed" and content_changed(rest)
                  and redirect_proven(p, tree, pmeta, home, xdg, procs)):
                # An existing file rewritten with no event (an mmap write): in a known service's path
                # class under an XDG base the app had redirected, and never mapped.
                res["redirect_noise"].append(p)
            else:
                res["unattributed"].append(p)  # no direct entry event: nobody explains this change
            continue
        worst = "ok"
        who = set()
        for w in ws:
            kind, name = service_verdict(w, w["path"], home, xdg)
            who.add(name)
            if kind == "unexpected":
                worst = "unexpected"
            elif kind == "unknown" and worst == "ok":
                worst = "unknown"
        if worst == "unexpected":
            res["unexpected"].append((p, sorted(who)))
        elif worst == "unknown":
            res["unknown_writer"].append((p, sorted(who)))  # not the app, not a known service, not the control
        else:
            for n in who:
                res["service_noise"].setdefault(n, []).append(p)
    # Events whose directory could not be resolved (a directory deleted before the handle was opened).
    # The watcher logs each one's leaf name: one that matches a changed path's name matters; the rest
    # are a note. More events than logged lines cannot be checked, so they count as mattering.
    if meta["v2"] and meta["unresolved_n"] > 0:
        names = set(meta["unresolved_names"])
        # A path already fully explained by resolved, attributed events (a known service's entry events,
        # an app transient) is not implicated by an unresolved event that merely shares its leaf name:
        # /tmp's change is explained by systemd's events for systemd-private-*, while the unresolved
        # `tmp` is that folder's inner tmp/. Unexplained paths keep the strict rule.
        explained = {q for ps in res["service_noise"].values() for q in ps} | set(res["transient_dirs"])
        hits = sorted({posixpath.basename(p) for _k, p, _d in only
                       if posixpath.basename(p) in names and p not in explained})
        if meta["unresolved_n"] > len(meta["unresolved_names"]):
            res["log_problems"].append("%d unresolved event(s), more than the watcher logged" % meta["unresolved_n"])
        elif hits:
            res["log_problems"].append("unresolved event(s) named like changed path(s): %s" % ", ".join(hits[:5]))
        else:
            res["unresolved_note"] = "%d event(s) in directories that were gone before they could be resolved; none named like a changed path" % meta["unresolved_n"]
    # gvfsd-metadata wrote its store: PASS WITH NOTE when the stick's files carry metadata (see report main).
    for w in writers:
        if not is_app_writer(w, tree) and service_verdict(w, w["path"], home, xdg) == ("ok", "gvfsd-metadata"):
            res["gvfs_paths"].append(w["path"])
    return res


def read_checks(run_dir):
    """checks.tsv rows (id, PASS|FAIL|EYES|SKIP, detail, screenshot), or None when the file is missing."""
    path = os.path.join(run_dir, "checks.tsv")
    if not os.path.isfile(path):
        return None
    with open(path, encoding="utf-8", errors="replace") as f:
        return [ln.rstrip("\n").split("\t") for ln in f if ln.strip()]


def read_gvfs_meta(run_dir):
    """gvfs-meta.tsv (guest/pass.sh): files on the stick that carry metadata:: attributes."""
    path = os.path.join(run_dir, "gvfs-meta.tsv")
    if not os.path.isfile(path):
        return []
    with open(path, encoding="utf-8", errors="replace") as f:
        return [ln.split("\t", 1)[0] for ln in f if ln.strip()]


def print_evaluation(ev):
    if ev["writers"] is None:
        print("  writers: no writers.tsv (no attribution)")
        return
    if ev["procs"] is None:
        print("  process tree: no procs.tsv (a kit older than tle-ry9.50); the app is identified by exe inside APPDIR and pid only")
    else:
        print("  process tree: %d pid(s) in the app tree (rows in procs.tsv: %d)" % (len(ev["tree"]), len(ev["procs"])))
    n_svc = sum(len(v) for v in ev["service_noise"].values())
    print("  writers (fanotify): app wrote %d path(s); known session services %d path(s); "
          "unexpected-class %d; unknown writer %d; no direct event %d (the control also changed %d of the changed paths; "
          "it explains nothing by itself)"
          % (len(ev["app_writes"]), n_svc, len(ev["unexpected"]), len(ev["unknown_writer"]),
             len(ev["unattributed"]), ev["also_in_control"]))
    for lp in ev["log_problems"]:
        print("    WRITER LOG INCOMPLETE: %s" % lp)
    if ev["unwatched"]:
        print("    unwatched roots (no mark, recorded limitation): %s" % ", ".join(ev["unwatched"]))
    for p in ev["unwatched_paths"][:60]:
        print("    changed under an unwatched root, no writer could be credited: %s" % p)
    for p, exe, pid in ev["app_writes"][:20]:
        print("    WRITTEN BY THE APP: %s  [%s pid %s]" % (p, exe, pid))
    for p in ev["redirect_noise"][:10]:
        print("    redirect-proven noise (no event, app's XDG base redirected, never mapped): %s" % p)
    for p in ev["transient_dirs"][:5]:
        print("    directory changed only by an app file unlinked at once: %s" % p)
    for p, exe, pid in ev["app_transient"][:5]:
        print("    app write, unlinked at once (nothing left behind): %s  [%s pid %s]" % (p, exe, pid))
    for n, ps in sorted(ev["service_noise"].items(), key=lambda kv: -len(kv[1])):
        print("    host noise, known service %-22s %d path(s), e.g. %s" % (n, len(ps), ps[0]))
    for p, who in ev["unexpected"][:10]:
        print("    known service on an unexpected path: %s  [%s]" % (p, ", ".join(who)))
    for p, who in ev["unknown_writer"][:10]:
        print("    writer is not the app and not a known service: %s  [%s]" % (p, ", ".join(who)))
    for p in ev["unattributed"][:10]:
        print("    no direct entry or write event: %s" % p)


# checks.tsv rows that prove the exit on Wayland (appdrive.sh; names agreed with the VM seat)
WAYLAND_EXIT_ROWS = ("exit_alive_before", "exit_alive_dialog", "exit_gone_after")
RANK = {"PASS": 0, "PASS WITH NOTE": 1, "STUB-OK": 2, "INCONCLUSIVE": 3, "FAIL": 4}


def main(argv=None):
    args = list(argv if argv is not None else sys.argv[1:])
    # --legacy: re-read a run from before procs.tsv existed. The tree then comes from exe paths and
    # pids only, and the verdict can be PASS with a printed note; without the flag such a run is
    # INCONCLUSIVE (the process tree is part of the primary signal).
    legacy = "--legacy" in args
    root = [x for x in args if x != "--legacy"][0]
    runs, incomplete = [], []
    for name in sorted(os.listdir(root)):
        d = os.path.join(root, name)
        if not os.path.isfile(os.path.join(d, "env.txt")):
            continue
        if not os.path.isfile(os.path.join(d, "diff.tsv")):
            # A pass that wrote env.txt but never finished (a crashed app run, say). Skipping it would
            # let a clean sibling run give PASS.
            incomplete.append(name)
            continue
        runs.append({"name": name, "dir": d, "env": read_env(os.path.join(d, "env.txt")),
                     "diff": read_diff(os.path.join(d, "diff.tsv"))})
    for name in incomplete:
        print("run %s: env.txt but no diff.tsv (the pass did not finish): INCONCLUSIVE" % name)
    if not runs:
        print("no runs found under %s" % root)
        return 2 if incomplete else 3
    controls = [r for r in runs if r["env"].get("mode") == "control"]
    apps = [r for r in runs if r["env"].get("mode") == "app"]

    for r in runs:
        e = r["env"]
        print("run %-26s mode=%-7s %s | %s | session=%s | mount=%s | changed paths=%d"
              % (r["name"], e.get("mode"), e.get("release", "?"), e.get("arch", "?"),
                 e.get("session", "?"), e.get("mount", "?"), len(r["diff"])))
        print("    settle_before=%s | settle_after=%s | app_step=%s | packages added by prep=%s"
              % (e.get("settle_before", "?"), e.get("settle_after", "?"), e.get("app_step", "?"),
                 e.get("pkgs_added", "?")))
        added = os.path.join(r["dir"], "pkgs-diff.txt")
        if os.path.isfile(added):
            names = [l[2:].split("\t")[0] for l in open(added, encoding="utf-8", errors="replace")
                     if l.startswith("> ")]
            removed = [l for l in open(added, encoding="utf-8", errors="replace") if l.startswith("< ")]
            print("    prep added %d package(s)%s%s; removed %d"
                  % (len(names), ": " if names else "", " ".join(names[:12]) + (" ..." if len(names) > 12 else ""),
                     len(removed)))
    sessions = {r["env"].get("session", "?") for r in runs}
    if "x11" in sessions:
        print("\nNote: the scripted passes ran on Xorg (xdotool drives X11 only). Wayland is Ubuntu's"
              " default session; run the wayland variant (ydotool) for that row.")

    if not apps:
        print("\nNo app pass found. Nothing to judge.")
        return 2 if incomplete else 3
    if not controls:
        print("\nNo control run: nothing to subtract. Run the control pass first.")
        return 2

    first = controls[0]["env"]
    home = first.get("home", "/home/tester")
    xdg = first.get("xdg_runtime", "")
    cpaths = set()
    for c in controls:
        cpaths |= {p for _, p, _ in c["diff"]}
    print("\ncontrol pass(es): %s" % ", ".join(c["name"] for c in controls))
    print("  changed paths by root: %s" % fmt_counts(counts(cpaths, home, xdg)))

    worst, worst_verdict = 0, "PASS"
    for a in apps:
        apaths = [p for _, p, _ in a["diff"]]
        only = [(k, p, d) for k, p, d in a["diff"] if p not in cpaths]
        overlap = sorted({p for p in apaths if p in cpaths})
        print("\napp pass %s: %d changed paths; %d app-only, %d also changed in a control"
              % (a["name"], len(apaths), len(only), len(overlap)))
        print("  app-only by root: %s" % fmt_counts(counts([p for _, p, _ in only], home, xdg)))
        for k, p, d in only[:60]:
            print("    %-8s %s [%s]" % (k, p, classify(p, home, xdg)))
        if len(only) > 60:
            print("    ... %d more" % (len(only) - 60))
        if overlap:
            print("  also changed in the control (host noise unless the app tree wrote them):")
            for p in overlap[:60]:
                print("    %s" % p)
        ev = evaluate(a["dir"], a["env"], a["diff"], cpaths, home, xdg, legacy)
        print_evaluation(ev)
        # An app-pass settle timeout blocks the verdict (writes may still be in flight). A control
        # pass's timeout is a note: the control excuses no path, so its quiet is not evidence (spec 12.9).
        problems = ["%s %s" % (a["name"], s) for s in settle_problems(a)]
        control_problems = []
        for r in controls:
            control_problems += ["%s %s" % (r["name"], s) for s in settle_problems(r)]
        for pr in problems:
            print("  settle problem: %s" % pr)
        for pr in control_problems:
            print("  settle note (control pass, not blocking): %s" % pr)
        steps = a["env"].get("__all__", {}).get("app_step", [])
        maps_vals = a["env"].get("__all__", {}).get("maps_check", [])
        # Repeated lines: every app_step line must say real for a real run, and every maps_check line
        # must be exactly ok. One bad line is enough to refuse PASS, whatever follows it.
        if steps and set(steps) == {"real"}:
            step = "real"
        elif "stub" in steps:
            step = "stub"
        else:
            step = ",".join(steps) if steps else "(missing)"
        maps_bad = [m for m in maps_vals if m != "ok"]
        maps = "; ".join(maps_bad) if maps_bad else ("ok" if maps_vals else "")
        stick = a["env"].get("stick", "")
        gvfs_named = [f for f in read_gvfs_meta(a["dir"]) if stick and under(f, stick)]
        why_not = []  # reasons for INCONCLUSIVE
        check_rows = read_checks(a["dir"])
        if step == "real":
            # The scripted steps must have run to the end with the app alive: a clean writer log from an
            # app that died at the first step says nothing about AC-5.2 (spec 12.9).
            if check_rows is None:
                why_not.append("no checks.tsv: the app step's own checks are missing")
            else:
                failed = [r[0] for r in check_rows if len(r) > 1 and r[1] == "FAIL"]
                if failed:
                    why_not.append("app step check(s) failed: %s" % ", ".join(failed[:8]))
                status = {r[0]: r[1] for r in check_rows if len(r) > 1}
                # On Wayland the confirm dialog cannot be queried, so appdrive.sh records exit_clean as EYES.
                # That is accepted only with machine-checked PASS rows for the three facts a look would
                # have confirmed: alive before File > Exit, alive while the dialog was up, gone after Yes.
                wayland_ok = (a["env"].get("session") == "wayland" and status.get("exit_clean") == "EYES"
                              and all(status.get(k) == "PASS" for k in WAYLAND_EXIT_ROWS))
                if status.get("exit_clean") != "PASS" and not wayland_ok:
                    why_not.append("the exit step was not reached or did not pass (no exit_clean PASS check%s)"
                                   % ("; Wayland EYES needs PASS rows %s" % ", ".join(WAYLAND_EXIT_ROWS)
                                      if a["env"].get("session") == "wayland" and status.get("exit_clean") == "EYES" else ""))
        for lp in ev["log_problems"]:
            why_not.append("writer log incomplete: %s" % lp)
        if ev["unattributed"]:
            why_not.append("%d changed path(s) with no direct entry or write event from any writer" % len(ev["unattributed"]))
        if ev["unexpected"]:
            why_not.append("%d path(s) written by a known session service outside its expected path classes" % len(ev["unexpected"]))
        if ev["unknown_writer"]:
            why_not.append("%d path(s) written by a process that is neither the app nor a known service" % len(ev["unknown_writer"]))
        if step == "real" and ev["writers"] is None:
            why_not.append("no writers.tsv: the primary signal (writer attribution) did not run")
        if step == "real" and not legacy and (ev["procs"] is None or a["env"].get("procs") == "off"):
            why_not.append("no process tree (procs.tsv missing or procs=off); re-run, or re-read an old run with --legacy")
        if problems:
            why_not.append("an unsettled desktop")
        if ev["app_writes"]:
            verdict, rc = "FAIL", 1
            why = "the app's process tree wrote %d path(s): %s" % (len(ev["app_writes"]), ev["app_writes"][0][0])
        elif step == "real" and maps_bad:
            verdict, rc = "FAIL", 1
            why = "the app did not load its bundled WebKit (maps_check line(s): %s)" % maps
        elif why_not:
            verdict, rc = "INCONCLUSIVE", 2
            why = "; ".join(why_not) + "; repeat once"
        elif step == "stub":
            verdict, rc = "STUB-OK", 4
            why = "stub app step: the kit ran clean, but this is not an AC-5.2 result"
        elif step != "real":
            verdict, rc = "INCONCLUSIVE", 2
            why = "app_step is '%s', not 'real'; only a real app step can PASS" % step
        elif maps != "ok":
            verdict, rc = "INCONCLUSIVE", 2
            why = "no maps_check=ok in env.txt (got '%s'); the WebKit load was not proven" % maps
        elif ((ev["gvfs_paths"] and gvfs_named) or ev["redirect_noise"] or ev["unwatched_paths"] or ev["unresolved_note"]
              or control_problems):
            verdict, rc = "PASS WITH NOTE", 0
            notes = []
            if control_problems:
                notes.append("control pass did not settle (%s); it excuses no path, so this is a note" % "; ".join(control_problems[:2]))
            if ev["unwatched_paths"]:
                shown = ev["unwatched_paths"][:20]
                more = len(ev["unwatched_paths"]) - len(shown)
                notes.append("limitation: no fanotify mark on %s, so %d changed path(s) there have no writer: %s%s; "
                             "$HOME is fully watched"
                             % (", ".join(ev["unwatched"]), len(ev["unwatched_paths"]), ", ".join(shown),
                                " and %d more" % more if more else ""))
            if ev["unresolved_note"]:
                notes.append(ev["unresolved_note"])
            if ev["gvfs_paths"] and gvfs_named:
                notes.append("gvfsd-metadata wrote metadata and %d stick file(s) carry metadata:: attributes, so the desktop "
                             "recorded file metadata through its own service (e.g. %s)" % (len(gvfs_named), gvfs_named[0]))
            if ev["redirect_noise"]:
                notes.append("%d existing file(s) changed with no event (likely mmap writes by a desktop service) while every "
                             "app process had its XDG base redirected and never mapped them (e.g. %s)"
                             % (len(ev["redirect_noise"]), ev["redirect_noise"][0]))
            why = "no write by the app's process tree; " + "; ".join(notes)
        else:
            verdict, rc = "PASS", 0
            why = "no write by the app's process tree; every other writer is a known session service; the app step ran to its exit; bundled WebKit loaded"
        print("  AC-5.2: %s (%s)" % (verdict, why))
        # The scripted app steps' own checks (guest/appdrive.sh, one tab-separated line each: id,
        # PASS|FAIL|EYES|SKIP, detail, screenshot). A FAIL row, or no exit_clean row, blocks AC-5.2 above.
        if check_rows is not None:
            rows = check_rows
            tally = {}
            for row in rows:
                tally[row[1] if len(row) > 1 else "?"] = tally.get(row[1] if len(row) > 1 else "?", 0) + 1
            print("  app checks (checks.tsv): %s" % ", ".join("%s=%d" % kv for kv in sorted(tally.items())))
            for row in rows:
                if len(row) > 1 and row[1] != "PASS":
                    print("    %-5s %s  %s" % (row[1], row[0], " | ".join(row[2:])))
        # Worst result wins: FAIL, then INCONCLUSIVE, then STUB-OK, then PASS WITH NOTE, then PASS.
        if RANK[verdict] > RANK[worst_verdict]:
            worst_verdict, worst = verdict, rc
    if incomplete and RANK["INCONCLUSIVE"] > RANK[worst_verdict]:
        worst = 2  # an unfinished run next to the judged ones: no better than INCONCLUSIVE
    return worst


if __name__ == "__main__":
    sys.exit(main())
