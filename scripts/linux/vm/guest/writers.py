#!/usr/bin/env python3
"""writers.py OUTFILE ROOT...: record which process writes files under the given roots (run as root).

The AC-5.2 diff says what changed, not who changed it, and the desktop writes under $HOME whenever a
window or dialog opens (gnome-shell's Mesa shader cache, the sound cache, the audio session's state).
This watches the whole filesystem under each root with fanotify (FAN_MARK_FILESYSTEM, FAN_REPORT_DFID_NAME,
kernel 5.9 or later: 22.04's 5.15 and 24.04's 6.8 both qualify). Every event names its directory by file
handle plus the entry name, and the directory handle is resolved with open_by_handle_at, so the report
has the full path of each write, create, delete, rename (moved from and moved to), attribute change,
and directory change, with the writing pid. Events outside the roots are dropped. SIGTERM or SIGINT
drains the queue, writes the end marker, and exits. It adds nothing to the roots: OUTFILE belongs on a
tmpfs outside them.

OUTFILE starts with header lines: `# tlr-writers v2`, `# mark <root> ok|failed <errno>` per root, `# marked:
<the roots that got a mark>`, and `# ready`. The first root ($HOME) must get its mark; a failed mark on
another root is a recorded limitation (report.py lists the unwatched roots). A kernel queue overflow writes `# OVERFLOW`; an event the
watcher could not process writes `# error ...`; a clean stop writes `# end clean ...` last. report.py
needs the end marker and every root in `# marked:`, and calls the run INCONCLUSIVE on an overflow or an
error. Each event line has eight columns: path, pid, exe, comm, the writer's ancestor chain
(`pid:comm>pid:comm...`, writer first, read from /proc at the moment of the event), the event names
(comma-separated: modify, close_write, attrib, create, delete, moved_from, moved_to), `d` or `f`
(the object is a directory or not), and the event's time on the monotonic clock. `procs.tsv` carries
the same clock as its seventh column (when a row was first written), so report.py can tell whether a
process was seen alive before an event (pid reuse guard). A pid that vanished before /proc could be read gets exe `(gone)
<comm or ?>`; that is recorded, never fatal. A second file, `procs.tsv` beside OUTFILE, is
the process tree: /proc is polled about 4 times a second while the pass runs, and each new (pid, ppid,
exe) is appended as `pid <TAB> ppid <TAB> starttime <TAB> comm <TAB> exe`. The app's helper processes
can exit before the final snapshot, and a helper can be re-parented to systemd --user or init when its
parent exits; a row per ppid, exe and argv seen keeps the first parent link (a sixth column holds argv).
report.py builds the app's process tree from this file (spec 12.9, tle-ry9.50). A third file,
`procmeta.tsv`, holds what the redirect-proof rule needs for each process of the app's tree: its XDG and
GSETTINGS environment (`env`, read from /proc/<pid>/environ the first time the pid is seen), and the
files under $HOME it had mapped (`maps`, sampled every poll; `mapsok` marks a pid whose maps were read).
The first root on the command line must be $HOME.
"""
import ctypes
import os
import signal
import struct
import sys
import time

FAN_CLOEXEC, FAN_NONBLOCK = 0x1, 0x2
FAN_REPORT_DFID_NAME = 0xC00  # FAN_REPORT_DIR_FID | FAN_REPORT_NAME
FAN_ATTRIB, FAN_MODIFY, FAN_CLOSE_WRITE = 0x4, 0x2, 0x8
FAN_MOVED_FROM, FAN_MOVED_TO, FAN_CREATE, FAN_DELETE = 0x40, 0x80, 0x100, 0x200
FAN_Q_OVERFLOW, FAN_ONDIR = 0x4000, 0x40000000
WATCH_MASK = (FAN_MODIFY | FAN_CLOSE_WRITE | FAN_ATTRIB | FAN_MOVED_FROM | FAN_MOVED_TO | FAN_CREATE
              | FAN_DELETE | FAN_ONDIR)
