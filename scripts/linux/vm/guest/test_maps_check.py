#!/usr/bin/env python3
"""Fixture tests for maps_check.py (tle-ry9.33). Run: python3 test_maps_check.py (stdlib unittest).

Each case builds a fake /proc tree and runs maps_check.main() over it, so the suite needs no Linux
kernel, no FUSE and no AppImage. The FUSE branch has not run on a real kernel: tle-ry9.11 (the VM
matrix) does that. The recorded line in fixtures/mountinfo-ry99-real.txt is from the tle-ry9.9 VM launch.
MAPS_CHECK_PATH points the suite at another copy of the script (used to show a test fails before its fix).
"""
import builtins
import contextlib
import importlib.util
import io
import os
import shutil
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.environ.get("MAPS_CHECK_PATH") or os.path.join(HERE, "maps_check.py")
IMAGE = "TimelineReviewer_0.1.0_aarch64.AppImage"
LIBS = ("libwebkit2gtk-4.1.so.0", "libjavascriptcoregtk-4.1.so.0", "libsoup-3.0.so.0")


def fuse_line(point, fstype="fuse." + IMAGE, source=IMAGE, uid=1000):
    return ("40 35 0:87 / %s ro,nosuid,nodev,relatime shared:619 - %s %s ro,user_id=%d,group_id=%d"
            % (point, fstype, source, uid, uid))


def proc(ppid, exe, env=None, maps=(), start=1000, comm="x"):
    return {"ppid": ppid, "exe": exe, "env": env or {}, "maps": list(maps), "start": start, "comm": comm}


def libmaps(appdir):
    return ["%s/usr/lib/%s" % (appdir, so) for so in LIBS]


def bundled_procs(appdir, env):
    """The app plus the two WebKit helpers, every library mapped from APPDIR."""
    return {
        100: proc(1, appdir + "/usr/bin/app", env, libmaps(appdir), comm="app"),
        101: proc(100, appdir + "/usr/bin/WebKitWebProcess", env, libmaps(appdir), comm="WebKitWebProces"),
        102: proc(100, appdir + "/usr/bin/WebKitNetworkProcess", env, libmaps(appdir), comm="WebKitNetworkPr"),
    }


def esc(s):
    """mountinfo escapes a space as \\040."""
    return s.replace(" ", "\\040")


def fuse_case(point="/tmp/.mount_TimeliKglAfm", tmp="/tmp", uid=1000, mountinfo=None, appimage=IMAGE,
              procs_extra=None, argv0=None):
    env = {"APPDIR": point, "TMPDIR": tmp}
    if appimage is not None:
        env["APPIMAGE"] = "/home/examiner/" + appimage
    if argv0 is not None:
        env["ARGV0"] = argv0
    procs = bundled_procs(point, env)
    procs.update(procs_extra or {})
    return {"app": 100, "procs": procs, "uid": uid, "fake_dirs": [point, tmp],
            "realpaths": {tmp: tmp, point: point},
            "mountinfo": [fuse_line(point)] if mountinfo is None else mountinfo}


