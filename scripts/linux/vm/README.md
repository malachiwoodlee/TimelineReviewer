# VM test kit (M-L4)

QEMU 11.1.3 on the Mac runs clean Ubuntu guests for the Linux AppImage matrix (SPEC `linux-appimage.md` §4.5, R3 to R5). The kit builds USB stick images, boots a guest through a throwaway overlay, runs scripted passes inside it, and reads the results back on the Mac.

## Rules the scripts enforce

- QEMU runs only under `cargo xtask heavy --`. `lib.sh` refuses to start unless `TLR_HEAVY_LOCK_HELD` names the pid that `heavy.lock` records as its holder and that pid is an ancestor of the script. The heavy lock keeps QEMU and Docker builds apart; a second heavy step waits for the lock.
- Docker running containers stops the kit. Docker Desktop idling with no containers passes with a warning (the kit never quits user apps). `TLR_VM_ALLOW_DOCKER=0` makes any Docker Desktop process fatal.
- The kit reads macOS's `memory_pressure` free percentage before it boots a guest and needs the guest size (4 GB) plus 2 GB free. Raw `vm_stat` free pages read near zero on a healthy Mac, so they are not used.
- Guests get 4096 MB and 4 CPUs (`TLR_VM_CPUS`).
- The kit stops only the QEMU process it started (its pid file), never by name.
- One base exists at a time. `install-base.sh` refuses when its qcow2 already exists. Delete a base when its matrix row is done.
- ISOs download only from `releases.ubuntu.com` or `cdimage.ubuntu.com`. `fetch-iso.sh` first checks `SHA256SUMS.gpg` against Ubuntu's CD image signing key, pinned by fingerprint (`843938DF228D22F7B3742BC0D94AA3F0EFE21092`), then checks the ISO against the signed sums and records its hash in `iso-hashes.txt`. `install-base.sh` re-hashes the exact ISO it is given, refuses a mismatch, and writes the hash it installed from to `<base>.iso-hashes.txt`.
- `make-stick.sh` and `make-disk.sh` refuse to replace an existing file without `--force`, and always refuse a path under `base/`.
- QEMU's stderr is saved as `runs/<id>/qemu.err` (`<base>.install.err` for the install).
- Everything big lives under `~/Library/Caches/TimelineReviewer-dev/vm/` (`iso/`, `base/`, `runs/`, `key/`), never in the repo.

## Files

| File | Job |
|--|--|
| `lib.sh` | Paths, heavy-lock and memory guards, per-arch QEMU flags |
| `fetch-iso.sh` | Download plus SHA-256 check against Ubuntu's SHA256SUMS; records hashes in `iso-hashes.txt` |
| `seed/user-data.tmpl` | Autoinstall seed (login, ssh, no prompts) |
| `install-base.sh` | Unattended base install into a 40 GB sparse qcow2 |
| `make-stick.sh` | Raw stick image: FAT32, exFAT, or ext4, labeled `TLRSTICK`, with `vmkit/`, a sample CSV, and an optional AppImage |
| `run-vm.sh` | Overlay, boot, ssh, one pass, results pulled to the Mac, power off |
| `ac52.sh` | Fresh stick, control pass, app pass, report |
| `guest/prep.sh` | In-guest: installs the GUI tool, picks the session type |
| `guest/pass.sh` | In-guest: before snapshot, steps, after snapshot, diff, results to the stick |
| `guest/gui.sh` | Scripted GUI helpers (session environment, xdotool, ydotool setup) |
| `guest/input.sh` | One set of input verbs (key, type, move, click, modifier click, drag) for Xorg (xdotool) and Wayland (ydotool) |
| `guest/appdrive.sh` | The scripted app steps and their checks (`app_full`, `app_smoke`, `app_ac62b`, `app_pull_before/after`); writes `checks.tsv` |
| `guest/about.sh` | The Help > About browser check, its own pass (`--pass about`) |
| `guest/csvcheck.py`, `guest/clip.py` | Summarize an export; read the clipboard (Xorg) |
| `shot-handler.sh` | Host side of the screenshot service (QEMU `guestfwd` to 10.0.2.100:4444, monitor `screendump`) |
| `guest/snapdiff.py`, `report.py`, `read-results.sh` | Diff, report, and the Mac reader |
| `test_report.py`, `guest/test_writers.py` | Verdict tests for `report.py` from fixture writer logs; fake-event tests for the `writers.py` parser (`python3 -I test_report.py`, `python3 -I guest/test_writers.py`) |

## Run it

From the repo root:

```sh
# 1. One-time: ISO (checked), then the unattended base. Both arches use the same script.
scripts/linux/vm/fetch-iso.sh ubuntu-24.04.5-desktop-arm64.iso https://cdimage.ubuntu.com/releases/24.04/release
cargo xtask heavy -- scripts/linux/vm/install-base.sh aarch64 24.04 \
    ~/Library/Caches/TimelineReviewer-dev/vm/iso/ubuntu-24.04.5-desktop-arm64.iso

# 2. Control pass, app pass, diff report (a fresh exFAT stick; add --appimage FILE later).
cargo xtask heavy -- scripts/linux/vm/ac52.sh aarch64 \
    ~/Library/Caches/TimelineReviewer-dev/vm/base/ubuntu-24.04-aarch64.qcow2 exfat

# 3. Read a stick again later (FAT32/exFAT via hdiutil, ext4 via debugfs):
scripts/linux/vm/read-results.sh ~/Library/Caches/TimelineReviewer-dev/vm/runs/stick-exfat-<stamp>.img
```

`make-stick.sh` and `read-results.sh` need no QEMU, so they run outside the lock. `e2fsprogs` (`brew install e2fsprogs`) supplies `mke2fs -d` and `debugfs`, because macOS can neither format nor mount ext4.

