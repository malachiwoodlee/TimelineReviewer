#!/usr/bin/env bash
# Runs in the build container after `cargo tauri build` (mounted by scripts/release-linux.sh).
# Re-hashes the bundler's tool cache against scripts/linux/pins.env, and fails on any file the
# pins don't name. The bundler patches 3 bytes of linuxdeploy at offset 8 (a `dd` call that
# hides it from AppImage integration tools); this zeroes those bytes in a temp copy first.
set -euo pipefail

# shellcheck disable=SC1091  # mounted into the container at run time, not present beside this file
. /opt/tle-config/pins.env
A="$(uname -m)"
CACHE="${XDG_CACHE_HOME:?}/tauri"
LD="linuxdeploy-$LINUXDEPLOY_COMMIT-$A.AppImage"
fail() { echo "verify-tools: FAIL: $*" >&2; exit 1; }
var() { eval "printf '%s' \"\${$1:-}\""; }

# Only these files may exist: the three pinned downloads, plus the two plugin scripts the bundler
# writes from its own embedded copies (pinned by hash of the crate's files).
EXPECTED="$(printf '%s\n' "AppRun-$A" "$LD" linuxdeploy-plugin-appimage.AppImage \
  linuxdeploy-plugin-gstreamer.sh linuxdeploy-plugin-gtk.sh | sort)"
ACTUAL="$(find "$CACHE" -mindepth 1 -maxdepth 1 -printf '%f\n' | sort)"
[ "$ACTUAL" = "$EXPECTED" ] || fail "tool cache holds unexpected files: $(printf '%s' "$ACTUAL" | tr '\n' ' ')"
# Nothing may land in a project-local tools dir (useLocalToolsDir is false).
if [ -d /target/.tauri ] && [ -n "$(find /target/.tauri -mindepth 1 -print -quit)" ]; then fail "files appeared in /target/.tauri"; fi

check() { # file, pin
  local got; got="$(sha256sum "$1" | cut -d' ' -f1)"
  [ "$got" = "$2" ] || fail "$(basename "$1") hash $got is not the pin $2"
}
check "$CACHE/AppRun-$A" "$(var "APPRUN_SHA256_$A")"
# The plugin's magic bytes may be zeroed by build-inner.sh (Rosetta); hash a copy with them restored.
T="$(mktemp)"
cp "$CACHE/linuxdeploy-plugin-appimage.AppImage" "$T"
printf 'AI\002' | dd of="$T" bs=1 seek=8 conv=notrunc 2>/dev/null
check "$T" "$(var "LDAI_PLUGIN_SHA256_$A")"
rm -f "$T"
T="$(mktemp)"
cp "$CACHE/$LD" "$T"
printf '\0\0\0' | dd of="$T" bs=1 seek=8 conv=notrunc 2>/dev/null
check "$T" "$(var "LINUXDEPLOY_NORM_SHA256_$A")"
rm -f "$T"
check "$CACHE/linuxdeploy-plugin-gtk.sh" "$LDPLUGIN_GTK_SHA256"
check "$CACHE/linuxdeploy-plugin-gstreamer.sh" "$LDPLUGIN_GSTREAMER_SHA256"
# The pinned type2 runtime that linuxdeploy-plugin-appimage uses (LDAI_RUNTIME_FILE).
check "/opt/appimage/runtime-$A" "$(var "RUNTIME_SHA256_$A")"
# linuxdeploy also picks up any linuxdeploy-plugin-* it finds on PATH; none may be there.
IFS=: read -ra PATH_DIRS <<< "$PATH"
for d in "${PATH_DIRS[@]}"; do
  [ -d "$d" ] || continue
  if [ -n "$(find "$d" -maxdepth 1 -name 'linuxdeploy-plugin-*' -print -quit)" ]; then
    fail "a linuxdeploy plugin is on PATH in $d"
  fi
done
echo "verify-tools: ok"
