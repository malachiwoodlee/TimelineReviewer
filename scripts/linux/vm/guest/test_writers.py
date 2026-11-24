#!/usr/bin/env python3
"""Fake-event tests for writers.py: `python3 -I scripts/linux/vm/guest/test_writers.py` (runs on macOS).

writers.py itself needs Linux (fanotify, open_by_handle_at, /proc). Its parser and its Watcher take the
resolver and the /proc reader as arguments, so these tests feed synthetic fanotify records and check the
parser, the output lines, the overflow line, the error line, and the end marker. Real proof of the
kernel side (marks, handle resolution) comes from the next VM run.
"""
import io
import os
import struct
import sys
import unittest

sys.path.insert(0, os.environ.get("TLR_WRITERS_DIR") or os.path.dirname(os.path.abspath(__file__)))
import writers as W  # noqa: E402

FSID = b"\x01\x00\x00\x00\x02\x00\x00\x00"
HOME = "/home/tester"


def info(itype, handle, name=None, htype=1):
    body = FSID + struct.pack("=Ii", len(handle), htype) + handle
    if name is not None:
        body += name.encode() + b"\0"
    body += b"\0" * (-(4 + len(body)) % 8)  # the kernel pads records to 8 bytes
    return struct.pack("=BBH", itype, 0, 4 + len(body)) + body


def event(mask, pid, handle=b"DIRH", name="", fd=-1, itype=W.INFO_DFID_NAME):
    infos = info(itype, handle, name) if handle is not None else b""
    length = W.EVENT.size + len(infos)
    return W.EVENT.pack(length, 3, 0, W.EVENT.size, mask, fd, pid) + infos


def watcher(resolver=None, proc=None, roots=(HOME,), self_pid=1):
    out = io.StringIO()
    res = resolver or (lambda fsid, htype, handle: {b"DIRH": HOME + "/.cache", b"GONE": None}.get(handle, HOME))
    pr = proc or (lambda pid: ("/usr/bin/gnome-shell", "gnome-shell", "%d:gnome-shell>1:systemd" % pid))
    return W.Watcher(out, list(roots), res, pr, self_pid=self_pid, clock=lambda: 1234.5), out


class ParserTests(unittest.TestCase):
    def test_dfid_name_event_is_parsed(self):
        evs = W.parse_buffer(event(W.FAN_CREATE | W.FAN_ONDIR, 4242, name="newdir"))
        self.assertEqual(len(evs), 1)
        e = evs[0]
        self.assertEqual((e["pid"], e["fd"]), (4242, -1))
        self.assertEqual(W.event_names(e["mask"]), ["create"])
        self.assertTrue(e["mask"] & W.FAN_ONDIR)
        itype, fsid, htype, handle, name = e["infos"][0]
        self.assertEqual((itype, fsid, handle, name), (W.INFO_DFID_NAME, FSID, b"DIRH", "newdir"))

    def test_two_events_in_one_buffer_and_a_truncated_tail(self):
        buf = event(W.FAN_MODIFY, 10, name="a") + event(W.FAN_DELETE, 11, name="b") + event(W.FAN_MODIFY, 12, name="c")[:20]
        evs = W.parse_buffer(buf)
        self.assertEqual([e["pid"] for e in evs], [10, 11])
        self.assertEqual(W.event_names(evs[1]["mask"]), ["delete"])

    def test_every_watched_event_name_decodes(self):
        mask = W.FAN_MODIFY | W.FAN_CLOSE_WRITE | W.FAN_ATTRIB | W.FAN_CREATE | W.FAN_DELETE | W.FAN_MOVED_FROM | W.FAN_MOVED_TO
        self.assertEqual(set(W.event_names(mask)),
                         {"modify", "close_write", "attrib", "create", "delete", "moved_from", "moved_to"})


