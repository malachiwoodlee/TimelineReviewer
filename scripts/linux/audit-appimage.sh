#!/usr/bin/env bash
# Static contents audit of one Linux AppImage (spec linux-appimage.md AC-2.1 to AC-2.4, section 13.2).
#
#   scripts/linux/audit-appimage.sh <AppImage> [--arch aarch64|x86_64]    run on the Mac, in Docker
#   scripts/linux/audit-appimage.sh --update-expected <AppImage>          rewrite expected-libs.txt
#   scripts/linux/audit-appimage.sh --inner <AppImage> [--print-libs]     internal: runs in the container
#
# The Mac run starts the matching tlr-linux-build:<arch> image under `cargo xtask heavy` (a no-op
# re-acquire when the caller already holds the lock), mounts the AppImage read-only, and runs this
# same script with --inner. The inner run extracts the AppImage and fails (exit 1) on any of:
#   1. size above 150 MB                                              (AC-2.2)
#   2. --appimage-version is not the pinned type2 runtime (dd6cebe), the embedded runtime differs
#      from /opt/appimage/runtime-<arch> by more than the 16-byte digest field, the pinned runtime's
#      sha256 is not the one in pins.env, or the runtime has NEEDED entries      (AC-2.1)
#   3. any ELF needs GLIBC_ above 2.35 or GLIBCXX_ above 3.4.30        (AC-2.4)
#   4. a library on the excludelist ships (libGL, libEGL, libstdc++, fontconfig, ...), a
#      gstreamer-1.0 plugin folder, libxdo, or an appindicator library   (AC-2.3)
#   5. the bundled lib*.so list differs from scripts/linux/expected-libs.txt, with the arch triplet
#      folder normalized to <triplet> (any addition or removal fails)
#   6. a "/Users/" string, or the build host's $HOME, appears in any file (the host-path check)
#   7. the desktop file fields or the four hicolor icons differ from what the app ships
# Every check runs even after a failure, so one run lists everything wrong. Exit 0 only when all pass.
#
# Environment: TLR_AUDIT_HOST_HOME is passed to the container so the host's home path can be searched
# for (default: the caller's $HOME).
set -uo pipefail

MAX_BYTES=150000000
MAX_GLIBC="2.35"
MAX_GLIBCXX="3.4.30"
RUNTIME_VERSION_LINE="AppImage runtime version: https://github.com/AppImage/type2-runtime/commit/dd6cebe"

log() { printf 'audit-appimage: %s\n' "$*"; }
die() { printf 'audit-appimage: ERROR: %s\n' "$*" >&2; exit 2; }
FAILS=0
fail() { printf 'audit-appimage: FAIL: %s\n' "$*"; FAILS=$((FAILS + 1)); }
pass() { printf 'audit-appimage: ok: %s\n' "$*"; }

MODE=outer; IMG=""; ARCH=""; PRINT_LIBS=0
while [ $# -gt 0 ]; do
  case "$1" in
    --inner) MODE=inner ;;
    --update-expected) MODE=update ;;
    --print-libs) PRINT_LIBS=1 ;;
    --arch) [ $# -ge 2 ] || die "--arch needs a value"; ARCH="$2"; shift ;;
    -h|--help) sed -n "2,27p" "$0"; exit 0 ;;
    -*) die "unknown option: $1" ;;
    *) [ -z "$IMG" ] || die "one AppImage at a time"; IMG="$1" ;;
  esac
  shift
done
[ -n "$IMG" ] || die "usage: audit-appimage.sh <AppImage> [--arch aarch64|x86_64]"
[ -f "$IMG" ] || die "no such file: $IMG"

