#!/usr/bin/env python3
"""maps_check.py APP_PID OUT_DIR: prove a running AppImage loads its bundled WebKit (SPEC §12.13).

Stock Ubuntu 24.04 ships libwebkit2gtk-4.1, libjavascriptcoregtk-4.1 and libsoup-3.0 under
/usr/lib, so a launch that quietly picks the host copies looks fine in every other check. This
helper looks at the kernel's view of the process:

  1. APPDIR comes from /proc/<app pid>/environ, but it is not trusted. Its real path must not be
     /, or be or sit under /usr, /lib, /lib64, /bin, /sbin, /etc or /opt. It must be the AppImage's
     FUSE mount for this process, in the shape the pinned type2 runtime creates (recorded from the
     tle-ry9.9 launch): a /proc/<pid>/mountinfo entry with fstype fuse.<basename of $APPIMAGE>,
     source <basename of $APPIMAGE>, user_id equal to the app's uid, and a mount point named
     .mount_<first 6 bytes of basename($ARGV0), else of the APPIMAGE name><6 alphanumerics> directly under
     realpath($TMPDIR or /tmp). Or it must be an appimage_extracted_* folder directly under the
     process's TMPDIR (extract-and-run mode), owned by the app's uid with no group or other write.
     The app's own /proc/<pid>/exe must resolve inside it.
     The FUSE branch has only run against fixtures, one of them the recorded line. The first run on
     a real kernel is the tle-ry9.11 VM matrix.
  2. The processes checked are the app, every descendant (walk of /proc/*/stat), and every other
     process of the same user whose environ carries the same APPDIR or APPIMAGE (a re-parented
     helper). In every one of them, any mapping of the three libraries from outside APPDIR fails.
     A process that started after the app, is not a descendant, and maps libwebkit2gtk-4.1 or
     libjavascriptcoregtk-4.1 is checked the same way. libsoup alone does not select a process
     (a GNOME service uses it).
  3. Separately, WebKitWebProcess and WebKitNetworkProcess (matched by the basename of
     /proc/<pid>/exe) must both exist, and each exe must resolve under APPDIR.
  4. Across the processes checked, each of the three libraries must be mapped at least once: an
     empty match fails, so the check cannot pass with nothing matched.

Output: OUT_DIR/maps-check.txt (processes, exe paths, /proc/<pid>/root, every matched mapping,
the reasons for a failure) and one status line on stdout, `maps_check=ok` or `maps_check=fail:
<reasons>`. Exit status 0 for ok, 1 for fail. When a WebKit sandbox (bwrap) is on, a child's paths
come from its own mount namespace, so /proc/<pid>/root is recorded beside each process.
"""
import os
import sys

LIBS = ("libwebkit2gtk-4.1", "libjavascriptcoregtk-4.1", "libsoup-3.0")
HELPERS = ("WebKitWebProcess", "WebKitNetworkProcess")
# Libraries that select a process for the late scan. libsoup-3.0 is left out: GNOME services map it.
LATE_LIBS = ("libwebkit2gtk-4.1", "libjavascriptcoregtk-4.1")


def read_environ(pid):
    with open("/proc/%d/environ" % pid, "rb") as f:
        raw = f.read()
    env = {}
    for item in raw.split(b"\0"):
        if b"=" in item:
            k, v = item.split(b"=", 1)
            env[k.decode("utf-8", "replace")] = v.decode("utf-8", "surrogateescape")
    return env


def parent_of(pid):
    with open("/proc/%d/stat" % pid, "rb") as f:
        data = f.read().decode("utf-8", "replace")
    # "pid (comm) state ppid ...": comm may hold spaces and parentheses, so split at the last ")".
    rest = data.rpartition(")")[2].split()
    return int(rest[1])


def descendants(root):
    kids = {}
    for name in os.listdir("/proc"):
        if not name.isdigit():
            continue
        try:
            kids.setdefault(parent_of(int(name)), []).append(int(name))
        except (OSError, ValueError, IndexError):
            continue  # the process exited while we walked
    found, todo = [], [root]
    while todo:
        for c in kids.get(todo.pop(), []):
            found.append(c)
            todo.append(c)
    return found


