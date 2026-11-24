#!/usr/bin/env bash
# Release build (SPEC sections 4.2 and 4.4).
#
#   TLR_RELEASE_OK=1 scripts/release.sh      build, sign, verify, make the DMG, notarize when able
#   scripts/release.sh --inspect <app>       read-only: print the signature and run the seal check
#
# Steps, in order. Any failure stops the script; nothing is skipped silently.
#   1. Build the .app with Tauri (no Apple variables in its environment, so Tauri's own partial
#      signing never runs: it leaves only a linker signature, which fails the seal check).
#   2. Sign the whole bundle. Developer ID when APPLE_SIGNING_IDENTITY (or APPLE_CERTIFICATE) is
#      set, else ad-hoc: `codesign --force --deep -s -`.
#   3. FAIL unless `codesign --verify --deep --strict` passes.
#   4. Build the DMG from the signed app, then verify the app inside the mounted DMG.
#   5. Notarize and staple the DMG, only when a Developer ID identity and the APPLE_API_* (or
#      APPLE_ID, APPLE_PASSWORD, APPLE_TEAM_ID) variables exist (SPEC 4.4).
#
# Environment:
#   TLR_RELEASE_OK=1       required for a build: it compiles everything, DuckDB included.
#   TLR_OUT_DIR            where the DMG and its .sha256 end up (clean-heavy deletes the build dirs).
#                          Default: ~/Library/Caches/TimelineReviewer-dev/release-out.
#   TLR_TARGET             universal-apple-darwin or aarch64-apple-darwin. Default: universal when
#                          the x86_64 Rust standard library is installed, else arm64 with a notice.
#   APPLE_SIGNING_IDENTITY Developer ID Application identity name. "-" means ad-hoc.
#   APPLE_CERTIFICATE      base64 .p12 (CI). Imported into a temporary keychain with
#   APPLE_CERTIFICATE_PASSWORD  its password; the identity is read back from it.
#   APPLE_API_ISSUER, APPLE_API_KEY, APPLE_API_KEY_PATH   App Store Connect API key (preferred).
#   APPLE_API_KEY_P8       the .p8 contents, for CI: written to a temporary file that becomes
#                          APPLE_API_KEY_PATH when that is unset.
#   APPLE_ID, APPLE_PASSWORD, APPLE_TEAM_ID               Apple ID alternative (app-specific password).
set -euo pipefail
cd "$(dirname "$0")/.."

APP_NAME="TimelineReviewer"
SIGN_ID=""
KEYCHAIN=""
WORK=""

log() { printf 'release.sh: %s\n' "$*"; }
die() { printf 'release.sh: ERROR: %s\n' "$*" >&2; exit 1; }

cleanup() {
  if [ -n "$KEYCHAIN" ]; then security delete-keychain "$KEYCHAIN" >/dev/null 2>&1 || true; fi
  if [ -n "$WORK" ]; then rm -rf "$WORK"; fi
}
trap cleanup EXIT

# pnpm lives in the dev tools folder when it is not on PATH (offline setups; same as e2e.sh).
TOOLS_BIN="${TLE_TOOLS_BIN:-$HOME/Library/Caches/TimelineReviewer-dev/tools/node_modules/.bin}"
if ! command -v pnpm >/dev/null 2>&1 && [ -x "$TOOLS_BIN/pnpm" ]; then
  export PATH="$TOOLS_BIN:$PATH"
fi

# The seal check every path must pass : resources listed in the signature must exist
# and match, for the app and everything nested in it.
verify_app() {
  local app="$1"
  log "codesign --verify --deep --strict $app"
  codesign --verify --deep --strict --verbose=2 "$app" \
    || die "codesign --verify --deep --strict failed for $app"
}

describe_app() {
  local app="$1"
  codesign -dv --verbose=2 "$app" 2>&1 | sed 's/^/  /' || true
}

if [ "${1:-}" = "--inspect" ]; then
  app="${2:-}"
  [ -d "$app" ] || die "usage: release.sh --inspect <path/to/App.app>"
  log "inspect only (read-only; nothing is signed or changed)"
  describe_app "$app"
  verify_app "$app"
  log "seal check passed"
  exit 0
fi

if [ -z "${TLR_RELEASE_OK:-}" ]; then
  echo "release.sh: builds the release app; set TLR_RELEASE_OK=1 to run it (or use --inspect <app>)" >&2
  exit 1
fi
[ "$(uname -s)" = "Darwin" ] || die "release builds run on macOS"
for tool in codesign hdiutil ditto python3 shasum; do
  command -v "$tool" >/dev/null 2>&1 || die "missing tool: $tool"
done
command -v pnpm >/dev/null 2>&1 || die "pnpm not found"

