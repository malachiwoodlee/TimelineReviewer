# Input verbs for the scripted app steps: one set for Xorg (xdotool) and Wayland (ydotool).
# Sourced after gui.sh. Coordinates are screen pixels on the guest's 1280x800 display.
# shellcheck shell=bash
#
# Wayland notes (measured on Ubuntu 24.04 with ydotool 0.1.8):
#   - `ydotool mousemove X Y` moves the pointer to X,Y from the corner, one for one, only when the
#     pointer acceleration profile is flat. prep.sh sets `accel-profile flat` for the Wayland session;
#     with the default profile the pointer lands at twice the coordinates.
#   - `ydotool click 0xC0` is a left click, 0x40 presses and 0x80 releases the left button.
#   - Every ydotool call creates and removes a virtual input device (and needs root for /dev/uinput).
#   - `ydotool key` is no use for chords: it reads each argument as a name it only half understands
#     ("Escape" types an "e", "30:1" types a "3"). Key chords go through uinput_keys.py (evdev codes,
#     one virtual keyboard per call). `ydotool type` works for text, `ydotool click` for the pointer.
#   - The window sits a few pixels lower than on Xorg (the client-side title bar is taller), and
#     popup menu items are spaced 29 px apart, not 26. The X11 coordinates the steps use are translated
#     in in_ty: menu bar +2, popup items by the spacing ratio (IN_POPUP=1), page content +6. A caller
#     sets IN_RAW=1 for coordinates it measured on Wayland itself (the exit dialog, the Messages panel).
in_wayland() { [ "${XDG_SESSION_TYPE:-}" = wayland ]; }
UINPUT_PY="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/uinput_keys.py"

# Ubuntu 22.04 (GNOME 42, Xorg) draws the same window about 4 px further right and 5 px (menu bar) to 9 px (page
# content) higher than 24.04, where the coordinates in appdrive.sh were measured (tle-ry9.11, aarch64: File menu at
# 90,76 against 86,81; Find box at y 139 against 147; first grid row at y 252 against 261). Wayland on 22.04 is not
# calibrated. A coordinate given to rclick/rmove is never shifted.
IN_DX=0; IN_DY1=0; IN_DY2=0
if ! in_wayland && grep -q '^VERSION_ID="22.04"' /etc/os-release 2> /dev/null; then IN_DX=4; IN_DY1=-5; IN_DY2=-9; fi
in_tx() { if [ -n "${IN_RAW:-}" ]; then echo "$1"; else echo $(($1 + IN_DX)); fi; }  # in_tx <x>
in_ty() { # in_ty <y>: the y to use on this session
  local y=$1
  if ! in_wayland && [ -z "${IN_RAW:-}" ]; then
    if [ -n "${IN_POPUP:-}" ] || [ "$y" -lt 100 ]; then echo $((y + IN_DY1)); else echo $((y + IN_DY2)); fi
  elif ! in_wayland || [ -n "${IN_RAW:-}" ]; then echo "$y"
  elif [ -n "${IN_POPUP:-}" ]; then awk -v y="$y" 'BEGIN { printf "%d", 113 + (y - 108) * 29.5 / 26 }'
  elif [ "$y" -lt 100 ]; then echo $((y + 2))
  else echo $((y + 6)); fi
}
pclick() { IN_POPUP=1 in_click "$@"; }   # a click on a popup menu item (X11 coordinates)
pmove()  { IN_POPUP=1 in_move "$@"; }
rclick() { IN_RAW=1 in_click "$@"; }     # a click at Wayland-measured coordinates on any session
rmove()  { IN_RAW=1 in_move "$@"; }

# in_key ctrl+shift+e | Return | Escape | Next | ctrl+Return ...   (xdotool names)
in_key() {
  if ! in_wayland; then xdotool key --clearmodifiers "$1"; return; fi
  sudo python3 -I "$UINPUT_PY" chord "$1" > /dev/null 2>&1
}
in_type() {
  if in_wayland; then ydo type "$1" > /dev/null 2>&1; else xdotool type --delay 40 -- "$1"; fi
}
in_move() {
  local y x; y=$(in_ty "$2"); x=$(in_tx "$1")
  if in_wayland; then ydo mousemove "$1" "$y" > /dev/null 2>&1; else xdotool mousemove "$x" "$y"; fi
  sleep 0.25
}
in_click() { # in_click [x y]
  [ $# -lt 2 ] || in_move "$1" "$2"
  if in_wayland; then ydo click 0xC0 > /dev/null 2>&1; else xdotool click 1; fi
  sleep 0.3
}
in_mclick() { # in_mclick ctrl|super|shift x y: one click with the modifier held
  local mod=$1; in_move "$2" "$3"
  if in_wayland; then
    # The modifier is held by the uinput keyboard while ydotool clicks (the click runs as a child of it).
    sudo python3 -I "$UINPUT_PY" hold "$mod" -- sudo env "YDOTOOL_SOCKET=${YDOTOOL_SOCKET:-}" ydotool click 0xC0 > /dev/null 2>&1
  else
    # Separate calls with short gaps, and a release of every modifier at the end: a one-line
    # `keydown super click 1 keyup super` once left Super held (xinput showed key 133 down), and
    # every later click and chord then went to GNOME as Super+something.
    xdotool keydown "$mod"; sleep 0.2; xdotool click 1; sleep 0.2; xdotool keyup "$mod"
    xdotool keyup Super_L Super_R Control_L Control_R Shift_L Shift_R Alt_L Alt_R
  fi
  sleep 0.4
}
in_down() { if in_wayland; then ydo click 0x40 > /dev/null 2>&1; else xdotool mousedown 1; fi; sleep 0.3; }
in_up()   { if in_wayland; then ydo click 0x80 > /dev/null 2>&1; else xdotool mouseup 1; fi; sleep 0.3; }
# in_drag x1 y1 x2 y2 [hold-shot-label]: press at 1, walk to 2 in 8 steps, optionally take a screenshot
# while the button is still down (needs shot()), then release.
in_drag() {
  local x1=$1 y1=$2 x2=$3 y2=$4 label=${5:-} i x y
  if in_wayland; then
    # ydotool cannot keep a button held across moves (every move goes through the screen's corner), so
    # Wayland drags use a virtual absolute pointer (uinput_keys.py drag). With a label, the button is
    # held 4 s at the end and the shot is taken while it is down.
    local ya yb hold=0.8
    ya=$(in_ty "$y1"); yb=$(in_ty "$y2"); [ -z "$label" ] || hold=4
    sudo python3 -I "$UINPUT_PY" drag "$x1" "$ya" "$x2" "$yb" "$hold" > /dev/null 2>&1 &
    local dpid=$!
    if [ -n "$label" ]; then sleep 3.2; shot "$label"; fi
    wait "$dpid" 2> /dev/null || true
    sleep 0.5
    return 0
  fi
  in_move "$x1" "$y1"; in_down
  for i in 1 2 3 4 5 6 7 8; do
    x=$(( x1 + (x2 - x1) * i / 8 )); y=$(( y1 + (y2 - y1) * i / 8 ))
    in_move "$x" "$y"; sleep 0.12
  done
  sleep 0.8
  if [ -n "$label" ]; then shot "$label"; fi
  in_up
}
