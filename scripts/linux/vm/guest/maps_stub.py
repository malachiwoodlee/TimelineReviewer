#!/usr/bin/env python3
"""maps_stub.py MODE APPDIR HELPERDIR READYFILE: stand-in for the app in maps-selftest.sh.

Run by a copy of the python3 binary placed at APPDIR/usr/bin/app. It loads the three WebKit
libraries, starts a WebKitWebProcess and a WebKitNetworkProcess child (more copies of the
interpreter, named so /proc/<pid>/exe matches), writes READYFILE, and sleeps.
  bundled  every process loads the copies under APPDIR/usr/lib, by absolute path (jsc and soup
           first, so webkit's NEEDED entries bind to the loaded copies)
  host     every process loads the system copies by soname
  none     no process loads any of the libraries
HELPERDIR is where the child executables live: APPDIR/usr/bin for a bundled launch, another folder
for the case where the helper binaries are not under APPDIR.
"""
import ctypes
import os
import subprocess
import sys
import time

mode, appdir, helperdir, ready = sys.argv[1:5]
LIBS = ["libjavascriptcoregtk-4.1.so.0", "libsoup-3.0.so.0", "libwebkit2gtk-4.1.so.0"]


def load():
    for lib in LIBS:
        if mode == "bundled":
            ctypes.CDLL(os.path.join(appdir, "usr/lib", lib))
        elif mode == "host":
            ctypes.CDLL(lib)


CHILD = "import sys, ctypes, os, time\n" \
        "mode, appdir = sys.argv[1], sys.argv[2]\n" \
        "libs = %r\n" \
        "for l in libs:\n" \
        "    if mode == 'bundled': ctypes.CDLL(os.path.join(appdir, 'usr/lib', l))\n" \
        "    elif mode == 'host': ctypes.CDLL(l)\n" \
        "open(sys.argv[3], 'w').write('up')\n" \
        "time.sleep(300)\n" % (LIBS,)

load()
kids = []
for name in ("WebKitWebProcess", "WebKitNetworkProcess"):
    flag = ready + "." + name
    kids.append(subprocess.Popen([os.path.join(helperdir, name), "-c", CHILD, mode, appdir, flag]))
for name in ("WebKitWebProcess", "WebKitNetworkProcess"):
    flag = ready + "." + name
    for _ in range(100):
        if os.path.exists(flag):
            break
        time.sleep(0.1)
open(ready, "w").write("up")
time.sleep(300)
