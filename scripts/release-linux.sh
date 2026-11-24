#!/usr/bin/env bash
# Linux AppImage release build, run on the Mac (spec linux-appimage.md sections 4.5, 4.9, 12).
#
#   TLR_RELEASE_OK=1 scripts/release-linux.sh [--arch aarch64|x86_64|all] [options]
#
# Per arch, under ONE `cargo xtask heavy` lock: disk-check, build the image (aarch64 native,
# x86_64 under Rosetta), check it against scripts/linux/pins.env and the recorded package list,
# copy the source into a volume, run `cargo tauri build`, re-check the tools, audit the AppImage
# (scripts/linux/audit-appimage.sh), write the manifest.
# ui/dist is built here on the Mac, so the container needs no Node, pnpm or registry token.
#
# Options:
#   --arch A           aarch64, x86_64 or all (default all).
#   --images-only      build and check the images, write manifest-<ver>-<arch>-image.txt, stop.
#   --dry-run          check the pins, print every command, run nothing heavy.
#   --update-manifest  accept this image's package list as the new recorded one
#                      (scripts/linux/dpkg-<arch>.txt). Without it, any difference fails.
#   --drop-target      delete the arch's target and source volumes after an AppImage was produced.
#   --release          implies --drop-target; needs TLR_RELEASE_OK=1; rejects --skip-ui and
#                      --update-manifest.
#   --skip-ui          reuse ui/dist as it is.
#   --stage            no build. Gather the release assets for both arches from TLR_OUT_DIR (the
#                      dated build folder) into a staging folder and write SHA256SUMS over them
#                      (spec AC-8.1). Needs --build-record. Runs no Docker and no cargo. Refuses
#                      when docs/LINUX.md still holds an UNPROVEN or TODO( marker.
#   --build-record F   REQUIRED with --stage: a file (BUILD-RECORD.txt, or a manifest) with one
#                      "TimelineReviewer_<ver>_<arch>.AppImage sha256=<hex>" entry per arch. The
#                      script refuses unless both AppImages hash to those values.
#   --sign             implies --stage. Also writes SHA256SUMS.asc with the project key (see
#                      "Signing" below). Only runs when asked; a plain --stage never signs.
#   --stage-dir DIR    where --stage puts the assets (default: $TLR_OUT_DIR/assets-<version>).
#                      Relative paths resolve against the folder you ran the script from. The
#                      folder must not exist yet, or must hold the .tlr-stage marker that an
#                      earlier --stage run wrote. Any other existing folder is refused, and the
#                      script never deletes a folder it did not create.
#   --_inner          internal: the per-arch child that holds the heavy lock. Refused unless
#                      TLR_HEAVY_LOCK_HELD is an ancestor that heavy.lock records as its holder
#                      and the flock on it is really held, one --arch is given, and (without
#                      --release) the parent's TLR_UI_DIGEST matches ui/dist. With --release the
#                      child builds ui/dist itself and takes no digest.
#
# Manifests: manifest-<ver>-<arch>.txt (build, with the artifact line), manifest-<ver>-<arch>-image.txt
# (images-only), and a combined manifest-<ver>.txt rebuilt from whichever of those exist.
#
# Environment:
#   TLR_RELEASE_OK=1        required for a real build (not for --dry-run or --images-only).
#   TLR_OUT_DIR             default ~/Library/Caches/TimelineReviewer-dev/release-out/linux.
#   TLR_LINUX_JOBS          CARGO_BUILD_JOBS inside the container (default: 3 when Docker has
#                           at least 7 GiB, else 2; 4 jobs got ld OOM-killed in a 7.7 GiB VM).
#   SOURCE_DATE_EPOCH       default: the git HEAD commit time (so DuckDB is not rebuilt on every
#                           run), or now when there is no commit. Set once, shared by both
#                           arches, recorded in the manifest.
#
# Signing (--sign). The project key (fingerprint 3089 8F73 8EA0 45E5 71A8 9BFC 7152 12FF 7E2A 7222)
# must be in the local gpg keyring. The passphrase is read from 1Password by `op read` and piped
# straight into gpg (--batch --pinentry-mode loopback --passphrase-fd 0). It is never put in a
# variable, an argument, or a file. `op` asks for Touch ID. The signature is written to a temporary
# name, then checked with gpgv against a keyring built from the STAGED release-signing-key.asc. That
# key's fingerprint, and the signature's, must equal the project fingerprint above. On exit the
# script clears gpg-agent's passphrase cache (gpgconf --reload gpg-agent).
#   TLR_SIGN_OP_REF         REQUIRED for --sign: the op:// reference of the passphrase. No default.
#   TLR_OP                  the 1Password CLI to call (default: op). A test hook: point it at a stub.
#   TLR_SIGN_FPR            TEST ONLY. Signs with another key. Prints a TEST MODE banner, appends
#                           -TEST-ONLY to the staging folder name, and relaxes the LINUX.md marker
#                           check to a warning. Never use it for a release.
set -euo pipefail
CALLER_PWD="$(pwd -P)"   # --stage-dir and --build-record paths resolve against this, not the repo root
cd "$(dirname "$0")/.."
ROOT="$(pwd)"
LIN="$ROOT/scripts/linux"
SELF="$ROOT/scripts/release-linux.sh"

log() { printf 'release-linux.sh: %s\n' "$*"; }
die() { printf 'release-linux.sh: ERROR: %s\n' "$*" >&2; exit 1; }

