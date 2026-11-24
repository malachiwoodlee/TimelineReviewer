# Releasing TimelineReviewer

The maintainer makes a release by hand on their Mac. `scripts/release.sh` builds the macOS app, signs it with a Developer ID certificate, makes a DMG, notarizes it through Apple's `notarytool`, and staples the ticket. The Linux AppImages are built and signed separately (see "Linux release" below). The maintainer uploads every asset to the GitHub Release with `gh`. No hosted pipeline is part of the release steps.

## The Mac release, step by step

Check the tree first: `<version>` in `src-tauri/tauri.conf.json` is the version you mean to ship (the release tag is `v<version>`; a suffix such as `v0.1.0-rc1` marks a pre-release), and the check gate passes:

```
cargo xtask check-registry
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
pnpm -C ui typecheck
pnpm -C ui test
```

Then build, sign, notarize, and staple. The build is universal (arm64 and x86_64), so it needs the rustup toolchain from `rust-toolchain.toml` with both macOS targets, not a Homebrew-installed Rust. rustup keeps its tools in `~/.cargo/bin` and may not be on your `PATH`. Put it first, and use a separate `CARGO_TARGET_DIR` so the rustup build never shares `target/` with a Homebrew-compiler build:

```
pnpm install --frozen-lockfile
PATH="$HOME/.cargo/bin:$PATH" CARGO_TARGET_DIR="$HOME/Library/Caches/TimelineReviewer-dev/target-rustup" \
  APPLE_SIGNING_IDENTITY="Developer ID Application: <name> (<team id>)" \
  APPLE_API_ISSUER="<issuer id>" APPLE_API_KEY="<key id>" APPLE_API_KEY_PATH="<path to the .p8 file>" \
  TLR_RELEASE_OK=1 scripts/release.sh
```

Read the secrets from your password manager at the moment you need them. Never write an account reference, a vault name, or a secret into this repository.

The DMG and its `.sha256` land in `~/Library/Caches/TimelineReviewer-dev/release-out` (override with `TLR_OUT_DIR`). When the signing and notarization variables are present, the script notarizes the DMG with `xcrun notarytool submit --wait`, staples the ticket with `xcrun stapler staple`, and validates it with `xcrun stapler validate`.

Upload the Mac assets to the GitHub Release (see "Upload" in the Linux section for the full command with the Linux assets):

```
gh release upload "v<version>" --repo "<owner>/<repo>" --clobber \
  "$HOME/Library/Caches/TimelineReviewer-dev/release-out/TimelineReviewer_<version>_universal.dmg" \
  "$HOME/Library/Caches/TimelineReviewer-dev/release-out/TimelineReviewer_<version>_universal.dmg.sha256"
```

The name ends in `_universal` for a universal build and `_aarch64` for an arm64-only build. Check the file name in the output folder first. Create the release with `gh release create "v<version>"` when it does not exist yet.

## Signing and notarization

`scripts/release.sh` signs the whole bundle itself. Tauri's own signing step is switched off for the build (the script removes every `APPLE_*` variable from Tauri's environment), because Tauri leaves only a linker signature, and `codesign --verify --deep` then fails with "code has no resources but signature indicates they must be present".

| Credentials present | Result |
| --- | --- |
| None | Ad-hoc signature (`codesign --force --deep -s -`), for a local test build only. The seal check passes and the app runs, but Gatekeeper blocks a plain open on another Mac. Never upload this DMG as a release. |
| Developer ID certificate or identity | Developer ID signature with the hardened runtime and a secure timestamp. The DMG is signed too. Not notarized. |
| Developer ID plus `APPLE_API_*` or `APPLE_ID` credentials | Signed, notarized by Apple, and the ticket stapled to the DMG. Opens with an ordinary click in Finder. |
| Notarization variables without a Developer ID identity | The script stops: notarization needs one. |

With any credentials, the script fails unless `codesign --verify --deep --strict` passes on the signed app, and again on the app inside the mounted DMG.

To read an existing app without changing it: `scripts/release.sh --inspect path/to/TimelineReviewer.app` prints the signature and runs the seal check.

