# The scripted app steps (tle-ry9.43): drive the real AppImage from the stick. Sourced by pass.sh,
# ac62b.sh, pull.sh and about.sh after common.sh, gui.sh and input.sh. Needs $res (the results
# folder) and, for the stick, $mnt. Every check appends one line to $res/checks.tsv:
#   id <TAB> PASS|FAIL|EYES|BLOCKED|SKIP <TAB> detail <TAB> screenshot
# BLOCKED means a precondition failed (a setting, a pull, an open), so the check proved nothing either way.
# EYES means the script took a screenshot and cannot judge it; a person or the verifier looks.
# Screenshots come from the host (shot-handler.sh, over QEMU's guestfwd) into results/<id>/screens/.
# Coordinates assume a 1280x800 display, the app maximized, and a stick whose Layouts/ and Settings/
# are fresh (a stick that an earlier run saved a column width on shifts the columns).
# shellcheck shell=bash
# shellcheck disable=SC2154  # res, mnt, here come from the sourcing script

KIT_BIN=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
ARCH=$(uname -m)
SLOW=1; [ "$ARCH" = x86_64 ] && SLOW=4          # TCG is about 4x slower than HVF for these waits
TITLE_LIMIT=10; [ "$ARCH" = x86_64 ] && TITLE_LIMIT=180   # AC-3.1
FIX=/opt/tlr-fixtures                           # an ext4 folder on the root disk, outside every snapshot root
SHOTN=0; LASTSHOT=""; APP_PID=""; APP_LOG=""; MSG_TEXT=""; WAIT_SECS=0; WIN_TITLE=""; T_START=0

nap() { sleep "$(awk -v a="$1" -v s="$SLOW" 'BEGIN { print a * s }')"; }
ck() { # ck <id> <PASS|FAIL|EYES|SKIP> <detail> [screenshot]
  printf '%s\t%s\t%s\t%s\n' "$1" "$2" "$3" "${4:-}" >> "$res/checks.tsv"
  log "check $1: $2 $3"
}

# ---- screenshots ---------------------------------------------------------------------------------
shot_request() { # one line to the host's shot service; prints its answer
  local r=""
  { exec 3<>/dev/tcp/10.0.2.100/4444 || exit 1; printf '%s\n' "$1" >&3; read -r -t 60 r <&3; printf '%s\n' "$r"; } 2> /dev/null
}
shot() { # shot <label>: sets LASTSHOT to the file name under the results folder
  local n r
  SHOTN=$((SHOTN + 1)); n=$(printf '%02d-%s' "$SHOTN" "$1")
  r=$(shot_request "$n") || r="fail connect"
  case "$r" in ok*) LASTSHOT="screens/$n.png" ;; *) LASTSHOT="(no screenshot: $r)"; log "shot $n: $r" ;; esac
}

# ---- desktop and app state ----------------------------------------------------------------------
x_titles() { # titles of the visible windows (Xorg only)
  in_wayland && return 0
  xdotool search --onlyvisible --name '.' 2> /dev/null | while read -r w; do xdotool getwindowname "$w" 2> /dev/null; done | sort -u
}
app_pid() { # the app's own process: its exe is <mount or extract folder>/usr/bin/timeline-reviewer
  # (pgrep -x cannot match: the kernel cuts the comm to 15 characters; pgrep -f would match this
  # script's own command line.)
  local p e
  for p in /proc/[0-9]*; do
    [ -O "$p" ] || continue
    e=$(readlink "$p/exe" 2> /dev/null) || continue
    case "$e" in */usr/bin/timeline-reviewer) echo "${p#/proc/}"; return 0 ;; esac
  done
  return 1
}
app_start() { # app_start <tag> <cwd> <command...>: start detached, stderr to app-stderr-<tag>.txt
  local tag=$1 cwd=$2; shift 2
  APP_LOG="$res/app-stderr-$tag.txt"; : > "$APP_LOG"
  # The redirections go on the whole subshell: otherwise the subshell keeps the caller's stdout (the ssh
  # channel) open until the app exits, and a phase that must return with the app still running (pull.sh
  # before) would hang its ssh call.
  ( cd "$cwd" && exec env TLR_LOAD_TRACE=1 setsid "$@" ) >> "$APP_LOG" 2>&1 < /dev/null &
  disown $! 2> /dev/null || true
  T_START=$(date +%s%N)
}
app_wait_window() { # wait for the main window; prints seconds to first title. Wayland has no title query.
  local i title="" t
  for i in $(seq 1 $((TITLE_LIMIT * 4 + 40))); do
    if in_wayland; then
      APP_PID=$(app_pid) && [ -n "$(pgrep -P "$APP_PID" -f WebKitWebProcess 2> /dev/null || true)" ] && { sleep 5; break; }
    else
      title=$(x_titles | grep -m1 '^TimelineReviewer v' || true)
      [ -z "$title" ] || break
    fi
    sleep 0.5
  done
  t=$(awk -v a="$T_START" -v b="$(date +%s%N)" 'BEGIN { printf "%.1f", (b - a) / 1e9 }')
  APP_PID=$(app_pid) || APP_PID=""
  WIN_TITLE=$title
  WAIT_SECS=$t
}
csv_sum() { python3 -I "$KIT_BIN/csvcheck.py" "$1" 2>&1 || true; }
maximize() { # Super+Up once the window takes keys; on Xorg, retry until the client is at least 1200 px wide
  local w i width=0
  nap 3
  # Wayland: a window started from an ssh session may not take the first Super+Up (no keyboard focus
  # yet), and a second one on a maximized window does nothing, so send it twice. Measured: one chord
  # sent after a title-bar click left the window unmaximized; the next one maximized it.
  if in_wayland; then in_key super+Up; nap 2; in_key super+Up; nap 2.5; return 0; fi
  for i in 1 2 3 4 5; do
    if ! in_wayland; then
      w=$(xdotool search --onlyvisible --name '^TimelineReviewer v' 2> /dev/null | tail -1)
      [ -z "$w" ] || xdotool windowactivate --sync "$w" 2> /dev/null || true
    fi
    sleep 0.5; in_key super+Up; nap 2
    in_wayland && return 0
    width=$(xdotool getwindowgeometry "$w" 2> /dev/null | awk '/Geometry/ {split($2, a, "x"); print a[1]}')
    [ "${width:-0}" -ge 1200 ] && { echo "maximized after $i try(ies), client width $width" >> "$res/app.txt"; return 0; }
  done
  echo "maximize failed: client width ${width:-?}" >> "$res/app.txt"
  return 1
}
wait_trace() { # wait_trace <pattern> <count> [seconds]: the stderr log holds >= count matching lines
  local pat=$1 want=$2 t=${3:-60} i
  for i in $(seq 1 $((t * 2))); do
    [ "$(grep -c -- "$pat" "$APP_LOG" 2> /dev/null || true)" -ge "$want" ] && return 0
    sleep 0.5
  done
  return 1
}
wait_file() { local f=$1 t=${2:-60} i; for i in $(seq 1 $((t * 2))); do [ -s "$f" ] && return 0; sleep 0.5; done; return 1; }
# No read on Wayland (every clipboard check there is EYES): clip.py starts GTK, which opens the user's dconf
# database, and a short-lived python3 that the 4 Hz process poll misses shows up as an unknown dconf writer
# in the AC-5.2 attribution (app-20261122-085223: python3.12 on /run/user/1000/dconf/user).
clip_text() { in_wayland && return 0; python3 -I "$KIT_BIN/clip.py" 2> /dev/null; }
clip_selftest() { in_wayland || clip_text > /dev/null || true; }
clip_set() { # clip_set <text>: own the clipboard with a sentinel, in the background (Xorg); gone when an app copies
  in_wayland && return 0
  python3 -I "$KIT_BIN/clip.py" set "$1" > /dev/null 2>&1 &
  sleep 1.2
  # Read it back: a sentinel that did not take is a failure of the caller's check, not a silent skip.
  [ "$(clip_text || true)" = "$1" ]
}
stick_ls() { ls -A "$mnt" | sort; }
title_present() { x_titles | grep -Eq "$1"; }  # Xorg: a visible window title matches

# meta_set <file> <mode> <xattr-name> <value>: chmod and a user xattr, each verified. chmod is read back with
# stat; the xattr through os.getxattr (getfattr is not on the stock image). Returns 0 only when both
# took; the "set" line in app.txt is written only then. A write that fails is a FAIL of the caller's check.
meta_set() {
  local f=$1 mode=$2 name=$3 val=$4 got
  META_WHY=""
  if ! chmod "$mode" "$f" 2> /dev/null; then META_WHY="chmod $mode failed"; return 1; fi
  got=$(stat -c %a "$f" 2> /dev/null)
  [ "$got" = "$mode" ] || { META_WHY="chmod $mode did not take (stat says $got)"; return 1; }
  if ! python3 -I -c 'import os,sys; os.setxattr(sys.argv[1], sys.argv[2], sys.argv[3].encode())' "$f" "$name" "$val" 2> "$res/meta-set.err"; then
    META_WHY="setxattr $name failed: $(head -c 120 "$res/meta-set.err")"; return 1
  fi
  got=$(python3 -I -c 'import os,sys; print(os.getxattr(sys.argv[1], sys.argv[2]).decode())' "$f" "$name" 2> /dev/null)
  [ "$got" = "$val" ] || { META_WHY="xattr $name reads back '$got', expected '$val'"; return 1; }
  echo "meta set on $f: mode $mode, $name=$val (read back by stat and getxattr); ctime now $(stat -c %z "$f")" >> "$res/app.txt"
}