ARCHES="all"; IMAGES_ONLY=0; DRY=0; UPDATE=0; DROP=0; SKIP_UI=0; RELEASE=0; INNER=0; STAGE=0; SIGN=0; STAGE_DIR=""; BUILD_RECORD=""
PASS=()   # the user's flags minus --arch, re-sent to the per-arch child that holds the lock
while [ $# -gt 0 ]; do
  case "$1" in
    --arch) [ $# -ge 2 ] || die "--arch needs a value"; ARCHES="$2"; shift ;;
    --images-only) IMAGES_ONLY=1; PASS+=("$1") ;;
    --dry-run) DRY=1; PASS+=("$1") ;;
    --update-manifest) UPDATE=1; PASS+=("$1") ;;
    --drop-target) DROP=1; PASS+=("$1") ;;
    --release) RELEASE=1; DROP=1; PASS+=("$1") ;;
    --skip-ui) SKIP_UI=1; PASS+=("$1") ;;
    --stage) STAGE=1 ;;
    --sign) STAGE=1; SIGN=1 ;;
    --stage-dir) [ $# -ge 2 ] || die "--stage-dir needs a value"; STAGE_DIR="$2"; shift ;;
    --build-record) [ $# -ge 2 ] || die "--build-record needs a value"; BUILD_RECORD="$2"; shift ;;
    --_inner) INNER=1 ;;
    -h|--help) sed -n "2,65p" "$0"; exit 0 ;;
    *) die "unknown option: $1" ;;
  esac
  shift
done
case "$ARCHES" in
  all) ARCHES="aarch64 x86_64" ;;
  aarch64|x86_64) ;;
  *) die "--arch must be aarch64, x86_64 or all" ;;
esac

