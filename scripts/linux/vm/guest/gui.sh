# Scripted GUI steps for the app pass. Sourced after prep.sh. On an Xorg session (prep.sh xorg) the
# helpers use xdotool: gui_wait_title, gui_key, gui_type, gui_click. On a Wayland session (prep.sh
# wayland) only ydotool is installed, run as root through ydo(); gui_selftest uses it, and the
# xdotool helpers do not work there (no window-title query on Wayland).
# shellcheck shell=bash
# session_env_import: copy the desktop session's whole environment into this shell, read from the
# session's gnome-shell process, so an app started from an ssh pass sees what it would see when the
# examiner starts it from a terminal (DBUS_SESSION_BUS_ADDRESS, XDG_*, WAYLAND_DISPLAY, GTK and
# locale settings, not just DISPLAY and XAUTHORITY). Skips only per-shell and ssh variables.
# Sets SESSION_ENV_COUNT to the number of variables imported (not a subshell, so the exports stay).
session_env_import() {
  local pid kv k n=0
  SESSION_ENV_COUNT=0
  pid=$(pgrep -u "$(id -u)" -x gnome-shell | head -1)
  [ -n "$pid" ] && [ -r "/proc/$pid/environ" ] || { echo "session_env_import: no gnome-shell environ" >&2; return 1; }
  while IFS= read -r -d '' kv; do
    k=${kv%%=*}
    case "$k" in _|PWD|OLDPWD|SHLVL|SSH_*) continue ;; esac
    # shellcheck disable=SC2163  # $kv is a NAME=value string on purpose
    export "$kv"
    n=$((n + 1))
  done < "/proc/$pid/environ"
  SESSION_ENV_COUNT=$n
}
gui_env() {
  session_env_import || export DISPLAY=:0
}
# ydotool needs its daemon (and /dev/uinput, so root). The socket lives in the kit's tmpfs work dir.
ydotool_start() {
  export YDOTOOL_SOCKET="$KIT_WORK/ydotool.sock"
  # ydotool writes through /dev/uinput. Without the module it aborts with a core dump, and the
  # crash handler (apport, update-notifier-crash, a launchpadlib cache in /tmp) then writes
  # randomly named files that no control pass can subtract. Load the module, and refuse to go on
  # without the device.
  sudo modprobe uinput 2> /dev/null || true
  [ -e /dev/uinput ] || { echo "ydotool_start: /dev/uinput is missing" >&2; return 1; }
  # Ubuntu 22.04 and 24.04 ship ydotool 0.1.8: no daemon, the client writes /dev/uinput itself (so it
  # needs root). Version 1.x has ydotoold; start it when it exists.
  if command -v ydotoold > /dev/null && ! pgrep -x ydotoold > /dev/null; then
    sudo -b sh -c "ydotoold --socket-path='$YDOTOOL_SOCKET' --socket-own='$(id -u):$(id -g)' > '$KIT_WORK/ydotoold.log' 2>&1"
    sleep 3
  fi
}
# ydo <ydotool args>: ydotool as root (uinput is root-only), keeping the socket variable.
ydo() { sudo env "YDOTOOL_SOCKET=${YDOTOOL_SOCKET:-}" ydotool "$@"; }
# gui_wait_title <regex> <timeout-s>: succeed when a window title matches.
gui_wait_title() {
  local re=$1 t=${2:-10}
  for _ in $(seq 1 "$t"); do
    xdotool search --name "$re" >/dev/null 2>&1 && return 0
    sleep 1
  done
  return 1
}
gui_key()   { xdotool key --clearmodifiers "$@"; }       # gui_key ctrl+o
gui_type()  { xdotool type --delay 40 -- "$1"; }
gui_click() { xdotool mousemove "$1" "$2" click 1; }     # gui_click x y
# Confirms the tool can drive the session. Xorg: prints the pointer position (xdotool). Wayland:
# presses and releases Shift through ydotool (uinput). Prints the session type it saw.
gui_selftest() {
  session_env_import || true
  echo "session_type=${XDG_SESSION_TYPE:-unknown} env_vars_imported=$SESSION_ENV_COUNT"
  case "${XDG_SESSION_TYPE:-}" in
    wayland) ydotool_start && ydo key 42:1 42:0 && echo "ydotool_key=ok" ;;
    *) xdotool getmouselocation ;;
  esac
}
