#!/usr/bin/env bash
# Fail-closed gate for the recipe pins. Usage: check-pins.sh [NAME...]
# With names, only those pins must be set (a Debian-only run needs DEBIAN_CD_KEY_FPR and GDM_CONF_DEBIAN).
# With no names, every pin in PINS.env must be set. Exits 1 while any needed value is UNVERIFIED or empty.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
bad=0
check() {
  local v
  v=$(awk -F= -v k="$1" '$1==k {print substr($0, length(k)+2); exit}' "$here/PINS.env")
  case "$v" in
    ""|*UNVERIFIED*) echo "check-pins: $1 is UNVERIFIED; fetch it from the official source and set it in PINS.env" >&2; bad=1 ;;
  esac
}
if [ $# -gt 0 ]; then
  for k in "$@"; do check "$k"; done
else
  for k in $(awk -F= '/^[A-Z0-9_]+=/ {print $1}' "$here/PINS.env"); do check "$k"; done
fi
exit "$bad"