# ---- menus and dialogs (coordinates from the maximized window) -------------------------------------
M_FILE="86 81"; M_TOOLS="131 81"; M_VIEW="228 81"; M_HELP="276 81"
menu_open() { # menu_open file|tools|view|help
  case "$1" in file) in_click $M_FILE ;; tools) in_click $M_TOOLS ;; view) in_click $M_VIEW ;; help) in_click $M_HELP ;; esac
  sleep 0.8
}
# Popup items use pmove/pclick: the Xorg coordinates, mapped to Wayland's wider item spacing in in_ty.
menu_file_open()      { menu_open file; pclick 115 108; nap 2.5; }
menu_session()        { menu_open file; pmove 122 161; sleep 0.8; pmove 190 161; pmove 290 161; }   # submenu is open
menu_session_open()   { menu_session; pclick 299 161; nap 2.5; }
menu_session_save()   { menu_session; pmove 296 187; pclick 296 187; nap 2.5; }
menu_export_csv()     { menu_open file; pmove 120 187; sleep 0.8; pmove 200 187; pmove 294 187; pclick 294 213; nap 2.5; }
menu_export_excel()   { menu_open file; pmove 120 187; sleep 0.8; pmove 200 187; pclick 294 187; nap 2.5; }
menu_file_exit()      { menu_open file; pclick 110 213; nap 2; }
menu_view_messages()  { menu_open view; pclick 265 134; nap 1.5; }
menu_help_about()     { menu_open help; pclick 304 160; nap 2; }
# Dialog buttons and the Messages panel, per session (measured: Xorg and Wayland differ by a few pixels).
exit_click_no()  { if in_wayland; then rclick 578 476; else in_click 580 471; fi; }
exit_click_yes() { if in_wayland; then rclick 767 476; else in_click 765 471; fi; }
# The second question ("Save session before exiting?") sits at a different height on Wayland than the first
# (measured: buttons at y=376 there, 471 on Xorg), so Wayland answers it with Escape (No).
exit_click_no2() { if in_wayland; then in_key Escape; else in_click 583 471; fi; }
msg_close()      { if in_wayland; then rclick 1234 498; else in_click 1234 497; fi; }
msg_select()     { if in_wayland; then IN_RAW=1 in_drag 100 535 1240 745; else in_drag 100 527 1240 740; fi; }
type_in_open_dialog() { in_key ctrl+l; sleep 0.6; in_type "$1"; sleep 0.6; in_key Return; }
type_in_save_dialog() { in_key ctrl+a; sleep 0.3; in_type "$1"; sleep 0.6; in_key Return; }

# dialog_cancel <id> <label> <opener...>: open a dialog, look at it, cancel it with Escape, and check
# the app is alive and the stick gained no file. Xorg also records the new window title.
dialog_cancel() { # dialog_cancel <id> <label> <expected title regex> <opener...>
  local id=$1 label=$2 want=$3 before_ls after_ls seen gone
  shift 3
  before_ls=$(stick_ls)
  "$@"
  seen=0; title_present "$want" && seen=1
  shot "dialog-$label"
  in_key Escape; sleep 1.2
  gone=1; title_present "$want" && gone=0
  after_ls=$(stick_ls)
  if [ -z "$(app_pid || true)" ]; then ck "$id" FAIL "app died on $label" "$LASTSHOT"
  elif [ "$before_ls" != "$after_ls" ]; then ck "$id" FAIL "$label: the stick changed after Cancel" "$LASTSHOT"
  elif in_wayland; then ck "$id" EYES "$label: titles are not queryable on Wayland; the screenshot must show a '$want' dialog; app alive, stick unchanged" "$LASTSHOT"
  elif [ "$seen" = 0 ]; then ck "$id" FAIL "$label: no window titled '$want' appeared (visible: $(x_titles | tr '\n' '|'))" "$LASTSHOT"
  elif [ "$gone" = 0 ]; then ck "$id" FAIL "$label: the '$want' window was still open after Escape" "$LASTSHOT"
  else ck "$id" PASS "$label: a '$want' window appeared and Escape closed it; app alive, stick unchanged" "$LASTSHOT"; fi
}

# export_to <csv|excel> <path>: run an export, wait for the file, dismiss "Export successful!".
export_to() {
  local kind=$1 path=$2
  "menu_export_$kind"
  type_in_save_dialog "$path"
  if wait_file "$path" $((40 * SLOW)); then
    nap 1.5; shot "export-$kind-done"; in_key Return; sleep 1
    return 0
  fi
  shot "export-$kind-missing"; in_key Escape; return 1
}

# read_messages: open View > Messages, copy its text, print it, close it (Xorg). The window opens by
# itself on an Error, and View > Messages then closes it, so retry once when the text lacks the
# first line ("ready!").
read_messages() { # sets MSG_TEXT (a subshell would lose the screenshot counter); returns 1 on Wayland
  local t=""
  MSG_TEXT=""
  if in_wayland; then menu_view_messages; shot messages; msg_close; return 1; fi
  menu_view_messages
  for _ in 1 2; do
    # The clipboard holds a sentinel first, so a stale copy from an earlier read can never pass for this
    # one. A click on the status bar moves the focus off the grid canvas, then a keyboard select-all
    # (Ctrl+A selects the whole page, Messages included, with no pixel box to miss a line) and
    # Ctrl+Insert (WebKit's own copy; Ctrl+C is the app's accelerator and copies grid cells instead).
    if ! clip_set "$MSG_SENTINEL"; then MSG_WHY="the clipboard sentinel did not take (read-back differs)"; t=""; break; fi
    in_click 150 781; sleep 0.4; in_key ctrl+a; sleep 0.5; in_key ctrl+Insert; sleep 0.8
    t=$(clip_text || true)
    case "$t" in "$MSG_SENTINEL") t=""; MSG_WHY="the clipboard still held the sentinel: nothing was copied" ;; esac
    case "$t" in *"ready!"*) break ;; esac
    [ -n "$t" ] && MSG_WHY="copied text lacks the first Messages line (the panel may have been closed)"
    t=""; menu_view_messages
  done
  shot messages
  msg_close; sleep 0.8
  MSG_TEXT=$t
}
MSG_SENTINEL="tlr-sentinel-no-copy-yet"; MSG_WHY=""
# msg_ok: the last read_messages returned real Messages text (so an absent line means absent, not unread)
msg_ok() { case "$MSG_TEXT" in *"ready!"*) return 0 ;; *) return 1 ;; esac; }

