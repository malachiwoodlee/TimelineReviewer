#!/usr/bin/env python3
"""uinput_keys.py: key chords for the Wayland app steps (run as root; /dev/uinput must exist).

ydotool 0.1.8 reads each `key` argument as a name it only half understands: "Escape" types an "e" and
"30:1" types a "3", so Escape, Return and the arrow keys cannot be sent. This writes evdev key codes
straight to a virtual keyboard instead.

  uinput_keys.py chord ctrl+shift+e        press the modifiers, tap the key, release in reverse
  uinput_keys.py hold ctrl -- CMD ARGS...   hold a modifier while CMD runs (a modified click)
  uinput_keys.py drag X1 Y1 X2 Y2 [HOLD]    drag with a virtual absolute pointer (screen pixels, 1280x800);
                                            holds the button HOLD seconds at the end (default 0.8)

Key names are the xdotool ones, case-insensitive: letters, digits, Return, Escape, Tab, BackSpace,
Delete, Insert, Home, End, Prior (Page Up), Next (Page Down), Up, Down, Left, Right, space, F4, and the
modifiers ctrl, shift, alt, super. The device is created, given 0.5 s to be noticed by the compositor,
used, and removed.
"""
import fcntl
import os
import struct
import subprocess
import sys
import time

UI_SET_EVBIT, UI_SET_KEYBIT, UI_SET_ABSBIT = 0x40045564, 0x40045565, 0x40045567
UI_DEV_CREATE, UI_DEV_DESTROY = 0x5501, 0x5502
EV_SYN, EV_KEY, EV_ABS = 0, 1, 3
ABS_X, ABS_Y, BTN_LEFT = 0, 1, 0x110

CODES = {
    "ctrl": 29, "shift": 42, "alt": 56, "super": 125, "return": 28, "escape": 1, "tab": 15, "backspace": 14,
    "delete": 111, "insert": 110, "home": 102, "end": 107, "prior": 104, "next": 109, "up": 103, "down": 108,
    "left": 105, "right": 106, "space": 57, "f4": 62,
}
for i, ch in enumerate("qwertyuiop"):
    CODES[ch] = 16 + i
for i, ch in enumerate("asdfghjkl"):
    CODES[ch] = 30 + i
for i, ch in enumerate("zxcvbnm"):
    CODES[ch] = 44 + i
for i, ch in enumerate("1234567890"):
    CODES[ch] = 2 + i


def emit(fd, etype, code, value):
    # struct input_event with a 64-bit timeval: "@" gives native sizes (long is 8 bytes), 24 bytes in all
    os.write(fd, struct.pack("@llHHi", 0, 0, etype, code, value))


def key(fd, code, value):
    emit(fd, EV_KEY, code, value)
    emit(fd, EV_SYN, 0, 0)


def open_device():
    fd = os.open("/dev/uinput", os.O_WRONLY | os.O_NONBLOCK)
    fcntl.ioctl(fd, UI_SET_EVBIT, EV_KEY)
    for c in set(CODES.values()):
        fcntl.ioctl(fd, UI_SET_KEYBIT, c)
    # struct uinput_user_dev: name[80], id (bustype, vendor, product, version), ff_effects_max, 4 x abs[64]
    dev = struct.pack("=80sHHHHi" + "i" * 256, b"tlr-vm-kit keyboard", 0x03, 0x1209, 0x7172, 1, 0, *([0] * 256))
    os.write(fd, dev)
    fcntl.ioctl(fd, UI_DEV_CREATE)
    time.sleep(0.5)
    return fd


def open_tablet():
    """A virtual absolute pointer (X and Y 0..32767, BTN_LEFT), like QEMU's USB tablet: the compositor maps
    it to the whole screen. ydotool 0.1.8 places the pointer by driving it to a corner and back, so a
    held button cannot survive a move through ydotool; this device moves without leaving the path."""
    fd = os.open("/dev/uinput", os.O_WRONLY | os.O_NONBLOCK)
    fcntl.ioctl(fd, UI_SET_EVBIT, EV_KEY)
    fcntl.ioctl(fd, UI_SET_KEYBIT, BTN_LEFT)
    fcntl.ioctl(fd, UI_SET_EVBIT, EV_ABS)
    fcntl.ioctl(fd, UI_SET_ABSBIT, ABS_X)
    fcntl.ioctl(fd, UI_SET_ABSBIT, ABS_Y)
    absmax = [0] * 64
    absmax[ABS_X] = absmax[ABS_Y] = 32767
    dev = struct.pack("=80sHHHHi" + "i" * 256, b"tlr-vm-kit tablet", 0x03, 0x1209, 0x7173, 1, 0,
                      *(absmax + [0] * 64 + [0] * 64 + [0] * 64))
    os.write(fd, dev)
    fcntl.ioctl(fd, UI_DEV_CREATE)
    time.sleep(0.6)
    return fd


def move_to(fd, x, y):
    emit(fd, EV_ABS, ABS_X, round(x * 32767 / 1279))
    emit(fd, EV_ABS, ABS_Y, round(y * 32767 / 799))
    emit(fd, EV_SYN, 0, 0)


def drag(args):
    """drag X1 Y1 X2 Y2 [HOLD_SECONDS]: press at 1, walk to 2 in 8 steps, hold, release."""
    x1, y1, x2, y2 = (int(a) for a in args[:4])
    hold = float(args[4]) if len(args) > 4 else 0.8
    fd = open_tablet()
    try:
        move_to(fd, x1, y1)
        time.sleep(0.3)
        key(fd, BTN_LEFT, 1)
        time.sleep(0.3)
        for i in range(1, 9):
            move_to(fd, x1 + (x2 - x1) * i / 8, y1 + (y2 - y1) * i / 8)
            time.sleep(0.12)
        time.sleep(hold)
        key(fd, BTN_LEFT, 0)
        time.sleep(0.3)
    finally:
        fcntl.ioctl(fd, UI_DEV_DESTROY)
        os.close(fd)


def codes_for(combo):
    out = []
    for part in combo.split("+"):
        c = CODES.get(part.lower())
        if c is None:
            sys.exit("uinput_keys: no key code for '%s'" % part)
        out.append(c)
    return out


def main():
    mode = sys.argv[1]
    if mode == "drag":
        drag(sys.argv[2:])
        return
    fd = open_device()
    try:
        if mode == "chord":
            codes = codes_for(sys.argv[2])
            # Slow enough for a shell keybinding (Super+Up) to see the modifier before the key.
            for c in codes:
                key(fd, c, 1)
                time.sleep(0.15)
            time.sleep(0.15)
            for c in reversed(codes):
                key(fd, c, 0)
                time.sleep(0.1)
        elif mode == "hold":
            mod = codes_for(sys.argv[2])[0]
            cmd = sys.argv[sys.argv.index("--") + 1:]
            key(fd, mod, 1)
            time.sleep(0.3)
            subprocess.run(cmd, check=False)
            time.sleep(0.2)
            key(fd, mod, 0)
        else:
            sys.exit("mode must be chord or hold")
        time.sleep(0.2)
    finally:
        fcntl.ioctl(fd, UI_DEV_DESTROY)
        os.close(fd)


if __name__ == "__main__":
    main()