# ---- --stage / --sign: assemble the release assets and write SHA256SUMS (AC-8.1) --------------
# No build, no Docker, no cargo, no heavy lock. Handled here, before any of that is touched.
if [ "$STAGE" = 1 ]; then
  [ "$IMAGES_ONLY$UPDATE$DROP$SKIP_UI$RELEASE$INNER" = 000000 ] \
    || die "--stage and --sign take no build options"
  if [ "$SIGN" = 1 ] && [ -z "${TLR_SIGN_OP_REF:-}" ]; then
    die "--sign needs TLR_SIGN_OP_REF: the op:// reference of the signing key's passphrase. Export it first; the script has no default."
  fi
  [ -n "${HOME:-}" ] || die "HOME is not set"
  PROJECT_FPR="30898F738EA045E571A89BFC715212FF7E2A7222"
  [ -n "$BUILD_RECORD" ] || die "--stage needs --build-record <BUILD-RECORD.txt>: the record of the build you tested. It ties the staged AppImages to that build."
  case "$BUILD_RECORD" in /*) ;; *) BUILD_RECORD="$CALLER_PWD/$BUILD_RECORD" ;; esac
  [ -f "$BUILD_RECORD" ] || die "no such build record: $BUILD_RECORD"
  # TEST MODE: TLR_SIGN_FPR names some other key. Nothing it produces can pass for a release.
  TEST_MODE=0
  if [ -n "${TLR_SIGN_FPR:-}" ]; then
    TEST_MODE=1
    {
      echo "release-linux.sh: ##################################################################"
      echo "release-linux.sh: ## TEST MODE (TLR_SIGN_FPR is set). NOT A RELEASE.                  ##"
      echo "release-linux.sh: ## The key is not the project key. The staging folder name ends in  ##"
      echo "release-linux.sh: ## -TEST-ONLY. Do not upload anything from it.                      ##"
      echo "release-linux.sh: ##################################################################"
    } >&2
  fi
  S_VERSION="$(sed -n 's/^ *"version": *"\([^"]*\)".*/\1/p' src-tauri/tauri.conf.json | head -1)"
  [ -n "$S_VERSION" ] || die "cannot read the version from src-tauri/tauri.conf.json"
  S_OUT="${TLR_OUT_DIR:-$HOME/Library/Caches/TimelineReviewer-dev/release-out/linux}"
  case "$S_OUT" in /*) ;; *) S_OUT="$CALLER_PWD/$S_OUT" ;; esac
  # The staging folder. A relative path resolves against the caller's folder. Trailing slashes go,
  # the parent must exist, and the folder itself must be new or carry the marker this script wrote.
  S_REQ="${STAGE_DIR:-$S_OUT/assets-$S_VERSION}"
  case "$S_REQ" in /*) ;; *) S_REQ="$CALLER_PWD/$S_REQ" ;; esac
  while [ "${#S_REQ}" -gt 1 ] && [ "${S_REQ%/}" != "$S_REQ" ]; do S_REQ="${S_REQ%/}"; done
  S_BASE="${S_REQ##*/}"
  case "$S_BASE" in ''|.|..) die "--stage-dir needs a folder name, not '$S_REQ'" ;; esac
  S_PARENT="$(cd "$(dirname "$S_REQ")" 2>/dev/null && pwd -P)" || die "the parent of the staging folder does not exist: $(dirname "$S_REQ")"
  [ "$TEST_MODE" = 0 ] || S_BASE="$S_BASE-TEST-ONLY"
  S_DIR="$S_PARENT/$S_BASE"
  # A folder this script made: its .tlr-stage marker names THIS folder's real path (a copied marker
  # names another path), and it holds only files this script writes. Anything else is not ours.
  case "$S_VERSION" in *[!0-9A-Za-z.-]*|'') die "the version '$S_VERSION' has characters the release names do not allow" ;; esac
  owned_dir_ok() {
    local d="$1" e b
    [ -d "$d" ] && [ ! -L "$d" ] || return 1
    [ "$(sed -n 1p "$d/.tlr-stage" 2>/dev/null)" = "tlr-stage v1" ] || return 1
    [ "$(sed -n 3p "$d/.tlr-stage" 2>/dev/null)" = "path=$d" ] || return 1
    while IFS= read -r e; do
      b="${e##*/}"
      case "$b" in
        .tlr-stage|SHA256SUMS|SHA256SUMS.asc|TEST-ONLY.txt|run-linux.sh|LINUX.md|release-signing-key.asc) ;;
        "TimelineReviewer_${S_VERSION}_aarch64.AppImage"|"TimelineReviewer_${S_VERSION}_aarch64.AppImage.sha256") ;;
        "TimelineReviewer_${S_VERSION}_x86_64.AppImage"|"TimelineReviewer_${S_VERSION}_x86_64.AppImage.sha256") ;;
        *) return 1 ;;
      esac
      { [ -f "$e" ] && [ ! -L "$e" ]; } || return 1
    done < <(find "$d" -mindepth 1 -maxdepth 1)
    return 0
  }
  [ ! -L "$S_DIR" ] || die "refusing: $S_DIR is a symlink"
  if [ -e "$S_DIR" ]; then
    owned_dir_ok "$S_DIR" \
      || die "refusing: $S_DIR exists and is not a folder this script made (no .tlr-stage marker for this path, or it holds other files). Choose a new folder."
  fi
  # The build record's SHA-256 for one arch. A line starts with an optional label ("artifact:",
  # "aarch64:" or "x86_64:"), then TimelineReviewer_<version>_<arch>.AppImage, one space, sha256=
  # and exactly 64 lowercase hex digits, then a space or the end of the line. Comments never match.
  record_sha() {
    local arch="$1" v="${S_VERSION//./\\.}" lines n
    lines="$(grep -E "^((artifact|aarch64|x86_64):[[:space:]]+)?TimelineReviewer_${v}_${arch}\.AppImage sha256=[0-9a-f]{64}([[:space:]]|\$)" "$BUILD_RECORD" || true)"
    n="$(printf '%s' "$lines" | grep -c . || true)"
    [ "$n" -ge 1 ] || die "$BUILD_RECORD has no line for TimelineReviewer_${S_VERSION}_${arch}.AppImage in the form '<arch>: TimelineReviewer_${S_VERSION}_${arch}.AppImage sha256=<64 lowercase hex>'"
    n="$(printf '%s\n' "$lines" | sed -E 's/.*sha256=([0-9a-f]{64}).*/\1/' | sort -u | grep -c . || true)"
    [ "$n" = 1 ] || die "$BUILD_RECORD names more than one different hash for ${arch}"
    printf '%s\n' "$lines" | sed -E 's/.*sha256=([0-9a-f]{64}).*/\1/' | sort -u
  }
  # Hash with sha256sum when it is on PATH (Linux, some Macs), else shasum -a 256. Both print "hash  name".
  if command -v sha256sum >/dev/null 2>&1; then S_HASH=(sha256sum); else S_HASH=(shasum -a 256); fi

  # Sources: the two AppImages from the build, plus the three files that ship beside them.
  S_NAMES=("TimelineReviewer_${S_VERSION}_aarch64.AppImage" "TimelineReviewer_${S_VERSION}_x86_64.AppImage" run-linux.sh LINUX.md release-signing-key.asc)
  S_SRCS=("$S_OUT/aarch64/${S_NAMES[0]}" "$S_OUT/x86_64/${S_NAMES[1]}" "$ROOT/scripts/linux/launcher/run-linux.sh" "$ROOT/docs/LINUX.md" "$ROOT/docs/release-signing-key.asc")
  for i in "${!S_SRCS[@]}"; do
    [ -f "${S_SRCS[$i]}" ] || die "missing ${S_NAMES[$i]}: ${S_SRCS[$i]}"
  done
  # Both AppImages must be the ones the build record names.
  for i in 0 1; do
    case "$i" in 0) A_ARCH=aarch64 ;; *) A_ARCH=x86_64 ;; esac
    REC="$(record_sha "$A_ARCH")" || exit 1
    GOT="$("${S_HASH[@]}" "${S_SRCS[$i]}" | cut -d' ' -f1)"
    [ "$GOT" = "$REC" ] || die "${S_NAMES[$i]} is $GOT but the build record says $REC; point TLR_OUT_DIR at the build folder the record describes"
  done
  # LINUX.md ships and is signed, so it must be final.
  if grep -nEo 'UNPROVEN|TODO\([^)]*\)' "$ROOT/docs/LINUX.md" >&2; then
    if [ "$TEST_MODE" = 1 ]; then log "WARNING (test mode only): docs/LINUX.md still holds the markers above"
    else die "docs/LINUX.md still holds the UNPROVEN or TODO markers above; resolve them before staging a release"; fi
  fi
  if [ "$DRY" = 1 ]; then
    log "dry run: would stage into $S_DIR"
    for i in "${!S_SRCS[@]}"; do echo "DRY-RUN: cp ${S_SRCS[$i]} -> $S_DIR/${S_NAMES[$i]}"; done
    echo "DRY-RUN: ${S_HASH[*]} <assets> > SHA256SUMS, then check it"
    [ "$SIGN" = 0 ] || echo "DRY-RUN: op read <passphrase ref> | gpg --batch --pinentry-mode loopback --passphrase-fd 0 --armor --detach-sign -u <fpr> -o SHA256SUMS.asc SHA256SUMS"
    exit 0
  fi

  # Build the folder beside its final place, then swap it in, so a failed run keeps the old one.
  S_TMP="$(mktemp -d "$S_PARENT/.$S_BASE.tmp.XXXXXX")"
  S_GH=""   # a throwaway gpg home for the verify step (--sign only)
  # On any exit: remove the temp folder (the swap below moves a good one away) and the gpg home, and
  # after signing clear gpg-agent's passphrase cache, so a later run cannot sign on a cached unlock.
  # shellcheck disable=SC2154  # S_TMP, S_GH and SIGN are set before any exit can run this
  trap 'rm -rf "$S_TMP"; [ -z "$S_GH" ] || { gpgconf --homedir "$S_GH" --kill gpg-agent >/dev/null 2>&1; rm -rf "$S_GH"; }; if [ "$SIGN" = 1 ]; then gpgconf --reload gpg-agent >/dev/null 2>&1; fi; true' EXIT
  for i in "${!S_SRCS[@]}"; do cp -p "${S_SRCS[$i]}" "$S_TMP/${S_NAMES[$i]}"; done
  printf 'tlr-stage v1\nmode=%s\npath=%s\n' "$([ "$TEST_MODE" = 1 ] && echo test || echo release)" "$S_DIR" > "$S_TMP/.tlr-stage"
  [ "$TEST_MODE" = 0 ] || printf 'TEST-ONLY: signed with a key that is not the project key. Do not upload.\n' > "$S_TMP/TEST-ONLY.txt"
  # The staged AppImages must still be the recorded ones (the copy could differ from the source).
  for i in 0 1; do
    case "$i" in 0) A_ARCH=aarch64 ;; *) A_ARCH=x86_64 ;; esac
    REC="$(record_sha "$A_ARCH")" || exit 1
    [ "$(cd "$S_TMP" && "${S_HASH[@]}" "${S_NAMES[$i]}" | cut -d' ' -f1)" = "$REC" ] || die "the staged ${S_NAMES[$i]} does not match the build record"
  done
  # The per-file .sha256 the build wrote for each AppImage must still match the file. They ship too.
  for i in 0 1; do
    A="${S_NAMES[$i]}"
    ( cd "$S_TMP" && "${S_HASH[@]}" "$A" ) > "$S_TMP/$A.sha256.new"
    if [ -f "${S_SRCS[$i]}.sha256" ] && ! cmp -s "${S_SRCS[$i]}.sha256" "$S_TMP/$A.sha256.new"; then
      die "$A.sha256 from the build does not match the AppImage; rebuild or delete the stale .sha256"
    fi
    mv "$S_TMP/$A.sha256.new" "$S_TMP/$A.sha256"
  done
  # SHA256SUMS covers the five assets (not the .sha256 files, not itself, not the signature).
  ( cd "$S_TMP" && printf '%s\n' "${S_NAMES[@]}" | LC_ALL=C sort | xargs "${S_HASH[@]}" > SHA256SUMS )
  ( cd "$S_TMP" && "${S_HASH[@]}" -c SHA256SUMS ) || die "SHA256SUMS does not check against the staged files"
  [ "$(wc -l < "$S_TMP/SHA256SUMS" | tr -d ' ')" = "${#S_NAMES[@]}" ] || die "SHA256SUMS has the wrong number of lines"

  if [ "$SIGN" = 1 ]; then
    FPR="${TLR_SIGN_FPR:-$PROJECT_FPR}"
    OP_REF="$TLR_SIGN_OP_REF"
    OP_BIN="${TLR_OP:-op}"
    command -v gpg >/dev/null 2>&1 || die "--sign needs gpg"
    command -v "$OP_BIN" >/dev/null 2>&1 || die "--sign needs the 1Password CLI ($OP_BIN)"
    gpg --list-secret-keys "$FPR" >/dev/null 2>&1 || die "the signing key $FPR is not in the local gpg keyring"
    log "signing SHA256SUMS with key $FPR (the 1Password prompt asks for Touch ID)"
    # The passphrase goes from op's stdout to gpg's stdin and nowhere else.
    "$OP_BIN" read "$OP_REF" | ( cd "$S_TMP" && gpg --batch --pinentry-mode loopback --passphrase-fd 0 \
      --armor --detach-sign -u "$FPR" -o SHA256SUMS.asc.new SHA256SUMS ) || die "signing failed"
    # Verify the way an examiner does: gpgv, against a keyring built only from the STAGED key file.
    # That key must be the one project key, and the signature must come from it.
    S_GH="$(mktemp -d)"; chmod 700 "$S_GH"
    if [ "$TEST_MODE" = 1 ]; then
      gpg --export "$FPR" | gpg --homedir "$S_GH" --batch --import >/dev/null 2>&1 || die "cannot copy the test key into the verify keyring"
    else
      gpg --homedir "$S_GH" --batch --import "$S_TMP/release-signing-key.asc" >/dev/null 2>&1 || die "cannot import the staged release-signing-key.asc"
    fi
    KEYS="$(gpg --homedir "$S_GH" --batch --with-colons --list-keys 2>/dev/null \
      | awk -F: '$1=="pub" {n++} $1=="fpr" && !f {f=$10} END {print n+0, f}')"
    [ "$KEYS" = "1 $FPR" ] || die "the staged key file must hold exactly one key with fingerprint $FPR (found: $KEYS)"
    VALID="$(cd "$S_TMP" && gpgv --homedir "$S_GH" --keyring "$S_GH/pubring.kbx" --status-fd 1 SHA256SUMS.asc.new SHA256SUMS 2>/dev/null \
      | awk '$1=="[GNUPG:]" && $2=="VALIDSIG" {print $3, $12; exit}')"
    log "gpgv: signature made by key ${VALID% *} (primary ${VALID#* }); expected $FPR"
    [ "$VALID" = "$FPR $FPR" ] || die "the signature does not verify against the staged key as $FPR (got: ${VALID:-no valid signature})"
    mv "$S_TMP/SHA256SUMS.asc.new" "$S_TMP/SHA256SUMS.asc"
  fi

  if [ -e "$S_DIR" ]; then   # only a folder this script made (marker rechecked) is ever replaced
    owned_dir_ok "$S_DIR" || die "refusing to replace $S_DIR: it is no longer a folder this script made"
    rm -rf "$S_DIR"
  fi
  mv "$S_TMP" "$S_DIR"
  chmod 755 "$S_DIR"   # mktemp makes it 700
  log "staged ${#S_NAMES[@]} assets and SHA256SUMS$([ "$SIGN" = 1 ] && echo ' and SHA256SUMS.asc') in $S_DIR"
  exit 0