FAN_MARK_ADD, FAN_MARK_FILESYSTEM = 0x1, 0x100
AT_FDCWD = -100
O_PATH = 0o10000000
INFO_FID, INFO_DFID_NAME, INFO_DFID = 1, 2, 3
EVENT = struct.Struct("=IBBHQii")  # event_len, vers, reserved, metadata_len, mask, fd, pid
INFO_HDR = struct.Struct("=BBH")  # info_type, pad, len
HANDLE_HDR = struct.Struct("=Ii")  # handle_bytes, handle_type
EVENT_NAMES = ((FAN_MODIFY, "modify"), (FAN_CLOSE_WRITE, "close_write"), (FAN_ATTRIB, "attrib"),
               (FAN_CREATE, "create"), (FAN_DELETE, "delete"), (FAN_MOVED_FROM, "moved_from"),
               (FAN_MOVED_TO, "moved_to"))
stop = False
libc = None


def load_libc():
    """libc with the fanotify and handle calls typed. Loaded on first use so the parser imports on any OS."""
    global libc
    if libc is None:
        libc = ctypes.CDLL("libc.so.6", use_errno=True)
        libc.fanotify_init.argtypes = [ctypes.c_uint, ctypes.c_uint]
        libc.fanotify_mark.argtypes = [ctypes.c_int, ctypes.c_uint, ctypes.c_ulonglong, ctypes.c_int, ctypes.c_char_p]
        libc.open_by_handle_at.argtypes = [ctypes.c_int, ctypes.c_char_p, ctypes.c_int]
    return libc


def on_signal(*_):
    global stop
    stop = True


def parse_buffer(buf):
    """Split a read() buffer into events. Each is a dict: mask, pid, fd, infos [(type, fsid, handle_type,
    handle, name)]. Stops at a truncated record. Pure: no /proc, no libc."""
    events, off = [], 0
    while off + EVENT.size <= len(buf):
        length, _vers, _res, mlen, mask, fd, pid = EVENT.unpack_from(buf, off)
        if length < EVENT.size or off + length > len(buf):
            break
        infos, pos = [], off + mlen
        while pos + INFO_HDR.size <= off + length:
            itype, _pad, ilen = INFO_HDR.unpack_from(buf, pos)
            if ilen < INFO_HDR.size + 8 + HANDLE_HDR.size or pos + ilen > off + length:
                break
            fsid = buf[pos + 4:pos + 12]
            hbytes, htype = HANDLE_HDR.unpack_from(buf, pos + 12)
            hstart = pos + 12 + HANDLE_HDR.size
            handle = bytes(buf[hstart:hstart + hbytes])
            name = ""
            if itype == INFO_DFID_NAME:
                raw = bytes(buf[hstart + hbytes:pos + ilen])
                name = raw.split(b"\0", 1)[0].decode("utf-8", "surrogateescape")
            infos.append((itype, bytes(fsid), htype, handle, name))
            pos += ilen
        events.append({"mask": mask, "pid": pid, "fd": fd, "infos": infos})
        off += length
    return events


def event_names(mask):
    return [n for bit, n in EVENT_NAMES if mask & bit]


def read_stat(pid):
    """(ppid, starttime, comm) from /proc/<pid>/stat, or None. comm can hold spaces and parentheses."""
    try:
        with open("/proc/%d/stat" % pid) as f:
            raw = f.read()
        head, _, tail = raw.rpartition(")")
        comm = head.split("(", 1)[1]
        rest = tail.split()
        return int(rest[1]), rest[19], comm
    except (OSError, ValueError, IndexError):
        return None


def read_exe(pid):
    try:
        return os.readlink("/proc/%d/exe" % pid)
    except OSError:
        return ""


def chain_of(pid):
    """`pid:comm>pid:comm...` from the process up to init, as far as /proc still has the links."""
    out, seen = [], set()
    while pid > 0 and pid not in seen and len(out) < 32:
        seen.add(pid)
        st = read_stat(pid)
        if st is None:
            break
        out.append("%d:%s" % (pid, st[2].replace(">", "_").replace("\t", " ")))
        pid = st[0]
    return ">".join(out)


XDG_VARS = ("HOME", "XDG_CACHE_HOME", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "GSETTINGS_BACKEND")


