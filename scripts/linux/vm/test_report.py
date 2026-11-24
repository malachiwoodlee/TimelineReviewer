#!/usr/bin/env python3
"""Verdict tests for report.py (AC-5.2, spec 12.9, tle-ry9.50): `python3 -I scripts/linux/vm/test_report.py`.

Each test builds a control run and an app run from fixture writer logs (writers.tsv, procs.tsv,
diff.tsv, env.txt), runs report.main on them, and checks the verdict and the exit status. The mutation
check (see the bead) copies report.py, breaks one rule, and runs this file against the copy with
TLR_REPORT_DIR=<copy's folder>: every test must fail for the rule it covers.
"""
import contextlib
import io
import os
import sys
import tempfile
import unittest

sys.path.insert(0, os.environ.get("TLR_REPORT_DIR") or os.path.dirname(os.path.abspath(__file__)))
import report  # noqa: E402

HOME = "/home/tester"
XDG = "/run/user/1000"
STICK = "/media/tester/TLRSTICK"
APPDIR = "/tmp/.mount_TimeliAbCdEf"
APP_EXE = APPDIR + "/usr/bin/timeline-reviewer"
HELPER_EXE = APPDIR + "/usr/lib/webkit2gtk-4.1/WebKitWebProcess"
MESA = HOME + "/.cache/mesa_shader_cache/0f/b531b1361c02"
WP = HOME + "/.local/state/wireplumber/restore-stream"
GVFS = HOME + "/.local/share/gvfs-metadata/root"


def env_text(mode, extra=(), override=None):
    vals = {"mode": mode, "home": HOME, "xdg_runtime": XDG, "stick": STICK, "session": "x11",
            "settle_before": "quiet after 30s", "settle_after": "quiet after 30s"}
    if mode == "app":
        vals.update({"app_step": "real", "maps_check": "ok", "writers": "on", "procs": "on"})
    vals.update(override or {})
    return "\n".join(["%s=%s" % kv for kv in vals.items()] + list(extra)) + "\n"


def diff_text(paths):
    # an entry is a path (a file), (path, "d") for a directory, or (path, "f", "changed") for an
    # existing file whose size and mtime moved
    out = []
    for p in paths:
        path, typ, kind = ((p, "f", "created") if isinstance(p, str) else tuple(p) + ("created",))[:3]
        if kind == "changed":
            out.append("changed\t%s\t%s\t644\t1\t10\t1.0\t1.0 -> %s\t644\t1\t20\t2.0\t2.0\n" % (path, typ, typ))
        else:
            out.append("created\t%s\t%s\t644\t1\t1\t1.0\t1.0\n" % (path, typ))
    return "".join(out)


ROOTS = [HOME, "/tmp", "/var/tmp", XDG]
END = "# end clean unresolved=0 overflows=0 errors=0"
OK_CHECKS = [("launch", "PASS"), ("exit_clean", "PASS")]


def writers_text(rows, v2=True, marked=None, tail=(END,)):
    # rows: (path, pid, exe, comm, chain[, events[, kind[, time]]]). A v2 log has the header, the event
    # columns, and an end marker; v2=False writes an older kit's five-column log with none of them.
    out = []
    if v2:
        out += ["# tlr-writers v2"] + ["# mark %s ok" % r for r in (ROOTS if marked is None else marked)]
        out += ["# marked: %s" % " ".join(ROOTS if marked is None else marked), "# ready"]
    for r in rows:
        r = tuple(r[:5]) + ((r[5] if len(r) > 5 else "modify", r[6] if len(r) > 6 else "f", r[7] if len(r) > 7 else "") if v2 else ())
        out.append("\t".join(str(x) for x in r))
    out += list(tail) if v2 else []
    return "\n".join(out) + "\n"


def procs_text(rows):
    # rows: (pid, ppid, comm, exe[, argv[, starttime[, first_seen_time]]])
    out = "# pid\tppid\tstarttime\tcomm\texe\targv\tfirst_seen\n"
    for r in rows:
        defaults = ["", "1", ""]  # argv, start time, first-seen time
        pid, ppid, comm, exe, argv, start, t = (list(r) + defaults[len(r) - 4:])[:7]
        out += "%d\t%d\t%s\t%s\t%s\t%s\t%s\n" % (pid, ppid, start, comm, exe, argv, t)
    return out


APP_TREE = [(100, 50, "timeline-reviewer", APP_EXE), (50, 1, "bash", "/usr/bin/bash")]


class Case:
    """One control run plus one app run in a temp folder."""

    def __init__(self, tmp, app_diff, writers, procs=None, control_diff=(), env_extra=(), gvfs_meta=None,
                 writers_missing=False, v2=True, marked=None, tail=(END,), checks=OK_CHECKS, control=True,
                 env_override=None, unfinished_app=False, procmeta=None, control_override=None):
        self.root = tmp
        runs = [("app-1", "app", app_diff)]
        if control:
            runs.insert(0, ("control-1", "control", control_diff))
        for name, mode, diff in runs:
            d = os.path.join(tmp, name)
            os.makedirs(d)
            with open(os.path.join(d, "env.txt"), "w") as f:
                f.write(env_text(mode, env_extra if mode == "app" else (), env_override if mode == "app" else control_override))
            with open(os.path.join(d, "diff.tsv"), "w") as f:
                f.write(diff_text(diff))
            if mode == "app":
                if checks is not None:
                    with open(os.path.join(d, "checks.tsv"), "w") as f:
                        f.write("".join("%s\t%s\tdetail\t\n" % c for c in checks))
                if not writers_missing:
                    with open(os.path.join(d, "writers.tsv"), "w") as f:
                        f.write(writers_text(writers, v2=v2, marked=marked, tail=tail))
                if procs is not None:
                    with open(os.path.join(d, "procs.tsv"), "w") as f:
                        f.write(procs_text(procs))
                if procmeta is not None:
                    with open(os.path.join(d, "procmeta.tsv"), "w") as f:
                        f.write("\n".join(procmeta) + "\n")
                if gvfs_meta is not None:
                    with open(os.path.join(d, "gvfs-meta.tsv"), "w") as f:
                        f.write(gvfs_meta)
        if unfinished_app:  # a pass that wrote env.txt and never wrote diff.tsv
            os.makedirs(os.path.join(tmp, "app-0"))
            with open(os.path.join(tmp, "app-0", "env.txt"), "w") as f:
                f.write(env_text("app"))

    def run(self, legacy=False):
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            rc = report.main([self.root] + (["--legacy"] if legacy else []))
        text = buf.getvalue()
        lines = [ln for ln in text.splitlines() if ln.startswith("  AC-5.2:")]
        verdict = lines[-1].split(":", 1)[1].split("(")[0].strip() if lines else "(none)"
        return verdict, rc, text


