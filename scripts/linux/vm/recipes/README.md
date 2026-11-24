# Install recipes for the best-effort distros (AC-3.2)

These folders hold install recipes for Debian 12, Kali, and SIFT. They are new files. Nothing in the kit reads them yet: `fetch-iso.sh`, `install-base.sh`, `lib.sh`, `run-vm.sh`, and `guest/prep.sh` are unchanged and still Ubuntu-only. Each README ends with the edits that would wire its recipe in.

| Folder | Distro | Architectures | Installer | Desktop |
| --- | --- | --- | --- | --- |
| `debian12/` | Debian 12 (bookworm) | aarch64, x86_64 | Debian installer, preseed | GNOME (GDM3) |
| `kali/` | Kali Linux, current rolling | aarch64, x86_64 | Debian installer, preseed | Xfce (LightDM) |
| `sift/` | SANS SIFT Workstation on Ubuntu 22.04 | x86_64 only | Ubuntu 22.04 base, then `sift-cli` | GNOME (from the Ubuntu base) |

Everything was written from the distros' published install methods and the kit's current scripts. No ISO was downloaded and no VM was run. Every value written from memory carries an inline `UNVERIFIED:` marker where it appears. `PINS.env` lists the pins and `check-pins.sh` exits 1 while any is still UNVERIFIED. Anything that wires a recipe in must run `check-pins.sh` first and stop on failure. The first real install must replace each one.