class WatcherTests(unittest.TestCase):
    def test_event_line_has_full_path_writer_events_and_kind(self):
        w, out = watcher()
        w.handle_buffer(event(W.FAN_CREATE | W.FAN_ONDIR, 2689, name="TimelineReviewer"))
        cols = out.getvalue().rstrip("\n").split("\t")
        self.assertEqual(cols[0], HOME + "/.cache/TimelineReviewer")
        self.assertEqual(cols[1:4], ["2689", "/usr/bin/gnome-shell", "gnome-shell"])
        self.assertEqual(cols[5:], ["create", "d", "1234.500"])  # the last column is the event's monotonic time

    def test_event_on_the_directory_itself_uses_the_directory_path(self):
        w, out = watcher()
        w.handle_buffer(event(W.FAN_ATTRIB | W.FAN_ONDIR, 5, name="."))
        self.assertEqual(out.getvalue().split("\t")[0], HOME + "/.cache")

    def test_event_outside_the_roots_is_dropped(self):
        w, out = watcher(resolver=lambda *_: "/var/lib/journal")
        w.handle_buffer(event(W.FAN_MODIFY, 5, name="system.journal"))
        self.assertEqual(out.getvalue(), "")

    def test_overflow_writes_a_marker_and_is_counted_in_the_end_line(self):
        w, out = watcher()
        w.handle_buffer(event(W.FAN_Q_OVERFLOW, 0, handle=None))
        w.finish()
        lines = out.getvalue().splitlines()
        self.assertEqual(lines[0], "# OVERFLOW")
        self.assertTrue(lines[-1].startswith("# end clean") and "overflows=1" in lines[-1])

    def test_end_marker_is_written_by_finish(self):
        w, out = watcher()
        w.finish()
        self.assertEqual(out.getvalue(), "# end clean unresolved=0 overflows=0 errors=0\n")

    def test_a_proc_error_writes_an_error_line_and_the_next_event_still_lands(self):
        calls = []

        def proc(pid):
            calls.append(pid)
            if pid == 1000:
                raise FileNotFoundError("proc vanished")
            return ("/usr/bin/x", "x", "")

        w, out = watcher(proc=proc)
        w.handle_buffer(event(W.FAN_MODIFY, 1000, name="a") + event(W.FAN_MODIFY, 1001, name="b"))
        text = out.getvalue()
        self.assertIn("# error FileNotFoundError", text)
        self.assertIn(HOME + "/.cache/b\t1001", text)
        w.finish()
        self.assertIn("errors=1", out.getvalue())

    def test_vanished_pid_is_recorded_as_gone(self):
        exe, comm, chain = W.proc_info(2 ** 22 + 12345)  # no such pid on any OS
        self.assertEqual((exe, comm, chain), ("(gone) ?", "?", ""))

    def test_unresolvable_directory_is_counted_not_fatal(self):
        w, out = watcher()
        w.handle_buffer(event(W.FAN_MODIFY, 5, handle=b"GONE", name="x"))
        w.finish()
        self.assertIn("unresolved=1", out.getvalue())
        self.assertIn("# unresolved\tx\t5\tmodify", out.getvalue())  # the leaf name report.py matches against changed paths

    def test_own_events_and_duplicates_are_skipped(self):
        w, out = watcher(self_pid=77)
        w.handle_buffer(event(W.FAN_MODIFY, 77, name="mine"))
        w.handle_buffer(event(W.FAN_MODIFY, 5, name="dup") + event(W.FAN_MODIFY, 5, name="dup"))
        self.assertEqual(len([ln for ln in out.getvalue().splitlines() if not ln.startswith("#")]), 1)


