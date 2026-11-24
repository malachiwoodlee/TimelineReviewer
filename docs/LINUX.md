# TimelineReviewer on Linux

TimelineReviewer ships for Linux as an AppImage: one file that carries its own web engine and libraries. You copy it to a drive, mark it executable, and run it. Nothing gets installed.

There is one file per CPU type: `TimelineReviewer_<version>_x86_64.AppImage` for Intel and AMD machines, and `TimelineReviewer_<version>_aarch64.AppImage` for ARM machines. Check yours with `uname -m`.

<!-- UNPROVEN: (1) the section 1 hash and signature commands ran on macOS with a throwaway key (tle-ry9.12), not yet on a Linux VM (AC-8.2, tle-ry9.14). (2) The section 4 fallback commands (fallbacks 2 to 4), section 7 and section 8 are not yet proven on a VM. (3) The Supported rows in section 2 wait for the VM matrix (tle-ry9.11). (4) Section 5's claim that the app writes nothing under the home folder waits for the AC-5.2 results of tle-ry9.11. Remove this comment when tle-ry9.11 and tle-ry9.14 cover all four. The release script refuses to stage a LINUX.md that holds this marker. -->

## 1. Check the download

Every release carries a `SHA256SUMS` file (one SHA-256 hash per file), a signature for it named `SHA256SUMS.asc`, and the project's public signing key, `release-signing-key.asc`. You also get `run-linux.sh`, the optional launcher in section 4, and this guide as `LINUX.md`. Download all of them from the **Assets** list of the GitHub Release. The key is also in the repository at `docs/release-signing-key.asc`.

Check the download on your own workstation, not on the machine you plan to examine. `gpg --import` creates a `~/.gnupg` folder in your home directory. Copy the verified files to the tool drive afterward.

Put the AppImage, `run-linux.sh` (if you plan to use it), `SHA256SUMS`, `SHA256SUMS.asc`, and `release-signing-key.asc` in one folder. Record the hash in your case notes. Then work through these steps.

**Step 1. Inspect the key before you import it.**

```sh
gpg --show-keys --with-fingerprint release-signing-key.asc
```

The output must show exactly one key, with this fingerprint (compare it character by character):

```text
3089 8F73 8EA0 45E5 71A8  9BFC 7152 12FF 7E2A 7222
```

The user ID reads exactly `TimelineReviewer Release Signing <malachi.woodlee@gmail.com>`. If the file holds more than one key, or the fingerprint differs, stop. Don't use the release.

**Step 2. Import the key.**

```sh
gpg --import release-signing-key.asc
```

**Step 3. Verify the signature on the hash list.**

```sh
gpg --verify SHA256SUMS.asc SHA256SUMS
```

You want this line (GPG ends it with `[unknown]` until you certify the key): `Good signature from "TimelineReviewer Release Signing <malachi.woodlee@gmail.com>" [unknown]`. GPG also prints a line that reads `using EDDSA key <fingerprint>` (the key type may read RSA or another name). Compare that fingerprint with the one in step 1, ignoring spaces. It must match. GPG may also warn that the key isn't certified with a trusted signature. That is expected, because you checked the fingerprint yourself.

**Step 4. Check the file against the hash list.**

```sh
sha256sum -c --ignore-missing SHA256SUMS
```

You want `OK` beside every file you have, `run-linux.sh` included. Any other result means the file changed or arrived damaged. Delete it and download it again.

`--ignore-missing` skips any file the list names but you don't have, so it can pass without checking your AppImage. If your browser renamed the AppImage (for example `TimelineReviewer_<version>_x86_64 (1).AppImage`), the check passes without ever looking at it. So also require the AppImage's own line, with its exact release name. This command prints that line and exits non-zero when it is missing:

```sh
sha256sum -c --ignore-missing SHA256SUMS | grep -F "TimelineReviewer_<version>_x86_64.AppImage: OK"
```

Use the `aarch64` name on ARM machines. If nothing prints, rename the file to its release name and run the check again, or download it again.

To see one hash for your notes, run the line for your CPU type:

```sh
sha256sum TimelineReviewer_*_x86_64.AppImage
sha256sum TimelineReviewer_*_aarch64.AppImage
```

A matching hash proves the file is intact. The signature proves the hash list came from the project's key.

## 2. Supported systems