# ---- the individual checks -----------------------------------------------------------------------
check_sha() {
  local img=$1 got want exp="$mnt/expected.sha256"
  got=$(sha256sum "$img" | awk '{print $1}')
  echo "appimage=$(basename "$img") sha256=$got" | tee -a "$res/app.txt"
  echo "appimage_sha256=$got" >> "$res/env.txt"
  if [ -f "$exp" ]; then
    want=$(awk '{print $1; exit}' "$exp")
    if [ "$got" = "$want" ]; then ck sha256 PASS "$got equals expected.sha256 (the build's own hash file; compare it with BUILD-RECORD.txt on the Mac)"
    else ck sha256 FAIL "got $got, expected $want"; fi
  else ck sha256 EYES "got $got; no expected.sha256 on the stick, compare with BUILD-RECORD.txt"; fi
}
prepare_fixtures() { # an ext4 copy of the fixtures on the root disk (a local volume), outside the snapshot roots
  sudo install -d -o "$(id -u)" -g "$(id -g)" "$FIX"
  # ry942.csv has its own row count (3000), so an export that shows 3000 rows can only be its tab, not tl.csv's 4000.
  head -n 3001 "$mnt/fixtures/tl.csv" > "$FIX/ry942.csv"
  cp "$mnt/fixtures/tl.csv" "$FIX/local-int.csv"
  [ ! -f "$mnt/fixtures/big.csv" ] || cp "$mnt/fixtures/big.csv" "$FIX/ry942-big.csv"
  echo "fixtures on $(findmnt -no FSTYPE -T "$FIX")" >> "$res/app.txt"
}
launch_app_relative() { # AC-3.1: from another folder, the file by relative path
  local img=$1 secs
  app_start rel "$mnt/fixtures" "../$(basename "$img")" tl.csv
  app_wait_window; secs=$WAIT_SECS
  [ -n "$APP_PID" ] || { ck launch FAIL "no app process after waiting"; return 1; }
  echo "launch_seconds=$secs app_pid=$APP_PID title='${WIN_TITLE:-}'" >> "$res/app.txt"
  if in_wayland; then ck title EYES "title not queryable on Wayland; the window was up after ${secs}s" "";
  elif [ "${WIN_TITLE:-}" = "TimelineReviewer v0.1.0" ] && awk -v s="$secs" -v l="$TITLE_LIMIT" 'BEGIN { exit !(s <= l) }'; then
    ck title PASS "'$WIN_TITLE' after ${secs}s (limit ${TITLE_LIMIT}s, AC-3.1)"
  else ck title FAIL "title '${WIN_TITLE:-}' after ${secs}s (limit ${TITLE_LIMIT}s)"; fi
  maximize || ck maximize FAIL "the window did not reach 1200 px wide; every pixel step after this misses"
  if wait_trace "materialize + append" 1 $((60 * SLOW)); then
    ck open_relative PASS "tl.csv opened by relative path from fixtures/ ($(grep -m1 'snapshot=' "$APP_LOG" | sed 's/^load *[0-9]* ms *//'))"
  else ck open_relative FAIL "no completed load in the trace after $((60 * SLOW))s"; fi
  nap 1.5; shot launch-blank-check
  ck blank_window EYES "AC-3.4: look at the screenshot; the window must not be blank" "$LASTSHOT"
  ck grid_font EYES "AC-6.8: grid text must be a monospace face (i and W the same width) at 16 px; fc-match Consolas gives '$(fc-match Consolas 2> /dev/null)'. tle-ry9.48 saw a small proportional face on 24.04 aarch64 Xorg" "$LASTSHOT"
  # The hidden second window seen in tle-ry9.9 (910x539): list every window with the app's title.
  if ! in_wayland; then
    xdotool search --name '^TimelineReviewer v' 2> /dev/null | while read -r w; do
      echo "window $w '$(xdotool getwindowname "$w")' $(xdotool getwindowgeometry "$w" | tr '\n' ' ') class=$(xprop -id "$w" WM_CLASS 2> /dev/null | cut -d= -f2) map=$(xwininfo -id "$w" 2> /dev/null | awk '/Map State/ {print $3}')"
    done >> "$res/windows.txt" 2>&1 || true
  fi
}
run_maps_check() { # run_maps_check <id>: as this user, on the app's own pid
  local app
  app=$(app_pid) || { ck "$1" FAIL "no app pid for the maps check"; return 1; }
  if bash "$KIT_BIN/maps-check.sh" "$app" "$res" > "$res/maps-check-$1.out" 2>&1; then ck "$1" PASS "$(tail -1 "$res/maps-check-$1.out")"
  else ck "$1" FAIL "$(tail -1 "$res/maps-check-$1.out")"; fi
}
check_messages_stick() { # AC-6.1: the stick file gets the "copied to the cache" line
  local t; read_messages || true; t=$MSG_TEXT
  printf '%s\n' "$t" > "$res/messages-1.txt"
  if in_wayland; then ck ac61_stick EYES "AC-6.1: Messages must show \"'tl.csv' is on a non-local volume; copied to the cache before indexing\"" "$LASTSHOT"
  else
    case "$t" in
      *"'tl.csv' is on a non-local volume; copied to the cache before indexing"*) ck ac61_stick PASS "stick file gets the copy message" "$LASTSHOT" ;;
      *) ck ac61_stick FAIL "no copy message in Messages (see messages-1.txt)" "$LASTSHOT" ;;
    esac
  fi
}
sort_tag_export() { # AC-3.1 tagging, sort, export
  in_click 540 210; nap 2; shot sorted-event
  in_click 310 261; sleep 0.5; in_key ctrl+t; nap 1.5; shot tagged-row
  local out="$mnt/out-sort-tag.csv" s
  if export_to csv "$out"; then
    s=$(csv_sum "$out"); echo "$s" > "$res/export-sort-tag.txt"
    case "$s" in
      "rows=4000 tagged=1 first_event=logon "*) ck sort_tag_export PASS "$s" "$LASTSHOT" ;;
      *) ck sort_tag_export FAIL "expected rows=4000 tagged=1 first_event=logon, got: $s" "$LASTSHOT" ;;
    esac
  else ck sort_tag_export FAIL "export file never appeared" "$LASTSHOT"; fi
}
filter_export() {
  in_click 662 236; in_type "needle"; nap 3; shot filtered-needle
  local out="$mnt/out-filter.csv" s
  if export_to csv "$out"; then
    s=$(csv_sum "$out"); echo "$s" > "$res/export-filter.txt"
    case "$s" in
      "rows=4 "*"needle_rows=4") ck filter_export PASS "$s" "$LASTSHOT" ;;
      *) ck filter_export FAIL "expected 4 needle rows, got: $s" "$LASTSHOT" ;;
    esac
  else ck filter_export FAIL "export file never appeared" "$LASTSHOT"; fi
  local x="$mnt/out-filter.xlsx"
  if ! export_to excel "$x"; then ck export_excel FAIL "no xlsx appeared" "$LASTSHOT"
  else
    # Open the workbook: the first sheet's XML must hold the filtered rows (4 data rows plus the header), and
    # the needle text must be in it. A zip that is not this export fails.
    s=$(python3 -I "$KIT_BIN/csvcheck.py" --xlsx "$x" 2>&1 || true); echo "$s" > "$res/export-excel.txt"
    case "$s" in
      "rows=4 needle_cells="[1-9]*) ck export_excel PASS "workbook opens; sheet has 4 data rows and needle cells ($s), $(stat -c %s "$x") bytes" "$LASTSHOT" ;;
      *) ck export_excel FAIL "expected 4 data rows with needle cells from the filtered view, got: $s" "$LASTSHOT" ;;
    esac
  fi
  in_key ctrl+e; nap 2
}
search_export() { # one search with the main window's Find box
  in_click 280 147; in_type "needle-997"; in_key Return; nap 3; shot search-needle-997
  local out="$mnt/out-search.csv" s
  if export_to csv "$out"; then
    s=$(csv_sum "$out"); echo "$s" > "$res/export-search.txt"
    case "$s" in
      "rows=1 "*"needle_rows=1") ck search PASS "$s" "$LASTSHOT" ;;
      *) ck search FAIL "expected 1 row, got: $s" "$LASTSHOT" ;;
    esac
  else ck search FAIL "export file never appeared" "$LASTSHOT"; fi
  in_click 280 147; in_key ctrl+a; in_key BackSpace; in_key Return; nap 2
}
session_save() {
  local f="$mnt/out-session.tle_sess"
  menu_session_save; type_in_save_dialog "$f"; nap 3; shot session-saved
  # The session file must name the file that is open (tl.csv from the stick's fixtures folder). Its content is
  # kept in the results (session-save.txt) for a person to read.
  if [ ! -s "$f" ]; then ck session_save FAIL "no session file" "$LASTSHOT"
  else
    # The real format (crates/sessions/src/lib.rs to_json): {"SessionFiles":{"<full path>":[<tagged Line numbers>]}}.
    # Exactly one file is open, tl.csv from the stick's fixtures folder, with the row tagged earlier (Line 5, the
    # first row of the Event-sorted view): the parsed file must be that path with tagged lines [5].
    tr -d '\000' < "$f" | head -c 4000 > "$res/session-save.txt"
    local want="$mnt/fixtures/tl.csv" parsed
    parsed=$(python3 -I "$KIT_BIN/csvcheck.py" --session "$f" 2>&1 || true)
    if [ "$parsed" = "file=$want tagged=5" ]; then
      ck session_save PASS "SessionFiles holds exactly $want with tagged lines [5] ($(stat -c %s "$f") bytes)" "$LASTSHOT"
    else ck session_save FAIL "expected one file=$want tagged=5, parsed: $parsed (raw in session-save.txt)" "$LASTSHOT"; fi
  fi
}
col_drag() { # tle-3mx: narrower than 50 px, wider than 500 px, both must hold after a re-sort
  shot col-before
  in_drag 586 210 526 210                  # Event: 91 px wide, border dragged 60 px left: about 31 px
  in_drag 494 210 1094 210                 # Host: 91+... wider than 500 px
  nap 1; shot col-after-drag
  in_click 310 210; nap 2; shot col-after-resort
  ck col_drag_3mx EYES "Event must be under 50 px (was 91) and Host over 500 px (was 79), and both must be unchanged between col-after-drag and col-after-resort" "$LASTSHOT"
}
chip_drag() { # tle-apn: drag a group chip, no text-selection highlight
  in_drag 450 210 240 180; nap 2; shot chip-grouped
  in_drag 104 180 600 180 chip-mid-drag; nap 1.5; shot chip-after-drag
  ck chip_drag_apn EYES "no blue text-selection highlight over the chips or the panel during (chip-mid-drag) or after (chip-after-drag) the drag" "$LASTSHOT"
  in_key ctrl+shift+e; nap 2
}
click_modifiers() { # AC-6.6: Ctrl-click adds a cell, Super-click does not
  local t
  in_click 455 261; in_mclick ctrl 455 309; sleep 0.5; shot ctrl-click
  in_key ctrl+c; sleep 1; t=$(clip_text || true); echo "ctrl-click clipboard: $(printf %q "$t")" >> "$res/app.txt"
  if in_wayland; then ck ctrl_click EYES "two cells must be highlighted" "$LASTSHOT"
  elif [ "$(printf '%s' "$t" | grep -c '^host')" -eq 2 ]; then ck ctrl_click PASS "two cells copied" "$LASTSHOT"
  else ck ctrl_click FAIL "clipboard: $(printf %q "$t")" "$LASTSHOT"; fi
  in_click 455 261; in_mclick super 455 309; sleep 0.5; shot super-click
  in_key ctrl+c; sleep 1; t=$(clip_text || true); echo "super-click clipboard: $(printf %q "$t")" >> "$res/app.txt"
  # A Super+click only reaches the app when mutter's window-move modifier is off. Assert the setting, live
  # and as prep.sh recorded it; if it is not off, this check proves nothing and is BLOCKED.
  # No gsettings call here: a gsettings process during the pass would be an unknown dconf writer in the AC-5.2
  # watch. prep.sh wrote the setting, read it back before the watcher started, and recorded the result.
  local prep_st
  prep_st=$(grep '^mouse_button_modifier=' "$KIT_WORK/prep-status.txt" 2> /dev/null || echo "mouse_button_modifier=(no prep-status.txt)")
  cp "$KIT_WORK/prep-status.txt" "$res/prep-status.txt" 2> /dev/null || true
  if [ "$prep_st" != "mouse_button_modifier=ok" ]; then
    ck super_click BLOCKED "mutter's window-move modifier is not recorded as off (prep.sh read-back: $prep_st), so a Super+click may never reach the app" "$LASTSHOT"
  elif ! grep -q '^overlay_key=ok' "$KIT_WORK/prep-status.txt" 2> /dev/null; then
    ck super_click BLOCKED "the Super overlay key (Activities overview) is not recorded as off in prep-status.txt; a Super+click opens the overview and the click never reaches the app" "$LASTSHOT"
  elif in_wayland; then ck super_click EYES "only the second cell may be highlighted (window-move modifier verified off)" "$LASTSHOT"
  elif [ "$(printf '%s' "$t" | grep -c '^host')" -eq 1 ]; then ck super_click PASS "one cell copied (window-move modifier verified off)" "$LASTSHOT"
  else ck super_click FAIL "clipboard: $(printf %q "$t")" "$LASTSHOT"; fi
}
copy_order() { # AC-6.5: Ctrl+C in the find box copies its text; in the grid it copies cells with headers
  local t
  in_click 280 147; in_key ctrl+a; in_type "copy-me-123"; in_key ctrl+a; in_key ctrl+c; sleep 1
  t=$(clip_text || true)
  # Paste into the Count filter box (a second text field) as the cross-check that works on Wayland too.
  in_click 772 236; in_key ctrl+v; nap 1.5; shot copy-find-box-pasted
  if in_wayland; then ck copy_find_box EYES "Count filter box must show copy-me-123" "$LASTSHOT"
  elif [ "$t" = "copy-me-123" ]; then ck copy_find_box PASS "clipboard is the selected find-box text" "$LASTSHOT"
  else ck copy_find_box FAIL "clipboard: $(printf %q "$t")" "$LASTSHOT"; fi
  in_key ctrl+a; in_key BackSpace; in_click 280 147; in_key ctrl+a; in_key BackSpace; nap 2
  in_click 455 285; sleep 0.5; in_key ctrl+c; sleep 1; t=$(clip_text || true); shot copy-grid-selected
  if in_wayland; then ck copy_grid EYES "no automatic read of the clipboard on Wayland" "$LASTSHOT"
  else case "$t" in "Host"*) ck copy_grid PASS "grid copy starts with the header: $(printf %q "$t")" "$LASTSHOT" ;;
         *) ck copy_grid FAIL "clipboard: $(printf %q "$t")" "$LASTSHOT" ;; esac; fi
  # tle-ry9.51: paste the copied grid cells into the Find box. On Wayland this is the read (EYES): the box must
  # show the cells' text (the old arboard path put nothing on a Wayland clipboard).
  in_click 280 147; in_key ctrl+a; in_key ctrl+v; nap 1.5; shot copy-grid-pasted
  if in_wayland; then ck copy_grid_paste EYES "tle-ry9.51: the Find box must show the pasted grid cells (Host header and values), not stay empty" "$LASTSHOT"; fi
  in_key ctrl+a; in_key BackSpace; in_key Return; nap 2
}
open_file_dialog() { menu_file_open; type_in_open_dialog "$1"; }
ry942_small() { # tle-ry9.42: chmod and a user xattr after open must not stop the tab
  local src="$FIX/ry942.csv" n
  local nsnap nmat
  nsnap=$(grep -c 'snapshot=' "$APP_LOG" || true); nmat=$(grep -c 'materialize + append' "$APP_LOG" || true)
  open_file_dialog "$src"
  # Both trace lines must be NEW: a missing one means ry942.csv never opened, and that is a FAIL, not a skip.
  if ! wait_trace "snapshot=" $((nsnap + 1)) $((40 * SLOW)) || ! wait_trace "materialize + append" $((nmat + 1)) $((40 * SLOW)); then
    shot ry942-open-failed
    ck ry942_after_open FAIL "ry942.csv never opened: no new snapshot= or materialize + append line in the trace" "$LASTSHOT"
    ck ac61_internal BLOCKED "ry942.csv did not open, so its Messages line cannot be judged" "$LASTSHOT"
    return 0
  fi
  echo "ry942 open trace: $(grep 'snapshot=' "$APP_LOG" | tail -1)" >> "$res/app.txt"
  if ! meta_set "$src" 600 user.tlr.ry942 1; then
    ck ry942_after_open FAIL "the chmod/xattr write did not take, so the case was not exercised: $META_WHY" ""
    return 0
  fi
  nap 3; in_key ctrl+End; nap 2
  local out="$mnt/out-ry942.csv" s msgs
  if ! export_to csv "$out"; then ck ry942_after_open FAIL "export never appeared" "$LASTSHOT"; return 0; fi
  s=$(csv_sum "$out"); echo "$s" > "$res/export-ry942.txt"
  read_messages || true; msgs=$MSG_TEXT; printf '%s\n' "$msgs" > "$res/messages-ry942.txt"
  # Its own tab: 3000 rows (tl.csv has 4000), the first line is 1, nothing tagged.
  case "$s" in
    "rows=3000 tagged=0 first_event=process first_line=1 "*) ;;
    *) ck ry942_after_open FAIL "export is not ry942.csv's tab (expected rows=3000 tagged=0 first_line=1): $s" "$LASTSHOT"; return 0 ;;
  esac
  if in_wayland; then
    ck ry942_after_open EYES "ry942.csv tab exported its 3000 rows after chmod + xattr (verified set); Messages must hold no 'changed on disk' line" "$LASTSHOT"
    ck ac61_internal EYES "Messages must show Loading ry942.csv and no 'ry942.csv is on a non-local volume' line" "$LASTSHOT"
    return 0
  fi
  if ! msg_ok; then
    ck ry942_after_open FAIL "Messages could not be read ($MSG_WHY); an absent line proves nothing" "$LASTSHOT"
    ck ac61_internal BLOCKED "Messages could not be read" "$LASTSHOT"
    return 0
  fi
  case "$msgs" in
    *"changed on disk"*) ck ry942_after_open FAIL "'changed on disk' in Messages; export: $s" "$LASTSHOT" ;;
    *) ck ry942_after_open PASS "ry942.csv's own tab (3000 rows) opened (new snapshot= and materialize lines), chmod 600 and user.tlr.ry942 verified, tab still exports 3000 rows, no 'changed on disk' line" "$LASTSHOT" ;;
  esac
  # AC-6.1 negative: only after Messages proves ry942.csv opened does the absence of the copy line count.
  case "$msgs" in
    *'Loading "'*"ry942.csv"*) ;;
    *) ck ac61_internal FAIL "Messages has no Loading line for ry942.csv" "$LASTSHOT"; return 0 ;;
  esac
  case "$msgs" in
    *"'ry942.csv' is on a non-local volume"*) ck ac61_internal FAIL "internal-disk file got the non-local copy message" "$LASTSHOT" ;;
    *) ck ac61_internal PASS "Loading ry942.csv is in Messages and no non-local copy message follows (internal disk, $(findmnt -no FSTYPE -T "$FIX"))" "$LASTSHOT" ;;
  esac
}
ry942_during_open() { # the race: apply chmod and xattr repeatedly while a 400k-row file loads
  [ -f "$FIX/ry942-big.csv" ] || { ck ry942_during_open SKIP "no big.csv on the stick"; return 0; }
  local src="$FIX/ry942-big.csv" nsnap nmat bg t_start t_open t_churn_end t_done
  nsnap=$(grep -c 'snapshot=' "$APP_LOG" || true); nmat=$(grep -c 'materialize + append' "$APP_LOG" || true)
  # One python process does the churn (chmod and setxattr every 0.1 s for ~8 s) and counts what worked.
  t_start=$(date +%s.%N)
  python3 -I - "$src" > "$res/meta-race.txt" 2>&1 << 'PY' &
import os, sys, time
f = sys.argv[1]
ok_mode = ok_xattr = errs = 0
for i in range(80):
    try:
        os.chmod(f, 0o600 if i % 2 == 0 else 0o644)
        ok_mode += 1
        os.setxattr(f, "user.tlr.race", b"x%d" % i)
        ok_xattr += 1
    except OSError:
        errs += 1
    time.sleep(0.1)
print("chmods=%d xattrs=%d errors=%d" % (ok_mode, ok_xattr, errs))
PY
  bg=$!
  open_file_dialog "$src"
  wait_trace "snapshot=" $((nsnap + 1)) $((60 * SLOW)) && t_open=$(date +%s.%N) || t_open=""
  wait_trace "materialize + append" $((nmat + 1)) $((180 * SLOW)) && t_done=$(date +%s.%N) || t_done=""
  wait "$bg" 2> /dev/null || true; t_churn_end=$(date +%s.%N)
  nap 3; shot ry942-big-loaded
  if [ -z "$t_open" ] || [ -z "$t_done" ]; then ck ry942_during_open FAIL "the 400k-row file never opened or loaded (no new snapshot= / materialize line)" "$LASTSHOT"; return 0; fi
  local race; race=$(cat "$res/meta-race.txt")
  case "$race" in "chmods=80 xattrs=80 errors=0") ;; *) ck ry942_during_open FAIL "the churn did not run clean ($race), so the case was not exercised" "$LASTSHOT"; return 0 ;; esac
  [ "$(python3 -I -c 'import os,sys; print(os.getxattr(sys.argv[1], "user.tlr.race").decode())' "$src" 2> /dev/null)" = x79 ] \
    || { ck ry942_during_open FAIL "the last xattr write does not read back as x79" "$LASTSHOT"; return 0; }
  # The churn must overlap the load: it began before the load finished and ended after the file was opened.
  if ! awk -v s="$t_start" -v d="$t_done" -v e="$t_churn_end" -v o="$t_open" 'BEGIN { exit !(s < d && e > o) }'; then
    ck ry942_during_open BLOCKED "the churn did not overlap the load (churn $t_start..$t_churn_end, opened $t_open, loaded $t_done)" "$LASTSHOT"; return 0
  fi
  # The trace line "materialize + append" prints before the post-load guard (load.rs:392 vs :395), so the load
  # alone proves nothing. What does: work that runs after the guard and fails if the doc was marked Changed.
  # A Find search and an export each read the source under the guard; both must still return rows.
  local out="$mnt/out-ry942-big-search.csv" s msgs
  in_click 280 147; in_type "detail-399999-"; in_key Return; nap 4; shot ry942-big-search
  if ! export_to csv "$out"; then ck ry942_during_open FAIL "the export after the load never appeared (the tab may have stopped)" "$LASTSHOT"; return 0; fi
  s=$(csv_sum "$out"); echo "$s" > "$res/export-ry942-big.txt"
  case "$s" in "rows=1 "*) ;; *) ck ry942_during_open FAIL "search+export after the load returned: $s (expected 1 row)" "$LASTSHOT"; return 0 ;; esac
  in_click 280 147; in_key ctrl+a; in_key BackSpace; in_key Return; nap 2
  read_messages || true; msgs=$MSG_TEXT; printf '%s\n' "$msgs" > "$res/messages-ry942-big.txt"
  if in_wayland; then
    ck ry942_during_open EYES "load, a later search and an export all worked under verified chmod/xattr churn; Messages must hold no 'changed on disk' line" "$LASTSHOT"
  elif ! msg_ok; then ck ry942_during_open FAIL "Messages could not be read ($MSG_WHY)" "$LASTSHOT"
  else case "$msgs" in
      *"changed on disk"*) ck ry942_during_open FAIL "'changed on disk' in Messages" "$LASTSHOT" ;;
      *) ck ry942_during_open PASS "400k-row load under overlapping chmod/xattr churn (80 of 80 writes ok); a search and an export AFTER the load still returned rows; no 'changed on disk' line" "$LASTSHOT" ;;
    esac; fi
}
refocus_app() { # bring the app window back to the front (a browser the app started covers it)
  if in_wayland; then in_key alt+Tab; sleep 1.5
  else
    local w; w=$(xdotool search --onlyvisible --name '^TimelineReviewer v' 2> /dev/null | tail -1)
    [ -z "$w" ] || xdotool windowactivate --sync "$w" 2> /dev/null || true
    sleep 1
  fi
}
exit_via_menu() { # File > Exit > Yes, then the clean-exit checks (AC-3.1, AC-5.3)
  local i gone=0 alive_before=0 confirm_seen=0 alive_at_confirm=0
  refocus_app
  [ -n "$(app_pid || true)" ] && alive_before=1
  menu_file_exit; shot exit-confirm
  # The app must be alive before File > Exit, and must still be alive with the confirmation showing:
  # it may only leave after the answer.
  [ -n "$(app_pid || true)" ] && alive_at_confirm=1
  if in_wayland; then confirm_seen=-1; else title_present '^Please confirm$' && confirm_seen=1; fi
  exit_click_yes
  # With a session open (the run saved one), TLE asks a second question, "Save session before exiting?".
  # Answer No (Session > Save is a check of its own).
  nap 2.5
  if [ -n "$(app_pid || true)" ]; then shot exit-second-dialog; exit_click_no2; fi
  for i in $(seq 1 $((30 * SLOW))); do [ -z "$(app_pid || true)" ] && { gone=1; break; }; sleep 1; done
  nap 2; shot after-exit-yes
  # Machine-checked rows from pid liveness, on both sessions (report.py accepts a Wayland exit_clean EYES only
  # when all three are PASS): alive before File > Exit, still alive with the confirmation up, gone after Yes.
  if [ "$alive_before" = 1 ]; then ck exit_alive_before PASS "the app pid was alive before File > Exit" "$LASTSHOT"
  else ck exit_alive_before FAIL "the app was not running before File > Exit" "$LASTSHOT"; fi
  if [ "$alive_at_confirm" = 1 ]; then ck exit_alive_dialog PASS "the app pid was still alive with the exit confirmation up (it left only after the answer)" "$LASTSHOT"
  else ck exit_alive_dialog FAIL "the app exited before the confirmation was answered" "$LASTSHOT"; fi
  if [ "$gone" = 1 ]; then ck exit_gone_after PASS "the app pid was gone ${i}s after Yes" "$LASTSHOT"
  else ck exit_gone_after FAIL "the app pid was still running 30 s after Yes" "$LASTSHOT"; fi
  if [ "$alive_before" = 0 ]; then ck exit_clean FAIL "the app was already gone before File > Exit (it died earlier)" "$LASTSHOT"
  elif [ "$alive_at_confirm" = 0 ]; then ck exit_clean FAIL "the app exited before the confirmation was answered" "$LASTSHOT"
  elif [ "$confirm_seen" = 0 ]; then ck exit_clean FAIL "no 'Please confirm' window appeared after File > Exit" "$LASTSHOT"
  elif [ "$gone" = 1 ] && [ "$confirm_seen" = -1 ]; then ck exit_clean EYES "app alive before File > Exit and with the dialog up, gone ${i}s after Yes; the confirm window is not queryable on Wayland (exit-confirm screenshot must show it)" "$LASTSHOT"
  elif [ "$gone" = 1 ]; then ck exit_clean PASS "app alive before File > Exit, the Please confirm window seen with the app still alive, gone ${i}s after Yes" "$LASTSHOT"
  else
    ck exit_clean FAIL "app still running after File > Exit > Yes (state in exit-hang.txt)" "$LASTSHOT"
    { p=$(app_pid || true); echo "pid=$p"; ps -o pid,stat,etime,wchan:30,args -p "$p" 2> /dev/null
      echo "threads: $(ls "/proc/$p/task" 2> /dev/null | wc -l)"
      for t in /proc/$p/task/*; do echo "  $(basename "$t") $(cut -d' ' -f2,3 "$t/stat" 2> /dev/null) $(cat "$t/wchan" 2> /dev/null)"; done | head -40
      echo "--- app stderr tail"; tail -15 "$APP_LOG" 2> /dev/null | cut -c1-200; } > "$res/exit-hang.txt" 2>&1
  fi
  local mounts leftovers temp k
  # The runtime removes an extract-and-run folder (about 317 MB) after the app is gone, which takes a few seconds
  # on a slow disk: poll up to 30 s before calling a folder a leftover, and record how long it took to vanish.
  for k in $(seq 0 $((15 * SLOW))); do
    mounts=$(mount | grep -c '\.mount_Timeli' || true); leftovers=$(find /tmp /var/tmp "${XDG_RUNTIME_DIR:-/run/user/$(id -u)}" -maxdepth 1 \( -name '.mount_Timeli*' -o -name 'appimage_extracted_*' \) 2> /dev/null | tr '\n' ' ')
    { [ "$mounts" = 0 ] && [ -z "$leftovers" ]; } && break
    sleep 2
  done
  echo "exit cleanup: mounts=$mounts leftovers='$leftovers' after $((k * 2)) s of polling" >> "$res/app.txt"
  if [ -n "$leftovers" ]; then
    # Evidence for a bug report: what is left, its owner and mode, who still has it open, what runs.
    {
      for d in $leftovers; do
        echo "== $d: $(stat -c '%U %a %y' "$d" 2> /dev/null), $(find "$d" 2> /dev/null | wc -l) entries, $(du -sh "$d" 2> /dev/null | cut -f1)"
        ls -la "$d" 2> /dev/null | head -12
        for p in /proc/[0-9]*; do
          for l in exe cwd; do case "$(readlink "$p/$l" 2> /dev/null)" in "$d"*) echo "  pid ${p#/proc/} $l -> $(readlink "$p/$l")" ;; esac; done
        done
      done
      echo "== processes naming TimelineReviewer or appimage:"
      ps -eo pid,ppid,stat,etime,args 2> /dev/null | grep -i -E 'timeline|appimage' | grep -v grep | cut -c1-200
    } > "$res/exit-leftover-$(date +%s).txt" 2>&1
  fi
  temp=$(ls -A "$mnt/TimelineReviewer-temp" 2> /dev/null | tr '\n' ' ')
  [ "$mounts" = 0 ] && [ -z "$leftovers" ] && ck exit_mount_gone PASS "no FUSE mount, no .mount_* or appimage_extracted_* folder" \
    || ck exit_mount_gone FAIL "mounts=$mounts leftovers='$leftovers'"
  [ -z "$temp" ] && ck exit_temp_gone PASS "TimelineReviewer-temp on the stick is empty or gone (AC-5.3)" \
    || ck exit_temp_gone FAIL "TimelineReviewer-temp holds: $temp"
  if [ "$gone" = 0 ]; then in_key Escape; fi
}
exit_dialog_no() { # the Exit confirmation's No keeps the app
  local seen=0 alive_at_dialog=0 gone=1
  menu_file_exit; shot exit-confirm-no
  [ -n "$(app_pid || true)" ] && alive_at_dialog=1
  title_present '^Please confirm$' && seen=1
  exit_click_no; nap 1.5
  title_present '^Please confirm$' && gone=0
  if [ "$alive_at_dialog" = 0 ]; then ck exit_no FAIL "the app was not running when File > Exit was used" "$LASTSHOT"
  elif [ -z "$(app_pid || true)" ]; then ck exit_no FAIL "app exited on No" "$LASTSHOT"
  elif in_wayland; then ck exit_no EYES "app alive after No; the Please confirm window is not queryable on Wayland (exit-confirm-no screenshot must show it)" "$LASTSHOT"
  elif [ "$seen" = 0 ]; then ck exit_no FAIL "no 'Please confirm' window appeared after File > Exit, so No was never answered" "$LASTSHOT"
  elif [ "$gone" = 0 ]; then ck exit_no FAIL "the confirm window was still open after No" "$LASTSHOT"
  else ck exit_no PASS "Please confirm appeared, No closed it, app still running" "$LASTSHOT"; fi
}

# ---- tle-ry9.47 / .49 / .48 / .51: the sub-windows, the dialog start folder, the grid font -----------
x_wins() { # every visible window as "<id> <title>", sorted by id (Xorg only)
  in_wayland && return 0
  xdotool search --onlyvisible --name '.' 2> /dev/null | sort -n | while read -r w; do printf '%s %s\n' "$w" "$(xdotool getwindowname "$w" 2> /dev/null)"; done
}
in_dblclick() { # in_dblclick x y: two quick clicks (Glide's double-click)
  in_move "$1" "$2"
  if in_wayland; then ydo click 0xC0 > /dev/null 2>&1; ydo click 0xC0 > /dev/null 2>&1; else xdotool click --repeat 2 --delay 90 1; fi
  sleep 0.4
}
# Settings is the last Tools item (G4). Keys Home/End did not move the menu on 24.04, where the item is at pixel row
# 663. The menu is shorter on 22.04 (its theme spaces items closer), so there the last item is reached by wrapping
# upward from the top with the Up key. The menu is photographed either way.
tools_settings() {
  menu_open tools; shot tools-menu
  if grep -q '^VERSION_ID="22.04"' /etc/os-release 2> /dev/null; then in_key Up; sleep 0.4; in_key Return
  else pclick 170 663; fi
}
help_quick() { menu_open help; sleep 0.3; in_key Down; sleep 0.3; in_key Return; }  # Quick help is the first Help item
# win_open <id> <label> <opener...>: run the opener, look for new windows. The window appearing is automatic
# (Xorg); that it RENDERS (and is not "The URL can't be shown", tle-ry9.47) is a screenshot a person looks at.
win_open() {
  local id=$1 label=$2 before after
  shift 2
  before=$(x_wins | awk '{print $1}')
  "$@"; nap 3; shot "win-$label"
  after=$(x_wins)
  WIN_IDS=$(comm -13 <(printf '%s\n' "$before" | sort) <(printf '%s\n' "$after" | awk '{print $1}' | sort) | sed '/^$/d')
  WIN_NEW=$(printf '%s\n' "$after" | while read -r wid title; do printf '%s\n' "$WIN_IDS" | grep -qx "$wid" && printf '%s\n' "$title"; done)
  printf '%s\n' "$WIN_NEW" > "$res/win-$label-new-titles.txt"
  if [ -z "$(app_pid || true)" ]; then ck "$id" FAIL "$label: the app is gone" "$LASTSHOT"
  elif in_wayland; then ck "$id" EYES "$label: titles are not queryable on Wayland; the screenshot must show the window, rendered" "$LASTSHOT"
  elif [ -z "$WIN_NEW" ]; then ck "$id" FAIL "$label: no new window appeared" "$LASTSHOT"
  else ck "$id" PASS "$label: new window(s) appeared: $(printf '%s' "$WIN_NEW" | tr '\n' '|')" "$LASTSHOT"
    ck "${id}_render" EYES "$label: the window must show its page, not 'The URL can't be shown' (tle-ry9.47)" "$LASTSHOT"; fi
}
# win_close: close the windows win_open just found (WIN_IDS on Xorg, the focused one on Wayland) with Alt+F4,
# one at a time, each activated first. An Alt+F4 that reached the main window shows the exit confirmation:
# that is answered No and noted.
win_close() {
  local w n=1
  if in_wayland; then in_key alt+F4; sleep 1.5
  else
    n=$(printf '%s\n' "$WIN_IDS" | sed '/^$/d' | wc -l | tr -d ' ')
    for w in $WIN_IDS; do
      xdotool windowactivate --sync "$w" 2> /dev/null || true
      sleep 0.4; in_key alt+F4; sleep 1.5
      if title_present '^Please confirm$'; then exit_click_no; sleep 1; echo "win_close: Alt+F4 reached the main window; answered No" >> "$res/app.txt"; fi
    done
  fi
  echo "win_close: $n window(s) closed" >> "$res/app.txt"
  refocus_app
}
windows_check() { # Settings x2 (the second is the tle-ry9.47 blocker: a rebuilt Settings), Find, Quick help x2, Details, Cell
  win_open win_settings_1 settings tools_settings; win_close
  win_open win_settings_2 settings-reopen tools_settings; win_close
  win_open win_find find in_key ctrl+f
  # Xorg lists two X windows for one app window (Find shows up twice), so one window is WIN_PER ids.
  WIN_PER=$(printf '%s\n' "$WIN_IDS" | sed '/^$/d' | wc -l | tr -d ' ')
  win_close
  # Two Quick help windows open at once; the second click needs the main window's menu bar visible.
  win_open win_quickhelp_x2 quickhelp-x2 quick_help_twice
  if ! in_wayland; then
    local qn; qn=$(printf '%s\n' "$WIN_IDS" | sed '/^$/d' | wc -l | tr -d ' ')
    if [ "$qn" = $((2 * ${WIN_PER:-1})) ]; then ck win_quickhelp_two PASS "two Quick Help windows at once: $qn X windows, $WIN_PER per app window" "$LASTSHOT"
    else ck win_quickhelp_two FAIL "expected $((2 * ${WIN_PER:-1})) X windows for two Quick Help windows, found $qn: $(printf '%s' "$WIN_NEW" | tr '\n' '|')" "$LASTSHOT"; fi
  fi
  win_close
  win_open win_cell cell in_dblclick 455 285; win_close      # a plain CSV opens Cell contents on a double click (G-26)
}
quick_help_twice() { help_quick; nap 2; refocus_app; help_quick; }
details_check() { # Details opens for a super timeline: open one, select a row, Ctrl+D, then a double click on a cell
  local f="$FIX/ry947-super.csv" nmat
  printf '%s\n' \
    'date,time,timezone,macb,source,sourcetype,type,user,host,short,desc,version,filename,inode,notes,format,extra' \
    '01/02/2020,03:04:05,UTC,M...,FILE,NTFS $MFT,Content Modification Time,-,HOST1,x.lnk,C:/Users/a/x.lnk,2,TSK:/Users/a/x.lnk,123,-,filestat,size: 10' \
    '02/03/2021,04:05:06,UTC,.A.B,WEBHIST,Chrome History,Last Visited Time,eric,HOST1,visit,https://example.com visited,2,TSK:/h,456,-,chrome,-' \
    '03/04/2022,05:06:07,UTC,..C.,EVT,WinEVTX,Content Modification Time,SYSTEM,HOST1,evt,Event Level: 4,2,TSK:/e,789,-,winevtx,-' > "$f"
  nmat=$(grep -c 'materialize + append' "$APP_LOG" || true)
  open_file_dialog "$f"
  wait_trace "materialize + append" $((nmat + 1)) $((40 * SLOW)) || true
  nap 2; in_click 455 285; sleep 0.5
  win_open win_details details in_key ctrl+d; win_close
  win_open win_details_dbl details-dblclick in_dblclick 455 285; win_close
}

# startdir_check <tag> <launch dir>: tle-ry9.49. The app was started with this folder as its working directory.
# Ctrl+O must open its chooser in that folder: a bare file name typed into the location bar resolves against the
# chooser's current folder, so a file that exists only there opens only if the chooser started there. Export's
# Save panel is judged the same way (a bare name lands in the folder). The AppImage's own cwd is $APPDIR/usr
# (AppRun leaves it there), so a start in the mount fails both.
startdir_check() {
  local tag=$1 dir=$2 nsnap probe exp
  probe="ry949-$tag.csv"; exp="ry949-export-$tag.csv"
  printf 'a,b\n1,2\n' > "$dir/$probe"
  nsnap=$(grep -c 'snapshot=' "$APP_LOG" || true)
  in_key ctrl+o; nap 2.5; shot "startdir-open-$tag"
  in_key ctrl+l; sleep 0.6; in_type "$probe"; sleep 0.6; in_key Return
  if wait_trace "snapshot=" $((nsnap + 1)) $((25 * SLOW)); then
    ck "startdir_open_$tag" PASS "Ctrl+O: the bare name $probe opened, so the chooser started in $dir ($tag mode)" "$LASTSHOT"
  else
    shot "startdir-open-$tag-failed"; in_key Escape
    ck "startdir_open_$tag" FAIL "Ctrl+O: the bare name $probe did not open, so the chooser did not start in $dir ($tag mode)" "$LASTSHOT"
  fi
  nap 1.5
  rm -f "$dir/$exp"
  menu_export_csv; sleep 0.5; shot "startdir-export-$tag"
  type_in_save_dialog "$exp"
  if wait_file "$dir/$exp" $((25 * SLOW)); then
    nap 1.5; in_key Return; sleep 1
    ck "startdir_export_$tag" PASS "Export: the bare name $exp was saved in $dir, so the Save panel started there ($tag mode)" "$LASTSHOT"
  else
    shot "startdir-export-$tag-failed"; in_key Escape
    ck "startdir_export_$tag" FAIL "Export: $exp did not appear in $dir (it may have gone to the mount or HOME; $tag mode)" "$LASTSHOT"
  fi
}
font_check() { # tle-ry9.48: a fixture whose cells are the same letter repeated; in a monospace face every cell is as wide as the next
  printf 'iii,WWW,mmm,000,lll\niiiiiiiiii,WWWWWWWWWW,mmmmmmmmmm,0000000000,llllllllll\niiiiiiiiii,WWWWWWWWWW,mmmmmmmmmm,0000000000,llllllllll\n' > "$FIX/ry948.csv"
  local nmat; nmat=$(grep -c 'materialize + append' "$APP_LOG" || true)
  open_file_dialog "$FIX/ry948.csv"
  wait_trace "materialize + append" $((nmat + 1)) $((40 * SLOW)) || true
  nap 2; shot grid-font-letters
  ck grid_font_glyphs EYES "tle-ry9.48 / AC-6.8: in this screenshot the rows of i, W, m, 0 and l cells must be the same width (monospace, i == W) in the first body rows, at 16 px" "$LASTSHOT"
}

# ---- the sets --------------------------------------------------------------------------------------
app_find_image() { find "$mnt" -maxdepth 1 -name 'TimelineReviewer_*_'"$ARCH"'.AppImage' | head -1; }
app_full() { # the whole list for an AC-5.2 app pass (and the AC-3.x, AC-6.x checks that need the GUI)
  local img; img=$(app_find_image)
  [ -n "$img" ] || { ck launch FAIL "no $ARCH AppImage on the stick"; return 1; }
  in_wayland && ydotool_start
  check_sha "$img"; prepare_fixtures
  launch_app_relative "$img" || return 1
  run_maps_check maps_check_early
  check_messages_stick
  dialog_cancel cancel_open "ctrl-o" "^Select files to open$" menu_file_open
  dialog_cancel cancel_session_open "session-open" "^Select a session$" menu_session_open
  dialog_cancel cancel_session_save "session-save" "^Save session$" menu_session_save
  dialog_cancel cancel_export_csv "export-csv" "^Select a file to export data$" menu_export_csv
  dialog_cancel cancel_export_excel "export-excel" "^Select a file to export data$" menu_export_excel
  exit_dialog_no
  sort_tag_export
  filter_export
  search_export
  session_save
  col_drag
  chip_drag
  click_modifiers
  copy_order
  windows_check                               # tle-ry9.47: Settings x2, Find, Quick help x2, Cell (inside the AC-5.2 diff)
  startdir_check mount "$mnt/fixtures"        # tle-ry9.49
  font_check                                  # tle-ry9.48
  details_check                               # tle-ry9.47: Details (needs a super timeline)
  ry942_small
  in_click 95 109; nap 1                      # back to the first tab
  ry942_during_open
  run_maps_check maps_check_late
  exit_via_menu
  echo "app_step=real" >> "$res/env.txt"
}
app_smoke() { # the x86_64 smoke set (spec 12.16 item 3): launch + title, maps check, blank-window look,
  # relative-path CSV open, the ry9.42 case, one search, tag a row, no writes (the pass), clean exit
  local img; img=$(app_find_image)
  [ -n "$img" ] || { ck launch FAIL "no $ARCH AppImage on the stick"; return 1; }
  in_wayland && ydotool_start
  check_sha "$img"; prepare_fixtures
  launch_app_relative "$img" || return 1
  run_maps_check maps_check
  in_click 310 261; sleep 0.5; in_key ctrl+t; nap 1.5; shot tagged-row
  local out="$mnt/out-smoke-tag.csv" s
  if export_to csv "$out"; then
    s=$(csv_sum "$out")
    case "$s" in "rows=4000 tagged=1 "*) ck tag_row PASS "$s" "$LASTSHOT" ;; *) ck tag_row FAIL "expected rows=4000 tagged=1, got: $s" "$LASTSHOT" ;; esac
  else ck tag_row FAIL "export never appeared" "$LASTSHOT"; fi
  search_export
  ry942_small
  exit_via_menu
  echo "app_step=real" >> "$res/env.txt"
}

# ---- AC-6.2b: the evidence and TLE_CACHE_DIR on the second virtio disk (called by ac62b.sh) ------------
app_ac62b() { # app_ac62b <btrfs|xfs|ext4>, with /mnt/tlr-data mounted by datadisk.sh
  local fs=$1 img src=/mnt/tlr-data/evidence/tl.csv cache=/mnt/tlr-data/cache want first second out s
  img=$(app_find_image)
  [ -n "$img" ] || { ck "ac62b_$fs" SKIP "no $ARCH AppImage on the stick"; return 0; }
  in_wayland && ydotool_start
  prepare_fixtures
  cp "$mnt/fixtures/tl.csv" "$src"
  case "$fs" in btrfs|xfs) want="snapshot=clone mapped=true" ;; *) want="snapshot=copy mapped=true" ;; esac
  app_start "ac62b-$fs" "$mnt" env TLE_CACHE_DIR="$cache" "./$(basename "$img")" "$src"
  app_wait_window; maximize
  wait_trace "materialize + append" 1 $((60 * SLOW)) || true
  first=$(grep -m1 'snapshot=' "$APP_LOG" | sed 's/^load *[0-9]* ms *//')
  nap 1.5; shot "ac62b-$fs-opened"
  if [ "$first" = "$want" ]; then ck "ac62b_${fs}_trace" PASS "first open: $first" "$LASTSHOT"
  else ck "ac62b_${fs}_trace" FAIL "expected '$want', got '$first'" "$LASTSHOT"; fi
  read_messages || true; printf '%s\n' "$MSG_TEXT" > "$res/messages-ac62b-$fs.txt"
  if in_wayland; then ck "ac62b_${fs}_no_copied" EYES "Messages must hold no 'copied to the cache' line for tl.csv" "$LASTSHOT"
  else case "$MSG_TEXT" in
      *"copied to the cache"*) ck "ac62b_${fs}_no_copied" FAIL "a 'copied' line is in Messages" "$LASTSHOT" ;;
      *"ready!"*) ck "ac62b_${fs}_no_copied" PASS "Messages has no 'copied' line" "$LASTSHOT" ;;
      *) ck "ac62b_${fs}_no_copied" EYES "could not read Messages" "$LASTSHOT" ;;
    esac; fi
  # The source is truncated; the tab's rows must stay intact (the clone or copy is the snapshot).
  truncate -s 0 "$src"; nap 2; in_click 455 285; in_key ctrl+End; nap 2; in_key ctrl+Home; nap 2; shot "ac62b-$fs-after-truncate"
  out="$mnt/out-ac62b-$fs.csv"
  if export_to csv "$out"; then
    s=$(csv_sum "$out")
    case "$s" in "rows=4000 "*) ck "ac62b_${fs}_truncate" PASS "rows intact after truncating the source; export: $s" "$LASTSHOT" ;;
      *) ck "ac62b_${fs}_truncate" FAIL "export after truncate: $s" "$LASTSHOT" ;; esac
  else ck "ac62b_${fs}_truncate" FAIL "export never appeared" "$LASTSHOT"; fi
  # A file on the guest's ext4 root disk, in the same run: a clone cannot cross file systems, so it is a copy.
  if [ "$fs" != ext4 ]; then
    open_file_dialog "$FIX/local-int.csv"
    wait_trace "materialize + append" 2 $((60 * SLOW)) || true
    second=$(grep 'snapshot=' "$APP_LOG" | sed -n 2p | sed 's/^load *[0-9]* ms *//')
    nap 1; shot "ac62b-$fs-root-disk-file"
    if [ "$second" = "snapshot=copy mapped=true" ]; then ck "ac62b_${fs}_rootdisk" PASS "root-disk file: $second" "$LASTSHOT"
    else ck "ac62b_${fs}_rootdisk" FAIL "expected 'snapshot=copy mapped=true', got '$second'" "$LASTSHOT"; fi
  fi
  exit_via_menu
}