def run_case(case):
    """Run maps_check.main() over a fake /proc. Returns (rc, stdout line, maps-check.txt text)."""
    work = tempfile.mkdtemp(prefix="mc")
    fake = os.path.join(work, "proc")
    out_dir = os.path.join(work, "out")
    os.makedirs(fake)
    links = {}
    for pid, p in case["procs"].items():
        d = os.path.join(fake, str(pid))
        os.makedirs(d)
        fields = ["S", str(p["ppid"])] + ["0"] * 17 + [str(p["start"])] + ["0"] * 30  # stat fields 3..52
        with open(os.path.join(d, "stat"), "w") as f:
            f.write("%d (%s) %s\n" % (pid, p["comm"], " ".join(fields)))
        with open(os.path.join(d, "environ"), "wb") as f:
            f.write("".join("%s=%s\0" % kv for kv in p["env"].items()).encode("utf-8", "surrogateescape"))
        with open(os.path.join(d, "maps"), "w", encoding="utf-8", errors="surrogateescape") as f:
            f.write("".join("7f0000000000-7f0000001000 r-xp 00000000 00:57 1 %s\n" % m for m in p["maps"]))
        with open(os.path.join(d, "mountinfo"), "w", encoding="utf-8", errors="surrogateescape") as f:
            f.write("1 0 252:2 / / rw,relatime - ext4 /dev/vda2 rw\n" + "".join(l + "\n" for l in case["mountinfo"]))
        with open(os.path.join(d, "status"), "w") as f:
            u = case["uid"]
            f.write("Name:\t%s\nUid:\t%d\t%d\t%d\t%d\n" % (p["comm"], u, u, u, u))
        links["/proc/%d/exe" % pid] = p["exe"]
        links["/proc/%d/root" % pid] = "/"
    for d in case.get("mkdirs", []):
        os.makedirs(d, exist_ok=True)
    fake_dirs, realpaths = set(case.get("fake_dirs", [])), dict(case.get("realpaths", {}))
    spec = importlib.util.spec_from_file_location("maps_check_under_test", SCRIPT)
    mc = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mc)
    real_open, real_listdir, real_readlink = builtins.open, os.listdir, os.readlink
    real_realpath, real_isdir, real_argv = os.path.realpath, os.path.isdir, sys.argv

    def mp(path):
        return os.path.join(fake, path[len("/proc/"):]) if isinstance(path, str) and path.startswith("/proc/") else path

    mc.open = lambda p, *a, **k: real_open(mp(p), *a, **k)
    os.listdir = lambda p=".": real_listdir(fake) if p == "/proc" else real_listdir(p)
    os.readlink = lambda p: links[p] if p in links else real_readlink(p)
    os.path.realpath = lambda p, **k: links.get(p) or realpaths.get(p) or real_realpath(p, **k)
    os.path.isdir = lambda p: p in fake_dirs or real_isdir(p)
    sys.argv = ["maps_check.py", str(case["app"]), out_dir]
    buf = io.StringIO()
    try:
        with contextlib.redirect_stdout(buf):
            rc = mc.main()
    finally:
        os.listdir, os.readlink, os.path.realpath, os.path.isdir = real_listdir, real_readlink, real_realpath, real_isdir
        sys.argv = real_argv
    with open(os.path.join(out_dir, "maps-check.txt")) as f:
        txt = f.read()
    shutil.rmtree(work, ignore_errors=True)
    return rc, buf.getvalue().strip(), txt


class Base(unittest.TestCase):
    def expect_ok(self, case):
        rc, out, txt = run_case(case)
        self.assertEqual((rc, out), (0, "maps_check=ok"), txt)

    def expect_fail(self, case, needle):
        rc, out, txt = run_case(case)
        self.assertEqual(rc, 1, txt)
        self.assertIn(needle, txt)