def looks_like_app_exe(exe):
    """The AppImage's own binaries (the same test report.py's is_app_exe makes)."""
    return ("/.mount_Timeli" in exe or "/appimage_extracted_" in exe or exe.endswith("TimelineReviewer.AppImage")
            or "TimelineReviewer_" in exe)


class LinuxProc:
    """/proc readers for ProcPoller. Every one returns None when the process is gone or unreadable."""

    def pids(self):
        try:
            return [int(n) for n in os.listdir("/proc") if n.isdigit()]
        except OSError:
            return []

    def stat(self, pid):
        return read_stat(pid)

    def exe(self, pid):
        return read_exe(pid)

    def argv(self, pid):
        try:
            with open("/proc/%d/cmdline" % pid, "rb") as f:
                return f.read(4096).replace(b"\0", b" ").decode("utf-8", "replace").strip()
        except OSError:
            return None

    def environ(self, pid):
        try:
            with open("/proc/%d/environ" % pid, "rb") as f:
                raw = f.read(1 << 20)
        except OSError:
            return None
        out = {}
        for item in raw.split(b"\0"):
            k, _, v = item.partition(b"=")
            if k.decode("utf-8", "replace") in XDG_VARS:
                out[k.decode()] = v.decode("utf-8", "replace")
        return out

    def maps_paths(self, pid):
        try:
            with open("/proc/%d/maps" % pid, errors="replace") as f:
                lines = f.read().splitlines()
        except OSError:
            return None
        paths = set()
        for ln in lines:
            cols = ln.split(None, 5)  # address perms offset dev inode path
            if len(cols) == 6 and cols[5].startswith("/"):
                paths.add(cols[5].replace(" (deleted)", ""))
        return paths


class ProcPoller:
    """Polls /proc for the process tree (procs.tsv) and, for the app's own processes, what the spec 12.9
    redirect-proof rule needs (procmeta.tsv): each app process's XDG and GSETTINGS environment, captured
    the first time it is seen, and every file under $HOME it ever had mapped (`mapsok` marks a pid whose
    maps were read at least once, `maps` is one mapped path). The app's pids are the processes whose exe
    is inside APPDIR plus everything below them, by every parent link seen. A process that exits before
    its first poll has no row: report.py counts it as unknown."""

    def __init__(self, procs_file, meta_file, home, reader=None, clock=time.monotonic):
        self.procs, self.meta, self.home, self.r = procs_file, meta_file, home, reader or LinuxProc()
        self.clock = clock  # the same clock as the Watcher's event times, so report.py can order them
        self.known, self.parents, self.app = set(), {}, set()
        self.env_done, self.mapsok, self.maps_seen = set(), set(), set()

    def poll(self):
        exes = {}
        for pid in self.r.pids():
            st = self.r.stat(pid)
            if st is None:
                continue
            ppid, start, comm = st
            exe = self.r.exe(pid)
            argv = self.r.argv(pid) or ""
            exes[pid] = exe
            self.parents.setdefault(pid, set()).add(ppid)
            key = (pid, ppid, start, exe, argv)
            if key not in self.known:
                self.known.add(key)
                self.procs.write("%d\t%d\t%s\t%s\t%s\t%s\t%.3f\n" % (
                    pid, ppid, start, comm.replace("\t", " "), exe, argv.replace("\t", " ")[:300], self.clock()))
        self.procs.flush()
        for pid, exe in exes.items():
            if looks_like_app_exe(exe):
                self.app.add(pid)
        grew = True
        while grew:  # descendants, by every parent link seen
            grew = False
            for pid, ps in self.parents.items():
                if pid not in self.app and ps & self.app:
                    self.app.add(pid)
                    grew = True
        for pid in sorted(self.app):
            if pid not in exes:
                continue  # already gone: nothing left to read
            if pid not in self.env_done:
                self.env_done.add(pid)
                env = self.r.environ(pid)
                if env is None:
                    self.meta.write("env\t%d\t(unreadable)\n" % pid)
                else:
                    self.meta.write("env\t%d\t%s\n" % (pid, ";".join("%s=%s" % (k, env[k]) for k in sorted(env))))
            paths = self.r.maps_paths(pid)
            if paths is not None:
                if pid not in self.mapsok:
                    self.mapsok.add(pid)
                    self.meta.write("mapsok\t%d\n" % pid)
                for p in sorted(paths):
                    if (p == self.home or p.startswith(self.home.rstrip("/") + "/")) and (pid, p) not in self.maps_seen:
                        self.maps_seen.add((pid, p))
                        self.meta.write("maps\t%d\t%s\n" % (pid, p))
        self.meta.flush()


