#!/usr/bin/env bash
# Guest-side layer for a SIFT base. NOT WIRED IN, and never run by the kit yet (tle-ry9.45).
# Runs INSIDE an Ubuntu 22.04 x86_64 guest (the base install-base.sh --server builds), as the harness
# user over ssh, with sudo. It installs SANS SIFT with the official sift-cli.
# Usage: provision-sift.sh <sift-cli-version> <sha256-of-sift-cli-linux> <desktop|server>
# The two release values come from the sift-cli GitHub release page and are checked on the host first
# (README.md, "Pin the installer"). This script stops if the downloaded file's hash differs.
set -euo pipefail
# Fail closed: these come from PINS.env (see the README) and the script refuses to run on any UNVERIFIED value.
# UNVERIFIED: the asset name, the release URL layout, and the install flags below were written from memory.
SIFT_CLI_ASSET=${SIFT_CLI_ASSET:-UNVERIFIED}
SIFT_INSTALL_FLAGS=${SIFT_INSTALL_FLAGS:-UNVERIFIED}   # e.g. the --mode and --user options, checked with: sift-cli install --help
for v in SIFT_CLI_ASSET SIFT_INSTALL_FLAGS; do
  case "${!v}" in *UNVERIFIED*) echo "provision-sift.sh: $v is UNVERIFIED; set it from the checked release (PINS.env) and retry" >&2; exit 4 ;; esac
done
[ $# -eq 3 ] || { echo "usage: $0 <version> <sha256> <desktop|server>" >&2; exit 2; }
ver=$1; want=$2; mode=$3
case "$mode" in desktop|server) ;; *) echo "mode must be desktop or server" >&2; exit 2 ;; esac
[ "$(uname -m)" = x86_64 ] || { echo "SIFT is x86_64 only" >&2; exit 2; }
. /etc/os-release
[ "${VERSION_ID:-}" = "22.04" ] || { echo "sift-cli targets Ubuntu 22.04; this is ${VERSION_ID:-unknown}" >&2; exit 2; }
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
url="https://github.com/teamdfir/sift-cli/releases/download/$ver/$SIFT_CLI_ASSET"
curl -fsSL -o "$work/sift-cli" "$url"
got=$(sha256sum "$work/sift-cli" | awk '{print $1}')
[ "$got" = "$want" ] || { echo "sift-cli hash $got, expected $want" >&2; exit 1; }
chmod +x "$work/sift-cli"
# --user names the account SIFT configures; --mode=desktop adds the GUI tools. Needs network for apt and salt. Flag names are from memory of the sift-cli README, not checked (README.md, "Unverified").
# shellcheck disable=SC2086  # SIFT_INSTALL_FLAGS holds several words on purpose
sudo "$work/sift-cli" install $SIFT_INSTALL_FLAGS --mode="$mode"