fi

# Temp files from this run, removed on any exit (failure included).
TMPS=()
cleanup() { [ "${#TMPS[@]}" -eq 0 ] || rm -rf "${TMPS[@]}"; }
trap cleanup EXIT

# --_inner is only valid as the child of `cargo xtask heavy`, which exports its own pid in
# TLR_HEAVY_LOCK_HELD. Walk the parent chain to confirm that pid is an ancestor, so a stray or
# spoofed value cannot run the build without the lock. Exactly one arch, never "all".
if [ "$INNER" = 1 ]; then
  HELD="${TLR_HEAVY_LOCK_HELD:-}"
  case "$HELD" in ''|*[!0-9]*) die "--_inner is internal: TLR_HEAVY_LOCK_HELD is not set to a pid" ;; esac
  kill -0 "$HELD" 2>/dev/null || die "--_inner is internal: TLR_HEAVY_LOCK_HELD names a dead pid"
  # heavy.lock must record that pid as its holder, and the lock must really be held. The path is
  # the one xtask uses (xtask/src/paths.rs: ~/Library/Caches/TimelineReviewer-dev, with $TLR_DEV_CACHE
  # honored only when TLR_DEV_CACHE_TEST=1 is also set, as xtask does).
  LOCK_FILE="$HOME/Library/Caches/TimelineReviewer-dev/heavy.lock"
  if [ "${TLR_DEV_CACHE_TEST:-}" = 1 ] && [ -n "${TLR_DEV_CACHE:-}" ]; then LOCK_FILE="$TLR_DEV_CACHE/heavy.lock"; fi
  LOCK_PID="$(awk -F= '$1=="pid" {print $2}' "$LOCK_FILE" 2>/dev/null || true)"
  [ "$LOCK_PID" = "$HELD" ] || die "--_inner is internal: heavy.lock records pid '${LOCK_PID:-none}', not $HELD"
  # The file names a holder, but only a held flock proves it. macOS has no flock(1), so probe with
  # python3 (flock(2) is the call xtask's File::try_lock makes): if we can take the lock, nobody
  # holds it and the recorded pid is stale or forged. A held lock refuses us, which is what we want.
  # shellcheck disable=SC2016  # the program text is python's, not this shell's
  if python3 -c '
