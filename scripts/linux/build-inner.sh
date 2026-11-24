#!/usr/bin/env bash
# Runs inside the build container (mounted by scripts/release-linux.sh).
# Needs: TLR_APP_VERSION, TLR_ARCH (aarch64|x86_64). Copies exactly one AppImage to /out.
set -euo pipefail

: "${TLR_APP_VERSION:?}" "${TLR_ARCH:?}"
case "$TLR_ARCH" in x86_64) BA=amd64 ;; aarch64) BA=aarch64 ;; *) echo "bad arch" >&2; exit 1 ;; esac
STAMP="$(mktemp)"

# Rosetta (x86_64 on an Apple Silicon Docker VM) refuses to exec an ELF whose header carries the
# AppImage magic ("AI\002" at offset 8): linuxdeploy runs the appimage plugin by path and gets
# "Exec format error". The bundler already zeroes those bytes in linuxdeploy; do the same for the
# plugin, in the container's own copy of the tool cache. verify-tools.sh re-adds the magic in a temp
# copy before it hashes the plugin, so the pin still names the upstream file.
if [ "$TLR_ARCH" = x86_64 ]; then
  printf '\0\0\0' | dd of="${XDG_CACHE_HOME:?}/tauri/linuxdeploy-plugin-appimage.AppImage" bs=1 seek=8 conv=notrunc 2>/dev/null
fi

# Cargo flags go after `--`; tauri-cli 2.12.4 rejects a bare --locked.
cargo tauri build --ci --bundles appimage --config /opt/tle-config/tauri.linux.conf.json -- --locked

/opt/tle-config/verify-tools.sh

DIR=/target/release/bundle/appimage
SRC="$DIR/TimelineReviewer_${TLR_APP_VERSION}_${BA}.AppImage"
DST="/out/TimelineReviewer_${TLR_APP_VERSION}_${TLR_ARCH}.AppImage"
# Exactly one file with the exact name, written during this run.
COUNT="$(find "$DIR" -maxdepth 1 -type f -name "TimelineReviewer_${TLR_APP_VERSION}_${BA}.AppImage" -newer "$STAMP" | wc -l | tr -d ' ')"
[ "$COUNT" = 1 ] || { echo "build-inner: expected 1 new AppImage named $(basename "$SRC"), found $COUNT" >&2; ls -l "$DIR" >&2 || true; exit 1; }
rm -f "$DST" "$DST.sha256"
cp "$SRC" "$DST"
ls -l "$DST"