Read-only stick: `ac52.sh ... --ro` attaches the image with QEMU `readonly=on`. The guest can't write results to it, so the report reads the copy pulled over ssh. Use this for AC-5.4.

## Base images (recipe)

Order of work: Ubuntu 24.04 arm64 desktop first, then 22.04 and 24.04 for each arch. "Desktop ISO" means the distro's own installer image with nothing added. Where Ubuntu publishes no desktop ISO, the fallback is the live-server ISO plus `ubuntu-desktop-minimal` (`install-base.sh ... --server`).

SHA-256 values come from Ubuntu's `SHA256SUMS` on the host named in the last column, read 2026-11-21. `fetch-iso.sh` re-checks them on every download.

| Base | ISO | SHA-256 | Source |
|--|--|--|--|
| 24.04 arm64 | `ubuntu-24.04.5-desktop-arm64.iso` (downloaded and verified) | `2be09ca883921bff6d8e6b0bfbafd13e32436553b7086f33bce3a4c5bad8bd14` | cdimage.ubuntu.com/releases/24.04/release |
| 24.04 arm64, fallback | `ubuntu-24.04.5-live-server-arm64.iso` | `f12484464c7d4d73e2167e0a7dbda1e669f8fae9bcf778dc0944937034b320cb` | cdimage.ubuntu.com/releases/24.04/release |
| 22.04 arm64 (no desktop ISO is published; server plus `ubuntu-desktop-minimal`) | `ubuntu-22.04.5-live-server-arm64.iso` | `eafec62cfe760c30cac43f446463e628fada468c2de2f14e0e2bc27295187505` | cdimage.ubuntu.com/releases/22.04/release |
| 24.04 x86_64 | `ubuntu-24.04.5.1-desktop-amd64.iso` | `4da4a0c9035da8e68a59a838674f403f0a54472c78a83b4fb7f78d03588f85a7` | releases.ubuntu.com/24.04 |
| 22.04 x86_64 | `ubuntu-22.04.5-desktop-amd64.iso` | `bfd1cee02bc4f35db939e69b934ba49a39a378797ce9aee20f6e3e3e728fefbf` | releases.ubuntu.com/22.04 |

The 22.04 desktop installer (Ubiquity) has no autoinstall support. Only the 24.04 desktop installer reads the seed, so a 22.04 x86_64 base may also need `--server`. Only 24.04 arm64 desktop has been built so far (see the Verified table at the end).

## What "clean" means, and how the kit keeps the claim

AC-3.1: the distro's default desktop install with no added packages (the spec adds "so no `libfuse2` and no WebKitGTK"; the second half is wrong for 24.04, see below). Three things go beyond that, and none touches what the AppImage depends on:

1. **Base image, install time:** `openssh-server` (how the Mac drives the guest), a passwordless sudo drop-in, GDM autologin, a dconf profile that turns off screen lock and idle, and an apt config that turns off the periodic timers. All of it is system configuration. None is in `$HOME`, `/tmp`, or `/var/tmp`, and none is a library the app loads. The `--server` fallback adds `ubuntu-desktop-minimal` too.
2. **Overlay, run time:** `prep.sh` installs `xdotool` (Xorg session) or `ydotool` (Wayland) and, for Xorg, sets `WaylandEnable=false` in `/etc/gdm3/custom.conf`. These land in the run's qcow2 overlay, which `run-vm.sh` deletes. The base never holds them.
3. **Both passes install the tool.** The control pass runs `prep.sh` and the same GUI self-test as the app pass, so everything the tool's install and use touch under `$HOME`, `/tmp`, or `/var/tmp` is in the control diff and gets subtracted. The app pass diff therefore isolates what the app wrote.

`xdotool` and `ydotool` are not libraries the AppImage loads. They don't ship libfuse2 or WebKitGTK. Evidence, per run: `prep.sh` records `dpkg-query -W` before it does anything (the base as installed) and again after installing the tool. `pass.sh` copies `pkgs-before.txt`, `pkgs-after.txt` and `pkgs-diff.txt` into the results, `report.py` prints the added package names, and `env.txt` carries `pkgs_added` and `pkgs_removed`. What the lists show on the 24.04.5 arm64 desktop base (2026-11-20): `libfuse2` is absent (only `fuse3`, `libfuse3-3`, `gvfs-fuse`). **WebKitGTK is present in the stock desktop**: `libwebkit2gtk-4.1-0` and `libwebkitgtk-6.0-4` (both 2.52.6) plus their `gir1.2` packages. AC-3.1's "no WebKitGTK" therefore does not describe a stock Ubuntu 24.04 desktop (bead filed). The prep step added only `xdotool` and `libxdo3`.

Why this tool: xdotool needs no daemon, and apt carries it on 22.04 and 24.04 for both arches. It drives X11 only, and Ubuntu's default session is Wayland. So the scripted AC-5.2 passes default to Xorg (`prep.sh xorg` switches GDM to Xorg), and the report says so when `session=x11`. For the default session, `ac52.sh ... --session wayland` installs `ydotool` in both passes and runs a Shift key press as its self-test. Ubuntu 22.04 and 24.04 ship ydotool 0.1.8, which has no daemon: the client writes `/dev/uinput`, so the kit loads the `uinput` module and runs it with `sudo`. A missing `/dev/uinput` stops the pass; before that check existed, ydotool aborted with a core dump and the crash handler wrote randomly named files under `/tmp` and `$XDG_RUNTIME_DIR` that no control pass could subtract. Window-title waits (`gui_wait_title`) work on Xorg only; a Wayland app pass needs another way to see the window.