# Events as literal bytes, hand-encoded from include/uapi/linux/fanotify.h (little-endian), so a wrong
# constant in writers.py cannot also corrupt the test. Values used:
#   FAN_CREATE 0x00000100, FAN_ONDIR 0x40000000, FAN_MODIFY 0x00000002, FAN_Q_OVERFLOW 0x00004000
#   FAN_EVENT_INFO_TYPE_FID 1, FAN_EVENT_INFO_TYPE_DFID_NAME 2, FAN_EVENT_INFO_TYPE_DFID 3
#   struct fanotify_event_metadata: u32 event_len, u8 vers (3), u8 reserved, u16 metadata_len (24),
#   u64 mask, s32 fd (-1 = FAN_NOFD), s32 pid
#   struct fanotify_event_info_header: u8 info_type, u8 pad, u16 len; then __kernel_fsid_t (8 bytes),
#   struct file_handle: u32 handle_bytes, s32 handle_type, handle bytes; DFID_NAME adds the NUL-ended name.
LITERAL_CREATE_DIR_DFID_NAME = bytes.fromhex(
    "3c000000" "03" "00" "1800"            # event_len 60, vers 3, reserved, metadata_len 24
    "00010040" "00000000"                  # mask: FAN_CREATE | FAN_ONDIR
    "ffffffff" "92100000"                  # fd -1, pid 4242
    "02" "00" "2400"                       # info type 2 (DFID_NAME), pad, len 36
    "0100000002000000"                     # fsid
    "08000000" "01000000" "1122334455667788"  # handle_bytes 8, handle_type 1, handle
    "6e65776469720000")                    # "newdir", NUL, pad
LITERAL_MODIFY_DFID = bytes.fromhex(
    "30000000" "03" "00" "1800"            # event_len 48, vers 3, reserved, metadata_len 24
    "02000000" "00000000"                  # mask: FAN_MODIFY
    "ffffffff" "07000000"                  # fd -1, pid 7
    "03" "00" "1800"                       # info type 3 (DFID, no name), pad, len 24
    "0100000002000000"                     # fsid
    "08000000" "01000000" "aabbccddeeff0011")  # handle_bytes 8, handle_type 1, handle
LITERAL_OVERFLOW = bytes.fromhex(
    "18000000" "03" "00" "1800" "00400000" "00000000" "ffffffff" "00000000")  # FAN_Q_OVERFLOW, pid 0


class LiteralBytesTests(unittest.TestCase):
    def test_dfid_name_event_from_literal_bytes(self):
        (e,) = W.parse_buffer(LITERAL_CREATE_DIR_DFID_NAME)
        self.assertEqual((e["pid"], e["fd"], e["mask"]), (4242, -1, 0x40000100))
        itype, fsid, htype, handle, name = e["infos"][0]
        self.assertEqual((itype, htype, handle, name), (2, 1, bytes.fromhex("1122334455667788"), "newdir"))
        self.assertEqual(W.event_names(e["mask"]), ["create"])

    def test_dfid_event_from_literal_bytes_has_no_name(self):
        (e,) = W.parse_buffer(LITERAL_MODIFY_DFID)
        itype, _fsid, _htype, handle, name = e["infos"][0]
        self.assertEqual((itype, handle, name), (3, bytes.fromhex("aabbccddeeff0011"), ""))
        self.assertEqual(W.event_names(e["mask"]), ["modify"])

    def test_overflow_from_literal_bytes(self):
        (e,) = W.parse_buffer(LITERAL_OVERFLOW)
        self.assertTrue(e["mask"] & 0x4000)
        w, out = watcher()
        w.handle_buffer(LITERAL_OVERFLOW)
        self.assertEqual(out.getvalue(), "# OVERFLOW\n")

    def test_watcher_line_from_literal_bytes(self):
        w, out = watcher(resolver=lambda fsid, htype, handle: HOME + "/.cache" if handle.startswith(b"\x11") else None)
        w.handle_buffer(LITERAL_CREATE_DIR_DFID_NAME)
        self.assertEqual(out.getvalue().split("\t")[0], HOME + "/.cache/newdir")
        self.assertTrue(out.getvalue().rstrip("\n").endswith("create\td\t1234.500"))

    def test_module_constants_equal_the_header_values(self):
        self.assertEqual((W.INFO_FID, W.INFO_DFID_NAME, W.INFO_DFID), (1, 2, 3))
        self.assertEqual((W.FAN_MODIFY, W.FAN_CLOSE_WRITE, W.FAN_ATTRIB), (0x2, 0x8, 0x4))
        self.assertEqual((W.FAN_MOVED_FROM, W.FAN_MOVED_TO, W.FAN_CREATE, W.FAN_DELETE), (0x40, 0x80, 0x100, 0x200))
        self.assertEqual((W.FAN_Q_OVERFLOW, W.FAN_ONDIR, W.FAN_REPORT_DFID_NAME), (0x4000, 0x40000000, 0xC00))
        self.assertEqual((W.FAN_MARK_ADD, W.FAN_MARK_FILESYSTEM), (0x1, 0x100))