## Architecture

The script builds `universal-apple-darwin` when the x86_64 Rust standard library is installed, and `aarch64-apple-darwin` (arm64 only) otherwise. It prints which one it chose. A rustup toolchain with both targets from `rust-toolchain.toml` gives a universal build. A Homebrew-installed Rust has only the host target, so a build there is arm64 only. Set `TLR_TARGET` to force a choice. A release ships the universal build.

## Disk and cleanup

The build needs about 8 GB of free disk plus headroom, which `cargo xtask disk-check` enforces. `cargo xtask clean-heavy` runs at the end of a local run and removes the build directories, so copy nothing from `target/`.

## Registry check

`cargo xtask check-registry` requires the public npm registry by default. Set `TLR_REQUIRED_REGISTRY` to a mirror's URL to require that registry instead; the check then also fails any file that names the public one. No file in the repository may hold an auth token.

## Licenses

`LICENSE`, `THIRD-PARTY-NOTICES.md`, and the files under `licenses/` are static files. They ship in the app at `Contents/Resources/Licenses/`. Update `THIRD-PARTY-NOTICES.md` by hand when a dependency changes.

## Linux release (AppImages)

The Linux release is built and published by hand from a Mac. No hosted pipeline builds it. Each release ships two AppImages (x86_64 and aarch64), a launcher, the examiner guide, the public signing key, and a signed hash list. The order follows decision L-D5 in the Linux spec: the signed Mac DMG exists locally, both AppImages pass the VM checks, one signed commit, the push, then the upload.

Needs: Docker Desktop (with at least 7 GiB of memory, so the build gets 3 jobs), the toolchain from the Mac build, `gpg`, `gh`, and the 1Password CLI (`op`) for signing. Each architecture needs about 14 GB free, and `cargo xtask disk-check` enforces it.

### 1. Build both AppImages

Build into a dated folder, so one release's files never mix with an older build's. Check the plan first, then build:

```
BUILD="$HOME/Library/Caches/TimelineReviewer-dev/release-out/linux/<date>"
TLR_OUT_DIR="$BUILD" scripts/release-linux.sh --dry-run
TLR_OUT_DIR="$BUILD" TLR_RELEASE_OK=1 scripts/release-linux.sh --release
```

Write `$BUILD/BUILD-RECORD.txt` from the two `artifact:` lines the build prints in its manifests (format in step 3), and review it against the VM-tested AppImages.

`--release` builds `ui/dist` itself, builds both architectures one after the other under a single `cargo xtask heavy` lock, and deletes each architecture's build volumes afterward. It fails when a pinned tool hash, the runtime signature, or the recorded package list (`scripts/linux/dpkg-<arch>.txt`) differs. Run with `--update-manifest` (and without `--release`) only to accept a reviewed package-list change on purpose.

The AppImages land in `$BUILD/<arch>/` (`TLR_OUT_DIR` sets the folder; without it the default is `~/Library/Caches/TimelineReviewer-dev/release-out/linux/<arch>/`) as `TimelineReviewer_<version>_<arch>.AppImage`, each with a `.sha256` file. The folder also holds `manifest-<version>.txt`, which records the base image, tool hashes, package counts, and the build inputs.

### 2. Run the static checks

`scripts/release-linux.sh` runs `scripts/linux/audit-appimage.sh` on each AppImage right after the build. A failed audit stops the run before the checksum and manifest are written. You can also run it by hand on any AppImage (it starts the matching `tlr-linux-build:<arch>` image under `cargo xtask heavy`):

```
scripts/linux/audit-appimage.sh "<path>/TimelineReviewer_<version>_<arch>.AppImage"
```

It runs every check even after a failure, prints one `ok` or `FAIL` line per check, and exits non-zero when any check fails:

- The file is at most 150 MB (AC-2.2).
- `--appimage-version` reports the pinned runtime (type2 `dd6cebe`). The embedded runtime equals the pinned one apart from its 16-byte digest field, the pinned runtime's hash equals `pins.env`, and the runtime has no `NEEDED` entries (AC-2.1).
- No excluded library ships inside (libGL, libEGL, libstdc++, fontconfig, and the rest of the list), and there is no `gstreamer-1.0` plugin folder, libxdo, or appindicator library (AC-2.3).
- The highest `GLIBC_` any ELF needs is 2.35 or lower, and the highest `GLIBCXX_` is 3.4.30 or lower (AC-2.4). Rocky 9 and RHEL 9 are out because of these numbers. If a build asks for more, stop and raise it.
- The bundled `.so` list equals `scripts/linux/expected-libs.txt`. An addition or removal fails. After a reviewed change (a new base image or a new dependency), refresh the list with `scripts/linux/audit-appimage.sh --update-expected <AppImage>` and commit it.
- No `/Users/` string, and not the build host's home path, appears in any file.
- The desktop file fields and the four hicolor icons are the ones the app ships.

The VM checks (spec R3 to R5, matrix in the spec) pass before you go on.

### 3. Assemble the release assets and write SHA256SUMS

Stage from the dated build folder you tested, and bind the stage to that build with its record. The record is `BUILD-RECORD.txt` in that folder. It holds one line per architecture in this form (the combined `manifest-<version>.txt` from the build also works):

```text
aarch64: TimelineReviewer_<version>_aarch64.AppImage sha256=<64 hex digits> bytes=<n>
x86_64:  TimelineReviewer_<version>_x86_64.AppImage sha256=<64 hex digits> bytes=<n>
```

```
BUILD="$HOME/Library/Caches/TimelineReviewer-dev/release-out/linux/<date>"
TLR_OUT_DIR="$BUILD" scripts/release-linux.sh --stage --build-record "$BUILD/BUILD-RECORD.txt"
```

This runs no build. The step refuses unless both AppImages hash to the values in the record, so an older build in a default folder cannot slip in. It also refuses while `docs/LINUX.md` still holds an `UNPROVEN` or `TODO(` marker. It copies the assets into `$BUILD/assets-<version>/` (override with `--stage-dir`; a relative path resolves against the folder you ran the script from). The staging folder must not exist yet, or must hold the `.tlr-stage` marker that an earlier run wrote. The script never deletes any other folder. It rebuilds a marked folder from scratch on every run, and writes `SHA256SUMS` over the five assets, then checks it:

| Asset | Source |
| --- | --- |
| `TimelineReviewer_<version>_x86_64.AppImage` | the build output |
| `TimelineReviewer_<version>_aarch64.AppImage` | the build output |
| `run-linux.sh` | `scripts/linux/launcher/run-linux.sh` |
| `LINUX.md` | `docs/LINUX.md` |
| `release-signing-key.asc` | `docs/release-signing-key.asc` |

The folder also gets each AppImage's `.sha256` file. `SHA256SUMS` lists the five assets and does not list the `.sha256` files, itself, or the signature. The step stops when a build's `.sha256` no longer matches its AppImage.

### 4. Sign SHA256SUMS

The project key is ed25519, sign-only, and expires on 2028-11-20. Its fingerprint:

```text
3089 8F73 8EA0 45E5 71A8  9BFC 7152 12FF 7E2A 7222
```

The secret key lives in your local `gpg` keyring. The passphrase lives in 1Password and goes straight from `op read` into `gpg`. It never touches a file, a variable, or a command line. 1Password asks for Touch ID.

```
export TLR_SIGN_OP_REF='op://<vault>/<item>/password'   # the 1Password reference of the passphrase
TLR_OUT_DIR="$BUILD" scripts/release-linux.sh --sign --build-record "$BUILD/BUILD-RECORD.txt"
```

`--sign` stops with a message when `TLR_SIGN_OP_REF` is not set. The script has no default, so no vault name lives in the repository. `--sign` does everything `--stage` does, then signs. It writes the signature to a temporary name and verifies it with `gpgv` against a keyring built only from the staged `release-signing-key.asc`. That file must hold exactly one key with the project fingerprint above, and the signature must come from that key. The script prints the fingerprint and moves the signature to `SHA256SUMS.asc` only when both checks pass. When the script exits, it clears gpg-agent's passphrase cache (`gpgconf --reload gpg-agent`), so a later run cannot sign on a passphrase that is still cached. The command it runs for the signature step is:

```
op read "$TLR_SIGN_OP_REF" \
  | gpg --batch --pinentry-mode loopback --passphrase-fd 0 --armor --detach-sign \
      -u 30898F738EA045E571A89BFC715212FF7E2A7222 -o SHA256SUMS.asc SHA256SUMS
```

Setting `TLR_SIGN_FPR` switches the script into a test-only mode that signs with some other key. It prints a TEST MODE banner, ends the staging folder's name in `-TEST-ONLY`, and writes a `TEST-ONLY.txt` file into it. Use it only to exercise the script. Never upload anything from such a folder.

A plain `--stage` never signs. Sign only after the final `LINUX.md` and `run-linux.sh` are in the tree, because any change to an asset changes its hash and breaks the signature. Rerun `--sign` after any such change.

### 5. Check the signed set the way an examiner does

The first full run of this flow inside a Linux VM (bead tle-ry9.14) uses a TEST-MODE set: stage and sign with a throwaway key (`TLR_SIGN_FPR`), and give the VM that throwaway public key in place of `release-signing-key.asc`. The real signing with the project key happens afterward, once the `UNPROVEN` marker is out of `docs/LINUX.md` and every VM proof has passed. Then check the real set as follows.

Copy the staged folder somewhere clean (or use a second machine) and run the verify flow from section 1 of `docs/LINUX.md`:

```
gpg --show-keys --with-fingerprint release-signing-key.asc
gpg --import release-signing-key.asc
gpg --verify SHA256SUMS.asc SHA256SUMS
sha256sum -c --ignore-missing SHA256SUMS | grep -F "TimelineReviewer_<version>_<arch>.AppImage: OK"
```

The first command must show the fingerprint above and one key. The `gpg --verify` output must say "Good signature" and `using EDDSA key 3089…7222` (all 40 characters). The last line must print the AppImage's own `OK` line. `--ignore-missing` skips any file it cannot find, so a renamed AppImage (a browser may add " (1)") passes with no check at all unless you require that line. On macOS, use `shasum -a 256 -c --ignore-missing SHA256SUMS` for the last command. Run the full flow inside a Linux VM on the downloaded copy before you announce the release (AC-8.2).

### 6. Upload with gh

After the verifier and auditor approve and the push is done, upload to the GitHub Release for the tag. The repository is the personal GitHub repository, so name it with `--repo`:

```
REL="$HOME/Library/Caches/TimelineReviewer-dev/release-out"
cd "$BUILD/assets-<version>"
gh release upload "v<version>" --repo "<owner>/<repo>" --clobber \
  "$REL/TimelineReviewer_<version>_universal.dmg" "$REL/TimelineReviewer_<version>_universal.dmg.sha256" \
  TimelineReviewer_<version>_x86_64.AppImage TimelineReviewer_<version>_x86_64.AppImage.sha256 \
  TimelineReviewer_<version>_aarch64.AppImage TimelineReviewer_<version>_aarch64.AppImage.sha256 \
  SHA256SUMS SHA256SUMS.asc run-linux.sh LINUX.md release-signing-key.asc
```

The DMG and its `.sha256` come from the Mac steps above. The staged folder holds the Linux assets. Create the release first with `gh release create` if the Mac upload has not already made it. `--clobber` lets you rerun the command to replace files. After the upload, download the assets from the release page and run the check in step 5 once more against the downloaded copies.

The release notes list the supported systems from `docs/LINUX.md` section 2 and say that Rocky 9 and RHEL 9 are not supported.

## Known limits

- `.cargo/config.toml` sets no target directory. Builds go to `target/` unless `CARGO_TARGET_DIR` is set. Set it to a separate folder for a rustup build, as in the Mac steps above.
- The Mac build uses the macOS SDK of the Xcode installed on the maintainer's machine.