def exe_of(pid):
    try:
        p = os.readlink("/proc/%d/exe" % pid)
    except OSError:
        return ""
    return p[:-len(" (deleted)")] if p.endswith(" (deleted)") else p


def under(path, root):
    return path == root or path.startswith(root.rstrip("/") + "/")


def lib_mappings(pid):
    """Yield (library, path, raw line) for each mapping of one of the three libraries."""
    with open("/proc/%d/maps" % pid, "rb") as f:
        for raw in f.read().decode("utf-8", "surrogateescape").splitlines():
            parts = raw.split(None, 5)
            if len(parts) < 6:
                continue
            path = parts[5]
            if path.endswith(" (deleted)"):
                path = path[:-len(" (deleted)")]
            base = os.path.basename(path)
            # A copy loaded from an anonymous memory file shows as /memfd:<name>; it is never under APPDIR.
            if base.startswith("memfd:"):
                base = base[len("memfd:"):]
            for lib in LIBS:
                if base.startswith(lib + ".so"):
                    yield lib, path, raw
                    break


SYSTEM_PREFIXES = ("/usr", "/lib", "/lib64", "/bin", "/sbin", "/etc", "/opt")


def unescape_mountinfo(s):
    """mountinfo writes space, tab, newline and backslash as \\040, \\011, \\012, \\134."""
    out, i = [], 0
    while i < len(s):
        if s[i] == "\\" and i + 3 < len(s) and s[i + 1:i + 4].isdigit():
            out.append(chr(int(s[i + 1:i + 4], 8)))
            i += 4
        else:
            out.append(s[i])
            i += 1
    return "".join(out)


def fuse_mounts(pid):
    """fuse.* mounts in the mount namespace of pid, as (mount point, fstype, source, super options)."""
    mounts = []
    with open("/proc/%d/mountinfo" % pid, "rb") as f:
        for raw in f.read().decode("utf-8", "surrogateescape").splitlines():
            head, sep, tail = raw.partition(" - ")
            fields, rest = head.split(), tail.split()
            if sep and len(fields) >= 5 and len(rest) >= 3 and rest[0].startswith("fuse."):
                mounts.append((unescape_mountinfo(fields[4]), unescape_mountinfo(rest[0]),
                               unescape_mountinfo(rest[1]), rest[2]))
    return mounts


def app_uid(pid):
    """Effective uid of pid (second field of the Uid: line in /proc/<pid>/status), or None."""
    try:
        with open("/proc/%d/status" % pid, "rb") as f:
            for raw in f.read().decode("utf-8", "replace").splitlines():
                if raw.startswith("Uid:"):
                    return int(raw.split()[2])
    except (OSError, ValueError, IndexError):
        pass
    return None


def fuse_problems(app, env, real, tmp, uid):
    """Reasons `real` is not the FUSE mount the type2 runtime made for this AppImage (empty = it is)."""
    image = os.path.basename(env.get("APPIMAGE", ""))
    if not image:
        return ["APPIMAGE is not set in the app's environment, so the FUSE mount cannot be matched"]
    # The runtime names the mount from basename(argv[0]) cut to 6 BYTES (build_mount_point) and exports
    # argv[0] as ARGV0. A symlink or `exec -a` launch makes it differ from APPIMAGE. Fall back to the
    # APPIMAGE name only when ARGV0 is absent.
    name = os.path.basename(env.get("ARGV0") or env.get("APPIMAGE", ""))
    enc = "utf-8", "surrogateescape"
    prefix = b".mount_" + name.encode(*enc)[:6]
    base = os.path.basename(real).encode(*enc)
    rand = base[len(prefix):]
    if os.path.dirname(real) != tmp:
        return ["FUSE mount point %s is not directly under TMPDIR (%s)" % (real, tmp)]
    if not (base.startswith(prefix) and len(rand) == 6 and rand.isalnum()):
        return ["FUSE mount point %s is not named %s<6 random characters>"
                % (real, prefix.decode("utf-8", "replace"))]
    try:
        mounts = fuse_mounts(app)
    except OSError as e:
        return ["cannot read /proc/%d/mountinfo (%s)" % (app, e)]
    if uid is None:
        return ["cannot read the app's uid from /proc/%d/status" % app]
    for point, fstype, source, opts in mounts:
        if (point == real and fstype == "fuse." + image and source == image
                and ("user_id=%d" % uid) in opts.split(",")):
            return []
    return ["no mountinfo entry for %s with fstype fuse.%s, source %s and user_id=%d" % (real, image, image, uid)]