The AppImage needs glibc 2.35 or newer and libstdc++ with `GLIBCXX_3.4.30` or newer (both are the floor of Ubuntu 22.04), a graphical desktop (X11 or Wayland), and a working display driver.

| System | Status |
| --- | --- |
| Ubuntu 22.04 and 24.04 (x86_64 and aarch64) | Supported |
| Debian 12 | Best effort, not yet tested on a VM |
| Kali Linux (current rolling release) | Best effort, not yet tested on a VM |
| SANS SIFT Workstation on Ubuntu 22.04 | Best effort, not yet tested on a VM |
| Rocky Linux 9 and RHEL 9 | Not supported: the bundled WebKitGTK needs glibc 2.35 and libstdc++ `GLIBCXX_3.4.30`, and these systems ship 2.34 and `GLIBCXX_3.4.29` |
| SIFT on Ubuntu 20.04, Debian 11, RHEL and Rocky 8 | Not supported: glibc is too old |

"Supported" means the release was run on that system. "Best effort" means the system meets the glibc floor and the app should start, but nobody has confirmed it yet.

You don't need to install WebKitGTK, GTK, or FUSE 2 libraries. The AppImage carries them. The graphics driver, fonts, and C++ runtime come from your system.

## 3. Prepare the drive

Format the tool drive **exFAT** (or ext4 if you only use Linux). exFAT runs on Windows, macOS, and Linux, and a stock Linux desktop mounts it so that programs can run from it.

**Avoid FAT32.** Two things break:

- Linux mounts FAT32 so that only `.exe`, `.com`, and `.bat` files can run. The AppImage won't start from it, and `chmod` can't change that. Use the RAM launcher in section 4 (fallback 3) or copy the file to a local disk.
- FAT32 caps a single file at 4 GiB. TimelineReviewer keeps its working store in a file, so a large timeline fails to load once the store hits that limit. The app shows a warning at startup when the drive is FAT32.

Keep evidence on another drive or on the local disk, not on the tool drive. When a file comes from a removable drive, the app copies it into its working folder before indexing it. On a tool drive that doubles the space and the time.

If a file is still being written (a collection in progress, for example), open a finished copy of it instead, so the app indexes a complete file.

## 4. Run it

Copy the AppImage for your CPU type (and, if you want it, `run-linux.sh`) into a folder on the drive. Keep one AppImage per CPU type in that folder. Open a terminal there. The examples use the x86_64 file for version `<version>`. On ARM machines, use the `aarch64` file name.

```sh
chmod +x "TimelineReviewer_<version>_x86_64.AppImage"
"./TimelineReviewer_<version>_x86_64.AppImage"
```

You can add file paths after the command to open them. Quote every path. Drives mount under names like `/media/$USER/<drive name>` on Ubuntu and `/run/media/$USER/<drive name>` on Fedora and similar systems, and a drive name can hold spaces.

In this mode the app keeps its settings, layouts, and temp files in the folder that holds the AppImage. Don't create folders named `<AppImage name>.home` or `<AppImage name>.config` beside it. The AppImage runtime would move your home folder there.

If it won't start, work down these four fallbacks.

### Fallback 1: use a drive format that runs programs

Reformat the tool drive as exFAT or ext4 (section 3). Copy your files off first.

### Fallback 2: remount with execute permission

An administrator may have mounted the drive `noexec`. Remount it:

```sh
sudo mount -o remount,exec "<mount point>"
```

The mount point is `/media/$USER/<drive name>` or `/run/media/$USER/<drive name>`. Run `mount | grep "<drive name>"` first to see the current options. This changes the mount for everyone on the machine until you unplug the drive.

### Fallback 3: run from RAM with the launcher

The launcher copies the AppImage into memory and runs it from there. It still keeps your data on the drive. Because `sh` reads the script as text, this works on a `noexec` or FAT32 drive:

```sh
sh run-linux.sh
sh run-linux.sh "/cases/host01/timeline.plaso"
```

The launcher finds the AppImage for your CPU in its own folder. It copies it to `$XDG_RUNTIME_DIR` (a memory-backed folder under `/run/user/<your id>`). If that is missing, it warns you and uses `/dev/shm`. It sets `TLR_PORTABLE_DIR` to the launcher's folder and deletes the RAM copy when the app exits. Relative file paths resolve against the folder where you typed the command.

