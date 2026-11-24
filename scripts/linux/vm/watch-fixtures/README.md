# Watchdog fixtures (tle-ry9.53)

Recorded on 2026-11-22 from the VM kit's own logs. Private details were stripped: ssh host-key blocks and
key lines, MAC addresses, and home-folder paths. Nothing else was edited.

| File | What it is | Detector must |
| --- | --- | --- |
| `x86_64-22.04-install-FAILED.log` | The x86_64 22.04 install that failed in subiquity postinstall (curtin exit 100) and stopped at the "An error occurred. Press enter to start a shell" prompt. | trip |
| `aarch64-24.04-install-HEALTHY.log` | A 24.04 arm64 install that finished and powered off. Holds firmware, `Failed unmounting`, and sssd `Dependency failed` noise. | stay quiet |
| `aarch64-22.04-install-HEALTHY.log` | The 22.04 arm64 install that finished and powered off. | stay quiet |
| `aarch64-22.04-add-desktop-apt-HEALTHY.log` | apt output of add-desktop.sh on arm64, ending in `ADD_DESKTOP_DONE`. | stay quiet |
| `aarch64-22.04-add-desktop-serial-HEALTHY.log` | Serial console of that run. | stay quiet |
| `x86_64-22.04-add-desktop-serial-HEALTHY.log` | The first 1100 lines of the x86_64 add-desktop serial console. Holds `Failed to start Wait for Network` and `GRUB failed boot detection`. | stay quiet |
| `SYNTHETIC-*.log` | Hand-written lines in the standard wording for a kernel panic, emergency mode, an apt error, and an OOM kill. No recording of these exists. | trip |

No recording of an aarch64 add-desktop failure survives (its log was overwritten by the later successful run), so
the apt-error case is synthetic.
