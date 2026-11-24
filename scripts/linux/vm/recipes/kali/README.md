# Kali Linux base image

Status: written, not run, not wired into the kit (tle-ry9.45).

## ISO and signed checksums

- ISO: the installer image, `kali-linux-<version>-installer-<arch>.iso` (`arm64` or `amd64`). Kali is a rolling release, so each ISO is a point in time. Record its hash in `iso-hashes.txt` and name the version in the test report.
- Checksums: `SHA256SUMS` and the signature `SHA256SUMS.gpg` in <https://cdimage.kali.org/current/>. The signing key is the Kali Linux Archive/Repository key, documented at <https://www.kali.org/docs/introduction/download-official-kali-linux-images/>. UNVERIFIED: no fingerprint is recorded here. Read it from that page and set `KALI_SIGNING_KEY_FPR` in `PINS.env`. Don't trust the key a mirror serves.

## Boot method (QEMU)

Kali's installer is the Debian installer, so the method matches `debian12/README.md`: extract the kernel and initrd from the ISO with `bsdtar`, append a cpio archive that holds `preseed.cfg`, boot with `-kernel` and `-initrd`, and use `auto=true priority=critical console=ttyAMA0 console=ttyS0`. Fill `preseed.cfg.tmpl` first (`@SSH_PUBKEY@`).

- UNVERIFIED: the kernel and initrd paths inside the Kali ISO (`KALI_KERNEL_PATH`, `KALI_INITRD_PATH` in `PINS.env`). The Debian ISOs use `install.a64/` and `install.amd/`; Kali's may differ. List the ISO and use what it holds.
- The preseed points apt at `http.kali.org/kali` and installs `kali-desktop-xfce` and `lightdm` with `openssh-server` and `sudo`. That is a full desktop download. Expect a long install, longer on x86_64 under TCG. UNVERIFIED: the mirror host, the package names `kali-desktop-xfce` and `lightdm`, and whether they give a usable session.
- Machine, firmware, and disk arguments come from `arch_setup` unchanged.

## Desktop and session

Xfce on LightDM. Xfce runs on X11 only, so only the Xorg pass applies: there is no Wayland pass for Kali. The preseed sets LightDM autologin to `tester` with the `xfce` session.

## What pass.sh and prep.sh assume, and what changes

| Assumption in the kit | Kali (Xfce) |
| --- | --- |
| User `tester`, ssh key login, passwordless sudo | Kept: the preseed's `late_command` sets all three. |
| `apt-get`, `dpkg-query` | Works as is (Kali is Debian-based). |
| `xdotool` installed by `prep.sh`; `ydotool` for Wayland | `xdotool` only. Run the Xorg pass. |
| `prep.sh` restarts GDM and edits `/etc/gdm3/custom.conf` | **Edit needed.** Kali uses LightDM. Skip the GDM edit (there is no Wayland to turn off), and restart `lightdm` only if the session needs it. |
| `pgrep -x gnome-shell` after prep, and in `gui.sh` `session_env_import` | **Edit needed.** The session process is `xfce4-session`, not `gnome-shell`. Make the process name a variable. |
| `gsettings` mouse settings (flat accel, no modifier) | **Edit needed.** Xfce has no GNOME schemas. Set pointer acceleration with `xinput` or `xfconf-query`, and verify no window-move modifier steals Alt or Super clicks. |
| `appdrive.sh` click coordinates, Super+Up maximize, dialog positions | **Edit needed.** The coordinates were measured on GNOME. Xfce uses other window borders and a different maximize key. Re-measure, or run the GUI checks as EYES until measured. |
| Screen lock and power settings | The preseed's autostart entry turns off the Xfce screensaver lock. UNVERIFIED: DPMS, Xfce power-manager blanking, and the `xfce` autologin session name; check them on the first boot. |
| glibc floor 2.35 | Kali rolling ships a newer glibc. Passes the floor. |

## Edits that would wire it in

See the list in the bead notes for tle-ry9.45.