# ---------------------------------------------------------------------------------------------
# The inner run: inside the build image (or any Linux with binutils and the pinned runtime).
# ---------------------------------------------------------------------------------------------
if [ "$MODE" = inner ]; then
  CONF="${TLR_AUDIT_CONF:-/opt/tle-config}"
  HERE_ARCH="$(uname -m)"
  # shellcheck disable=SC1091
  . "$CONF/pins.env"
  WORK="$(mktemp -d)"
  trap 'rm -rf "$WORK"' EXIT
  cp "$IMG" "$WORK/app.AppImage" || die "cannot copy the AppImage"
  chmod +x "$WORK/app.AppImage"
  # Rosetta refuses an ELF whose header carries the AppImage magic at offset 8. Zero it in the
  # working copy only (the original is never touched), as the bundler does for linuxdeploy.
  if [ "$HERE_ARCH" = x86_64 ]; then printf '\0\0\0' | dd of="$WORK/app.AppImage" bs=1 seek=8 conv=notrunc 2>/dev/null; fi

  ( cd "$WORK" && ./app.AppImage --appimage-extract >/dev/null 2>&1 ) || die "--appimage-extract failed"
  AD="$WORK/squashfs-root"
  [ -d "$AD" ] || die "no squashfs-root after extraction"

  # Normalized bundled-library list: every lib*.so* path, arch folder replaced by <triplet>.
  libs_list() {
    ( cd "$AD" && find . -name '*.so*' ) | sed -e 's#^\.##' -E -e 's#^/usr/lib/(aarch64|x86_64)-linux-gnu/#/usr/lib/<triplet>/#' | LC_ALL=C sort
  }
  if [ "$PRINT_LIBS" = 1 ]; then libs_list; exit 0; fi

  log "auditing $(basename "$IMG") ($HERE_ARCH)"

  # 1. size
  BYTES="$(stat -c %s "$IMG")"
  if [ "$BYTES" -le "$MAX_BYTES" ]; then pass "size $BYTES bytes (limit $MAX_BYTES)"; else fail "size $BYTES bytes is above $MAX_BYTES"; fi

  # 2. runtime
  VER="$(cd "$WORK" && ./app.AppImage --appimage-version 2>&1 | head -1)"
  if [ "$VER" = "$RUNTIME_VERSION_LINE" ]; then pass "runtime: $VER"; else fail "runtime version line is '$VER', expected '$RUNTIME_VERSION_LINE'"; fi
  OFF="$(cd "$WORK" && ./app.AppImage --appimage-offset 2>/dev/null)"
  case "$OFF" in ''|*[!0-9]*) fail "cannot read the squashfs offset"; OFF=0 ;; esac
  PINNED="/opt/appimage/runtime-$HERE_ARCH"
  head -c "$OFF" "$IMG" > "$WORK/runtime.elf"
  if [ -f "$PINNED" ]; then
    EXPECT_SHA="$(eval "printf '%s' \"\${RUNTIME_SHA256_$HERE_ARCH:-}\"")"
    GOT_SHA="$(sha256sum "$PINNED" | cut -d' ' -f1)"
    if [ -n "$EXPECT_SHA" ] && [ "$GOT_SHA" = "$EXPECT_SHA" ]; then pass "pinned runtime sha256 matches pins.env (release $RUNTIME_RELEASE)"; else fail "pinned runtime sha256 $GOT_SHA is not the pins.env value"; fi
    SZ1="$(stat -c %s "$WORK/runtime.elf")"; SZ2="$(stat -c %s "$PINNED")"
    DIFFN="$(cmp -l "$WORK/runtime.elf" "$PINNED" 2>/dev/null | wc -l | tr -d ' ')"
    if [ "$SZ1" = "$SZ2" ] && [ "$DIFFN" -le 16 ]; then pass "embedded runtime equals the pinned one ($SZ1 bytes, $DIFFN bytes differ; at most 16 allowed for the digest field)"
    else fail "embedded runtime ($SZ1 bytes) differs from the pinned runtime ($SZ2 bytes) in $DIFFN bytes"; fi
  else
    fail "pinned runtime $PINNED is missing in this environment"
  fi
  if readelf -d "$WORK/runtime.elf" 2>/dev/null | grep -qE 'NEEDED|Shared library'; then fail "the runtime has NEEDED entries"; else pass "runtime has no NEEDED entries"; fi

  # 3. glibc and libstdc++ symbol versions across every ELF
  : > "$WORK/glibc.txt"; : > "$WORK/glibcxx.txt"; NELF=0
  while IFS= read -r -d '' f; do
    if head -c4 "$f" 2>/dev/null | grep -q 'ELF'; then
      NELF=$((NELF + 1))
      T="$(objdump -T "$f" 2>/dev/null)"
      printf '%s\n' "$T" | grep -o 'GLIBC_[0-9.]*' | sort -u | sed "s|^|${f#"$AD"} |" >> "$WORK/glibc.txt"
      printf '%s\n' "$T" | grep -o 'GLIBCXX_[0-9.]*' | sort -u | sed "s|^|${f#"$AD"} |" >> "$WORK/glibcxx.txt"
    fi
  done < <(find "$AD" -type f -print0)
  [ "$NELF" -gt 0 ] || fail "no ELF files found in the AppDir"
  for K in GLIBC GLIBCXX; do
    case "$K" in GLIBC) LIM="$MAX_GLIBC"; F="$WORK/glibc.txt" ;; *) LIM="$MAX_GLIBCXX"; F="$WORK/glibcxx.txt" ;; esac
    MX="$(awk '{print $2}' "$F" | sort -V | uniq | tail -1)"
    MXV="${MX#"${K}_"}"
    if [ -z "$MXV" ]; then fail "no ${K}_ symbols found (objdump missing?)"
    elif [ "$(printf '%s\n%s\n' "$MXV" "$LIM" | sort -V | tail -1)" = "$LIM" ]; then
      pass "highest ${K}_ is $MXV across $NELF ELF files (limit $LIM); at max: $(grep " $MX\$" "$F" | awk '{print $1}' | tr '\n' ' ')"
    else
      fail "highest ${K}_ is $MXV (limit $LIM); needed by: $(grep " $MX\$" "$F" | awk '{print $1}' | tr '\n' ' ')"
    fi
  done

  # 4. excludelist, gstreamer plugins, libxdo, appindicator
  EXCL="$(find "$AD" \( -type f -o -type l \) \( -name 'libGL.so*' -o -name 'libEGL.so*' -o -name 'libGLX*.so*' -o -name 'libGLdispatch.so*' \
      -o -name 'libstdc++.so*' -o -name 'libgcc_s.so*' -o -name 'libfontconfig.so*' -o -name 'libfreetype.so*' -o -name 'libharfbuzz.so*' \
      -o -name 'libX11.so*' -o -name 'libX11-xcb.so*' -o -name 'libxcb.so*' -o -name 'libwayland-client.so*' -o -name 'libdrm.so*' \
      -o -name 'libgbm.so*' -o -name 'libasound.so*' -o -name 'libz.so*' -o -name 'libxdo.so*' -o -name 'libayatana*.so*' \
      -o -iname '*appindicator*.so*' \) | sed "s|$AD||" | LC_ALL=C sort)"
  GSTP="$(find "$AD" -type d -name 'gstreamer-1.0' | sed "s|$AD||")"
  if [ -z "$EXCL" ] && [ -z "$GSTP" ]; then pass "no excludelist library, no gstreamer-1.0 plugin folder, no libxdo, no appindicator library"
  else fail "excluded content ships:$(printf '\n%s\n%s\n' "$EXCL" "$GSTP" | sed '/^$/d; s/^/  /')"; fi

  # 5. bundled library list against the checked-in list
  if [ ! -f "$CONF/expected-libs.txt" ]; then fail "expected-libs.txt is not mounted at $CONF"
  else
    libs_list > "$WORK/libs.txt"
    if diff <(LC_ALL=C sort "$CONF/expected-libs.txt") "$WORK/libs.txt" > "$WORK/libs.diff"; then pass "bundled library list matches expected-libs.txt ($(wc -l < "$WORK/libs.txt" | tr -d ' ') entries)"
    else fail "bundled library list differs from expected-libs.txt ('<' expected only, '>' found only):$(printf '\n'; head -40 "$WORK/libs.diff")"; fi
  fi

  # 6. host paths: any "/Users/" string, and the build host's $HOME (when it is a real path)
  LEAK="$(grep -rlaF '/Users/' "$AD" 2>/dev/null | sed "s|$AD||" | LC_ALL=C sort | head -20)"
  HH="${TLR_AUDIT_HOST_HOME:-}"
  HHLEAK=""
  case "$HH" in ''|/|/root|/home|/Users) ;; *) HHLEAK="$(grep -rlaF "$HH" "$AD" 2>/dev/null | sed "s|$AD||" | head -20)" ;; esac
  if [ -z "$LEAK" ] && [ -z "$HHLEAK" ]; then pass "no /Users/ string and no host home path in any file"
  else fail "host path strings found in:$(printf '\n%s\n%s\n' "$LEAK" "$HHLEAK" | sed '/^$/d; s/^/  /')"; fi

  # 7. desktop file and icons
  DESK="$(find "$AD" -maxdepth 4 -name '*.desktop' | head -1)"
  if [ -z "$DESK" ]; then fail "no .desktop file in the AppDir"
  else
    EXPECTED_DESKTOP="$(printf '%s\n' '[Desktop Entry]' 'Categories=' 'Exec=timeline-reviewer' 'StartupWMClass=timeline-reviewer' 'Icon=timeline-reviewer' 'Name=TimelineReviewer' 'Terminal=false' 'Type=Application' 'MimeType=text/csv;text/tab-separated-values;text/plain' | LC_ALL=C sort)"
    if [ "$(LC_ALL=C sort "$DESK")" = "$EXPECTED_DESKTOP" ]; then pass "desktop file fields as expected ($(basename "$DESK"))"
    else fail "desktop file differs from the expected fields:$(printf '\n'; diff <(printf '%s\n' "$EXPECTED_DESKTOP") <(LC_ALL=C sort "$DESK"))"; fi
  fi
  ICONS_OK=1
  for d in 32x32 128x128 256x256@2 512x512; do
    ic="$AD/usr/share/icons/hicolor/$d/apps/timeline-reviewer.png"
    if [ -f "$ic" ] && [ "$(head -c8 "$ic" | od -An -tx1 | tr -d ' \n')" = 89504e470d0a1a0a ]; then :; else ICONS_OK=0; fail "icon missing or not a PNG: hicolor/$d/apps/timeline-reviewer.png"; fi
  done
  [ "$ICONS_OK" = 1 ] && pass "four hicolor icons present and valid PNGs"

  if [ "$FAILS" -eq 0 ]; then log "PASS: $(basename "$IMG")"; exit 0; fi
  log "FAIL: $FAILS check(s) failed for $(basename "$IMG")"; exit 1