def extract_problems(real, tmp, uid):
    """Reasons `real` is not an extract-and-run folder this app's user made (empty = it is)."""
    if os.path.dirname(real) != tmp:
        return ["extract folder %s is not directly under TMPDIR (%s)" % (real, tmp)]
    try:
        st = os.stat(real)
    except OSError as e:
        return ["cannot stat extract folder %s (%s)" % (real, e)]
    why = []
    if uid is None or st.st_uid != uid:
        why.append("extract folder %s is owned by uid %d, not the app's uid %s" % (real, st.st_uid, uid))
    if st.st_mode & 0o022:
        why.append("extract folder %s is writable by group or other (mode %o)" % (real, st.st_mode & 0o7777))
    return why


def appdir_problems(app, env, appdir):
    """Reasons APPDIR cannot be trusted as this process's AppImage root (empty list = trusted)."""
    if not appdir:
        return ["APPDIR is not set in the app's environment"], ""
    real = os.path.realpath(appdir)
    if not os.path.isdir(real):
        return ["APPDIR %s is not a directory" % appdir], real
    if real == "/" or any(under(real, p) for p in SYSTEM_PREFIXES):
        return ["APPDIR resolves to %s, a system location" % real], real
    base = os.path.basename(real)
    tmp = os.path.realpath(env.get("TMPDIR") or "/tmp")
    uid = app_uid(app)
    if base.startswith(".mount_"):
        why = fuse_problems(app, env, real, tmp, uid)
    elif base.startswith("appimage_extracted_"):
        why = extract_problems(real, tmp, uid)
    else:
        why = ["APPDIR %s is neither this process's AppImage FUSE mount (.mount_*) nor an "
               "appimage_extracted_* folder under TMPDIR (%s)" % (real, tmp)]
    exe = exe_of(app)
    if not under(exe, real):
        why.append("the app's own exe %s is outside APPDIR %s" % (exe or "(unreadable)", real))
    return why, real


def same_appimage_processes(app, env, appdir):
    """Other processes of this user whose environ carries the same APPDIR or APPIMAGE."""
    want_dir, want_img = appdir, env.get("APPIMAGE", "")
    found = []
    for name in os.listdir("/proc"):
        if not name.isdigit() or int(name) in (app, os.getpid()):
            continue
        try:
            e = read_environ(int(name))
        except OSError:
            continue  # another user's process, or one that exited
        if (want_dir and e.get("APPDIR") == want_dir) or (want_img and e.get("APPIMAGE") == want_img):
            found.append(int(name))
    return found


def start_time(pid):
    """Field 22 of /proc/<pid>/stat (clock ticks since boot), or None when it cannot be read."""
    try:
        with open("/proc/%d/stat" % pid, "rb") as f:
            rest = f.read().decode("utf-8", "replace").rpartition(")")[2].split()
        return int(rest[19])
    except (OSError, ValueError, IndexError):
        return None


