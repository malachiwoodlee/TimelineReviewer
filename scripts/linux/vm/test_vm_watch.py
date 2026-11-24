#!/usr/bin/env python3
"""Tests for vm_watch.py (tle-ry9.53): `python3 -I scripts/linux/vm/test_vm_watch.py`.

Feeds recorded serial and install logs (watch-fixtures/, see its README) to the marker detector and the
progress snapshot. The detector must trip on the failures and stay quiet on the healthy logs. The bash side
(lib-watch.sh) is covered by test-lib-watch.sh.
"""
import os
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.environ.get("TLR_WATCH_DIR") or HERE)
import vm_watch  # noqa: E402

FIX = os.path.join(HERE, "watch-fixtures")


def fx(name):
    return os.path.join(FIX, name)


HEALTHY = [
    "aarch64-24.04-install-HEALTHY.log",
    "aarch64-22.04-install-HEALTHY.log",
    "aarch64-22.04-add-desktop-apt-HEALTHY.log",
    "aarch64-22.04-add-desktop-serial-HEALTHY.log",
    "x86_64-22.04-add-desktop-serial-HEALTHY.log",
]


class MarkerTests(unittest.TestCase):
    def names(self, name):
        return {h[2] for h in vm_watch.find_markers([fx(name)])}

    def test_failed_x86_install_trips_on_all_three_signals(self):
        got = self.names("x86_64-22.04-install-FAILED.log")
        self.assertEqual(got, {"command-failed", "crash-report", "subiquity-error-prompt"})

    def test_failed_install_names_the_postinstall_step(self):
        hits = vm_watch.find_markers([fx("x86_64-22.04-install-FAILED.log")])
        self.assertIn("install_ubuntu-desktop-minimal", hits[0][3])

    def test_healthy_logs_never_trip(self):
        for name in HEALTHY:
            with self.subTest(name=name):
                self.assertEqual(vm_watch.find_markers([fx(name)]), [])

    def test_synthetic_failures_trip(self):
        want = {
            "SYNTHETIC-kernel-panic.log": "kernel-panic",
            "SYNTHETIC-emergency-mode.log": "emergency-mode",
            "SYNTHETIC-apt-error.log": "apt-error",
            "SYNTHETIC-oom.log": "oom-kill",
        }
        for name, marker in want.items():
            with self.subTest(name=name):
                self.assertIn(marker, self.names(name))

    def test_noisy_words_alone_are_not_markers(self):
        noisy = [
            "[FAILED] Failed unmounting /cdrom.",
            "Error: Image at 0013FDB6000 start failed: Aborted",
            "[DEPEND] Dependency failed for sssd-nss.socket",
            "Tpm2GetCapabilityPcrs fail!",
            "Starting GRUB failed boot detection...",
            "NUMA: Failed to initialise from firmware",
            "jitterentropy: Initialization failed with host not compliant with requirements: 2",
        ]
        with tempfile.NamedTemporaryFile("w", suffix=".log", delete=False) as f:
            f.write("\n".join(noisy) + "\n")
        self.addCleanup(os.unlink, f.name)
        self.assertEqual(vm_watch.find_markers([f.name]), [])

    def test_terminal_escapes_do_not_hide_a_marker(self):
        with tempfile.NamedTemporaryFile("w", suffix=".log", delete=False) as f:
            f.write("\x1b[2J\x1b[01;01H\x1b[=3hAn error occurred. Press enter to start a shell\n")
        self.addCleanup(os.unlink, f.name)
        self.assertEqual([h[2] for h in vm_watch.find_markers([f.name])], ["subiquity-error-prompt"])

    def test_missing_file_is_not_an_error(self):
        self.assertEqual(vm_watch.find_markers(["/nonexistent/serial.log"]), [])


class SnapshotTests(unittest.TestCase):
    def copy_failed(self, extra=""):
        d = tempfile.mkdtemp()
        p = os.path.join(d, "install.log")
        with open(fx("x86_64-22.04-install-FAILED.log")) as src, open(p, "w") as dst:
            dst.write(src.read() + extra)
        self.addCleanup(lambda: (os.unlink(p), os.rmdir(d)))
        return p

    def test_network_change_spam_is_not_progress(self):
        spam = "start: subiquity/Network/_send_update: CHANGE enp0s7\nfinish: subiquity/Network/_send_update: CHANGE enp0s7\n" * 300
        base = self.copy_failed()
        more = self.copy_failed(spam)
        self.assertEqual(vm_watch.snapshot([base]), vm_watch.snapshot([more]))

    def test_a_new_real_line_is_progress(self):
        base = self.copy_failed()
        more = self.copy_failed("start: subiquity/Install/install/postinstall/configure_x: step\n")
        self.assertNotEqual(vm_watch.snapshot([base]), vm_watch.snapshot([more]))

    def test_stage_is_reported(self):
        snap = vm_watch.snapshot([fx("aarch64-22.04-install-HEALTHY.log")])
        self.assertIn("stage=subiquity/", snap)

    def test_disk_growth_is_progress(self):
        d = tempfile.mkdtemp()
        q = os.path.join(d, "base.qcow2")
        log = os.path.join(d, "x.log")
        with open(log, "w") as f:
            f.write("line\n")
        with open(q, "wb") as f:
            f.write(b"\0" * 4096)
        a = vm_watch.snapshot([log], qcow2=q)
        with open(q, "ab") as f:
            f.write(os.urandom(1 << 20))
        b = vm_watch.snapshot([log], qcow2=q)
        for p in (q, log):
            os.unlink(p)
        os.rmdir(d)
        self.assertNotEqual(a, b)

    def test_progress_tail_skips_the_spam(self):
        spam = "start: subiquity/Network/_send_update: CHANGE enp0s7\n" * 50
        tail = vm_watch.progress_tail([self.copy_failed(spam)], 4)
        self.assertEqual(len(tail), 4)
        self.assertFalse(any("CHANGE" in t for t in tail))
        self.assertIn("An error occurred", tail[-1])


if __name__ == "__main__":
    unittest.main()