Session environment: `gui.sh` copies the desktop session's whole environment from the session's gnome-shell process (`/proc/<pid>/environ`) before it drives the GUI or launches the app, and records the count as `env_vars_imported`. An app started from an ssh pass then sees the desktop session's `DBUS_SESSION_BUS_ADDRESS`, `XDG_*`, `WAYLAND_DISPLAY`, locale, and the rest, not only `DISPLAY` and `XAUTHORITY`.

## AC-5.2 diff method

`pass.sh` snapshots `$HOME`, `/tmp`, `/var/tmp`, and `$XDG_RUNTIME_DIR` before and after the steps (`find -xdev`, so the stick and FUSE mounts drop out; the two FUSE mount points under `$XDG_RUNTIME_DIR`, `gvfs` and `doc`, deny even root and are pruned by path). Each record is NUL-delimited and holds path, type, mode, inode, size, ctime, and mtime, so tabs and newlines in a path survive and a chmod or a write that resets mtime still shows. Any field that differs is a change, directories included. Extended attributes are not recorded: the kit only adds them when `getfattr` is on the stock image, and `env.txt` records whether it is (`getfattr=`).

Both passes call `wait_quiet` before the first snapshot and again before the last: 30 s with nothing changing under the roots, up to 420 s (`SETTLE_SECONDS`). A timeout is recorded as `settle_before=timeout...` or `settle_after=timeout...`. Every snapshot is checked (`snapdiff.py check`): it must be non-empty, list `$HOME` and a canary file (`~/.tlr-canary`, created in `prep.sh`), and `find` must have written nothing to stderr. A failed check stops the pass with a non-zero exit.

`report.py` judges each app run on **writer attribution** (spec 12.9, ruling 2026-11-22, tle-ry9.50). A real GNOME desktop writes under `$HOME` whenever a window opens, so the bare diff could never PASS. `guest/writers.py` (fanotify, root) marks the whole filesystem under each root (`FAN_MARK_FILESYSTEM`, `FAN_REPORT_DFID_NAME`; kernels 5.9 and later, so 22.04's 5.15 and 24.04's 6.8 both work) and records every modify, close-write, attribute change, create, delete, and move, with the directory handle resolved to a full path (`open_by_handle_at`). `writers.tsv` has a header (`# tlr-writers v2`, one `# mark <root> ok` per root, `# marked:`, `# ready`), one line per event (path, pid, exe, comm, ancestor chain, event names, `d` or `f`), `# OVERFLOW` and `# error` lines when events were lost, and `# end clean` when the watcher stops. A pid that vanishes before `/proc` is read is recorded as `(gone) <comm>`. `pass.sh` records `writers=on` only when the watcher printed `# ready` and no mark failed. The watcher also polls `/proc` four times a second for the process tree (`procs.tsv`: pid, ppid, start time, comm, exe, one row per parent and exe seen, so a helper that exits or is re-parented to init keeps its first parent link). The app's tree is every pid whose exe is inside `APPDIR`, plus all descendants of those through every parent link seen.

A changed **directory** is credited only to the writer of a create, delete, or move of one of its direct children, or of an event on the directory itself. A write deeper down does not move a directory's mtime, so it explains nothing. A changed directory with no such event is INCONCLUSIVE. A writer whose exe is gone is unknown: comm alone is never trusted as a system exe.

The control pass (the GTK stand-in, `control_gtk.py`) runs with the environment the app sets for itself in `early_startup` (`src-tauri/src/platform/linux.rs`, `portable.rs` `redirect_vars`): `GSETTINGS_BACKEND=memory` and `XDG_CACHE_HOME`, `XDG_DATA_HOME`, `XDG_STATE_HOME` pointing into a run folder on the stick (or in `$TMPDIR` when the stick is read-only). The app does not set `TMPDIR` itself, and the control inherits the same one. A redirect regression in the app therefore shows up as an app-only write. The control stays informational: it does not excuse any path (the report prints how many changed paths it shares with the app).

A real run is INCONCLUSIVE when `checks.tsv` is missing, has a `FAIL` row, or has no `exit_clean` row (the scripted steps did not run to the end), when the writer log lacks the end marker or a root's mark or shows an overflow or watcher error, and when a run has no process tree.

| Verdict | When | Exit |
|--|--|--|
| FAIL | Any write under `$HOME` by the app's tree (the app pid, its descendants, any process with an exe inside `APPDIR`, WebKit helpers included, even one re-parented to init), deleted files too; or an app write that left a path under `/tmp`, `/var/tmp`, or `$XDG_RUNTIME_DIR` (even one a control also changed); or a real app step with `maps_check=fail` | 1 |
| INCONCLUSIVE | No FAIL, but a changed path has no writer event (the control never excuses it); or a known session service wrote a path class it is not expected to write; or the writer is neither the app nor a known service, or its exe is gone; or the writer log is incomplete (no end marker, a root not marked, overflow, error, not v2); or `checks.tsv` has a FAIL row or no `exit_clean`; or a run never settled, there is no control, `app_step` is neither `stub` nor `real`, or a real run has no `maps_check=ok`. Repeat once; the matrix needs PASS | 2 |
| STUB-OK | No FAIL or INCONCLUSIVE, with a stub app step. The kit ran clean; this is not an AC-5.2 result | 4 |
| PASS WITH NOTE | PASS conditions, and gvfsd-metadata wrote its store while `gvfs-meta.tsv` lists files on the stick with `metadata::` attributes: the desktop recorded file metadata through its own service. `docs/LINUX.md` carries the examiner note | 0 |
| PASS | None of the above, with `app_step=real` and `maps_check=ok` | 0 |