def late_library_users(app, known):
    """Same-user processes outside `known` that map libwebkit2gtk-4.1 or libjavascriptcoregtk-4.1 and
    did not start before the app. A helper re-parented away from the app, carrying no APPDIR or
    APPIMAGE in its environment, shows up only this way. A browser the examiner opens during the run
    would too; the check fails closed and the reason says so. libsoup alone does not count: a GNOME
    service started on demand maps it, and the WebKit network helper links libwebkit2gtk anyway."""
    app_start = start_time(app)
    found = []
    for name in os.listdir("/proc"):
        pid = int(name) if name.isdigit() else 0
        if not pid or pid in known or pid == os.getpid():
            continue
        try:
            if not any(lib in LATE_LIBS for lib, _, _ in lib_mappings(pid)):
                continue
        except OSError:
            continue  # another user's process, or one that exited
        st = start_time(pid)
        if st is None or app_start is None or st >= app_start:
            found.append(pid)
    return found


def main():
    app = int(sys.argv[1])
    out_dir = sys.argv[2]
    os.makedirs(out_dir, exist_ok=True)
    lines, reasons = [], []

    try:
        env = read_environ(app)
    except OSError as e:
        print("maps_check=fail: cannot read /proc/%d/environ (%s)" % (app, e))
        return 1
    appdir = env.get("APPDIR", "")
    why, appdir_real = appdir_problems(app, env, appdir)
    reasons += why
    lines.append("app_pid=%d APPDIR=%s (real %s)" % (app, appdir, appdir_real))
    lines.append("app pid=%d exe=%s root=%s" % (app, exe_of(app), os.path.realpath("/proc/%d/root" % app)))
    # An untrusted APPDIR makes every other comparison meaningless, so stop here.
    if why:
        return finish(out_dir, lines, reasons)

    kids = descendants(app)
    extra = [p for p in same_appimage_processes(app, env, appdir) if p not in kids]
    late = late_library_users(app, set([app] + kids + extra))
    checked = [app] + kids + extra + late
    if extra:
        lines.append("also checked (same APPDIR or APPIMAGE, not descendants): %s" % extra)
    if late:
        # Their mappings are judged below like everyone else's: outside APPDIR is a failure (a
        # re-parented helper on host libraries, or another program using WebKit: close it and re-run).
        lines.append("also checked (map libwebkit2gtk or libjavascriptcoregtk, started after the app, "
                     "not descendants): %s" % late)
    helpers = {}
    for pid in kids + extra:
        name = os.path.basename(exe_of(pid))
        if name in HELPERS:
            helpers.setdefault(name, []).append(pid)
    for h in HELPERS:
        if h not in helpers:
            reasons.append("no %s process among the app's descendants" % h)
    for h in HELPERS:
        for pid in helpers.get(h, []):
            exe = exe_of(pid)
            lines.append("helper %s pid=%d exe=%s root=%s"
                         % (h, pid, exe, os.path.realpath("/proc/%d/root" % pid)))
            if not under(exe, appdir_real):
                reasons.append("%s pid %d runs %s, outside APPDIR" % (h, pid, exe))

    seen = {lib: 0 for lib in LIBS}
    for pid in checked:
        try:
            for lib, path, raw in lib_mappings(pid):
                seen[lib] += 1
                ok = under(path, appdir_real) and os.path.normpath(path) == path
                lines.append("map pid=%d %s %s" % (pid, "ok  " if ok else "HOST", raw))
                if not ok:
                    reasons.append("pid %d maps %s outside APPDIR" % (pid, path))
        except OSError as e:
            reasons.append("cannot read /proc/%d/maps (%s)" % (pid, e))
    for lib in LIBS:
        if seen[lib] == 0:
            reasons.append("no mapping of %s in the app or its WebKit helpers" % lib)
    return finish(out_dir, lines, reasons)


def finish(out_dir, lines, reasons):

    # De-duplicate the reasons for the one-line status, keep them all in the file.
    uniq = list(dict.fromkeys(reasons))
    with open(os.path.join(out_dir, "maps-check.txt"), "w", encoding="utf-8", errors="replace") as f:
        f.write("\n".join(lines) + "\n")
        f.write("verdict=%s\n" % ("fail" if uniq else "ok"))
        for r in uniq:
            f.write("reason: %s\n" % r)
    if uniq:
        print("maps_check=fail: " + "; ".join(uniq[:3]) + (" ..." if len(uniq) > 3 else ""))
        return 1
    print("maps_check=ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