class VerdictTests(unittest.TestCase):
    def go(self, **kw):
        with tempfile.TemporaryDirectory() as tmp:
            return Case(tmp, **kw).run()

    def test_app_descendant_write_under_home_fails(self):
        # A WebKit helper with a host exe (not inside APPDIR) that descends from the app pid.
        procs = APP_TREE + [(101, 100, "helper", "/usr/lib/aarch64-linux-gnu/webkit2gtk-4.1/WebKitWebProcess")]
        v, rc, _ = self.go(app_diff=[HOME + "/.cache/x"], procs=procs,
                           writers=[(HOME + "/.cache/x", 101, "/usr/lib/aarch64-linux-gnu/webkit2gtk-4.1/WebKitWebProcess",
                                     "helper", "101:helper")])  # no chain: only procs.tsv links it to the app
        self.assertEqual((v, rc), ("FAIL", 1))

    def test_app_write_to_a_path_the_control_also_changed_fails(self):
        v, rc, _ = self.go(app_diff=["/var/tmp/shared"], control_diff=["/var/tmp/shared"], procs=APP_TREE,
                           writers=[("/var/tmp/shared", 100, APP_EXE, "timeline-reviewer", "100:timeline-reviewer")])
        self.assertEqual((v, rc), ("FAIL", 1))

    def test_helper_reparented_to_init_with_appdir_exe_fails(self):
        # The helper's parent is gone: ppid 1, no link to the app pid. Its exe is inside APPDIR.
        procs = APP_TREE + [(200, 1, "WebKitWebProces", HELPER_EXE)]
        v, rc, _ = self.go(app_diff=[HOME + "/.local/x"], procs=procs,
                           writers=[(HOME + "/.local/x", 200, HELPER_EXE, "WebKitWebProces", "200:WebKitWebProces>1:systemd")])
        self.assertEqual((v, rc), ("FAIL", 1))

    def test_helper_reparented_with_host_exe_fails_by_first_parent_link(self):
        # procs.tsv saw the helper under the app (ppid 100), then under init (ppid 1). Its exe is not in APPDIR.
        procs = APP_TREE + [(300, 100, "helper", "/usr/bin/helper"), (300, 1, "helper", "/usr/bin/helper")]
        v, rc, _ = self.go(app_diff=[HOME + "/.cache/h"], procs=procs,
                           writers=[(HOME + "/.cache/h", 300, "/usr/bin/helper", "helper", "300:helper>1:systemd")])
        self.assertEqual((v, rc), ("FAIL", 1))

    def test_writer_found_only_by_ancestor_chain_fails(self):
        # No procs.tsv row for the writer; the chain captured at write time reaches the app pid.
        v, rc, _ = self.go(app_diff=[HOME + "/.cache/c"], procs=APP_TREE,
                           writers=[(HOME + "/.cache/c", 400, "/usr/bin/helper", "helper", "400:helper>100:timeline-reviewer")])
        self.assertEqual((v, rc), ("FAIL", 1))

    def test_app_write_under_home_that_is_deleted_still_fails(self):
        v, rc, _ = self.go(app_diff=[], procs=APP_TREE,
                           writers=[(HOME + "/.cache/t (deleted)", 100, APP_EXE, "timeline-reviewer", "100:timeline-reviewer")])
        self.assertEqual((v, rc), ("FAIL", 1))

    def test_app_file_left_in_var_tmp_fails(self):
        v, rc, _ = self.go(app_diff=["/var/tmp/leftover"], procs=APP_TREE,
                           writers=[("/var/tmp/leftover", 100, APP_EXE, "timeline-reviewer", "100:timeline-reviewer")])
        self.assertEqual((v, rc), ("FAIL", 1))

    def test_known_services_on_expected_paths_pass(self):
        v, rc, text = self.go(
            app_diff=[MESA, WP], procs=APP_TREE,
            writers=[(MESA, 2689, "/usr/bin/gnome-shell", "gnome-shell", "2689:gnome-shell>1:systemd"),
                     (WP, 1336, "/usr/bin/wireplumber", "wireplumber", "1336:wireplumber>1:systemd")])
        self.assertEqual((v, rc), ("PASS", 0), text)

    def test_known_service_on_unexpected_path_is_inconclusive(self):
        v, rc, _ = self.go(
            app_diff=[HOME + "/Documents/notes.txt"], procs=APP_TREE,
            writers=[(HOME + "/Documents/notes.txt", 2689, "/usr/bin/gnome-shell", "gnome-shell", "2689:gnome-shell")])
        self.assertEqual((v, rc), ("INCONCLUSIVE", 2))

    def test_binary_named_like_a_service_outside_system_paths_is_not_trusted(self):
        v, rc, _ = self.go(
            app_diff=[MESA], procs=APP_TREE,
            writers=[(MESA, 2689, "/media/tester/TLRSTICK/gnome-shell", "gnome-shell", "2689:gnome-shell")])
        self.assertEqual((v, rc), ("INCONCLUSIVE", 2))

    def test_unknown_writer_not_in_control_is_inconclusive(self):
        v, rc, _ = self.go(
            app_diff=[HOME + "/.cache/y"], procs=APP_TREE,
            writers=[(HOME + "/.cache/y", 555, "/usr/bin/somethingelse", "somethingelse", "555:somethingelse")])
        self.assertEqual((v, rc), ("INCONCLUSIVE", 2))

    def test_unattributed_app_only_path_is_inconclusive(self):
        v, rc, _ = self.go(app_diff=[HOME + "/.cache/unknown-writer"], procs=APP_TREE, writers=[])
        self.assertEqual((v, rc), ("INCONCLUSIVE", 2))

    def test_control_does_not_excuse_an_unattributed_path(self):
        # F5: the control changing the same path is not an attribution.
        v, rc, _ = self.go(app_diff=[HOME + "/.cache/both"], control_diff=[HOME + "/.cache/both"], procs=APP_TREE, writers=[])
        self.assertEqual((v, rc), ("INCONCLUSIVE", 2))

    def test_gone_writer_on_a_path_the_control_changed_is_inconclusive(self):
        # F4 and F5: the exe is gone, so comm alone is not trusted, and the control does not excuse it.
        # The path is one gnome-shell is expected to write, so a trusted comm would make it noise.
        v, rc, _ = self.go(app_diff=[MESA], control_diff=[MESA], procs=APP_TREE,
                           writers=[(MESA, 4243, "(gone) gnome-shell", "gnome-shell", "")])
        self.assertEqual((v, rc), ("INCONCLUSIVE", 2))

    def test_directory_changed_credited_to_a_deep_writer_is_inconclusive(self):
        # F1: ~/.cache's mtime moves only when its own entries change. A write two levels down does not.
        v, rc, _ = self.go(app_diff=[(HOME + "/.cache", "d")], procs=APP_TREE,
                           writers=[(MESA, 2689, "/usr/bin/gnome-shell", "gnome-shell", "2689:gnome-shell", "modify", "f")])
        self.assertEqual((v, rc), ("INCONCLUSIVE", 2))

    def test_directory_changed_by_a_service_entry_event_on_it_passes(self):
        # F1: gnome-shell created ~/.cache/mesa_shader_cache (a direct child of ~/.cache).
        d = HOME + "/.cache/mesa_shader_cache"
        v, rc, text = self.go(app_diff=[(HOME + "/.cache", "d")], procs=APP_TREE,
                              writers=[(d, 2689, "/usr/bin/gnome-shell", "gnome-shell", "2689:gnome-shell", "create", "d")])
        self.assertEqual((v, rc), ("PASS", 0), text)

    def test_dconf_service_write_to_the_users_database_is_not_host_noise(self):
        # F3: the app redirects GSETTINGS_BACKEND to memory, so ~/.config/dconf must stay untouched.
        p = HOME + "/.config/dconf/user"
        v, rc, _ = self.go(app_diff=[p], procs=APP_TREE,
                           writers=[(p, 900, "/usr/libexec/dconf-service", "dconf-service", "900:dconf-service")])
        self.assertEqual((v, rc), ("INCONCLUSIVE", 2))

    def test_missing_writer_log_on_a_real_run_is_inconclusive(self):
        v, rc, _ = self.go(app_diff=[], procs=APP_TREE, writers=[], writers_missing=True)
        self.assertEqual((v, rc), ("INCONCLUSIVE", 2))

    def test_gvfs_metadata_about_stick_files_is_pass_with_note(self):
        v, rc, text = self.go(
            app_diff=[GVFS], procs=APP_TREE,
            writers=[(GVFS, 3346, "/usr/libexec/gvfsd-metadata", "gvfsd-metadata", "3346:gvfsd-metadata")],
            gvfs_meta=STICK + "/tl.csv\tmetadata::gtk-last-used=1\n")
        self.assertEqual((v, rc), ("PASS WITH NOTE", 0), text)

    def test_gvfs_metadata_with_no_stick_file_named_is_plain_pass(self):
        v, rc, _ = self.go(
            app_diff=[GVFS], procs=APP_TREE,
            writers=[(GVFS, 3346, "/usr/libexec/gvfsd-metadata", "gvfsd-metadata", "3346:gvfsd-metadata")],
            gvfs_meta="")
        self.assertEqual((v, rc), ("PASS", 0))

    def test_app_runtime_mount_folder_created_and_removed_in_tmp_passes(self):
        # The AppImage runtime makes /tmp/.mount_X and removes it at exit: /tmp's mtime moved, and
        # no path of the app's is left in the diff. Credited to the app, nothing left behind.
        v, rc, _ = self.go(
            app_diff=[("/tmp", "d")], procs=APP_TREE,
            writers=[("/tmp/.mount_TimeliAbCdEf", 100, APP_EXE, "timeline-reviewer", "100:timeline-reviewer", "create,delete", "d")])
        self.assertEqual((v, rc), ("PASS", 0))

    def test_unlinked_app_temp_file_in_tmp_is_noted_and_passes(self):
        v, rc, text = self.go(
            app_diff=[], procs=APP_TREE,
            writers=[("/tmp/#786818 (deleted)", 100, APP_EXE, "timeline-reviewer", "100:timeline-reviewer")])
        self.assertEqual((v, rc), ("PASS", 0))
        self.assertIn("nothing left behind", text)

    def clean_run(self, legacy=False, **kw):
        with tempfile.TemporaryDirectory() as tmp:
            return Case(tmp, app_diff=[MESA],
                        writers=[(MESA, 2689, "/usr/bin/gnome-shell", "gnome-shell", "2689:gnome-shell")], **kw).run(legacy)

    def test_run_without_procs_tsv_is_inconclusive(self):
        v, rc, _ = self.clean_run(procs=None)
        self.assertEqual((v, rc), ("INCONCLUSIVE", 2))

    def test_run_that_recorded_procs_off_is_inconclusive(self):
        v, rc, _ = self.clean_run(procs=APP_TREE, env_extra=["procs=off"])
        self.assertEqual((v, rc), ("INCONCLUSIVE", 2))

    def test_legacy_flag_rereads_an_old_run_as_pass(self):
        # An older kit: five-column writer log with no header and no end marker, and no procs.tsv.
        v, rc, text = self.clean_run(procs=None, legacy=True, v2=False)
        self.assertEqual((v, rc), ("PASS", 0))
        self.assertIn("no procs.tsv", text)

    def test_old_log_without_legacy_is_inconclusive(self):
        v, rc, text = self.clean_run(procs=APP_TREE, v2=False)
        self.assertEqual((v, rc), ("INCONCLUSIVE", 2))
        self.assertIn("not a v2 log", text)

    def test_stub_probe_run_fails_with_exit_1(self):
        # F7: the stub step's probe files are written by bash, not the app; the run must still FAIL.
        v, rc, _ = self.go(
            app_diff=[HOME + "/.cache/tlr-probe", ("/tmp/TimelineReviewer-test", "d"), "/tmp/TimelineReviewer-test/leftover"],
            procs=[(77, 1, "bash", "/usr/bin/bash")], env_override={"app_step": "stub", "probe": "yes"}, checks=None,
            writers=[(HOME + "/.cache/tlr-probe", 77, "/usr/bin/bash", "bash", "77:bash"),
                     ("/tmp/TimelineReviewer-test/leftover", 77, "/usr/bin/bash", "bash", "77:bash")])
        self.assertEqual((v, rc), ("FAIL", 1))

    def test_probe_value_pass_sh_writes_is_the_one_report_py_reads(self):
        here = os.path.dirname(os.path.abspath(__file__))
        pass_sh = open(os.path.join(here, "guest", "pass.sh")).read()
        self.assertIn('echo "probe=yes"', pass_sh)
        self.assertIn('env.get("probe") == "yes"', open(os.path.join(here, "report.py")).read())

    # ---- the writer log must be complete (F2) ----------------------------------------------------
    def log_case(self, **kw):
        return self.go(app_diff=[MESA], procs=APP_TREE,
                       writers=[(MESA, 2689, "/usr/bin/gnome-shell", "gnome-shell", "2689:gnome-shell")], **kw)

    def test_clean_log_passes(self):
        self.assertEqual(self.log_case()[:2], ("PASS", 0))

    def test_log_without_the_end_marker_is_inconclusive(self):
        self.assertEqual(self.log_case(tail=())[:2], ("INCONCLUSIVE", 2))

    def test_missing_home_mark_is_inconclusive(self):
        self.assertEqual(self.log_case(marked=["/tmp", "/var/tmp", XDG])[:2], ("INCONCLUSIVE", 2))

    def test_failed_mark_on_another_root_is_a_listed_limitation_not_a_refusal(self):
        v, rc, text = self.log_case(marked=[HOME])
        self.assertEqual((v, rc), ("PASS", 0), text)
        self.assertIn("unwatched roots", text)
        self.assertIn("/tmp", text.split("unwatched roots")[1].splitlines()[0])

    def test_changed_path_under_an_unwatched_root_is_pass_with_note(self):
        v, rc, text = self.go(app_diff=[MESA, "/tmp/somefile"], procs=APP_TREE, marked=[HOME],
                              writers=[(MESA, 2689, "/usr/bin/gnome-shell", "gnome-shell", "2689:gnome-shell")])
        self.assertEqual((v, rc), ("PASS WITH NOTE", 0), text)
        verdict_line = [ln for ln in text.splitlines() if ln.startswith("  AC-5.2:")][-1]
        self.assertIn("limitation", verdict_line)
        self.assertIn("/tmp/somefile", verdict_line)  # the verdict line names the path itself

    def test_unresolved_event_named_like_a_changed_path_is_inconclusive(self):
        # The changed file is explained only by the redirect rule (no attributed event), so an unresolved
        # event with its leaf name implicates it.
        tail = ("# unresolved\tindex\t2689\tmodify", "# end clean unresolved=1 overflows=0 errors=0")
        v, rc, text = self.go(app_diff=[(self.INDEX, "f", "changed")], procs=APP_TREE, tail=tail, writers=[],
                              procmeta=self.REDIRECTED)
        self.assertEqual((v, rc), ("INCONCLUSIVE", 2))
        self.assertIn("unresolved event(s) named like", text)

    def test_unresolved_event_does_not_implicate_a_path_explained_by_attributed_events(self):
        # The real runs' case: /tmp changed because systemd created and removed systemd-private-* folders;
        # the unresolved `tmp` is the inner tmp/ of a deleted one, not /tmp itself.
        p = "/tmp/systemd-private-abc-systemd-hostnamed.service-X1"
        tail = ("# unresolved\ttmp\t6769\tdelete", "# end clean unresolved=1 overflows=0 errors=0")
        v, rc, text = self.go(app_diff=[("/tmp", "d")], procs=APP_TREE, tail=tail,
                              writers=[(p, 1, "/usr/lib/systemd/systemd", "systemd", "1:systemd", "create", "d")])
        self.assertEqual((v, rc), ("PASS WITH NOTE", 0), text)

    def test_unresolved_event_with_an_unrelated_name_is_only_a_note(self):
        tail = ("# unresolved\tsomething-else\t5\tcreate", "# end clean unresolved=1 overflows=0 errors=0")
        v, rc, text = self.log_case(tail=tail)
        self.assertEqual((v, rc), ("PASS WITH NOTE", 0), text)
        self.assertIn("none named like a changed path", text)

    def test_more_unresolved_events_than_logged_is_inconclusive(self):
        self.assertEqual(self.log_case(tail=("# end clean unresolved=3 overflows=0 errors=0",))[:2], ("INCONCLUSIVE", 2))

    def test_log_with_an_overflow_is_inconclusive(self):
        self.assertEqual(self.log_case(tail=("# OVERFLOW", END))[:2], ("INCONCLUSIVE", 2))

    def test_log_with_a_watcher_error_is_inconclusive(self):
        self.assertEqual(self.log_case(tail=("# error OSError: boom", END))[:2], ("INCONCLUSIVE", 2))

    def test_pass_sh_recording_writers_off_is_inconclusive(self):
        self.assertEqual(self.log_case(env_override={"writers": "off: # init-failed"})[:2], ("INCONCLUSIVE", 2))

    # ---- the app step must have run to its end (F8) ----------------------------------------------
    def test_a_failed_check_makes_the_run_inconclusive_and_is_named(self):
        v, rc, text = self.log_case(checks=[("launch", "PASS"), ("export_csv", "FAIL"), ("exit_clean", "PASS")])
        self.assertEqual((v, rc), ("INCONCLUSIVE", 2))
        self.assertIn("export_csv", text.splitlines()[[i for i, ln in enumerate(text.splitlines()) if "AC-5.2:" in ln][-1]])

    def test_missing_exit_step_is_inconclusive(self):
        v, rc, text = self.log_case(checks=[("launch", "PASS")])
        self.assertEqual((v, rc), ("INCONCLUSIVE", 2))
        self.assertIn("exit step was not reached", text)

    def test_exit_clean_must_be_a_pass(self):
        for status in ("EYES", "SKIP"):
            v, rc, _ = self.log_case(checks=[("launch", "PASS"), ("exit_clean", status)])
            self.assertEqual((v, rc), ("INCONCLUSIVE", 2), status)

    WL_ROWS = [("exit_alive_before", "PASS"), ("exit_alive_dialog", "PASS"), ("exit_gone_after", "PASS")]

    def wl(self, checks, session="wayland"):
        return self.log_case(checks=[("launch", "PASS")] + checks, env_override={"session": session})

    def test_gone_writer_takes_the_exe_the_poller_saw_for_that_pid(self):
        # From app-20261122-085223: clip.py (pid 7962) wrote dconf's runtime file, then its close_write
        # arrived after it had exited. procs.tsv saw it alive as a system python running clip.py.
        v, rc, text = self.gone_case([(7962, 7961, "python3", "/usr/bin/python3.12", self.CLIP_ARGV, "37002", "10.0")], t=20.0)
        self.assertEqual((v, rc), ("PASS", 0), text)

    CLIP_ARGV = "python3 -I /run/tlr-kit/bin/clip.py"

    def gone_case(self, proc_rows, t=20.0):
        # clip.py's close_write arrives as `(gone) ?` at monotonic time t; proc_rows are its procs.tsv rows.
        p = XDG + "/dconf/user"
        return self.go(app_diff=[p], procs=APP_TREE + proc_rows,
                       writers=[(p, 7962, "(gone) ?", "?", "", "close_write", "f", "%.3f" % t)])

    def test_gone_writer_pid_with_two_different_exes_stays_unknown(self):
        rows = [(7962, 7961, "python3", "/usr/bin/python3.12", self.CLIP_ARGV, "37002", "10.0"),
                (7962, 7961, "other", "/usr/bin/other", "other", "37002", "11.0")]
        self.assertEqual(self.gone_case(rows)[:2], ("INCONCLUSIVE", 2))

    def test_gone_writer_pid_first_seen_after_the_event_stays_unknown(self):
        # pid reuse guard: a row written after the event could be another process that took the number.
        rows = [(7962, 7961, "python3", "/usr/bin/python3.12", self.CLIP_ARGV, "37002", "30.0")]
        self.assertEqual(self.gone_case(rows, t=20.0)[:2], ("INCONCLUSIVE", 2))

    def test_gone_writer_pid_seen_with_a_different_start_time_stays_unknown(self):
        rows = [(7962, 7961, "python3", "/usr/bin/python3.12", self.CLIP_ARGV, "37002", "10.0"),
                (7962, 7961, "python3", "/usr/bin/python3.12", self.CLIP_ARGV, "88888", "12.0")]
        self.assertEqual(self.gone_case(rows)[:2], ("INCONCLUSIVE", 2))

    def test_gone_writer_without_timestamps_stays_unknown(self):
        rows = [(7962, 7961, "python3", "/usr/bin/python3.12", self.CLIP_ARGV, "37002", "")]
        self.assertEqual(self.gone_case(rows)[:2], ("INCONCLUSIVE", 2))

    def test_wayland_exit_clean_eyes_with_the_three_pass_rows_is_accepted(self):
        v, rc, text = self.wl([("exit_clean", "EYES")] + self.WL_ROWS)
        self.assertEqual((v, rc), ("PASS", 0), text)

    def test_wayland_exit_clean_eyes_needs_each_of_the_three_rows(self):
        for missing in self.WL_ROWS:
            rows = [r for r in self.WL_ROWS if r != missing]
            self.assertEqual(self.wl([("exit_clean", "EYES")] + rows)[:2], ("INCONCLUSIVE", 2), missing[0])

    def test_wayland_exit_row_that_is_not_pass_is_inconclusive(self):
        rows = [("exit_alive_before", "PASS"), ("exit_alive_dialog", "EYES"), ("exit_gone_after", "PASS")]
        self.assertEqual(self.wl([("exit_clean", "EYES")] + rows)[:2], ("INCONCLUSIVE", 2))

    def test_xorg_exit_clean_eyes_stays_inconclusive_even_with_the_rows(self):
        self.assertEqual(self.wl([("exit_clean", "EYES")] + self.WL_ROWS, session="x11")[:2], ("INCONCLUSIVE", 2))

    def test_wayland_exit_clean_fail_is_inconclusive_even_with_the_rows(self):
        self.assertEqual(self.wl([("exit_clean", "FAIL")] + self.WL_ROWS)[:2], ("INCONCLUSIVE", 2))

    def test_wayland_run_with_no_exit_clean_row_is_inconclusive(self):
        self.assertEqual(self.wl(self.WL_ROWS)[:2], ("INCONCLUSIVE", 2))

    def test_missing_checks_tsv_is_inconclusive(self):
        self.assertEqual(self.log_case(checks=None)[:2], ("INCONCLUSIVE", 2))

    def test_eyes_checks_do_not_block(self):
        self.assertEqual(self.log_case(checks=[("launch", "PASS"), ("blank_window", "EYES"), ("exit_clean", "PASS")])[:2],
                         ("PASS", 0))

    # ---- redirect-proven noise: an event-less change to an existing file (mmap write) -------------
    INDEX = HOME + "/.cache/mesa_shader_cache/index"
    REDIRECTED = ["env\t100\tXDG_CACHE_HOME=" + STICK + "/run/xdg/cache;GSETTINGS_BACKEND=memory", "mapsok\t100"]

    def redirect_case(self, diff=None, procmeta=None, procs=APP_TREE):
        return self.go(app_diff=diff if diff is not None else [(self.INDEX, "f", "changed")], procs=procs,
                       writers=[], procmeta=self.REDIRECTED if procmeta is None else procmeta)

    def test_redirect_proven_mmap_change_is_pass_with_note(self):
        v, rc, text = self.redirect_case()
        self.assertEqual((v, rc), ("PASS WITH NOTE", 0), text)
        self.assertIn("redirect-proven noise", text)

    def test_no_environ_capture_for_an_app_process_fails_the_rule(self):
        # pid 101 is an app child that exited before its environ could be read.
        v, rc, _ = self.redirect_case(procs=APP_TREE + [(101, 100, "helper", "/usr/bin/helper")])
        self.assertEqual((v, rc), ("INCONCLUSIVE", 2))

    def test_run_with_no_app_process_seen_fails_the_rule(self):
        # An app that was never seen proves nothing about its environment.
        self.assertEqual(self.redirect_case(procs=[(50, 1, "bash", "/usr/bin/bash")])[:2], ("INCONCLUSIVE", 2))

    def test_missing_procmeta_file_fails_the_rule(self):
        with tempfile.TemporaryDirectory() as tmp:
            c = Case(tmp, app_diff=[(self.INDEX, "f", "changed")], procs=APP_TREE, writers=[])
            self.assertEqual(c.run()[:2], ("INCONCLUSIVE", 2))

    # The app redirects with set_var in-process, so /proc/<pid>/environ of the app and of the runtime never
    # shows it; the WebKit children, spawned after set_var, do.
    RUNTIME_EXE = STICK + "/TimelineReviewer_0.1.0_aarch64.AppImage"
    N1_PROCS = [(50, 1, "bash", "/usr/bin/bash"), (90, 50, "runtime", RUNTIME_EXE), (100, 90, "timeline-reviewer", APP_EXE),
                (101, 100, "WebKitWebProces", HELPER_EXE)]
    EXEC_ENV = "env\t%d\tHOME=" + HOME + ";GSETTINGS_BACKEND=dconf"
    CHILD_ENV = "env\t101\tXDG_CACHE_HOME=" + STICK + "/run/xdg/cache;GSETTINGS_BACKEND=memory"
    MAPS_OK = ["mapsok\t90", "mapsok\t100", "mapsok\t101"]

    def n1_case(self, meta, procs=None):
        return self.redirect_case(procs=procs or self.N1_PROCS, procmeta=meta)

    def test_real_run_procmeta_lines_fire_the_rule_through_the_webkit_children(self):
        # Copied from app-20261122-072957 (procs.tsv and procmeta.tsv): the main app's environ has only HOME
        # (exec time), the runtime's too; the WebKit children show the redirect. Fixtures, not a claim
        # about N1: the real run showed the redirect on the children, so the exemption does apply.
        xdg = "/media/tester/TLRSTICK/TimelineReviewer-temp/4248/xdg"
        child = "GSETTINGS_BACKEND=memory;HOME=/home/tester;XDG_CACHE_HOME=%s/cache;XDG_DATA_HOME=%s/data;XDG_STATE_HOME=%s/state" % (xdg, xdg, xdg)
        procs = [(4248, 3351, "timeline-review", "/tmp/.mount_TimeliBibBfJ/usr/bin/timeline-reviewer"),
                 (4261, 1, "TimelineReviewe", "/media/tester/TLRSTICK/TimelineReviewer_0.1.0_aarch64.AppImage"),
                 (4286, 4248, "WebKitNetworkPr", "/tmp/.mount_TimeliBibBfJ/usr/lib/aarch64-linux-gnu/webkit2gtk-4.1/WebKitNetworkProcess"),
                 (4320, 4248, "WebKitWebProces", "/tmp/.mount_TimeliBibBfJ/usr/lib/aarch64-linux-gnu/webkit2gtk-4.1/WebKitWebProcess")]
        meta = ["env\t4248\tHOME=/home/tester", "mapsok\t4248", "env\t4261\tHOME=/home/tester", "mapsok\t4261",
                "env\t4286\t" + child, "mapsok\t4286", "env\t4320\t" + child, "mapsok\t4320"]
        v, rc, text = self.n1_case(meta, procs=procs)
        self.assertEqual((v, rc), ("PASS WITH NOTE", 0), text)

    def test_main_app_without_redirect_in_environ_passes_when_a_child_shows_it(self):
        v, rc, text = self.n1_case([self.EXEC_ENV % 100, self.CHILD_ENV] + self.MAPS_OK)
        self.assertEqual((v, rc), ("PASS WITH NOTE", 0), text)

    def test_main_app_without_a_child_redirect_row_fails_the_rule(self):
        self.assertEqual(self.n1_case([self.EXEC_ENV % 100, self.EXEC_ENV % 101] + self.MAPS_OK)[:2], ("INCONCLUSIVE", 2))
        self.assertEqual(self.n1_case([self.EXEC_ENV % 100] + self.MAPS_OK)[:2], ("INCONCLUSIVE", 2))
        # No WebKit child was seen at all: nothing shows the main app's effective environment.
        self.assertEqual(self.n1_case([self.EXEC_ENV % 100, "mapsok\t90", "mapsok\t100"], procs=self.N1_PROCS[:3])[:2],
                         ("INCONCLUSIVE", 2))

    def test_runtime_pid_is_exempt_from_the_environ_check(self):
        # The runtime has no env row at all, and the main app is covered by its child.
        v, rc, _ = self.n1_case([self.EXEC_ENV % 100, self.CHILD_ENV] + self.MAPS_OK)
        self.assertEqual((v, rc), ("PASS WITH NOTE", 0))
        # A WebKit child is not exempt: without its own redirect row the rule fails.
        self.assertEqual(self.n1_case([self.EXEC_ENV % 100, self.EXEC_ENV % 101] + self.MAPS_OK)[:2], ("INCONCLUSIVE", 2))

    def test_main_app_that_mapped_the_file_fails_even_with_a_redirected_child(self):
        pm = [self.EXEC_ENV % 100, self.CHILD_ENV, "maps\t100\t" + self.INDEX] + self.MAPS_OK
        self.assertEqual(self.n1_case(pm)[:2], ("INCONCLUSIVE", 2))

    def test_runtime_pid_that_mapped_the_file_fails(self):
        pm = [self.EXEC_ENV % 100, self.CHILD_ENV, "maps\t90\t" + self.INDEX] + self.MAPS_OK
        self.assertEqual(self.n1_case(pm)[:2], ("INCONCLUSIVE", 2))

    def test_xdg_variable_not_redirected_fails_the_rule(self):
        pm = ["env\t100\tXDG_CACHE_HOME=" + HOME + "/.cache;GSETTINGS_BACKEND=memory", "mapsok\t100"]
        self.assertEqual(self.redirect_case(procmeta=pm)[:2], ("INCONCLUSIVE", 2))

    def test_xdg_variable_missing_fails_the_rule(self):
        self.assertEqual(self.redirect_case(procmeta=["env\t100\tGSETTINGS_BACKEND=memory", "mapsok\t100"])[:2],
                         ("INCONCLUSIVE", 2))

    def test_app_process_that_mapped_the_file_fails_the_rule(self):
        pm = self.REDIRECTED + ["maps\t100\t" + self.INDEX]
        self.assertEqual(self.redirect_case(procmeta=pm)[:2], ("INCONCLUSIVE", 2))

    def test_app_process_whose_maps_were_never_read_fails_the_rule(self):
        pm = [self.REDIRECTED[0]]
        self.assertEqual(self.redirect_case(procmeta=pm)[:2], ("INCONCLUSIVE", 2))

    def test_new_file_create_is_not_redirect_noise(self):
        self.assertEqual(self.redirect_case(diff=[self.INDEX])[:2], ("INCONCLUSIVE", 2))

    def test_path_outside_an_xdg_base_is_not_redirect_noise(self):
        # A pipewire path class under the runtime dir: allowlisted, but not under ~/.cache, ~/.config,
        # ~/.local/share or ~/.local/state.
        self.assertEqual(self.redirect_case(diff=[(XDG + "/pipewire-0", "f", "changed")])[:2], ("INCONCLUSIVE", 2))

    def test_path_in_no_service_class_is_not_redirect_noise(self):
        self.assertEqual(self.redirect_case(diff=[(HOME + "/.cache/unrelated-file", "f", "changed")])[:2], ("INCONCLUSIVE", 2))

    def test_metadata_only_change_is_not_a_content_change(self):
        with tempfile.TemporaryDirectory() as tmp:
            c = Case(tmp, app_diff=[], procs=APP_TREE, writers=[], procmeta=self.REDIRECTED)
            with open(os.path.join(tmp, "app-1", "diff.tsv"), "w") as f:  # same size and mtime, new ctime
                f.write("changed\t%s\tf\t644\t1\t10\t1.0\t1.0 -> f\t644\t1\t10\t2.0\t1.0\n" % self.INDEX)
            self.assertEqual(c.run()[:2], ("INCONCLUSIVE", 2))

    # ---- python3 on dconf's runtime file only as one of the kit's helpers ----------------------
    DCONF_USER = XDG + "/dconf/user"

    def python_case(self, argv):
        return self.go(app_diff=[self.DCONF_USER],
                       procs=APP_TREE + [(900, 1, "python3", "/usr/bin/python3.12", argv)],
                       writers=[(self.DCONF_USER, 900, "/usr/bin/python3.12", "python3", "900:python3")])

    def test_kit_helper_python_on_the_dconf_runtime_file_is_noise(self):
        self.assertEqual(self.python_case("python3 -I /run/tlr-kit/bin/clip.py")[:2], ("PASS", 0))

    def test_other_python_on_the_dconf_runtime_file_is_unknown(self):
        self.assertEqual(self.python_case("python3 /home/tester/evil.py")[:2], ("INCONCLUSIVE", 2))

    # ---- systemd PrivateTmp, from the first real VM run (app-20261122-072957, writers.tsv lines 55-101) ----
    SD = "/tmp/systemd-private-6616e9c5647941babe9c801ecd63c5a1-systemd-hostnamed.service-ZLglcy"
    SDV = "/var/tmp/systemd-private-6616e9c5647941babe9c801ecd63c5a1-systemd-hostnamed.service-5N3wgP"
    SDT = "/tmp/systemd-private-6616e9c5647941babe9c801ecd63c5a1-systemd-timedated.service-5xYi84"
    REAL_SYSTEMD = (SYSTEMD_ROWS := [
        (SD, 1, "/usr/lib/systemd/systemd", "systemd", "1:systemd", "create", "d"),
        (SD + "/tmp", 1, "/usr/lib/systemd/systemd", "systemd", "1:systemd", "create", "d"),
        (SDV, 1, "/usr/lib/systemd/systemd", "systemd", "1:systemd", "create", "d"),
        (SDV + "/tmp", 1, "/usr/lib/systemd/systemd", "systemd", "1:systemd", "create", "d"),
        (SD + "/tmp", 6692, "(gone) ?", "?", "", "delete", "d"),
        (SD, 6692, "(gone) ?", "?", "", "delete", "d"),
        (SDV, 6693, "(gone) ?", "?", "", "delete", "d"),
        (SDT, 6769, "(gone) (sd-rmrf)", "(sd-rmrf)", "6769:(sd-rmrf)>1:systemd", "delete", "d"),
        ("/tmp/fileIN1Ojb", 705, "/usr/sbin/anacron", "anacron", "705:anacron>1:systemd", "modify,close_write,create,delete", "f"),
    ])
    REAL_TAIL = ("# unresolved\ttmp\t6769\tdelete", "# unresolved\ttmp\t6770\tdelete",
                 "# end clean unresolved=2 overflows=0 errors=0")

    def sd_case(self, rows=None, diff=None, procs=None):
        return self.go(app_diff=diff or [("/tmp", "d"), ("/var/tmp", "d")], procs=procs or APP_TREE,
                       writers=self.SYSTEMD_ROWS if rows is None else rows, tail=self.REAL_TAIL)

    def test_real_run_systemd_private_tmp_traffic_is_host_noise(self):
        v, rc, text = self.sd_case()
        self.assertEqual((v, rc), ("PASS WITH NOTE", 0), text)
        self.assertIn("none named like a changed path", text)

    def test_systemd_on_a_path_outside_private_tmp_is_an_unexpected_class(self):
        rows = self.SYSTEMD_ROWS + [("/tmp/other-folder", 1, "/usr/lib/systemd/systemd", "systemd", "1:systemd", "create", "d")]
        self.assertEqual(self.sd_case(rows=rows)[:2], ("INCONCLUSIVE", 2))

    def test_gone_helper_outside_private_tmp_stays_unknown(self):
        rows = self.SYSTEMD_ROWS + [("/tmp/other-folder", 6800, "(gone) (sd-rmrf)", "(sd-rmrf)", "6800:(sd-rmrf)>1:systemd", "delete", "d")]
        self.assertEqual(self.sd_case(rows=rows)[:2], ("INCONCLUSIVE", 2))

    def test_gone_helper_whose_parent_is_not_pid_1_stays_unknown(self):
        procs = APP_TREE + [(6692, 4248, "(sd-rmrf)", "")]  # seen, but with no exe (it had already exited)
        self.assertEqual(self.sd_case(procs=procs)[:2], ("INCONCLUSIVE", 2))

    def test_gone_helper_whose_chain_parent_is_not_pid_1_stays_unknown(self):
        rows = [r for r in self.SYSTEMD_ROWS if r[1] != 6769] + [
            (self.SDT, 6769, "(gone) (sd-rmrf)", "(sd-rmrf)", "6769:(sd-rmrf)>4248:timeline-reviewer", "delete", "d")]
        self.assertEqual(self.sd_case(rows=rows)[:2], ("INCONCLUSIVE", 2))

    def test_gone_helper_with_another_comm_is_unknown(self):
        rows = [r for r in self.SYSTEMD_ROWS if r[1] != 6769] + [
            (self.SDT, 6769, "(gone) rm", "rm", "", "delete", "d")]
        self.assertEqual(self.sd_case(rows=rows)[:2], ("INCONCLUSIVE", 2))

    # ---- rules that survived the verifier's mutations (F6) ---------------------------------------
    def test_maps_check_fail_is_a_fail(self):
        self.assertEqual(self.log_case(env_extra=["maps_check=fail: system libwebkit loaded"])[:2], ("FAIL", 1))

    def test_settle_timeout_is_inconclusive(self):
        self.assertEqual(self.log_case(env_override={"settle_after": "timeout after 420s"})[:2], ("INCONCLUSIVE", 2))

    def test_control_settle_timeout_is_a_note_not_a_refusal(self):
        v, rc, text = self.log_case(control_override={"settle_before": "timeout after 420s (desktop never went quiet)",
                                                      "settle_after": "timeout after 420s (desktop never went quiet)"})
        self.assertEqual((v, rc), ("PASS WITH NOTE", 0), text)
        self.assertIn("control pass did not settle", text)

    def test_app_settle_timeout_before_is_inconclusive(self):
        self.assertEqual(self.log_case(env_override={"settle_before": "timeout after 420s"})[:2], ("INCONCLUSIVE", 2))

    def test_a_control_timeout_does_not_hide_an_app_settle_timeout(self):
        v, rc, _ = self.log_case(env_override={"settle_after": "timeout after 420s"},
                                 control_override={"settle_after": "timeout after 420s"})
        self.assertEqual((v, rc), ("INCONCLUSIVE", 2))

    def test_an_unfinished_run_next_to_a_clean_one_is_inconclusive(self):
        v, rc, text = self.log_case(unfinished_app=True)
        self.assertEqual(rc, 2)
        self.assertIn("did not finish", text)

    def test_no_control_run_is_inconclusive(self):
        v, rc, text = self.log_case(control=False)
        self.assertEqual(rc, 2)
        self.assertIn("No control run", text)

    def test_stub_step_is_stub_ok(self):
        v, rc, _ = self.go(app_diff=[], procs=APP_TREE, writers=[], env_override={"app_step": "stub"}, checks=None)
        self.assertEqual((v, rc), ("STUB-OK", 4))

    def test_app_step_that_is_not_real_is_inconclusive(self):
        v, rc, _ = self.go(app_diff=[], procs=APP_TREE, writers=[], env_override={"app_step": "partial"}, checks=None)
        self.assertEqual((v, rc), ("INCONCLUSIVE", 2))

    def test_missing_maps_check_is_inconclusive(self):
        with tempfile.TemporaryDirectory() as tmp:
            c = Case(tmp, app_diff=[], procs=APP_TREE, writers=[])
            p = os.path.join(tmp, "app-1", "env.txt")
            text = open(p).read().replace("maps_check=ok\n", "")
            open(p, "w").write(text)
            self.assertEqual(c.run()[:2], ("INCONCLUSIVE", 2))


if __name__ == "__main__":
    unittest.main()
