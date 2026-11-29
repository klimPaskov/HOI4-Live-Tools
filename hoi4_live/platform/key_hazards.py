"""Key chords the desktop takes before the game sees them (the Python input layers' copy of the
native runtime's rule, native/src/platform/key_hazards.rs).

A function key with any modifier is a system shortcut on every desktop: on macOS Control+F1..F8
move the keyboard focus to the menu bar, Dock, window or toolbar, and the app's main thread then
sits in menu tracking with the game clock stopped (build-up bu4e, 29 Nov 2026); on Linux
Control+Alt+F-keys switch the virtual terminal and Alt+F4 closes the window; on Windows Alt+F4
closes the window and Shift+F10 opens the context menu. A Command chord is an application menu
shortcut on macOS (Command+Q quits). Control with an arrow or Space switches desktops or the
input source on macOS. Such chords are refused before any key goes out.
"""
from __future__ import annotations

FUNCTION_KEYS = {f"f{n}" for n in range(1, 21)}
MODIFIERS = {"shift", "rshift", "lshift", "ctrl", "rctrl", "lctrl", "control", "alt", "ralt",
             "lalt", "option", "cmd", "command", "meta", "win", "super"}
COMMAND = {"cmd", "command", "meta", "win", "super"}
CONTROL = {"ctrl", "rctrl", "lctrl", "control"}


def reserved(modifiers, key):
    """Why the chord `modifiers` + `key` must not be sent, or None when it is free."""
    mods = {m.lower() for m in modifiers if m}
    key = (key or "").lower()
    if not mods:
        return None
    if key in FUNCTION_KEYS:
        return (f"{'+'.join(sorted(mods))}+{key}: a function key with a modifier is a system shortcut "
                "(macOS: Control+F2 moves the focus to the menu bar and stops the game; Linux: "
                "Control+Alt+F-keys, Alt+F4; Windows: Alt+F4, Shift+F10)")
    if mods & COMMAND:
        return f"{'+'.join(sorted(mods))}+{key}: a Command/Windows-key chord is a system or menu shortcut"
    if mods & CONTROL and key in ("left", "right", "up", "down", "space"):
        return f"{'+'.join(sorted(mods))}+{key}: Control with an arrow or Space switches desktops or the input source"
    return None