The launcher stops with a list of files if the folder holds more than one AppImage for your CPU type. Remove the extras. If the RAM folder is mounted `noexec`, the launcher exits with status 126 and prints "see the fallbacks in LINUX.md (in the release assets): remount with exec, or reformat the drive". Those are fallback 2 and fallback 1 in this guide. The copy uses as much RAM as the AppImage file is large. Check with `free -h` first.

### Fallback 4: no FUSE

The AppImage mounts itself through FUSE. If your system has no `/dev/fuse` or no `fusermount` program, you see: "Cannot mount AppImage, please check your FUSE setup."

**On a host without FUSE, start with `run-linux.sh`.** Run `sh run-linux.sh` (fallback 3). It detects the missing FUSE on its own, unpacks the app into a private folder in memory, and deletes that folder when the app exits. It leaves nothing behind. You can also force this mode with `APPIMAGE_EXTRACT_AND_RUN=1 sh run-linux.sh`. Any value forces it, an empty one included. This also helps when `/tmp` is mounted `noexec`.

**A direct `--appimage-extract-and-run` leaves about 300 MB behind.** The AppImage runtime unpacks the app into `$TMPDIR/appimage_extracted_<md5>` and does not delete that folder when the app exits, even after a clean File > Exit. Delete it yourself (see the command below), or use the launcher.

**Warning: extract-and-run mode in a shared `/tmp`.** The AppImage runtime reuses an existing `appimage_extracted_<hash>` folder in the temp folder when the file sizes inside match. On a shared `/tmp`, another user could plant such a folder and have you run their files. Never run `--appimage-extract-and-run` against a shared `/tmp`. If you run it by hand, point `TMPDIR` at your own memory-backed folder, as the launcher does:

```sh
TLR_HOST_TMPDIR="${TMPDIR:-/tmp}" TMPDIR="${XDG_RUNTIME_DIR:?}" "./TimelineReviewer_<version>_x86_64.AppImage" --appimage-extract-and-run
```

`${XDG_RUNTIME_DIR:?}` stops the command with an error when the variable is unset, instead of passing an empty `TMPDIR`. With it set, the unpacked copy lives in memory under `/run/user/<your id>`. `TLR_HOST_TMPDIR` tells the app where your system's real temp folder is, so a read-only-drive store goes there and not into RAM.

After the app exits, delete the leftover unpacked copy (about 300 MB of RAM until you do, or until a reboot). List the folders first, newest first. Each AppImage gets its own `appimage_extracted_<md5>` folder, and the one from your run is the newest:

```sh
ls -dlt "${XDG_RUNTIME_DIR:?}"/appimage_extracted_*
rm -rf "${XDG_RUNTIME_DIR:?}/appimage_extracted_<md5>"
```

Replace `<md5>` with the characters from the `ls` output, and remove only that one folder. Don't use a wildcard: it would also remove the folders of other AppImages that other users or other runs still need. If you ran the app without the `TMPDIR` setting, the copy is in your temp folder, so use `"${TMPDIR:-/tmp}"` in place of `"${XDG_RUNTIME_DIR:?}"` in both commands.

## 5. What the app writes, and where

The app writes no files under your home folder. Your desktop does write there while the app runs: it caches graphics shaders, saves audio state, and keeps file metadata. Those are the desktop's own services at work, and the app does not write them. The desktop may record file metadata through its own services, so a file you open from the drive can get a metadata entry in `~/.local/share/gvfs-metadata`. The entry holds attributes such as when the file chooser last used the file. It does not hold file contents. If your lab needs a home folder with no changes at all, run the app under a separate, disposable user account.

