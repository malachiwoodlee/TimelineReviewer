#!/usr/bin/env bash
# Download one Ubuntu ISO and verify it against Ubuntu's own SHA256SUMS.
# Hosts allowed: releases.ubuntu.com and cdimage.ubuntu.com only. Output: $VM_ISO_DIR/<name>.
# Usage: fetch-iso.sh <name.iso> <url-of-the-release-directory>
#   fetch-iso.sh ubuntu-24.04.5-desktop-arm64.iso https://cdimage.ubuntu.com/releases/24.04/release
# Appends "<sha256>  <name>  <url>" to iso-hashes.txt beside this script when not already recorded.
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=lib.sh
. "$(dirname "$0")/lib.sh"
[ $# -eq 2 ] || die "usage: $0 <name.iso> <release-dir-url>"
name=$1; base=${2%/}
case "$base" in
  https://releases.ubuntu.com/*|https://cdimage.ubuntu.com/*) ;;
  *) die "refusing host: ISOs come only from releases.ubuntu.com or cdimage.ubuntu.com" ;;
esac
mkdir -p "$VM_ISO_DIR"
sums=$(curl -fsSL "$base/SHA256SUMS") || die "cannot fetch $base/SHA256SUMS"

# The sums file must carry a good signature from Ubuntu's CD image signing key, pinned here by
# fingerprint ("Ubuntu CD Image Automatic Signing Key (2012)"; the fingerprint also appears in the
# signature itself on 2026-11-21). A short GNUPGHOME keeps dirmngr's socket path under the limit.
PINNED_FPR=843938DF228D22F7B3742BC0D94AA3F0EFE21092
gh=$(mktemp -d /tmp/tlrgpg.XXXXXX); chmod 700 "$gh"
trap 'GNUPGHOME=$gh gpgconf --kill all 2>/dev/null; rm -rf "$gh"' EXIT
printf '%s\n' "$sums" > "$gh/SHA256SUMS"
curl -fsSL "$base/SHA256SUMS.gpg" -o "$gh/SHA256SUMS.gpg" || die "cannot fetch $base/SHA256SUMS.gpg"
export GNUPGHOME=$gh
gpg --batch -q --keyserver hkps://keyserver.ubuntu.com --recv-keys "$PINNED_FPR" 2>/dev/null \
  || die "could not fetch Ubuntu's signing key $PINNED_FPR"
status=$(gpg --batch --status-fd 1 --verify "$gh/SHA256SUMS.gpg" "$gh/SHA256SUMS" 2>/dev/null || true)
printf '%s\n' "$status" | grep -q "^\[GNUPG:\] VALIDSIG $PINNED_FPR " \
  || die "SHA256SUMS.gpg is not a valid signature by $PINNED_FPR"
log "SHA256SUMS signature verified against pinned key $PINNED_FPR"
want=$(printf '%s\n' "$sums" | awk -v n="*$name" '$2==n {print $1}')
[ -n "$want" ] || die "$name is not listed in $base/SHA256SUMS"
out="$VM_ISO_DIR/$name"
curl -fL -C - -o "$out" "$base/$name"
got=$(shasum -a 256 "$out" | awk '{print $1}')
if [ "$got" != "$want" ]; then
  rm -f "$out"
  die "SHA-256 mismatch for $name: got $got, Ubuntu lists $want (file deleted)"
fi
log "verified $name sha256=$got"
rec="$VM_KIT_DIR/iso-hashes.txt"
grep -q "^$got " "$rec" 2>/dev/null || echo "$got  $name  $base/SHA256SUMS" >> "$rec"