# ---- AC-6.11: pull the stick and scroll (called by pull.sh) ----------------------------------------------
# rows_visible_check <label>: select the 21 visible rows of the Host column (click, then Shift+click),
# copy, and count the lines that are real values. A blank row in the copy is the failure the spec names.
# Pass means no blank row; a correct row with no error is fine (cached blocks, spec 12.7 R-D).
rows_visible_check() { # rows_visible_check <label> [quiet]: quiet sets ROWS_GOOD and records no check line
  local label=$1 quiet=${2:-} t good
  ROWS_GOOD=-1
  # A fresh sentinel goes on the clipboard before EVERY copy, so rows left by an earlier copy can never pass for
  # this one. Wayland has no clipboard read; there the check is EYES.
  local sentinel_ok=1
  clip_set "tlr-rows-sentinel-$label" || sentinel_ok=0
  in_click 455 261; in_mclick shift 455 741; sleep 0.5; in_key ctrl+c; sleep 1
  shot "rows-$label"
  if in_wayland; then [ -n "$quiet" ] || ck "pull_rows_$label" EYES "no blank row in the screenshot" "$LASTSHOT"; return 0; fi
  if [ "$sentinel_ok" = 0 ]; then
    ROWS_GOOD=0; [ -n "$quiet" ] || ck "pull_rows_$label" BLOCKED "the clipboard sentinel did not take, so the copy cannot be told from an old one" "$LASTSHOT"; return 0
  fi
  t=$(clip_text || true)
  if [ "$t" = "tlr-rows-sentinel-$label" ] || [ -z "$t" ]; then
    ROWS_GOOD=0; [ -n "$quiet" ] || ck "pull_rows_$label" FAIL "the copy put nothing on the clipboard (the sentinel is still there): the rows could not be read" "$LASTSHOT"; return 0
  fi
  good=$(printf '%s\n' "$t" | grep -c '^host[0-9]*$' || true)
  ROWS_GOOD=$good
  printf '%s\n' "$t" > "$res/rows-$label.txt"
  [ -z "$quiet" ] || return 0
  if [ "$good" -ge 21 ]; then ck "pull_rows_$label" PASS "21 visible rows read back, none blank" "$LASTSHOT"
  elif [ "$good" -gt 0 ]; then ck "pull_rows_$label" FAIL "only $good of 21 visible rows hold a value (blank rows), copy: rows-$label.txt" "$LASTSHOT"
  else ck "pull_rows_$label" EYES "nothing readable in the copy (clipboard empty or no rows); look at the screenshot" "$LASTSHOT"; fi
}
app_pull_before() {
  local img; img=$(app_find_image)
  [ -n "$img" ] || { ck pull_launch SKIP "no $ARCH AppImage on the stick"; return 0; }
  in_wayland && ydotool_start
  app_start pull "$mnt" sh "$mnt/run-linux.sh" "$mnt/fixtures/big.csv"
  app_wait_window; maximize
  if wait_trace "materialize + append" 1 $((300 * SLOW)); then ck pull_open PASS "big.csv (400k rows) opened through run-linux.sh: $(grep -m1 'snapshot=' "$APP_LOG" | sed 's/^load *[0-9]* ms *//')"
  else ck pull_open FAIL "big.csv did not finish loading"; fi
  nap 2; shot pull-before
  rows_visible_check before
  echo "pull_app_log=$APP_LOG" >> "$res/pull.txt"
}
app_pull_after() {
  APP_LOG="$res/app-stderr-pull.txt"
  local pid i pulled=1; pid=$(app_pid || true)
  PULL_T0=$(date +%s)
  # The pull must really have happened: no stick block device and no mount for it.
  if [ -n "$(findmnt -rn -S "LABEL=$STICK_LABEL" -o TARGET 2> /dev/null || true)" ] || lsblk -no LABEL 2> /dev/null | grep -qx "$STICK_LABEL"; then pulled=0; fi
  [ "$pulled" = 1 ] || ck pull_stick_gone BLOCKED "the stick is still present (block device or mount); nothing below tests a pull"
  in_wayland && ydotool_start
  [ -n "$pid" ] || { ck pull_alive FAIL "the app is gone after the pull"; shot pull-app-gone; return 0; }
  shot pull-after-immediate
  rows_visible_check after-top
  in_click 455 285; in_key ctrl+End; nap 4; shot pull-scroll-end
  rows_visible_check after-end
  in_key ctrl+Home; nap 2
  for i in $(seq 1 25); do in_key Next; done; nap 3; shot pull-scroll-pages
  rows_visible_check after-pages
  in_click 280 147; in_type "detail-399999-"; in_key Return; nap 6; shot pull-search
  in_click 280 147; in_key ctrl+a; in_key BackSpace; in_key Return; nap 3
  in_click 772 236; in_type "39999"; nap 6; shot pull-filter
  in_key ctrl+a; in_key BackSpace; nap 3
  read_messages || true; printf '%s\n' "$MSG_TEXT" > "$res/messages-pull.txt"
  if [ -n "$(app_pid || true)" ]; then ck pull_alive PASS "app still running after scroll, search, filter" "$LASTSHOT"; else ck pull_alive FAIL "app died during the post-pull steps" "$LASTSHOT"; fi
  if in_wayland; then ck pull_messages EYES "Messages must hold the R-D error \"'big.csv' could not be read from disk (...). Its rows can't be shown.\" (or none, with cached blocks and every row correct)" "$LASTSHOT"
  elif [ "$pulled" = 0 ]; then ck pull_messages BLOCKED "the stick was not pulled" "$LASTSHOT"
  elif ! msg_ok; then ck pull_messages FAIL "Messages could not be read ($MSG_WHY)" "$LASTSHOT"
  else
    # The app's own text (crates/engine/src/model.rs:64): '{name}' could not be read from disk ({why}). Its rows can't
    # be shown. Close the tab and open the file again. It must name big.csv and be stamped after the pull step began.
    local rd rdts rdsec
    rd=$(printf '%s\n' "$MSG_TEXT" | tr -d '\r' | grep -E "\[Error\]: 'big\.csv' could not be read from disk \(.+\)\. Its rows can't be shown\. Close the tab and open the file again\." | head -1 || true)
    rdts=$(printf '%s' "$rd" | grep -oE '^[0-9]{4}-[0-9]{2}-[0-9]{2} [0-9:]{8}' || true)
    rdsec=""; [ -z "$rdts" ] || rdsec=$(date -d "$rdts" +%s 2> /dev/null || true)
    PULL_RD_SEEN=0
    if [ -n "$rd" ] && [ -n "$rdsec" ] && [ "$rdsec" -ge $((PULL_T0 - 2)) ]; then
      PULL_RD_SEEN=1
      ck pull_messages PASS "the R-D error for big.csv, stamped after the pull: $(printf '%s' "$rd" | cut -c1-220)" "$LASTSHOT"
    elif [ -n "$rd" ]; then ck pull_messages FAIL "an R-D error for big.csv is in Messages but is stamped before the pull step ($rdts < $(date -d @"$PULL_T0" '+%F %T'))" "$LASTSHOT"
    else ck pull_messages EYES "no R-D error line for big.csv in Messages; fine only if every visible row was correct (cached blocks)" "$LASTSHOT"; fi
    # The spec's rule: no row shows blank without that error. After the error the tab shows no rows by design.
    rows_visible_check final quiet
    if [ "$PULL_RD_SEEN" = 1 ]; then ck pull_blank_rule PASS "the big.csv R-D error is in Messages (rows read back at the end: $ROWS_GOOD of 21); blank rows after it are the R-C stop" "$LASTSHOT"
    elif [ "${ROWS_GOOD:-0}" -ge 21 ]; then ck pull_blank_rule PASS "no R-D error and every visible row correct (cached blocks)" "$LASTSHOT"
    else ck pull_blank_rule FAIL "blank or unreadable rows (read back: ${ROWS_GOOD:-?} of 21) with no R-D error for big.csv in Messages" "$LASTSHOT"; fi
  fi
  echo "stick mount after pull: $(findmnt -rn -S "LABEL=$STICK_LABEL" -o TARGET 2> /dev/null || echo none)" >> "$res/pull.txt"
}