| What | Where |
| --- | --- |
| Settings and window position | `Settings/` in the folder that holds the AppImage (or the launcher's folder) |
| Layout files | `Layouts/` in the AppImage folder |
| Working store, temp files, evidence copies | `TimelineReviewer-temp/<process id>/` in the AppImage folder. The app deletes it at exit and removes leftovers from crashed runs at the next start. |
| FUSE mount point | `$TMPDIR/.mount_<name>XXXXXX` (`/tmp` when `TMPDIR` is unset), removed when the app exits |
| Unpacked copy, direct extract-and-run mode only | `$TMPDIR/appimage_extracted_<md5>`, about 300 MB. The runtime does **not** remove it when the app exits. Delete it yourself (section 4, fallback 4). The launcher never leaves this folder behind. |
| RAM copy, launcher only (also the unpacked copy when the launcher runs without FUSE) | `$XDG_RUNTIME_DIR/timelinereviewer.XXXXXX`, removed when the launcher exits. When `XDG_RUNTIME_DIR` is missing, the launcher warns and uses `/dev/shm/timelinereviewer.XXXXXX` |

**Read-only drive.** If the folder is read-only (a write-blocked drive, or a read-only mount), the app still runs. It reads any existing `Settings/` and `Layouts/`, keeps your changes in memory, and puts temp files in `$TMPDIR` (or `/tmp`) under `TimelineReviewer-<user id>-<process id>`. The app deletes that folder at exit. A warning appears in the Messages panel. Changes you make aren't saved.

## 6. What the app can't control

Your system records some activity no matter what the app does. Account for these in your notes:

- **Shell history.** The commands you type, including the file paths, may land in your shell's history file.
- **System logs.** The journal and any audit rules can log the FUSE mount, the process start, and the paths touched.
- **Desktop indexers and thumbnailers.** Tracker, Baloo, and file-manager previews may read files on the drive when it mounts or when you browse it.
- **Recent-file lists kept by other programs.** Your file manager and other apps keep their own histories.

For a clean run, use a dedicated examiner account or a live system, and disable indexers before you plug the drive in.

## 7. Display problems

Some graphics drivers fail with WebKitGTK. Signs are a blank or white window, flicker when you resize, a crash on resize, or messages such as `AcceleratedSurfaceDMABuf was unable to construct a complete framebuffer` or `Error 71 (Protocol error) dispatching to Wayland display`.

Try these in order and stop at the first one that works. Set one at a time.

1. On NVIDIA drivers older than 545, turn on kernel mode setting. Add `nvidia-drm.modeset=1` to the kernel command line (or to the `nvidia-drm` module options), then reboot.
2. On NVIDIA, set `__NV_DISABLE_EXPLICIT_SYNC=1`.
3. Set `WEBKIT_DISABLE_DMABUF_RENDERER=1`.
4. Set `WEBKIT_DISABLE_COMPOSITING_MODE=1`.

```sh
__NV_DISABLE_EXPLICIT_SYNC=1 "./TimelineReviewer_<version>_x86_64.AppImage"
WEBKIT_DISABLE_DMABUF_RENDERER=1 "./TimelineReviewer_<version>_x86_64.AppImage"
WEBKIT_DISABLE_COMPOSITING_MODE=1 "./TimelineReviewer_<version>_x86_64.AppImage"
```

With the launcher, put the variable before `sh`: `WEBKIT_DISABLE_DMABUF_RENDERER=1 sh run-linux.sh`.

Don't set these by default. They slow rendering on systems that don't need them.

Virtual machines without 3D acceleration draw in software. The app works there, with slower scrolling. Fonts come from your system. If Consolas or Tahoma is missing, the app falls back to another font.

## 8. Exit cleanly

Don't remove the tool drive while the app is open. Start the app with `run-linux.sh` when you can: it keeps running and shows errors if the drive drops, where a direct start from the drive ends the app.

Close the app with **File > Exit**, or close the window. Don't kill the process with `kill -9`, the Task Manager equivalent, or by pulling the drive.

A clean exit removes the FUSE mount, the temp folder on the drive, and the launcher's RAM copy (the launcher's unpacked copy included). `kill -9`, a power loss, or pulling the drive leaves the mount and the temp folders behind. A direct `--appimage-extract-and-run` always leaves its unpacked copy, even after a clean exit (section 4, fallback 4). The app removes old temp folders on the drive at its next start. To clean up a stale mount by hand:

```sh
if command -v fusermount3 >/dev/null 2>&1; then um=fusermount3; else um=fusermount; fi
for m in "${TMPDIR:-/tmp}"/.mount_Timeli*; do [ "$m" != "${TMPDIR:-/tmp}/.mount_Timeli*" ] && "$um" -u "$m"; done
```

If the launcher itself was killed with `kill -9` (a trap can't catch that), its RAM copy stays behind in `$XDG_RUNTIME_DIR/timelinereviewer.XXXXXX` (or `/dev/shm/timelinereviewer.XXXXXX` when `XDG_RUNTIME_DIR` was missing). Make sure no TimelineReviewer process is running, then delete the leftover folders:

```sh
rm -rf "${XDG_RUNTIME_DIR:?}"/timelinereviewer.*
```

Then eject the drive from your file manager before you unplug it.
