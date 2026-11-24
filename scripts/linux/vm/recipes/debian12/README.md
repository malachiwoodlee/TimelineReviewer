# Debian 12 base image

Status: written, not run, not wired into the kit (tle-ry9.45).

## ISO and signed checksums

- ISO: the network-install image, `debian-12.<point>.0-<arch>-netinst.iso`, where `<arch>` is `arm64` or `amd64`. Pick the newest 12.x point release from the directory listing. The netinst image needs network during install; QEMU user networking supplies it.
- Checksums: `SHA256SUMS` and the detached signature `SHA256SUMS.sign` beside the ISO:
  - arm64: <https://cdimage.debian.org/debian-cd/current/arm64/iso-cd/>
  - amd64: <https://cdimage.debian.org/debian-cd/current/amd64/iso-cd/>
  - Older point releases move to <https://cdimage.debian.org/cdimage/archive/>.
- The Debian CD signing key fingerprint is published at <https://www.debian.org/CD/verify>. UNVERIFIED: a fingerprint written from memory, `DF9B 9C49 EAA9 2984 3258  9D76 DA87 E80D 6294 BE9B`, never checked against that page. Do not pin it. Read the fingerprint from the page and set `DEBIAN_CD_KEY_FPR` in `PINS.env`. A wired-in `fetch-iso.sh` would pin it the way the Ubuntu script pins `843938DF...`.

## Boot method (QEMU)

`install-base.sh` boots the ISO's own kernel and initrd with a custom command line. The Debian installer works the same way:

1. Extract the kernel and initrd from the ISO with `bsdtar`:
   - arm64: `install.a64/vmlinuz` and `install.a64/initrd.gz` (UNVERIFIED: paths from memory)
   - amd64: `install.amd/vmlinuz` and `install.amd/initrd.gz` (UNVERIFIED: paths from memory)
   List the ISO with `bsdtar -tf` and use the names it shows.
2. Fill `preseed.cfg.tmpl` (replace `@SSH_PUBKEY@`) into `preseed.cfg`.
3. Add the preseed to the initrd by appending a gzip-compressed cpio archive that holds `preseed.cfg` at its root. The installer finds `/preseed.cfg` in the initrd on its own. Pass the two files to QEMU as `-kernel` and `-initrd`, with the original initrd and the extra archive joined into one file.
4. Kernel command line: `auto=true priority=critical console=ttyAMA0 console=ttyS0` (arm64 uses `ttyAMA0`; amd64 needs `console=ttyS0` only). `auto=true priority=critical` suppresses every question the preseed does not answer.
5. Machine, firmware, disk, and network arguments come from `arch_setup` in `lib.sh` unchanged: aarch64 uses `-accel hvf` and edk2 firmware, x86_64 uses `-machine q35 -accel tcg`. Attach the ISO as the CD, as `install-base.sh` does. The preseed ends with `poweroff`, so keep `-no-reboot`.

The x86_64 guest runs under TCG and is slow. Allow far more than the 120-minute install limit's usual use, and keep `TLR_VM_INSTALL_MAX_MIN` in mind.

## Desktop and session

GNOME on GDM3, as Ubuntu uses. Debian 12's GNOME defaults to Wayland, so both the Xorg and Wayland passes apply. The preseed selects the `gnome-desktop` task and `ssh-server`, creates `tester` with passwordless sudo and the kit's ssh key, turns on GDM autologin, and switches off the screen lock and apt timers.

## What pass.sh and prep.sh assume, and what changes

| Assumption in the kit | Debian 12 |
| --- | --- |
| User `tester`, ssh key login, passwordless sudo | Kept: the preseed's `late_command` sets all three. |
| `apt-get`, `dpkg-query` for the clean-host diff | Works as is. |
| `xdotool` (Xorg pass) and `ydotool` (Wayland pass) installed by `prep.sh` | Both are in Debian 12. UNVERIFIED: the ydotool version. `gui.sh` handles 0.1.8 (no daemon) and 1.x (`ydotoold`). |
| GDM config at `/etc/gdm3/custom.conf` (`prep.sh` edits it for Xorg) | **Edit needed.** UNVERIFIED: Debian reads `/etc/gdm3/daemon.conf` (from memory; set `GDM_CONF_DEBIAN` in `PINS.env` after checking a booted guest). The preseed writes that file. `prep.sh` must use `daemon.conf` here, or its `sed` fails under `set -e`. UNVERIFIED: whether Debian 12 also honors `custom.conf`. |
| `update-notifier` autostart file | Not present; `prep.sh` already ignores a failed `mv`. |
| `gnome-shell` process, `gsettings` keys | Present on Debian GNOME; same keys. |
| glibc floor 2.35 | Debian 12 ships glibc 2.36. Passes the floor. |
| 3D, fonts, WebKit | The AppImage bundles WebKitGTK; the host supplies the driver and C++ runtime (libstdc++ from GCC 12, `GLIBCXX_3.4.30`). Meets the floor. |

## Edits that would wire it in

See the list in the bead notes for tle-ry9.45. In short: a distro argument for `fetch-iso.sh` and `install-base.sh`, a Debian key pin, a preseed branch in `install-base.sh`, and a GDM-path variable in `prep.sh`.