Known session services (gnome-shell, mutter, wireplumber, pipewire, pipewire-pulse, gvfsd-metadata, xdg-desktop-portal*, tracker-miner*, localsearch*, at-spi*, ibus*, gnome-keyring*, evolution-*, gsd-*) are host noise: listed in the report, never a FAIL. `dconf-service` is not on the list: a write to `~/.config/dconf` means the app's `GSETTINGS_BACKEND=memory` redirect failed. Two entries come from the saved runs and not from the ruling's list, and guppi accepted both (2026-11-22): `anacron` on `/tmp/file*`, and `python3*` on dconf's runtime file when its argv names one of the kit's helpers (`control_gtk.py`, `clip.py`). The table is `SERVICES` at the top of `report.py`, one comment per entry. A service counts only when its exe basename matches, its exe is under a system path (`/usr/`, `/bin/`, `/sbin/`, `/lib/`, `/opt/`), and the path it wrote matches one of its own path classes. Adding a service or a class means adding a line to that table with the reason.

No app run gives exit 3. `ac52.sh` exits with the report's status (0 covers PASS and PASS WITH NOTE; read the verdict line to tell them apart). A real run with no process tree (`procs=off` in `env.txt`, or no `procs.tsv`) is INCONCLUSIVE. `python3 report.py --legacy RESULTS_DIR` re-reads a run from before `procs.tsv` existed: the tree comes from exe paths and pids only, the verdict can be PASS, and the report prints that note. `ac52.sh --probe` makes the stub app step write `~/.cache/tlr-probe` and leave `/tmp/TimelineReviewer-test`; the report counts those two paths as the stub app's writes when `env.txt` has `probe=yes`, so it still fails on both.

`python3 -I test_report.py` runs the verdict tests from fixture writer logs (app-tree write, helper re-parented to init, service allowlist, a known service on an unexpected path, an unattributed write, directory credit, an incomplete log, failed checks, gvfs metadata about stick files, the stub probe run, and the older rules: maps_check, settle timeout, unfinished run, no control, stub, step not real). `python3 -I guest/test_writers.py` feeds synthetic fanotify records to the watcher's parser (overflow, error, end marker, vanished pid; it runs on macOS, but the kernel side, marks and handle resolution, is proven only by a VM run). Each rule listed in the bead's mutation report was checked by mutating a copy of `report.py` (or `writers.py`) and confirming at least one test goes red; a rule added later has to pass the same check before this sentence is true for it.

## Maps check (SPEC §12.13)

Stock Ubuntu 24.04 already carries `libwebkit2gtk-4.1`, `libjavascriptcoregtk-4.1` and `libsoup-3.0` under `/usr/lib`, so an AppImage that quietly loads the host copies would look fine in every other launch check. `guest/maps-check.sh <app-pid> <results-dir>` (for M-L5's `step_app`, after the app has opened a file so its WebKit helpers exist) runs `guest/maps_check.py`:

1. It reads `APPDIR` from `/proc/<pid>/environ` and does not trust it. The real path must not be `/` or `/usr`, `/lib`, `/lib64`, `/bin`, `/sbin`, `/etc` or `/opt`, or a path inside any of them. It must be this process's AppImage FUSE mount, in the shape the type2 runtime creates: a `/proc/<pid>/mountinfo` entry with fstype `fuse.<basename of $APPIMAGE>`, source `<basename of $APPIMAGE>` and `user_id` equal to the app's uid, at a mount point named `.mount_<first 6 bytes of basename($ARGV0), else of the APPIMAGE name><6 alphanumerics>` directly under `realpath($TMPDIR or /tmp)`. Or it must be an `appimage_extracted_*` folder directly under the process's `TMPDIR` (extract-and-run), owned by the app's uid with no group or other write. The FUSE branch has run only on fixtures (one is the line recorded from the tle-ry9.9 launch); tle-ry9.11 runs it on a real kernel. The app's own `/proc/<pid>/exe` must be inside it.
2. It checks the maps of the app, every descendant (walk of `/proc/*/stat`), every other same-user process whose environment carries the same `APPDIR` or `APPIMAGE`, and every other same-user process that maps `libwebkit2gtk-4.1` or `libjavascriptcoregtk-4.1` and started after the app (a re-parented helper with no marker in its environment; a browser opened during the run would also trip it, and the check fails closed; `libsoup-3.0` alone does not select a process, because GNOME services map it). Any mapping of `libwebkit2gtk-4.1`, `libjavascriptcoregtk-4.1` or `libsoup-3.0` from outside `APPDIR` fails, including a `/memfd:` copy and a path that is not normalized.
3. Separately, `WebKitWebProcess` and `WebKitNetworkProcess` (matched by the basename of `/proc/<pid>/exe`) must both exist, with their exes under `APPDIR`. Across all the processes checked, each library must be mapped at least once; an empty match fails.
4. It writes `maps-check.txt` (processes, exe paths, `/proc/<pid>/root`, every matched mapping, the reasons) and appends `maps_check=ok` or `maps_check=fail: ...` to `env.txt`. `report.py` gives no PASS without `maps_check=ok`, and any `maps_check` line that is not exactly `ok` is a FAIL even when an `ok` line follows (the same goes for `app_step` lines: PASS needs every one to say `real`). A run folder with `env.txt` but no `diff.tsv` makes the report INCONCLUSIVE.

`--pass mapscheck` tests the check against stand-ins: copies of the three libraries and of `python3` under a fake `APPDIR` named `/var/tmp/appimage_extracted_tlrselftest` (`/run` is noexec). The fake `APPDIR` is mode 0700, like the runtime's extract folder. Eight launches, each with the verdict it must get, and each fail must also name its intended reason in `maps-check.txt`: system libraries loaded by name (fail), libraries loaded from `APPDIR` (ok), nothing loaded (fail), helper executables outside `APPDIR` (fail), `APPDIR=/usr` with host libraries (fail), `APPDIR` an ordinary folder (fail), a wrapper pid whose child is the app (fail), and a 0775 `APPDIR` (fail). The fake-`/proc` unit tests are `guest/test_maps_check.py` (`python3 guest/test_maps_check.py`). The verifier's fake-`/proc` cases (13 of them, `scratchpad/verify-ry92/r3/`) also run against the check, with a fake `mountinfo` added (a fake `/proc` without one fails every case for that reason alone). The check reads `/proc/<pid>/maps` through the process's own mount namespace; a bwrap sandbox would change the paths, which is why `/proc/<pid>/root` is recorded.

## The app steps (tle-ry9.43)

`pass.sh app` (and `--pass smoke`) runs `guest/appdrive.sh` once the stick holds a `TimelineReviewer_*_<arch>.AppImage`; without one it stays a stub (`app_step=stub`). A real run appends `app_step=real` to `env.txt` only when it finishes, so a run that dies midway is INCONCLUSIVE, not a stub pass. Every check lands in `checks.tsv` (`id`, `PASS|FAIL|EYES|SKIP`, detail, screenshot), and `report.py` prints the non-PASS rows under the run's verdict. EYES means a screenshot exists that a person has to look at. Screenshots come from the host: the guest asks 10.0.2.100:4444, QEMU's `guestfwd` runs `shot-handler.sh`, and the handler takes a monitor `screendump` into `runs/<id>/results/<id>/screens/` (so the guest writes no picture, and Xorg and Wayland work the same).

Input: `guest/input.sh` gives key, type, move, click, modifier click and drag on both sessions. Xorg uses xdotool. Wayland uses ydotool 0.1.8, which places the pointer exactly only with a flat acceleration profile (`prep.sh` sets it; the default profile lands at twice the coordinates). `prep.sh` also sets two things for both sessions, before any snapshot: mutter's window-move modifier to none (with Super as the modifier, a Super+click never reaches the app, so AC-6.6's "Super-click doesn't add" would pass without testing the app), and it stops `update-notifier` (its "Software Updater" and "Upgrade Available" windows took focus a few minutes after login and swallowed clicks in the first runs).