# --- Target ------------------------------------------------------------------------------
x86_std_installed() {
  local dir
  dir="$(rustc --print target-libdir --target x86_64-apple-darwin 2>/dev/null)" || return 1
  [ -d "$dir" ] && [ -n "$(ls "$dir"/libstd-*.rlib "$dir"/libstd-*.dylib 2>/dev/null | head -n 1)" ]
}
TARGET="${TLR_TARGET:-}"
if [ -z "$TARGET" ]; then
  if x86_std_installed; then
    TARGET="universal-apple-darwin"
  else
    TARGET="aarch64-apple-darwin"
    log "NOTICE: the x86_64 Rust standard library is not installed, so this build is arm64 only (rust-toolchain.toml lists both targets; use rustup, not a Homebrew rust)"
  fi
fi
case "$TARGET" in
  universal-apple-darwin) ARCH_LABEL="universal" ;;
  aarch64-apple-darwin) ARCH_LABEL="aarch64" ;;
  *) die "unsupported TLR_TARGET: $TARGET" ;;
esac
log "target: $TARGET"

VERSION="$(python3 -I -c 'import json;print(json.load(open("src-tauri/tauri.conf.json"))["version"])')"
TARGET_DIR="${CARGO_TARGET_DIR:-$(cargo metadata --format-version 1 --no-deps --offline | python3 -I -c 'import json,sys;print(json.load(sys.stdin)["target_directory"])')}"
BUNDLE_DIR="$TARGET_DIR/$TARGET/release/bundle"
APP="$BUNDLE_DIR/macos/$APP_NAME.app"
DMG_DIR="$BUNDLE_DIR/dmg"
DMG="$DMG_DIR/${APP_NAME}_${VERSION}_${ARCH_LABEL}.dmg"

# --- Signing identity --------------------------------------------------------------------
import_certificate() {
  WORK="$(mktemp -d)"
  KEYCHAIN="$WORK/release.keychain-db"
  local pw
  pw="$(uuidgen)"
  security create-keychain -p "$pw" "$KEYCHAIN"
  security set-keychain-settings -lut 21600 "$KEYCHAIN"
  security unlock-keychain -p "$pw" "$KEYCHAIN"
  printf '%s' "$APPLE_CERTIFICATE" | base64 -D > "$WORK/cert.p12"
  security import "$WORK/cert.p12" -k "$KEYCHAIN" -P "${APPLE_CERTIFICATE_PASSWORD:-}" \
    -T /usr/bin/codesign -T /usr/bin/security >/dev/null
  rm -f "$WORK/cert.p12"
  security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$pw" "$KEYCHAIN" >/dev/null
  # shellcheck disable=SC2046
  security list-keychains -d user -s "$KEYCHAIN" $(security list-keychains -d user | tr -d '"')
  SIGN_ID="$(security find-identity -v -p codesigning "$KEYCHAIN" | awk -F'"' '/Developer ID Application/ {print $2; exit}')"
  [ -n "$SIGN_ID" ] || die "APPLE_CERTIFICATE holds no Developer ID Application identity"
}

if [ -n "${APPLE_CERTIFICATE:-}" ] && [ -z "${APPLE_SIGNING_IDENTITY:-}" ]; then
  log "importing APPLE_CERTIFICATE into a temporary keychain"
  import_certificate
elif [ -n "${APPLE_SIGNING_IDENTITY:-}" ] && [ "${APPLE_SIGNING_IDENTITY}" != "-" ]; then
  SIGN_ID="$APPLE_SIGNING_IDENTITY"
fi
if [ -n "$SIGN_ID" ]; then
  log "signing with Developer ID: $SIGN_ID"
else
  log "no Developer ID configured; signing ad-hoc (Gatekeeper will block a plain open)"
fi

# --- Notarization credentials (SPEC 4.4) ---------------------------------------------------
if [ -n "${APPLE_API_KEY_P8:-}" ] && [ -z "${APPLE_API_KEY_PATH:-}" ]; then
  WORK="${WORK:-$(mktemp -d)}"
  ( umask 077; printf '%s\n' "$APPLE_API_KEY_P8" > "$WORK/AuthKey.p8" )
  export APPLE_API_KEY_PATH="$WORK/AuthKey.p8"
fi
NOTARY_MODE=""
if [ -n "${APPLE_API_ISSUER:-}" ] && [ -n "${APPLE_API_KEY:-}" ] && [ -n "${APPLE_API_KEY_PATH:-}" ]; then
  NOTARY_MODE="api"
elif [ -n "${APPLE_ID:-}" ] && [ -n "${APPLE_PASSWORD:-}" ] && [ -n "${APPLE_TEAM_ID:-}" ]; then
  NOTARY_MODE="appleid"
fi
if [ -n "$NOTARY_MODE" ] && [ -z "$SIGN_ID" ]; then
  die "notarization variables are set but there is no Developer ID identity to sign with"