import fcntl, sys
f = open(sys.argv[1], "rb")
try:
    fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
except OSError:
    sys.exit(0)
sys.exit(1)
' "$LOCK_FILE"; then :; else die "--_inner is internal: heavy.lock at $LOCK_FILE is not held (stale or forged pid file)"; fi
  FOUND=0; CUR=$$
  while [ "$CUR" -gt 1 ]; do
    CUR="$(/bin/ps -o ppid= -p "$CUR" 2>/dev/null | tr -d ' ')"
    case "$CUR" in ''|*[!0-9]*) break ;; esac
    if [ "$CUR" = "$HELD" ]; then FOUND=1; break; fi
  done
  [ "$FOUND" = 1 ] || die "--_inner is internal: pid $HELD in TLR_HEAVY_LOCK_HELD is not an ancestor of this process"
  case "$ARCHES" in *" "*) die "--_inner needs exactly one --arch (aarch64 or x86_64)" ;; esac
fi

if [ "$RELEASE" = 1 ]; then
  [ "${TLR_RELEASE_OK:-}" = 1 ] || die "--release needs TLR_RELEASE_OK=1"
  [ "$SKIP_UI" = 0 ] || die "--release rejects --skip-ui"
  [ "$UPDATE" = 0 ] || die "--release rejects --update-manifest"
  [ "$IMAGES_ONLY" = 0 ] || die "--release rejects --images-only"
fi
if [ "$DRY" = 0 ] && [ "$IMAGES_ONLY" = 0 ] && [ "${TLR_RELEASE_OK:-}" != 1 ]; then
  die "a build compiles everything, DuckDB included. Set TLR_RELEASE_OK=1 (or use --dry-run / --images-only)."
fi

# shellcheck disable=SC1091
. "$LIN/pins.env"
# shellcheck disable=SC1091
. "$LIN/pins-rustup.env"

OUT_DIR="${TLR_OUT_DIR:-$HOME/Library/Caches/TimelineReviewer-dev/release-out/linux}"
# CARGO_BUILD_JOBS: 3 when Docker has at least 7 GiB, else 2 (spec 4.5, 12.3); TLR_LINUX_JOBS wins.
# 4 jobs got the aarch64 link step OOM-killed in a 7.7 GiB Docker VM.
if [ -n "${TLR_LINUX_JOBS:-}" ]; then
  JOBS="$TLR_LINUX_JOBS"; JOBS_WHY="TLR_LINUX_JOBS"
else
  DOCKER_MEM="$(docker info --format '{{.MemTotal}}' 2>/dev/null || echo 0)"
  if [ "${DOCKER_MEM:-0}" -ge $(( 7 * 1024 * 1024 * 1024 )) ]; then JOBS=3; else JOBS=2; fi
  JOBS_WHY="Docker memory $(( ${DOCKER_MEM:-0} / 1048576 )) MiB"
fi
[ "$INNER" = 1 ] || log "CARGO_BUILD_JOBS=$JOBS ($JOBS_WHY)"
# One epoch for the whole run: set and exported here, before the per-arch re-exec, so both arches
# (and the --_inner children, which inherit it) share it. The git HEAD commit time keeps the value
# stable between runs of the same commit, so DuckDB is not rebuilt each time; "now" is the fallback.
if [ -z "${SOURCE_DATE_EPOCH:-}" ]; then
  SOURCE_DATE_EPOCH="$(git log -1 --format=%ct 2>/dev/null || true)"
  case "$SOURCE_DATE_EPOCH" in ''|*[!0-9]*) SOURCE_DATE_EPOCH="$(date +%s)" ;; esac