Order of the full set (`app_full`): SHA-256 of the AppImage against `expected.sha256` (the build's own hash file; compare it with `BUILD-RECORD.txt`), launch from `fixtures/` with a relative path and a title within 10 s (180 s on x86_64), maximize, blank-window and grid-font screenshots, maps check, AC-6.1 stick message, cancel of each dialog (Ctrl+O, Session Open, Session Save, Export CSV, Export Excel, Exit's No), sort, tag, export CSV (4000 rows, one tagged, first Event `logon`), filter and export (4 rows) and Excel export, the Find box and an export (1 row), Session > Save, the tle-3mx column drags (a column under 50 px and one over 500 px, held after a re-sort), the tle-apn chip drag (screenshots during and after), Ctrl-click and Super-click (clipboard on Xorg), the Ctrl+C order (find box text, then grid cells), tle-ry9.42 (chmod 600 and a `user.*` xattr on an open file on the guest's ext4 disk, small and during a 400k-row load, and the tab must still export 4000 rows with no "changed on disk" line), the late maps check, and File > Exit > Yes with the clean-exit checks (process gone, no `.mount_*` or `appimage_extracted_*` folder, empty `TimelineReviewer-temp`). The clipboard and Messages reads need Xorg; on Wayland those checks are EYES. Messages is read by dragging a selection over its text and pressing Ctrl+Insert (WebKit's copy), because the app's Ctrl+C accelerator copies the grid's cells whenever the grid has a selection.

`app_smoke` is the x86_64 smoke set (spec 12.16 item 3): SHA-256, launch and title, blank-window screenshot, relative-path CSV open, maps check, tag a row, one search, the ry9.42 case, and a clean exit. Run it as a pair: `ac52.sh <arch> <base> exfat --appimage FILE --smoke`. Run `--pass mapscheck` (the self-test) first on each base.

`--pass about` is its own pass (no AC-5.2 snapshot): it opens Help > About, clicks "Eric Zimmerman's tools", exits the app through File > Exit > Yes, and reads `/proc/<browser pid>/cwd`, which must be `$HOME`. It stays out of the maps-check pass because a browser maps libwebkit on some hosts and would trip the late-process scan.

**AC-5.2 with a real GUI, and who writes what.** The desktop writes under `$HOME` whenever a window or dialog opens: gnome-shell's Mesa shader cache (`~/.cache/mesa_shader_cache`), libcanberra's sound cache, the audio session's stream state, gvfs metadata. A control pass with no windows cannot subtract them, so a control that pairs with a real app pass also runs `guest/control_gtk.py`, a GTK 3 stand-in with a menu bar, an Open and a Save chooser, and two message boxes. It cuts the app-only paths but does not remove them (shader cache names are hashes of the shaders each window needs). So both passes also run `guest/writers.py` (fanotify, root): it records the pid and executable of every file write under the roots plus the process tree. Since 2026-11-22 (tle-ry9.50) the verdict is judged on that attribution (see "AC-5.2 diff method"), not on the diff alone. On 24.04 aarch64 (Xorg and Wayland) the app wrote none of the app-only paths: gnome-shell, wireplumber and gvfsd-metadata wrote them, and the report lists them as host noise. The app did write one unlinked file under `/tmp` (an anonymous file, deleted at once); the report notes it and it does not fail the run. After the app steps, `pass.sh` also writes `gvfs-meta.tsv` (the stick's files that carry gvfs metadata) for the PASS WITH NOTE rule.

