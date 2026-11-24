#!/usr/bin/env python3
"""clip.py: the clipboard, read or written through GTK 3 (python3-gi is in the stock desktop).

  clip.py            print the text on the CLIPBOARD selection; exit 1 when there is none
  clip.py set TEXT   own the CLIPBOARD with TEXT (a sentinel) for up to 25 s, and leave as soon as
                     another program takes the selection. The steps use it to prove a later copy
                     really happened: a read that still returns the sentinel means nothing was copied.

Works on an Xorg session. A Wayland client without keyboard focus can neither read nor own the
clipboard in a way that matters, so the callers mark those checks "needs eyes"."""
import sys
import time

import gi

# The AC-5.2 writer watch polls the process table at 4 Hz and records argv; a process that lives under
# 0.25 s can be missed and then has no argv on record. Stay up at least 0.5 s after the work.
LINGER = 0.6

gi.require_version("Gdk", "3.0")
gi.require_version("Gtk", "3.0")
from gi.repository import Gdk, GLib, Gtk  # noqa: E402

cb = Gtk.Clipboard.get(Gdk.SELECTION_CLIPBOARD)

if len(sys.argv) > 2 and sys.argv[1] == "set":
    cb.set_text(sys.argv[2], -1)
    while Gtk.events_pending():
        Gtk.main_iteration()

    def on_owner_change(*_):
        # Another program took the clipboard: our job is done.
        if cb.get_owner() is None:
            Gtk.main_quit()

    cb.connect("owner-change", on_owner_change)
    GLib.timeout_add_seconds(25, Gtk.main_quit)
    Gtk.main()
    time.sleep(LINGER)
    sys.exit(0)

text = cb.wait_for_text()
if text is None:
    time.sleep(LINGER)
    sys.exit(1)
sys.stdout.write(text)
sys.stdout.flush()
time.sleep(LINGER)
