# SIFT Workstation base image

Status: written, not run, not wired into the kit (tle-ry9.45).

SIFT is not an ISO. SANS SIFT is a set of tools that the `sift-cli` installer adds to Ubuntu 22.04. The recipe is therefore two steps: the Ubuntu 22.04 x86_64 base the kit already builds, then the SIFT layer. SIFT is x86_64 only here, and runs under TCG on this Mac.

## Step 1: the Ubuntu base

Build it as before: `install-base.sh x86_64 22.04 <ubuntu-22.04.x-live-server-amd64.iso> --server`, with the ISO fetched by `fetch-iso.sh` (Ubuntu's signed `SHA256SUMS`). The kit already has this base for the x86_64 lane. A SIFT build copies it, so the plain 22.04 base stays untouched.

## Step 2: the SIFT layer

1. **Pin the installer on the host first.** On the sift-cli GitHub release page (<https://github.com/teamdfir/sift-cli/releases>), record the release tag, the SHA-256 of `sift-cli-linux`, and the signature file's key fingerprint. UNVERIFIED: the release asset name, the signing method, and the `install` flags (`--mode`, `--user`) in the script are all from memory of the project. Read the release page, set `SIFT_CLI_TAG`, `SIFT_CLI_ASSET`, `SIFT_CLI_SHA256`, and `SIFT_CLI_SIGNING_FPR` in `PINS.env`, and check the flags against `sift-cli install --help`. The script reads `SIFT_CLI_ASSET` and `SIFT_INSTALL_FLAGS` (for example the `--mode` and `--user` options) from the environment and exits 4 while either says UNVERIFIED. Check the signature on the host and keep the verified hash.
2. Copy the Ubuntu base: `qemu-img convert -O qcow2 ubuntu-22.04-x86_64.qcow2 sift-22.04-x86_64.qcow2` (plus its `.vars.fd`).
3. Boot it with `run-vm.sh` (no pass script, `--keep`), copy `provision-sift.sh` in, and run it over ssh: `provision-sift.sh <tag> <sha256> desktop`. It refuses a different architecture, a different Ubuntu release, or a hash mismatch. The install needs network and takes long under TCG.
4. Shut the guest down cleanly and keep the qcow2 as the SIFT base.

## Desktop and session

GNOME on Ubuntu 22.04, from the base. `sift-cli install --mode=desktop` may change the desktop settings or install extra desktop packages. UNVERIFIED: whether it changes the session type or the display manager; check `loginctl show-session` on the first boot.

## What changes in the test pass

| Assumption in the kit | SIFT |
| --- | --- |
| User `tester`, ssh, sudo, GDM autologin | Kept from the Ubuntu base. |
| Clean-host claim (spec 12.13: base plus only the package list `prep.sh` records) | **Changes.** SIFT adds hundreds of packages and system changes on purpose. The claim becomes "SIFT as installed". Record a `dpkg-query -W` list at the end of the SIFT layer, and report the diff against the plain 22.04 base. |
| `prep.sh` `update-notifier` and GDM edits | Work as on Ubuntu 22.04. |
| WebKitGTK | SIFT may install its own webkit2gtk. The maps check (spec 12.13) must still show the AppImage loads WebKit from `$APPDIR`. |
| Anything SIFT adds under `$HOME` (dotfiles, desktop shortcuts) | The AC-5.2 no-writes-under-`$HOME` snapshot may see SIFT's first-login setup. Run the control pass first and judge only the app-only writes. |
| Wayland pass | Applies if the SIFT desktop keeps GNOME on Wayland. |

## Edits that would wire it in

See the list in the bead notes for tle-ry9.45.