Wayland differences (measured on 24.04 with ydotool 0.1.8, handled in `input.sh`): `ydotool key` cannot send Escape or the arrow keys, so key chords go through `guest/uinput_keys.py` (evdev codes, slowed so the shell sees Super before Up); a held button cannot survive a ydotool move (every move goes through the corner), so drags use a virtual absolute pointer (`uinput_keys.py drag`); the window draws 2 to 6 px lower, popup menu items are 29 px apart, and the two exit questions appear at different heights, so `in_ty`, `pclick`, `rclick` and the exit helpers translate or measure them; the first Super+Up after launch may not maximize, so it is sent twice. The clipboard and Messages reads need Xorg; on Wayland those checks are EYES.

## Failure markers and the stall watchdog (tle-ry9.53)

`lib-watch.sh` (with `vm_watch.py`) checks every long wait as it runs, so a guest that failed does not wait at a prompt until a wall-clock timeout ends it. It stops only the qemu pid the caller hands it, and only when that pid's command line contains `qemu`.

1. **Failure markers.** A fatal line in a serial or install log stops the wait at once: the subiquity `An error occurred. Press enter to start a shell` prompt, a written crash report (`/var/crash/*.crash`), a subiquity or curtin command that returned non-zero (`exit status 100`), a kernel panic, an emergency-mode prompt, an apt or dpkg error (`E: `, `dpkg: error processing`), or an OOM kill. Lines that only contain "Failed" or "Error" are not markers: firmware, shutdown, and service output holds many of them.
2. **Progress watchdog.** The snapshot is the qcow2's allocated size, the count of non-noise log lines, and the subiquity stage. No change for the stall limit stops the wait. Repeating `Network/_send_update: CHANGE` lines are noise and do not count.
3. **Idle guest.** qemu's CPU (`ps -o %cpu`) under the idle threshold with no progress for the idle limit stops the wait. A busy guest, or one still writing log lines, never trips it.

Each trip prints the reason and the last real progress lines.

| Variable | Default | Effect |
| --- | --- | --- |
| `TLR_VM_STALL_MIN` | 20 (HVF), 45 (TCG) | Minutes without progress before the wait stops. |
| `TLR_VM_IDLE_MIN` | 10 | Minutes of idle CPU with no progress. `0` turns the idle check off. |
| `TLR_VM_IDLE_CPU` | 2 | CPU percent counted as idle. |
| `TLR_VM_WATCH` | 1 | `0` turns every check off. |
| `TLR_WATCH_POLL_S` | 15 | Seconds between checks. |
| `TLR_WATCH_STALL_S`, `TLR_WATCH_IDLE_S` | unset | The two limits in seconds, for tests. |

The existing wall-clock limits (`TLR_VM_INSTALL_MAX_MIN`) stay as the last backstop. `ps -o %cpu` on macOS is a decaying average, so the idle check needs the no-progress condition too. Tests: `python3 -I test_vm_watch.py` (markers and snapshots against the recorded logs in `watch-fixtures/`, see its README) and `bash test-lib-watch.sh` (the shell functions, using throwaway `sleep` processes as the fake qemu).

## Limits