fi
export SOURCE_DATE_EPOCH
EPOCH="$SOURCE_DATE_EPOCH"
# What the build is made from, for the manifest: the HEAD commit and how many paths differ from it.
GIT_HEAD="$(git rev-parse HEAD 2>/dev/null || echo none)"
GIT_CHANGED="$(git status --porcelain 2>/dev/null | wc -l | tr -d ' ')"
APP_VERSION="$(sed -n 's/^ *"version": *"\([^"]*\)".*/\1/p' src-tauri/tauri.conf.json | head -1)"
[ -n "$APP_VERSION" ] || die "cannot read the version from src-tauri/tauri.conf.json"
RUST_VERSION="$(sed -n 's/^ *channel *= *"\([^"]*\)".*/\1/p' rust-toolchain.toml)"
[ -n "$RUST_VERSION" ] || die "cannot read the channel from rust-toolchain.toml"

# Pin consistency: the Dockerfile's FROM digest must be the one pins.env records.
grep -q "^FROM ubuntu:22.04@$BASE_IMAGE_DIGEST\$" "$LIN/Dockerfile" \
  || die "Dockerfile FROM digest does not match BASE_IMAGE_DIGEST in scripts/linux/pins.env"

# Runs a command under the heavy lock (a no-op re-acquire when the caller already holds it), or
# prints it under --dry-run.
HEAVY() {
  if [ "$DRY" = 1 ]; then printf 'DRY-RUN: cargo xtask heavy --'; printf ' %q' "$@"; printf '\n'; return 0; fi
  cargo xtask heavy -- "$@"
}

platform_for() { case "$1" in aarch64) echo linux/arm64 ;; x86_64) echo linux/amd64 ;; esac; }
var() { eval "printf '%s' \"\${$1:-}\""; }
now() { date +%s; }

# ---- ui/dist on the Mac (once, in the parent) ------------------------------------------------
TOOLS_BIN="${TLE_TOOLS_BIN:-$HOME/Library/Caches/TimelineReviewer-dev/tools/node_modules/.bin}"
if ! command -v pnpm >/dev/null 2>&1 && [ -x "$TOOLS_BIN/pnpm" ]; then export PATH="$TOOLS_BIN:$PATH"; fi
# A --release build runs the ui build inside each --_inner child instead (below), so no caller can
# hand the child a ui/dist and a matching digest it built some other way.
if [ "$INNER" = 0 ] && [ "$IMAGES_ONLY" = 0 ] && [ "$SKIP_UI" = 0 ]; then
  if [ "$DRY" = 1 ]; then
    if [ "$RELEASE" = 1 ]; then echo "DRY-RUN: pnpm -C ui build   (in each --_inner child, under the lock)"
    else echo "DRY-RUN: pnpm -C ui build"; fi
  elif [ "$RELEASE" = 1 ]; then
    :   # built in the child
  else
    log "building ui/dist on the Mac"
    pnpm -C ui build || die "pnpm -C ui build failed"
  fi
fi

# Digest of ui/dist: a sorted file list with a content hash each, hashed once more.
ui_digest() {
  ( cd ui/dist && find . -type f -print0 | LC_ALL=C sort -z | xargs -0 shasum -a 256 | shasum -a 256 | cut -d' ' -f1 )
}
if [ "$RELEASE" = 1 ] && [ "$IMAGES_ONLY" = 0 ] && [ "$DRY" = 0 ]; then
  if [ "$INNER" = 0 ]; then
    unset TLR_UI_DIGEST   # a --release child takes no digest from anyone; it builds ui/dist itself
  else
    log "building ui/dist in the lock-holding child"
    rm -rf ui/dist
    pnpm -C ui build || die "pnpm -C ui build failed"
    [ -f ui/dist/index.html ] || die "ui/dist/index.html is missing"
    unset TLR_UI_DIGEST
  fi
elif [ "$IMAGES_ONLY" = 0 ] && [ "$DRY" = 0 ]; then   # every other build path, the --_inner child included
  [ -f ui/dist/index.html ] || die "ui/dist/index.html is missing"
  if [ "$INNER" = 0 ]; then
    # The parent vouches for the ui build it just ran (or the --skip-ui tree); the child checks it.
    TLR_UI_DIGEST="$(ui_digest)"; export TLR_UI_DIGEST
  else
    [ -n "${TLR_UI_DIGEST:-}" ] || die "--_inner is internal: TLR_UI_DIGEST is not set (only the parent run passes it)"
    [ "$(ui_digest)" = "$TLR_UI_DIGEST" ] || die "--_inner: ui/dist changed since the parent built it"
  fi
fi

mkdir -p "$OUT_DIR"

# Files that never go into the build volume, even when .gitignore does not hide them.
# Listing is: tracked + untracked-not-ignored files, minus these, minus files deleted from the tree.
source_list() {
  git ls-files -z -co --exclude-standard | python3 -c '
import os, sys
SKIP_PREFIX = (b"porting-notes/", b".claude/", b".beads/", b"rea/", b"TimelineExplorer", b"scratchpad/", b"target/", b"node_modules/")
SKIP_EXACT = (b"CLAUDE.md", b"AGENTS.md")
for p in sys.stdin.buffer.read().split(b"\0"):
    if not p or p in SKIP_EXACT or p.startswith(SKIP_PREFIX) or b"/node_modules/" in p:
        continue
    if os.path.lexists(p):
        sys.stdout.buffer.write(p + b"\0")
'
  # ui/dist is gitignored but is the app's frontend.
  if [ -d ui/dist ]; then find ui/dist -type f -print0; fi
}

# ---- one arch, run under one heavy lock --------------------------------------------------------
run_arch() {
  local ARCH="$1" TAG PLATFORM AMAN LOCK
  TAG="tlr-linux-build:$ARCH"
  PLATFORM="$(platform_for "$ARCH")"
  if [ "$IMAGES_ONLY" = 1 ]; then
    AMAN="$OUT_DIR/manifest-$APP_VERSION-$ARCH-image.txt"
  else
    AMAN="$OUT_DIR/manifest-$APP_VERSION-$ARCH.txt"
  fi
  {
    echo "TimelineReviewer Linux build manifest ($ARCH)"
    echo "app_version=$APP_VERSION"
    echo "base_image=ubuntu:22.04@$BASE_IMAGE_DIGEST"
    # shellcheck disable=SC2153  # RUSTUP_VERSION comes from the sourced pins.env
    echo "rust_version=$RUST_VERSION rustup_version=$RUSTUP_VERSION"
    echo "tauri_cli_version=$TAURI_CLI_VERSION"
    echo "runtime_release=$RUNTIME_RELEASE runtime_pubkey_fpr=$RUNTIME_PUBKEY_FPR"
    echo "SOURCE_DATE_EPOCH=$EPOCH"
    echo "git_head=$GIT_HEAD changed_files=$GIT_CHANGED"
    echo "cargo_build_jobs=$JOBS ($JOBS_WHY)"
  } > "$AMAN.tmp"
  TMPS+=("$AMAN.tmp")
  log "=== $ARCH ($PLATFORM) ==="

  if [ "$DRY" = 1 ]; then echo "DRY-RUN: cargo xtask disk-check --need 14"; else cargo xtask disk-check --need 14; fi

  local T0 IMG_SECS
  T0="$(now)"
  HEAVY docker build --platform "$PLATFORM" \
    --build-arg "RUST_VERSION=$RUST_VERSION" --build-arg "TAURI_CLI_VERSION=$TAURI_CLI_VERSION" \
    -t "$TAG" "$LIN"
  IMG_SECS=$(( $(now) - T0 ))

  if [ "$DRY" = 0 ]; then
    local DPKG VERS IMG_BYTES TOOLS EXPECT CID TMPD DPKG_SHA f
    DPKG="$(cargo xtask heavy -- docker run --rm --platform "$PLATFORM" "$TAG" cat /opt/manifest/dpkg.txt)"
    VERS="$(cargo xtask heavy -- docker run --rm --platform "$PLATFORM" "$TAG" cat /opt/manifest/versions.txt)"
    IMG_BYTES="$(docker image inspect "$TAG" --format '{{.Size}}')"

    # Tool hashes: copy the four files out of a fresh, never-started container and hash them here
    # with the Mac's shasum, not the image's own tools. A fresh container is the pristine image
    # layer, so the bundler's linuxdeploy patch (it only ever lands in a build container) is absent.
    TMPD="$(mktemp -d)"
    TMPS+=("$TMPD")
    CID="$(cargo xtask heavy -- docker create --platform "$PLATFORM" "$TAG")"
    for f in "/opt/xdg-cache/tauri/AppRun-$ARCH" \
             "/opt/xdg-cache/tauri/linuxdeploy-$LINUXDEPLOY_COMMIT-$ARCH.AppImage" \
             "/opt/xdg-cache/tauri/linuxdeploy-plugin-appimage.AppImage" \
             "/opt/appimage/runtime-$ARCH"; do
      cargo xtask heavy -- docker cp "$CID:$f" "$TMPD/" >/dev/null
    done
    cargo xtask heavy -- docker rm -f "$CID" >/dev/null
    TOOLS="$(cd "$TMPD" \
      && shasum -a 256 "AppRun-$ARCH" "linuxdeploy-$LINUXDEPLOY_COMMIT-$ARCH.AppImage" \
           linuxdeploy-plugin-appimage.AppImage "runtime-$ARCH")"
    rm -rf "$TMPD"
    EXPECT="$(printf '%s\n' \
      "$(var "APPRUN_SHA256_$ARCH")  AppRun-$ARCH" \
      "$(var "LINUXDEPLOY_SHA256_$ARCH")  linuxdeploy-$LINUXDEPLOY_COMMIT-$ARCH.AppImage" \
      "$(var "LDAI_PLUGIN_SHA256_$ARCH")  linuxdeploy-plugin-appimage.AppImage" \
      "$(var "RUNTIME_SHA256_$ARCH")  runtime-$ARCH")"
    [ "$TOOLS" = "$EXPECT" ] || die "$ARCH: tool hashes in the image differ from scripts/linux/pins.env"
    printf '%s\n' "$VERS" | grep -q "^tauri-cli $TAURI_CLI_VERSION\$" \
      || die "$ARCH: cargo tauri --version is not $TAURI_CLI_VERSION (got: $(printf '%s' "$VERS" | tr '\n' ' '))"
    printf '%s\n' "$VERS" | grep -q "^rustc $RUST_VERSION " \
      || die "$ARCH: rustc is not $RUST_VERSION"

    # Package list: must equal the recorded one unless --update-manifest.
    LOCK="$LIN/dpkg-$ARCH.txt"
    if [ "$UPDATE" = 1 ]; then
      printf '%s\n' "$DPKG" > "$LOCK"; log "$ARCH: recorded $(wc -l < "$LOCK" | tr -d ' ') packages in scripts/linux/dpkg-$ARCH.txt"
    elif [ ! -f "$LOCK" ]; then
      die "$ARCH: no recorded package list. Run once with --update-manifest."
    elif [ "$(cat "$LOCK")" != "$DPKG" ]; then
      diff <(cat "$LOCK") <(printf '%s\n' "$DPKG") | head -20 || true
      die "$ARCH: image package list differs from scripts/linux/dpkg-$ARCH.txt. Review it, then pass --update-manifest."
    fi
    DPKG_SHA="$(printf '%s\n' "$DPKG" | shasum -a 256 | cut -d' ' -f1)"
    {
      echo "[$ARCH]"
      echo "image=$TAG size_bytes=$IMG_BYTES image_build_seconds=$IMG_SECS"
      echo "dpkg_list_sha256=$DPKG_SHA packages=$(printf '%s\n' "$DPKG" | wc -l | tr -d ' ')"
      printf '%s\n' "$VERS" | sed 's/^/version: /'
      printf '%s\n' "$TOOLS" | sed 's/^/tool: /'
    } >> "$AMAN.tmp"
    log "$ARCH: image ok ($(( IMG_BYTES / 1000000 )) MB, ${IMG_SECS}s)"
  fi

  if [ "$IMAGES_ONLY" = 1 ]; then
    if [ "$DRY" = 1 ]; then rm -f "$AMAN.tmp"; else mv "$AMAN.tmp" "$AMAN"; fi
    return 0
  fi

  # ---- the build -----------------------------------------------------------------------
  local TARGET_VOL="tlr-linux-target-$ARCH" SRC_VOL="tlr-linux-src-$ARCH"
  local REG_VOL="tlr-linux-cargo-registry"   # shared by both arches (registry sources are arch-free)
  local ARCH_OUT="$OUT_DIR/$ARCH" NAME="TimelineReviewer_${APP_VERSION}_${ARCH}.AppImage"
  mkdir -p "$ARCH_OUT"

  # Source: tauri-build writes src-tauri/gen and a Rust test writes ui/tests/unit/ipc-samples.json,
  # so the build needs a writable tree. The Mac tree is never mounted read-write. The filtered file
  # list (see source_list) is streamed as a tar into a per-arch volume, which is wiped first.
  local LIST TAR DK
  LIST="$(mktemp)"
  TMPS+=("$LIST")
  source_list > "$LIST"
  # COPYFILE_DISABLE=1 and --no-xattrs: no AppleDouble ._* files or xattr headers from macOS tar.
  TAR=(env COPYFILE_DISABLE=1 tar --no-xattrs --null -T "$LIST" -cf -)
  # shellcheck disable=SC2016  # the $ and quotes belong to the container's shell, not this one
  DK=(docker run -i --rm --platform "$PLATFORM" -v "$SRC_VOL:/work" "$TAG"
      bash -c 'find /work -mindepth 1 -delete && tar -xf - -C /work')
  if [ "$DRY" = 1 ]; then
    printf 'DRY-RUN: (%s files) ' "$(tr -cd '\0' < "$LIST" | wc -c | tr -d ' ')"
    printf ' %q' "${TAR[@]}"; printf ' | cargo xtask heavy --'; printf ' %q' "${DK[@]}"; printf '\n'
  else
    log "$ARCH: copying source into volume $SRC_VOL"
    "${TAR[@]}" | cargo xtask heavy -- "${DK[@]}"
  fi
  rm -f "$LIST"

  local RUN T1 STAMPF BUILD_SECS
  STAMPF="$(mktemp)"
  TMPS+=("$STAMPF")
  RUN=(docker run --rm --platform "$PLATFORM"
    -e "CARGO_BUILD_JOBS=$JOBS" -e CARGO_TARGET_DIR=/target -e "SOURCE_DATE_EPOCH=$EPOCH"
    -e CI=1 -e "TLR_APP_VERSION=$APP_VERSION" -e "TLR_ARCH=$ARCH"
    -v "$SRC_VOL:/work"
    -v "$LIN/tauri.linux.conf.json:/opt/tle-config/tauri.linux.conf.json:ro"
    -v "$LIN/pins.env:/opt/tle-config/pins.env:ro"
    -v "$LIN/verify-tools.sh:/opt/tle-config/verify-tools.sh:ro"
    -v "$LIN/build-inner.sh:/opt/tle-config/build-inner.sh:ro"
    -v "$REG_VOL:/opt/cargo/registry" -v "$TARGET_VOL:/target" -v "$ARCH_OUT:/out"
    "$TAG" /opt/tle-config/build-inner.sh)
  T1="$(now)"
  HEAVY "${RUN[@]}"
  BUILD_SECS=$(( $(now) - T1 ))

  if [ "$DRY" = 1 ]; then
    echo "DRY-RUN: scripts/linux/audit-appimage.sh $ARCH_OUT/$NAME --arch $ARCH"
    rm -f "$AMAN.tmp" "$STAMPF"; return 0
  fi

  # The manifest records only the AppImage this run produced: the exact name, newer than the stamp.
  local F="$ARCH_OUT/$NAME" TV_BYTES SUM
  [ -f "$F" ] && [ "$F" -nt "$STAMPF" ] || die "$ARCH: no fresh $NAME in $ARCH_OUT; nothing recorded, volumes kept"
  rm -f "$STAMPF"
  # Static contents audit (AC-2.1 to AC-2.4): a failure stops the run before the checksum and the
  # manifest are written, and the build volumes are kept.
  log "$ARCH: auditing $NAME"
  "$LIN/audit-appimage.sh" "$F" --arch "$ARCH" || die "$ARCH: the AppImage audit failed (see the lines above); no checksum or manifest written, volumes kept"
  TV_BYTES="$(cargo xtask heavy -- docker run --rm -v "$TARGET_VOL:/target" "$TAG" du -sb /target | cut -f1)"
  SUM="$(shasum -a 256 "$F" | cut -d' ' -f1)"
  rm -f "$F.sha256"   # only this file's checksum is replaced; other artifacts keep theirs
  printf '%s  %s\n' "$SUM" "$NAME" > "$F.sha256"
  {
    echo "build_seconds=$BUILD_SECS target_volume_bytes=$TV_BYTES"
    echo "artifact: $NAME sha256=$SUM bytes=$(stat -f %z "$F")"
    echo "audit: scripts/linux/audit-appimage.sh passed"
  } >> "$AMAN.tmp"
  mv "$AMAN.tmp" "$AMAN"
  if [ "$DROP" = 1 ]; then
    cargo xtask heavy -- docker volume rm "$TARGET_VOL" "$SRC_VOL" >/dev/null
    log "$ARCH: target and source volumes removed"
  fi
}

# ---- main ------------------------------------------------------------------------------------
if [ "$INNER" = 1 ]; then
  run_arch "$ARCHES"   # the parent passes exactly one arch
  exit 0
fi

for ARCH in $ARCHES; do
  if [ "$DRY" = 1 ]; then
    run_arch "$ARCH"
  else
    # Re-run this script as the lock holder: the whole arch sequence shares one heavy lock, and the
    # nested `cargo xtask heavy` calls inside see TLR_HEAVY_LOCK_HELD and skip re-acquiring.
    cargo xtask heavy -- "$SELF" ${PASS[@]+"${PASS[@]}"} --arch "$ARCH" --_inner
  fi
done

if [ "$DRY" = 1 ]; then log "dry run complete; no manifest written"; else
  # Combined manifest: every per-arch file present, so a one-arch run keeps the other.
  MANIFEST="$OUT_DIR/manifest-$APP_VERSION.txt"
  TMPS+=("$MANIFEST.tmp")
  { echo "TimelineReviewer Linux build manifest (combined, $(date -u +%Y-%m-%dT%H:%M:%SZ))"
    for a in aarch64 x86_64; do
      for f in "$OUT_DIR/manifest-$APP_VERSION-$a.txt" "$OUT_DIR/manifest-$APP_VERSION-$a-image.txt"; do
        if [ -f "$f" ]; then echo; echo "== $(basename "$f") =="; cat "$f"; fi
      done
    done
  } > "$MANIFEST.tmp" && mv "$MANIFEST.tmp" "$MANIFEST"
  log "manifest: $MANIFEST"
fi
