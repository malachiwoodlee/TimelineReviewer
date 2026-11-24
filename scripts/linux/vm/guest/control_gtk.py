#!/usr/bin/env python3
"""control_gtk.py: the control pass's stand-in for the app's windows (AC-5.2).

The desktop writes under $HOME in reaction to windows and dialogs: gnome-shell's Mesa shader cache,
libcanberra's event-sound cache, the audio session's stream state, gvfs metadata. A control pass that
never opens a window cannot subtract those, and every real app run would fail AC-5.2 for the desktop's
sake. This script opens what the app opens, with GTK 3 alone and none of the app's code: a maximized
top-level window with a menu bar and a popped-up menu, an Open and a Save file chooser, an info message
box, and a Yes/No question box. It runs for about 20 seconds and exits. It is not a test of anything.
"""
import gi

gi.require_version("Gdk", "3.0")
gi.require_version("Gtk", "3.0")
from gi.repository import GLib, Gtk  # noqa: E402

win = Gtk.Window(title="TimelineReviewer stand-in")
win.set_default_size(900, 600)
box = Gtk.VBox()
bar = Gtk.MenuBar()
file_item = Gtk.MenuItem(label="File")
file_menu = Gtk.Menu()
for name in ("Open", "Session", "Export", "Exit"):
    file_menu.append(Gtk.MenuItem(label=name))
file_item.set_submenu(file_menu)
bar.append(file_item)
box.pack_start(bar, False, False, 0)
box.pack_start(Gtk.Entry(), False, False, 0)
win.add(box)
win.maximize()
win.show_all()


def show_then_close(dialog, ms=2500):
    dialog.show_all()
    GLib.timeout_add(ms, lambda: (dialog.destroy(), False)[1])


def steps(counter=[0]):
    counter[0] += 1
    n = counter[0]
    if n == 1:
        file_menu.popup_at_widget(file_item, 3, 1, None)
        GLib.timeout_add(2000, lambda: (file_menu.popdown(), False)[1])
    elif n in (2, 4):
        d = Gtk.FileChooserDialog(title="Select files to open", parent=win, action=Gtk.FileChooserAction.OPEN)
        d.add_button("Cancel", Gtk.ResponseType.CANCEL)
        d.add_button("Open", Gtk.ResponseType.OK)
        show_then_close(d)
    elif n in (3, 5):
        d = Gtk.FileChooserDialog(title="Select a file to export data", parent=win, action=Gtk.FileChooserAction.SAVE)
        d.add_button("Cancel", Gtk.ResponseType.CANCEL)
        d.add_button("Save", Gtk.ResponseType.OK)
        show_then_close(d)
    elif n == 6:
        show_then_close(Gtk.MessageDialog(parent=win, message_type=Gtk.MessageType.INFO,
                                          buttons=Gtk.ButtonsType.OK, text="Export successful!"))
    elif n == 7:
        show_then_close(Gtk.MessageDialog(parent=win, message_type=Gtk.MessageType.QUESTION,
                                          buttons=Gtk.ButtonsType.YES_NO, text="Are you sure you want to exit?"))
    else:
        Gtk.main_quit()
        return False
    return True


GLib.timeout_add(3500, steps)
Gtk.main()