- Writer attribution depends on fanotify. A write it misses leaves a path with no event: INCONCLUSIVE, repeated once (spec 12.9). Writes through a shared mmap raise no modify event, so a file written that way (Mesa's `mesa_shader_cache/index`) has no writer in the log. **Redirect-proven noise** covers that one case: an existing file (`changed`, size or mtime moved, no create, delete, or move event) inside a known service's path class under `~/.cache`, `~/.config`, `~/.local/share`, or `~/.local/state` is PASS WITH NOTE only when both hold. (a) Every process in the app's tree had the matching XDG variable set to an absolute path outside `$HOME` (`procmeta.tsv` `env` row, read from `/proc/<pid>/environ` when the poller first saw the pid; the app redirects cache, data, and state but never config, so a `~/.config` file never qualifies). `/proc/<pid>/environ` shows only the exec-time environment, and the app redirects with `set_var` in-process, so two processes are exempt from (a): the AppImage runtime, and the main app process (`timeline-reviewer` inside `APPDIR`) when at least one of its descendants (the WebKit processes, spawned after `set_var`) shows the redirect. With no such descendant the rule fails. Both stay subject to (b). A tree process the poller saw but could not read (`(unreadable)`) fails the rule. (b) No tree process ever had that file in its `/proc/<pid>/maps` (`procmeta.tsv` `maps` rows, sampled every poll, and each seen pid needs a `mapsok` row). A new file still needs real attribution. A helper the poll never saw is not failed by the rule: it is not in the tree, and it is harmless here, because writing through mmap needs a descriptor opened for write, and closing it raises close-write, which attributes the file. The residue: a process that maps and unmaps the file between two polls is not seen.
- **Marks.** The `$HOME` mark is mandatory (a failed one is INCONCLUSIVE, and `pass.sh` records `writers=off`). Marks on `/tmp`, `/var/tmp`, and `$XDG_RUNTIME_DIR` are best effort: on 22.04 a tmpfs can report fsid 0 and refuse a filesystem mark. A failed one is written as `# mark <root> failed <errno>`. The report lists the unwatched roots, leaves the `$HOME` verdict alone, and gives PASS WITH NOTE when a changed path is under an unwatched root (no writer could be credited there).
- **Unresolved events.** The end line carries `unresolved=N` (events whose directory was gone before the handle opened), and the watcher logs each leaf name as `# unresolved`. A name that matches a changed path, or more events than logged lines, is INCONCLUSIVE. Otherwise it is a note.
- **Wayland exit check.** On Wayland the Please-confirm window cannot be queried, so `appdrive.sh` records `exit_clean` as EYES. `report.py` accepts that on a run whose `env.txt` says `session=wayland` only when `checks.tsv` also has PASS rows `exit_alive_before`, `exit_alive_dialog`, and `exit_gone_after` (the app alive before File > Exit, alive with the dialog up, gone after Yes). Missing or non-PASS rows, or an Xorg run with EYES, stay INCONCLUSIVE. Xorg still needs `exit_clean` PASS.
- **Gone writers seen alive.** A later event from a pid that has exited (`(gone)`) takes the exe the poller saw for that pid, when it saw exactly one exe and exactly one start time, and the pid's first `procs.tsv` row was written at or before the event's time (both files carry the watcher's monotonic clock: the eighth column of `writers.tsv`, the seventh of `procs.tsv`). A pid never seen, seen with two exes or two start times, first seen after the event, or logged without times (a run from before this guard) stays gone and unknown, so the saved run `app-20261122-085223` shows the `clip.py` writer as unknown again. This covers a kit helper (`clip.py`) whose close-write arrives after it exits.
- **Settle timeouts.** An app-pass `settle_before` or `settle_after` timeout is INCONCLUSIVE, because writes may still be in flight. A control-pass timeout is a note (PASS WITH NOTE, and the report prints "settle note (control pass, not blocking)"): the control excuses no path, so its quiet is not evidence.
- A writer that exits before `/proc` is read is recorded as `(gone)` and counts as unknown. One exception, from the first VM runs: systemd's PrivateTmp. pid 1 (`/usr/lib/systemd/systemd`) creates and removes `/tmp/systemd-private-*` and `/var/tmp/systemd-private-*` for D-Bus-activated services (hostnamed, timedated), and its short-lived `(sd-rmrf)` cleanup helpers show up as gone writers (comm `(sd-rmrf)`, or `?` when comm was unreadable). `SERVICES` lists systemd on those two path classes, and a gone writer with comm `(sd-rmrf)` or `?` counts only for a path under `systemd-private-*`, and only when its parent is pid 1 (from `procs.tsv` or the ancestor chain) or was never seen. Anywhere else a gone writer stays unknown.
- An unresolved event (its directory was gone before the handle opened) implicates a changed path only when that path is not already fully explained by resolved, attributed events. The real runs logged an unresolved `tmp`, the inner folder of a deleted `systemd-private-*` directory, and it shares a leaf name with `/tmp`, whose change systemd's entry events explain. Paths nothing explains keep the strict name match.
- `python3` counts as the kit's own helper on dconf's runtime file only when its exe is a system python and its argv (the sixth `procs.tsv` column) names `control_gtk.py` or `clip.py`.
- gvfsd-metadata writing metadata for files on the host's own disk (not the stick) stays a plain PASS, as the spec says. The note rule only looks at the stick.
- The watcher marks the whole filesystem under each root, so it sees every write on those filesystems and drops the ones outside the roots. A busy host disk costs CPU in the guest, not in the verdict.
- Everything the app starts counts as the app. A browser that `xdg-open` launches from the About link is a descendant, so its writes under `$HOME` would FAIL the run. The full app step does not click that link. The `about` pass does, and it is not AC-5.2-graded, so this stays as it is.
- `gvfs-meta.tsv` comes from `gio info -a 'metadata::*'` on the files on the stick, not from the gvfs-metadata binary format. A stick whose files carry no metadata attribute gives a plain PASS even though gvfsd-metadata wrote.
- The app steps drive the real AppImage by pixel coordinates on a 1280x800 display with the window maximized. Use a fresh stick for each run (`ac52.sh` makes one): the app saves column widths to the stick's `Layouts/`, and a later run on that stick finds the columns elsewhere. See "The app steps" below.
- The stick has no partition table (filesystem at sector 0). The guest sees `/dev/sdX` and udisks2 automounts it the same way. A stick with an MBR or GPT table might behave differently for the mount name only.
- Results pass through ssh (user-mode networking on `127.0.0.1:2222`). Change `SSH_PORT` if another process holds the port.
- x86_64 under TCG is slow. `run-vm.sh` waits up to 15 minutes for ssh (180 tries, 5 s apart); each pass waits up to 420 s twice for the desktop to settle. Raise these if a base boots slower.

## Extra disks, the monitor socket, and the §12.7 passes

`run-vm.sh` takes these on top of the stick (SPEC §12.7 R-G):

| Option | What it attaches |
|--|--|
| `--data-disk FILE` | A second virtio-blk disk (serial `TLRDATA`, shows as `/dev/disk/by-id/virtio-TLRDATA`). `make-disk.sh <out> [MB]` creates an empty sparse image; the guest formats it (`guest/datadisk.sh`, btrfs, XFS with `reflink=1`, or ext4) because macOS has no mkfs for them. |
| `--nvme FILE` | An emulated NVMe disk (serial `TLRNVME`). Alone it shows as a plain PCI NVMe disk with no multipath head. |
| `--nvme-multipath` | With `--nvme`: one `nvme-subsys` and two controllers sharing the namespace. The Ubuntu 24.04 kernel (`nvme_core.multipath=Y`) then builds a head disk under `virtual/nvme-subsystem`. |
| `--usb-disk FILE` | An extra removable `usb-storage` disk (serial `TLRUSB`). |
| `--kernel 6.8` | Not a disk: boots the run on the older GA kernel. `guest/boot-kernel.sh` installs `linux-image-generic` into the overlay, sets GRUB's default to that kernel, and reboots; `run-vm.sh` waits for ssh, checks `uname -r`, and re-copies the kit (`/run` is a tmpfs). Used for the pre-6.14 NVMe multipath capture. |

The monitor is a unix socket (`-monitor unix:...,server,nowait`) in a short private directory under `/tmp` (macOS caps socket paths at 104 bytes; `TLR_VM_SOCK_DIR` moves it). `run-vm.sh` prints the path and saves it in `runs/<id>/monitor.path`. `mon-cmd.sh <run-id> '<command>'` sends one command. The stick's QEMU device id is `stickdev`, so `device_del stickdev` pulls it.

New passes (`--pass`):

- `sysfs` runs `guest/sysfs.sh` and copies the files to `--capture-dir/<name>/`. The name defaults to the base name; `--capture-name` overrides it. One file per block device and partition, plus `_system.txt`, `_ls-sys-block.txt`, `_mountinfo.txt`, `_lsblk.txt`, and `_nvme-multipath.txt`. Each device file has `readlink -f /sys/dev/block/M:m`, the `removable` value at every ancestor, listings of `multipath/`, `slaves/` and `holders/`, and that device's mountinfo lines. NVMe multipath path nodes (`nvme0c0n1`) are hidden from `/sys/dev/block`, so the script also walks `/sys/block`.
- `ac62b` (AC-6.2b) formats `--data-disk` as `--data-fs`, mounts it at `/mnt/tlr-data`, and checks `cp --reflink=always` works there, then reformats the same disk as ext4 and shows the copy failing inside it. Then `app_ac62b` runs the AppImage with `TLE_CACHE_DIR=/mnt/tlr-data/cache` and `TLR_LOAD_TRACE=1`: the first open must trace `snapshot=clone mapped=true` on btrfs and XFS (`snapshot=copy mapped=true` on the ext4 re-run), Messages must hold no "copied" line, the tab's rows must stay intact after the source is truncated (an export has all 4000 rows), and a file on the guest's ext4 root disk opened in the same run traces `snapshot=copy mapped=true`. Make the data disk at least 3 GiB (`make-disk.sh <out> 4096`): the copy fallback needs twice the file's size plus 1 GiB free on the cache's file system (spec 12.7 R-B rule 4), and a 1 GiB disk makes the app read the root-disk file in place (`snapshot=in-place mapped=false`), which is correct app behavior and fails the check.
- `pull` (AC-6.11) runs `guest/pull.sh before`, sends `device_del stickdev` through the monitor, waits 3 s, then runs `guest/pull.sh after`. The guest steps record whether the stick block device and mount are still there. The app steps start the AppImage through `run-linux.sh`, open the 400,000-row `fixtures/big.csv` from the stick, and read the 21 visible Host cells (click, Shift+click, copy). After the pull they scroll to the end and by pages, search, filter, and read Messages. Pass means no blank row without an Error (cached blocks can show correct rows with no error; spec 12.7 R-D, AC-6.11): `pull_blank_rule` fails only on blank or unreadable rows with no Error in Messages.

The mkfs tools for btrfs and XFS install into the overlay only (`datadisk.sh`), with the same clean-host reasoning as the GUI tool: the AppImage depends on neither.

## Verified (2026-11-20, Ubuntu 24.04.5 desktop arm64, QEMU 11.1.3, HVF)

| Check | Result |
|--|--|
| Unattended install, desktop ISO | 470 s, 8.6 GB qcow2 |
| Control pass then stub app pass, exFAT, Xorg (after the verifier's fixes, 2026-11-21) | Verdict STUB-OK, exit 0 at the time (now 4), 0 changed paths, settle 166-171 s then 30 s, prep added `xdotool` and `libxdo3` |
| Control pass then stub app pass, exFAT, Xorg, with `--probe` (the stub writes `~/.cache/tlr-probe`, leaves `/tmp/TimelineReviewer-test`) | Verdict FAIL, exit 1, app-only: `$HOME` 2, `/tmp` 3 |
| Control pass then stub app pass, exFAT, Wayland (ydotool) | Verdict STUB-OK, exit 0 at the time (now 4), 0 changed paths, `session=wayland`, prep added `ydotool` |
| Earlier pairs (before the fixes): exFAT, ext4, FAT32 read-only | Reports printed. Mount options: exFAT `rw,nosuid,nodev,uid=1000,gid=1000,fmask=0022,dmask=0022`; ext4 `rw,nosuid,nodev`; FAT32 `ro,nosuid,nodev,...fmask=0022` |
| A fixed 45 s settle gave 40 and 48 changed paths (shader cache, gvfs metadata, systemd private dirs) | Replaced by `wait_quiet` (30 s with nothing changing) |
| First Wayland pair | FAIL on a stub: the ydotool self-test aborted (no `/dev/uinput` access, no daemon in 0.1.8), and apport wrote randomly named files. Fixed in `gui.sh` |
| `ac62b`, btrfs data disk, then the same disk as ext4 | Reflink copy works on btrfs; `cp --reflink=always` inside the ext4 disk fails with "Operation not supported" (earlier run: XFS also works) |
| `pull` | After `device_del stickdev` the guest shows no stick block device or mount |
| `sysfs`, virtio plus NVMe multipath plus USB | Native multipath head `nvme0n1` resolves under `virtual/nvme-subsystem/nvme-subsys0`; paths `nvme0c0n1` and `nvme0c1n1` resolve under PCI. Plain NVMe resolves under PCI, no head |

NVMe multipath on the 6.8 GA kernel (`--kernel 6.8`, 6.8.0-151): the head `nvme0n1` under `virtual/nvme-subsystem/nvme-subsys0/` has `holders/` and an empty `slaves/` but no `multipath/` folder, unlike 7.0. The subsystem folder links the controllers (`nvme0`, `nvme1`) to PCI paths, which is what `volume.rs` reads on kernels before 6.14. `sysfs.sh` records that folder for every NVMe subsystem head.

Not run: x86_64 (no base built; the TCG path in `lib.sh` is untested), Ubuntu 22.04, the scripted app steps (so no real AC-5.2 PASS exists yet). Xattrs are not recorded: `getfattr` is not on the stock 24.04 desktop image (`env.txt` shows `getfattr=none`).
