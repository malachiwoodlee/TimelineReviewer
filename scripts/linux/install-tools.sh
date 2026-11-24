#!/usr/bin/env bash
# Runs once inside the build image (Dockerfile). Downloads each pinned tool, checks its SHA-256,
# verifies the type2 runtime's GPG signature, and pre-seeds Tauri's tool cache so the bundler
# never downloads at release time (spec section 4.9). Any mismatch fails the image build.
set -euo pipefail

# shellcheck disable=SC1091  # copied into the image by the Dockerfile, not present beside this file
. /usr/local/share/tle/pins.env

case "$(uname -m)" in
  x86_64) A=x86_64 ;;
  aarch64) A=aarch64 ;;
  *) echo "install-tools: unsupported arch $(uname -m)" >&2; exit 1 ;;
esac

# Tauri's cache is $XDG_CACHE_HOME/tauri (dirs::cache_dir on Linux); the Dockerfile sets XDG_CACHE_HOME.
CACHE="${XDG_CACHE_HOME:?}/tauri"
RT_DIR=/opt/appimage
mkdir -p "$CACHE" "$RT_DIR"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

get() { # url, dest, sha256
  curl -fsSL --retry 3 -o "$2" "$1"
  echo "$3  $2" | sha256sum -c - >/dev/null || { echo "install-tools: SHA-256 mismatch for $1" >&2; exit 1; }
}

TAURI=https://github.com/tauri-apps/binary-releases/releases/download
var() { eval "printf '%s' \"\${$1}\""; }

get "$TAURI/apprun-old/AppRun-$A" "$CACHE/AppRun-$A" "$(var APPRUN_SHA256_$A)"
get "$TAURI/linuxdeploy-$LINUXDEPLOY_COMMIT/linuxdeploy-$A.AppImage" \
  "$CACHE/linuxdeploy-$LINUXDEPLOY_COMMIT-$A.AppImage" "$(var LINUXDEPLOY_SHA256_$A)"
get "https://github.com/linuxdeploy/linuxdeploy-plugin-appimage/releases/download/continuous/linuxdeploy-plugin-appimage-$A.AppImage" \
  "$CACHE/linuxdeploy-plugin-appimage.AppImage" "$(var LDAI_PLUGIN_SHA256_$A)"
chmod 0755 "$CACHE/AppRun-$A" "$CACHE/linuxdeploy-$LINUXDEPLOY_COMMIT-$A.AppImage" "$CACHE/linuxdeploy-plugin-appimage.AppImage"

# type2 runtime: hash, then detached signature against the pinned key.
R=https://github.com/AppImage/type2-runtime/releases/download/$RUNTIME_RELEASE
get "$R/signing-pubkey.asc" "$WORK/signing-pubkey.asc" "$RUNTIME_PUBKEY_SHA256"
get "$R/runtime-$A" "$RT_DIR/runtime-$A" "$(var RUNTIME_SHA256_$A)"
curl -fsSL --retry 3 -o "$WORK/runtime-$A.sig" "$R/runtime-$A.sig"
export GNUPGHOME="$WORK/gnupg"
mkdir -m 700 "$GNUPGHOME"
gpg --batch --quiet --import "$WORK/signing-pubkey.asc"
gpg --batch --status-fd 1 --verify "$WORK/runtime-$A.sig" "$RT_DIR/runtime-$A" 2>/dev/null \
  | grep -q "^\[GNUPG:\] VALIDSIG $RUNTIME_PUBKEY_FPR " \
  || { echo "install-tools: type2 runtime signature check FAILED" >&2; exit 1; }
chmod 0755 "$RT_DIR/runtime-$A"
cp "$WORK/runtime-$A.sig" "$RT_DIR/"
echo "install-tools: $A tools seeded and verified"

# Record what the image holds, for the release manifest.
mkdir -p /opt/manifest
( cd "$CACHE" && sha256sum "AppRun-$A" "linuxdeploy-$LINUXDEPLOY_COMMIT-$A.AppImage" linuxdeploy-plugin-appimage.AppImage
  cd "$RT_DIR" && sha256sum "runtime-$A" ) > /opt/manifest/tools.sha256