class FakeProc:
    """A fake /proc for ProcPoller: procs maps pid -> dict(ppid, comm, exe, argv, environ, maps)."""

    def __init__(self, procs):
        self.procs = procs

    def pids(self):
        return list(self.procs)

    def stat(self, pid):
        p = self.procs[pid]
        return p["ppid"], "1", p["comm"]

    def exe(self, pid):
        return self.procs[pid]["exe"]

    def argv(self, pid):
        return self.procs[pid].get("argv", "")

    def environ(self, pid):
        return self.procs[pid].get("environ")

    def maps_paths(self, pid):
        return self.procs[pid].get("maps")


APP = "/tmp/.mount_TimeliAbCdEf/usr/bin/timeline-reviewer"


def poll(procs, home=HOME):
    pf, mf = io.StringIO(), io.StringIO()
    W.ProcPoller(pf, mf, home, FakeProc(procs), clock=lambda: 99.25).poll()
    return pf.getvalue(), mf.getvalue()


class ProcPollerTests(unittest.TestCase):
    def test_app_and_descendant_get_environ_and_maps_rows_but_other_processes_do_not(self):
        env = {"XDG_CACHE_HOME": "/media/stick/run/xdg/cache", "GSETTINGS_BACKEND": "memory"}
        procs_out, meta = poll({
            100: {"ppid": 1, "comm": "timeline-revie", "exe": APP, "environ": env, "maps": {"/usr/lib/x.so"}},
            101: {"ppid": 100, "comm": "helper", "exe": "/usr/bin/helper", "environ": env, "maps": {HOME + "/.cache/mesa_shader_cache/index"}},
            200: {"ppid": 1, "comm": "gnome-shell", "exe": "/usr/bin/gnome-shell", "environ": {"HOME": HOME}, "maps": {HOME + "/z"}}})
        self.assertIn("env\t100\tGSETTINGS_BACKEND=memory;XDG_CACHE_HOME=/media/stick/run/xdg/cache", meta)
        self.assertIn("env\t101\t", meta)
        self.assertNotIn("env\t200", meta)
        self.assertIn("mapsok\t101", meta)
        self.assertIn("maps\t101\t" + HOME + "/.cache/mesa_shader_cache/index", meta)
        self.assertNotIn("/usr/lib/x.so", meta)  # only files under $HOME are recorded
        self.assertEqual(len(procs_out.splitlines()), 3)

    def test_unreadable_environ_is_recorded_not_fatal(self):
        _, meta = poll({100: {"ppid": 1, "comm": "t", "exe": APP, "environ": None, "maps": set()}})
        self.assertIn("env\t100\t(unreadable)", meta)

    def test_argv_is_the_sixth_procs_column(self):
        out, _ = poll({7: {"ppid": 1, "comm": "python3", "exe": "/usr/bin/python3.12", "argv": "python3 -I /run/tlr-kit/bin/clip.py"}})
        cols = out.rstrip("\n").split("\t")
        self.assertEqual(cols[5], "python3 -I /run/tlr-kit/bin/clip.py")
        self.assertEqual(cols[6], "99.250")  # first-seen time, same clock as the writer log

    def test_environ_is_read_once_per_pid(self):
        pf, mf = io.StringIO(), io.StringIO()
        fake = FakeProc({100: {"ppid": 1, "comm": "t", "exe": APP, "environ": {"HOME": HOME}, "maps": set()}})
        p = W.ProcPoller(pf, mf, HOME, fake)
        p.poll()
        p.poll()
        self.assertEqual(mf.getvalue().count("env\t100"), 1)
        self.assertEqual(mf.getvalue().count("mapsok\t100"), 1)


if __name__ == "__main__":
    unittest.main()