fi
if [ -n "$NOTARY_MODE" ]; then
  log "notarization: on (${NOTARY_MODE})"
else
  log "notarization: off (no APPLE_API_* or APPLE_ID credentials in the environment)"
fi

# --- 1. Build the app ----------------------------------------------------------------------
cargo xtask disk-check --need 8
log "building the app (heavy lock held)"
cargo xtask heavy -- env -u APPLE_SIGNING_IDENTITY -u APPLE_CERTIFICATE -u APPLE_CERTIFICATE_PASSWORD -u APPLE_API_ISSUER -u APPLE_API_KEY -u APPLE_API_KEY_PATH -u APPLE_ID -u APPLE_PASSWORD -u APPLE_TEAM_ID pnpm tauri build --target "$TARGET" --bundles app
[ -d "$APP" ] || die "the build left no app at $APP"

# --- 2 and 3. Sign the whole bundle, then gate on the seal check ------------------------------
if [ -n "$SIGN_ID" ]; then
  codesign --force --deep --options runtime --timestamp --sign "$SIGN_ID" "$APP"
else
  codesign --force --deep --sign - "$APP"
fi
describe_app "$APP"
verify_app "$APP"
if [ -n "$SIGN_ID" ]; then
  # Gatekeeper's view of a Developer ID app. A not-yet-notarized app is rejected here; that is
  # reported, not fatal, because notarization comes after the DMG.
  spctl --assess --type execute --verbose=2 "$APP" 2>&1 | sed 's/^/  spctl: /' || true
fi

# --- 4. DMG from the signed app --------------------------------------------------------------
WORK="${WORK:-$(mktemp -d)}"
STAGE="$WORK/stage"
mkdir -p "$STAGE" "$DMG_DIR"
ditto "$APP" "$STAGE/$APP_NAME.app"
ln -s /Applications "$STAGE/Applications"
rm -f "$DMG"
hdiutil create -volname "$APP_NAME $VERSION" -srcfolder "$STAGE" -fs HFS+ -format UDZO -ov "$DMG" >/dev/null
if [ -n "$SIGN_ID" ]; then
  codesign --force --timestamp --sign "$SIGN_ID" "$DMG"
fi

MOUNT="$WORK/mount"
mkdir -p "$MOUNT"
hdiutil attach "$DMG" -readonly -nobrowse -mountpoint "$MOUNT" >/dev/null
trap 'hdiutil detach "$MOUNT" -force >/dev/null 2>&1 || true; cleanup' EXIT
verify_app "$MOUNT/$APP_NAME.app"
hdiutil detach "$MOUNT" >/dev/null
trap cleanup EXIT

# --- 5. Notarize and staple the DMG ----------------------------------------------------------
if [ -n "$NOTARY_MODE" ]; then
  log "notarizing $DMG (waits for Apple)"
  if [ "$NOTARY_MODE" = "api" ]; then
    RESULT="$(xcrun notarytool submit "$DMG" --key "$APPLE_API_KEY_PATH" --key-id "$APPLE_API_KEY" \
      --issuer "$APPLE_API_ISSUER" --wait --output-format json)" || die "notarytool submit failed: $RESULT"
  else
    RESULT="$(xcrun notarytool submit "$DMG" --apple-id "$APPLE_ID" --password "$APPLE_PASSWORD" \
      --team-id "$APPLE_TEAM_ID" --wait --output-format json)" || die "notarytool submit failed: $RESULT"
  fi
  STATUS="$(printf '%s' "$RESULT" | python3 -I -c 'import json,sys;print(json.load(sys.stdin).get("status",""))')"
  [ "$STATUS" = "Accepted" ] || die "notarization status was '$STATUS': $RESULT"
  xcrun stapler staple "$DMG"
  xcrun stapler validate "$DMG"
fi

OUT_DIR="${TLR_OUT_DIR:-$HOME/Library/Caches/TimelineReviewer-dev/release-out}"
mkdir -p "$OUT_DIR"
cp -f "$DMG" "$OUT_DIR/"
( cd "$OUT_DIR" && shasum -a 256 "$(basename "$DMG")" | tee "$(basename "$DMG").sha256" )
FINAL="$OUT_DIR/$(basename "$DMG")"
log "done: $FINAL ($ARCH_LABEL, $([ -n "$SIGN_ID" ] && echo "Developer ID" || echo "ad-hoc")$([ -n "$NOTARY_MODE" ] && echo ", notarized" || echo ", not notarized"))"
if [ -z "${CI:-}" ]; then
  # Best-effort: the exit status reflects the build, signing, seal check, DMG and in-DMG verify only.
  # clean-heavy refuses while another step holds heavy.lock; that must not fail a finished release.
  cargo xtask clean-heavy || log "WARNING: clean-heavy did not run (heavy.lock busy or error); run cargo xtask clean-heavy later"
fi
log "DMG: $FINAL"
exit 0
