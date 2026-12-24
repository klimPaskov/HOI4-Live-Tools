"""Whether the game's window fits the Windows screen it opens on.

A window as large as the screen hangs over its edge by its title bar: it cannot be captured whole while the game loads,
and clicks near the lower edge miss.
"""

import sys

CURE = "in the game: Options > Graphics > Display mode: Borderless"


def problem(display, screen):
    """One sentence when a windowed game is as large as the screen or larger, else None."""
    size = (display or {}).get("resolution")
    if (display or {}).get("mode") != "windowed" or not size or not screen:
        return None
    if size[0] < screen[0] and size[1] < screen[1]:
        return None
    return (f"the game window ({size[0]}x{size[1]}) is as large as the screen ({screen[0]}x{screen[1]}) or larger, so "
            "its title bar pushes it over the edge")


def screen_size():
    """(width, height) of the main Windows screen in pixels; None elsewhere."""
    if sys.platform != "win32":
        return None
    from . import win32
    return win32.primary_size()


def warning(user_dir):
    """The problem and its cure for the settings in this user folder, or None."""
    screen = screen_size()
    if not screen:
        return None
    from .. import doctor
    found = problem(doctor.read_display(user_dir), screen)
    return f"{found}. Cure, {CURE}" if found else None