class FuseShape(Base):  # F1
    def test_recorded_line_is_accepted(self):
        with open(os.path.join(HERE, "fixtures", "mountinfo-ry99-real.txt")) as f:
            line = f.read().strip()
        self.assertEqual(line.split()[4], "/tmp/.mount_TimeliKglAfm")
        self.expect_ok(fuse_case(mountinfo=[line]))

    def test_synthetic_baseline_is_accepted(self):
        self.expect_ok(fuse_case())

    def test_old_fake_shape_is_rejected(self):  # the shape the earlier fixtures used
        self.expect_fail(fuse_case(mountinfo=[fuse_line("/tmp/.mount_TimeliKglAfm", "fuse.TimelineReviewer.AppImage",
                                                 "/dev/fuse")]), "no mountinfo entry")

    def test_squashfuse_fstype_is_rejected(self):  # the earlier reading of the runtime source
        self.expect_fail(fuse_case(mountinfo=[fuse_line("/tmp/.mount_TimeliKglAfm", "fuse.squashfuse", "squashfuse")]),
                  "no mountinfo entry")

    def test_wrong_source_is_rejected(self):
        self.expect_fail(fuse_case(mountinfo=[fuse_line("/tmp/.mount_TimeliKglAfm", source="squashfuse")]),
                  "no mountinfo entry")

    def test_other_fuse_fs_is_rejected(self):  # a bindfs mirror named .mount_*
        self.expect_fail(fuse_case(mountinfo=[fuse_line("/tmp/.mount_TimeliKglAfm", "fuse.bindfs", "/")]),
                  "no mountinfo entry")

    def test_user_id_mismatch_is_rejected(self):
        self.expect_fail(fuse_case(mountinfo=[fuse_line("/tmp/.mount_TimeliKglAfm", uid=1001)]), "user_id=1000")

    def test_mount_outside_tmpdir_is_rejected(self):
        point = "/home/examiner/.mount_TimeliKglAfm"
        case = fuse_case(point=point, mountinfo=[fuse_line(point)])
        self.expect_fail(case, "not directly under TMPDIR")

    def test_mount_one_level_below_tmpdir_is_rejected(self):
        point = "/tmp/x/.mount_TimeliKglAfm"
        case = fuse_case(point=point, mountinfo=[fuse_line(point)])
        self.expect_fail(case, "not directly under TMPDIR")

    def test_name_prefix_must_come_from_the_image_name(self):
        point = "/tmp/.mount_WrongpKglAfm"
        self.expect_fail(fuse_case(point=point, mountinfo=[fuse_line(point)]), "not named .mount_Timeli")

    def test_random_part_must_be_six_characters(self):
        for point in ("/tmp/.mount_TimeliKglAf", "/tmp/.mount_TimeliKglAfmX"):
            self.expect_fail(fuse_case(point=point, mountinfo=[fuse_line(point)]), "not named .mount_Timeli")

    def test_missing_appimage_variable_is_rejected(self):
        self.expect_fail(fuse_case(appimage=None), "APPIMAGE is not set")

    def test_only_fstype_wrong_is_rejected(self):  # source right, fstype wrong
        self.expect_fail(fuse_case(mountinfo=[fuse_line("/tmp/.mount_TimeliKglAfm", fstype="fuse.other")]),
                         "no mountinfo entry")

    def test_random_part_must_be_alphanumeric(self):
        for point in ("/tmp/.mount_Timeli-glAfm", "/tmp/.mount_Timeli.glAfm", "/tmp/.mount_Timeli glAfm"):
            self.expect_fail(fuse_case(point=point, mountinfo=[fuse_line(point)]), "not named .mount_Timeli")

    def test_symlink_launch_uses_argv0_for_the_prefix(self):  # ARGV0 differs from APPIMAGE
        point = "/tmp/.mount_tleKglAfm"
        case = fuse_case(point=point, argv0="tle", mountinfo=[fuse_line(point)])
        self.expect_ok(case)

    def test_symlink_launch_with_prefix_from_appimage_is_rejected(self):
        # ARGV0 says "tle", so a mount named from the APPIMAGE name does not match
        self.expect_fail(fuse_case(argv0="tle"), "not named .mount_tle")

    def test_argv0_with_a_path_uses_its_basename(self):
        point = "/tmp/.mount_launchAbCdEf"
        self.expect_ok(fuse_case(point=point, argv0="./bin/launcher", mountinfo=[fuse_line(point)]))

    def test_non_ascii_name_is_cut_at_six_bytes(self):
        # "Zeitlücke.AppImage": the runtime cuts at 6 bytes, "Zeitl" plus the first byte of "ü" (0xc3)
        name = "Zeitlücke.AppImage"
        cut = name.encode("utf-8")[:6]
        self.assertEqual(cut, b"Zeitl\xc3")
        point = os.fsdecode(b"/tmp/.mount_" + cut + b"AbCdEf")
        case = fuse_case(point=point, appimage=name, mountinfo=[fuse_line(point, "fuse." + name, name)])
        self.expect_ok(case)

    def test_non_ascii_name_cut_by_characters_is_rejected(self):
        name = "Zeitlücke.AppImage"
        point = "/tmp/.mount_ZeitlüAbCdEf"  # six characters, not six bytes
        case = fuse_case(point=point, appimage=name, mountinfo=[fuse_line(point, "fuse." + name, name)])
        self.expect_fail(case, "not named .mount_")

    def test_space_in_name_is_unescaped_in_fstype(self):
        name = "My App 1.0.AppImage"
        point = "/tmp/.mount_My AppAbCdEf"
        info = fuse_line(esc(point), "fuse." + esc(name), esc(name))
        self.expect_ok(fuse_case(point=point, appimage=name, mountinfo=[info]))

    def test_mount_entry_for_another_point_is_rejected(self):
        self.expect_fail(fuse_case(mountinfo=[fuse_line("/tmp/.mount_TimeliAAAAAA")]), "no mountinfo entry")