def proc_info(pid):
    """(exe, comm, chain) for a pid. Every /proc read can race with the process exiting: a vanished
    pid gives exe `(gone) <comm or ?>` and an empty chain, and nothing here raises."""
    exe = read_exe(pid)
    st = read_stat(pid)
    comm = st[2].replace("\t", " ") if st else "?"
    if not exe:
        exe = "(gone) " + comm
    return exe, comm, chain_of(pid)


def under_roots(path, roots):
    return any(path == r or path.startswith(r.rstrip("/") + "/") for r in roots)


class Watcher:
    """Turns fanotify events into OUTFILE lines. `resolve(fsid, htype, handle)` gives a directory (or
    file) path or None; `proc(pid)` gives (exe, comm, chain). Both are injected so a unit test can feed
    synthetic events (guest/test_writers.py)."""

    def __init__(self, out, roots, resolve, proc, self_pid=-1, clock=time.monotonic):
        self.out, self.roots, self.resolve, self.proc, self.self_pid = out, roots, resolve, proc, self_pid
        self.clock = clock
        self.seen = set()
        self.unresolved = 0
        self.overflows = 0
        self.errors = 0

    def handle_buffer(self, buf):
        for ev in parse_buffer(buf):
            try:
                self.handle_event(ev)
            except Exception as e:  # a race or a surprise must not stop the watcher; the report sees the error line
                self.errors += 1
                self.out.write("# error %s: %s\n" % (type(e).__name__, str(e).replace("\n", " ")[:160]))
                self.out.flush()

    def handle_event(self, ev):
        mask = ev["mask"]
        if mask & FAN_Q_OVERFLOW:
            self.overflows += 1
            self.out.write("# OVERFLOW\n")
            self.out.flush()
            return
        if ev["fd"] >= 0:  # not asked for (no FAN_REPORT_FID class); never leak the descriptor
            try:
                os.close(ev["fd"])
            except OSError:
                pass
        if ev["pid"] == self.self_pid:
            return
        path = None
        for itype, fsid, htype, handle, name in ev["infos"]:
            base = self.resolve(fsid, htype, handle)
            if base is None:
                continue
            path = base if itype != INFO_DFID_NAME or name in ("", ".") else base.rstrip("/") + "/" + name
            break
        if path is None:
            self.unresolved += 1
            if self.unresolved <= 500:  # the leaf name lets report.py tell whether it matters to a changed path
                names = [i[4] for i in ev["infos"] if i[4]]
                self.out.write("# unresolved\t%s\t%d\t%s\n" % (names[0] if names else "", ev["pid"], ",".join(event_names(mask))))
                self.out.flush()
            return
        if not under_roots(path.replace(" (deleted)", ""), self.roots):
            return
        exe, comm, chain = self.proc(ev["pid"])
        events = ",".join(event_names(mask))
        kind = "d" if mask & FAN_ONDIR else "f"
        key = (path, exe, comm, events, kind)
        if key in self.seen:
            return
        self.seen.add(key)
        self.out.write("%s\t%d\t%s\t%s\t%s\t%s\t%s\t%.3f\n" % (path, ev["pid"], exe, comm, chain, events, kind, self.clock()))
        self.out.flush()

    def finish(self):
        self.out.write("# end clean unresolved=%d overflows=%d errors=%d\n" % (self.unresolved, self.overflows, self.errors))
        self.out.flush()