fi

# ---------------------------------------------------------------------------------------------
# The outer run, on the Mac: start the image.
# ---------------------------------------------------------------------------------------------
cd "$(dirname "$0")/../.." || die "cannot cd to the repository root"
ROOT="$(pwd)"
LIN="$ROOT/scripts/linux"
if [ -z "$ARCH" ]; then
  case "$IMG" in *_aarch64.AppImage) ARCH=aarch64 ;; *_x86_64.AppImage) ARCH=x86_64 ;; *) die "cannot tell the arch from the file name; pass --arch" ;; esac
fi
case "$ARCH" in aarch64) PLATFORM=linux/arm64 ;; x86_64) PLATFORM=linux/amd64 ;; *) die "--arch must be aarch64 or x86_64" ;; esac
IMG_ABS="$(cd "$(dirname "$IMG")" && pwd)/$(basename "$IMG")"
TAG="tlr-linux-build:$ARCH"
docker image inspect "$TAG" >/dev/null 2>&1 || die "image $TAG is not built; run scripts/release-linux.sh --images-only first"

RUNARGS=(docker run --rm --platform "$PLATFORM"
  -e "TLR_AUDIT_HOST_HOME=${TLR_AUDIT_HOST_HOME:-$HOME}"
  -v "$IMG_ABS:/in/$(basename "$IMG"):ro"
  -v "$LIN/audit-appimage.sh:/opt/tle-config/audit-appimage.sh:ro"
  -v "$LIN/pins.env:/opt/tle-config/pins.env:ro"
  -v "$LIN/expected-libs.txt:/opt/tle-config/expected-libs.txt:ro"
  "$TAG" /opt/tle-config/audit-appimage.sh --inner "/in/$(basename "$IMG")")

if [ "$MODE" = update ]; then
  OUT="$(mktemp)"
  trap 'rm -f "$OUT"' EXIT
  cargo xtask heavy -- "${RUNARGS[@]}" --print-libs > "$OUT" || die "listing the libraries failed"
  [ "$(wc -l < "$OUT" | tr -d ' ')" -gt 100 ] || die "the library list looks too short; not writing it"
  cp "$OUT" "$LIN/expected-libs.txt"
  log "wrote $(wc -l < "$LIN/expected-libs.txt" | tr -d ' ') entries to scripts/linux/expected-libs.txt from $(basename "$IMG")"
  exit 0
fi

log "running the audit of $(basename "$IMG") in $TAG"
cargo xtask heavy -- "${RUNARGS[@]}"