class ExtractFolder(Base):  # F2
    def setUp(self):
        self.root = os.path.realpath(tempfile.mkdtemp(prefix="mcx"))
        self.addCleanup(shutil.rmtree, self.root, True)
        self.appdir = os.path.join(self.root, "appimage_extracted_0123456789abcdef")
        os.makedirs(self.appdir)

    def case(self, uid=None, mode=0o755):
        os.chmod(self.appdir, mode)
        env = {"APPDIR": self.appdir, "TMPDIR": self.root, "APPIMAGE": "/home/examiner/" + IMAGE}
        return {"app": 100, "procs": bundled_procs(self.appdir, env), "mountinfo": [],
                "uid": os.getuid() if uid is None else uid}

    def test_own_folder_0755_is_accepted(self):
        self.expect_ok(self.case())

    def test_own_folder_0700_is_accepted(self):
        self.expect_ok(self.case(mode=0o700))

    def test_folder_owned_by_another_uid_is_rejected(self):
        self.expect_fail(self.case(uid=os.getuid() + 1), "is owned by uid")

    def test_group_writable_folder_is_rejected(self):
        self.expect_fail(self.case(mode=0o775), "writable by group or other")

    def test_world_writable_folder_is_rejected(self):
        self.expect_fail(self.case(mode=0o757), "writable by group or other")

    def test_folder_outside_tmpdir_is_rejected(self):
        case = self.case()
        for p in case["procs"].values():
            p["env"]["TMPDIR"] = "/var/empty"
        self.expect_fail(case, "not directly under TMPDIR")


class LateScan(Base):  # F3
    def late(self, maps):
        # started after the app (start 1000), no APPDIR or APPIMAGE in the environment, not a descendant
        return {200: proc(1, "/usr/bin/gnome-thing", maps=maps, start=2000, comm="gnome-thing")}

    def test_libsoup_only_process_is_not_checked(self):
        self.expect_ok(fuse_case(procs_extra=self.late(["/usr/lib/x86_64-linux-gnu/libsoup-3.0.so.0.4.0"])))

    def test_host_webkit_process_started_late_fails(self):
        self.expect_fail(fuse_case(procs_extra=self.late(["/usr/lib/x86_64-linux-gnu/libwebkit2gtk-4.1.so.0.14.4"])),
                  "pid 200 maps /usr/lib/x86_64-linux-gnu/libwebkit2gtk-4.1.so.0.14.4 outside APPDIR")

    def test_host_javascriptcore_process_started_late_fails(self):
        self.expect_fail(fuse_case(procs_extra=self.late(["/usr/lib/x86_64-linux-gnu/libjavascriptcoregtk-4.1.so.0.4.0"])),
                  "pid 200 maps")

    def test_late_process_with_soup_and_webkit_fails(self):
        maps = ["/usr/lib/x86_64-linux-gnu/libsoup-3.0.so.0.4.0", "/usr/lib/x86_64-linux-gnu/libwebkit2gtk-4.1.so.0.14.4"]
        self.expect_fail(fuse_case(procs_extra=self.late(maps)), "pid 200 maps")


if __name__ == "__main__":
    unittest.main(verbosity=2)