def make_resolver(mount_fds):
    """open_by_handle_at against each root's descriptor until one fits the filesystem; the result is
    cached per (fsid, handle) and the cache is dropped when a directory moves or goes away."""
    lc = load_libc()
    cache, good = {}, {}

    def resolve(fsid, htype, handle):
        key = (fsid, htype, handle)
        if key in cache:
            return cache[key]
        blob = HANDLE_HDR.pack(len(handle), htype) + handle
        order = ([good[fsid]] if fsid in good else []) + [m for m in mount_fds if good.get(fsid) != m]
        path = None
        for m in order:
            hfd = lc.open_by_handle_at(m, blob, O_PATH | os.O_CLOEXEC)
            if hfd < 0:
                continue
            try:
                path = os.readlink("/proc/self/fd/%d" % hfd)
                good[fsid] = m
            except OSError:
                path = None
            finally:
                os.close(hfd)
            break
        cache[key] = path
        return path

    resolve.clear = cache.clear
    return resolve


def main():
    out_path, roots = sys.argv[1], sys.argv[2:]
    signal.signal(signal.SIGTERM, on_signal)
    signal.signal(signal.SIGINT, on_signal)
    lc = load_libc()
    procs_path = os.path.join(os.path.dirname(os.path.abspath(out_path)), "procs.tsv")
    meta_path = os.path.join(os.path.dirname(os.path.abspath(out_path)), "procmeta.tsv")
    with open(out_path, "w") as f, open(procs_path, "w") as pf, open(meta_path, "w") as mf:
        f.write("# tlr-writers v2\n")
        pf.write("# pid\tppid\tstarttime\tcomm\texe\targv\n")
        mf.write("# env <pid> <XDG vars>; mapsok <pid>; maps <pid> <file under $HOME>\n")
        fd = lc.fanotify_init(FAN_CLOEXEC | FAN_NONBLOCK | FAN_REPORT_DFID_NAME, os.O_RDONLY | os.O_LARGEFILE)
        if fd < 0:
            f.write("# init-failed errno %d\n" % ctypes.get_errno())
            f.flush()
            sys.exit("fanotify_init failed: errno %d" % ctypes.get_errno())
        marked, mount_fds = [], []
        for r in roots:
            if os.path.isdir(r) and lc.fanotify_mark(fd, FAN_MARK_ADD | FAN_MARK_FILESYSTEM, WATCH_MASK, AT_FDCWD, r.encode()) == 0:
                marked.append(r)
                f.write("# mark %s ok\n" % r)
                try:
                    mount_fds.append(os.open(r, os.O_RDONLY | os.O_DIRECTORY))
                except OSError:
                    pass
            else:
                # $HOME (the first root) is mandatory; the others are best effort (a tmpfs can report
                # fsid 0 on 22.04 and refuse a filesystem mark). report.py lists the unwatched roots.
                f.write("# mark %s failed %d\n" % (r, ctypes.get_errno() if os.path.isdir(r) else 2))
        f.write("# marked: %s\n" % " ".join(marked))
        f.write("# ready\n")
        f.flush()
        resolver = make_resolver(mount_fds)
        w = Watcher(f, roots, resolver, proc_info, self_pid=os.getpid())
        poller = ProcPoller(pf, mf, roots[0])  # pass.sh passes $HOME first
        next_poll = 0.0

        def poll_once():
            try:
                poller.poll()
            except Exception as e:  # never die on a /proc race; the report sees the error line
                f.write("# error poll %s: %s\n" % (type(e).__name__, str(e).replace("\n", " ")[:160]))
                f.flush()

        def drain():
            while True:
                try:
                    buf = os.read(fd, 262144)
                except BlockingIOError:
                    return True
                except InterruptedError:
                    continue
                if not buf:
                    return True
                w.handle_buffer(buf)
                if any(e["infos"] and e["mask"] & (FAN_MOVED_FROM | FAN_DELETE) and e["mask"] & FAN_ONDIR
                       for e in parse_buffer(buf)):
                    resolver.clear()  # a directory went away or moved: handles may now resolve differently

        while not stop:
            if time.monotonic() >= next_poll:
                poll_once()
                next_poll = time.monotonic() + 0.25
            drain()
            time.sleep(0.05)
        drain()
        poll_once()
        w.finish()


if __name__ == "__main__":
    main()
