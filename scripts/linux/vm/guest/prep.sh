#!/usr/bin/env bash
# Run first in BOTH passes (control and app), so the scripted-GUI tool is on the host in both and
# the control diff subtracts everything its install touches. Packages go into the run's qcow2
# overlay only; the base image stays as installed.
# Usage: prep.sh <xorg|wayland>
#   xorg    installs xdotool and switches GDM to an Xorg session (xdotool drives X11 only).
#   wayland installs ydotool (uinput; works on both) and leaves GDM on its default session.
# shellcheck disable=SC2024  # the log redirections write to $KIT_WORK, which this user owns
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=common.sh
. "$(dirname "$0")/common.sh"
session=${1:-xorg}
sudo install -d -o "$(id -u)" -g "$(id -g)" "$KIT_WORK"
# Evidence for the clean-host claim: the package list of the base as installed, before anything
# below runs, and again after. pass.sh copies both lists and their diff into the results.
dpkg-query -W > "$KIT_WORK/pkgs-before.txt"
# update-notifier opens "Software Updater" and "Ubuntu ... Upgrade Available" windows a few minutes
# after login. They take keyboard focus and pointer clicks in the middle of a scripted run. Keep it out
# of the next session start now; the running copy is stopped below, after the session is up. System
# configuration in the run's overlay only, the same class as the base's other test settings.
sudo mv /etc/xdg/autostart/update-notifier.desktop /etc/xdg/autostart/update-notifier.desktop.disabled 2> /dev/null || true
export DEBIAN_FRONTEND=noninteractive
log "apt install for session=$session"
sudo apt-get update -qq
case "$session" in
  xorg)
    sudo apt-get install -y -qq xdotool >"$KIT_WORK/apt-install.log" 2>&1
    sudo sed -i.bak 's/^#\?WaylandEnable=.*//' /etc/gdm3/custom.conf
    sudo sed -i 's/^\[daemon\]/[daemon]\nWaylandEnable=false/' /etc/gdm3/custom.conf
    sudo systemctl restart gdm3
    ;;
  wayland)
    # Ubuntu's default session. ydotool (uinput) works there; it installs in both passes.
    sudo apt-get install -y -qq ydotool >"$KIT_WORK/apt-install.log" 2>&1
    ;;
  *) echo "session must be xorg or wayland" >&2; exit 2 ;;
esac
dpkg-query -W > "$KIT_WORK/pkgs-after.txt"
# Wait for the autologin desktop session to come back.
shell_tries=90; [ "$(uname -m)" = x86_64 ] && shell_tries=450   # 2 s each; x86_64 guests run under TCG (about 4x slower, appdrive.sh SLOW)
for _ in $(seq 1 "$shell_tries"); do
  pgrep -u "$(id -u)" -x gnome-shell >/dev/null && break
  sleep 2
done
pgrep -u "$(id -u)" -x gnome-shell >/dev/null || { log "no gnome-shell after prep"; exit 3; }
# Two desktop settings the scripted GUI steps depend on, set here (before any snapshot, in both passes)
# through the session's own bus: (1) mutter's window-move modifier is Super, so a Super+click never
# reaches the app (AC-6.6 would pass without testing anything); an empty modifier lets it through.
# (2) ydotool 0.1.8 places the pointer at twice the requested coordinates under the default
# acceleration profile; a flat profile makes it exact.
# Stop this session's update-notifier and update-manager by pid (the Wayland path never restarts the session).
for p in $(pgrep -u "$(id -u)" -x update-notifier; pgrep -u "$(id -u)" -x update-manager; pgrep -u "$(id -u)" -f check-new-release-gtk); do kill "$p" 2> /dev/null || true; done
# The "Upgrade Available" window comes from check-new-release-gtk, started at login; never prompt for a release.
sudo sed -i 's/^Prompt=.*/Prompt=never/' /etc/update-manager/release-upgrades
DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/$(id -u)/bus"
export DBUS_SESSION_BUS_ADDRESS
# Each setting is written, read back, and recorded as a status line in $KIT_WORK/prep-status.txt
# (name=ok or name=FAILED:reason). appdrive.sh copies the file into the results and marks the checks
# that depend on a failed setting BLOCKED instead of letting them PASS.
: > "$KIT_WORK/prep-status.txt"
prep_setting() { # prep_setting <status-name> <schema> <key> <value-to-set> <expected-read-back>
  local name=$1 schema=$2 key=$3 val=$4 want=$5 got
  if ! gsettings set "$schema" "$key" "$val" 2> "$KIT_WORK/prep-gsettings.err"; then
    echo "$name=FAILED:set: $(head -c 100 "$KIT_WORK/prep-gsettings.err")" >> "$KIT_WORK/prep-status.txt"; log "could not set $name"; return 0
  fi
  got=$(gsettings get "$schema" "$key" 2> /dev/null) || got="(unreadable)"
  if [ "$got" = "$want" ]; then echo "$name=ok" >> "$KIT_WORK/prep-status.txt"
  else echo "$name=FAILED:reads back '$got', wanted '$want'" >> "$KIT_WORK/prep-status.txt"; log "$name reads back '$got'"; fi
}
prep_setting mouse_button_modifier org.gnome.desktop.wm.preferences mouse-button-modifier '""' "''"
prep_setting accel_profile org.gnome.desktop.peripherals.mouse accel-profile flat "'flat'"
prep_setting pointer_speed org.gnome.desktop.peripherals.mouse speed 0 "0.0"
# A Super key press and release with no other key opens the Activities overview (GNOME 42 did on every
# Super+click of the AC-6.6 check: the screenshot showed the overview). An empty overlay key turns that off.
prep_setting overlay_key org.gnome.mutter overlay-key '""' "''"
# A known file in $HOME. Every snapshot must list it (snapdiff.py check), so an empty or partial
# find run cannot pass as "nothing changed".
echo "tlr canary" > "$HOME/.tlr-canary"
log "prep done"
