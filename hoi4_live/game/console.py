"""The in-game console: open, run commands (pasted, since typed characters drop while the game is busy), read the
response with OCR, and verify it is closed again.

The console toggles with the grave key (`) and slides in over about a second; a toggle pressed mid-slide is
ignored, so every toggle waits out the animation and the state is verified from the screen afterwards.
"""

import re
import time

from .. import hotkeys
from ..desktop import clipboard
from ..errors import ToolError
from ..perception import screen as screen_mod

# commands that are not cheats: allowed even in campaign mode
SAFE_COMMANDS = re.compile(r"^\s*(save|savegame|time|help|helphelp|version|fps)\b", re.I)


def is_open(session, img=None):
    img = session.grab() if img is None else img
    return screen_mod.console_open(img)


def _toggle(session, key, alternate=False):
    if key in ("grave", "`") and hasattr(type(session.input), "toggle_console"):
        session.input.toggle_console(alternate=alternate)
    else:
        session.input.key(key)
    session.sleep(session.cfg["console"]["slide_seconds"])


BLIND_CHANGE = 0.08     # share of the console zone that must change for a toggle to count when the frame is not seen


def zone_change(a, b):
    """Share of pixels in the area the console draws over (top-left) that differ clearly between two screenshots."""
    import numpy as np
    h, w = a.shape[:2]
    y0, y1, x1 = int(h * 0.05), int(h * 0.7), int(w * 0.4)
    d = np.abs(a[y0:y1, :x1].astype(np.int16) - b[y0:y1, :x1].astype(np.int16)).max(2)
    return float((d > 24).mean())


def open_console(session):
    """Open the console. Returns "frame" when its frame colour was seen, or "blind" when it was not and the toggle
    only visibly changed the console area. A dark panel behind the console (an open sea-region panel) or a total
    conversion's own interface hides the frame; the screen change then has to do. Nothing is remembered between
    calls: run() closes the console in the same call, the way it was opened."""
    img = session.grab()
    if screen_mod.console_open(img):
        return "frame"
    how = None

    def press(key):
        nonlocal how
        before = img
        for attempt in range(3):
            # Some Mac keyboards need the other physical position after two unchanged frames.
            _toggle(session, key, alternate=attempt == 2)
            after = session.grab()
            if screen_mod.console_open(after):
                how = "frame"
                return
            change = zone_change(before, after)
            if change >= BLIND_CHANGE:
                how = "blind"
                return
            if change:                       # partial transition: don't toggle it back
                session.sleep(session.cfg["console"]["slide_seconds"])
                after = session.grab()
                if screen_mod.console_open(after):
                    how = "frame"
                elif zone_change(before, after) >= BLIND_CHANGE:
                    how = "blind"
                return
            before = after

    if hotkeys.try_action(session, "@engine", "console", lambda: how is not None, press=press,
                          fallback_key=session.cfg["console"]["toggle_key"]):
        return how
    raise ToolError("the console did not open (is the console key bound to ` on this keyboard layout? An open "
                    "panel or a mod's own window can also sit over it)", {"error": "console_not_open"})


def close_console(session, blind=False):
    """Close the console. blind=True confirms the close by the screen change, because the frame is not seen."""
    before = session.grab()
    if not blind and not screen_mod.console_open(before):
        return True

    closed = False

    def press(key):
        nonlocal closed
        for attempt in range(3):
            if attempt:
                # A delayed close must not be toggled back open by the retry.
                frame = session.grab()
                if (zone_change(before, frame) >= BLIND_CHANGE if blind else not screen_mod.console_open(frame)):
                    closed = True
                    return
            _toggle(session, key, alternate=attempt == 2)
            after = session.grab()
            if (zone_change(before, after) >= BLIND_CHANGE if blind else not screen_mod.console_open(after)):
                closed = True
                return

    if hotkeys.try_action(session, "@engine", "console", lambda: closed, press=press,
                          fallback_key=session.cfg["console"]["toggle_key"]):
        return True
    raise ToolError("the console did not close", {"error": "console_not_closed"})


def console_region(img):
    """The console's output area: inside its frame (found on screen), or the usual top-left area."""
    r = screen_mod.console_rect(img)
    h, w = img.shape[:2]
    if r is None:
        return [0, int(h * 0.15), int(w * 0.27), int(h * 0.33)]
    x0, y0, x1, y1 = r
    return [x0 + 9, y0 + 7, x1 - x0 - 18, y1 - y0 - 12]


def _bright_text(crop, low=90, gain=1.6):
    """Black text on white from bright text of any hue: replies are white, but 1.19.4.1 prints errors such as
    'Unknown command' in red, which a near-white filter drops. The panel darkens the map behind it."""
    import numpy as np
    mx = crop.astype(np.int16).max(2)
    g = np.clip(255 - (mx - low) * gain, 0, 255).astype(np.uint8)
    return np.stack([g, g, g], 2)


def read_output(session, img=None):
    """OCR the console log. The map shows through the translucent panel in dim colours, so only bright
    pixels are kept (black text on white) before OCR."""
    from ..desktop import images
    img = session.grab() if img is None else img
    region = console_region(img)
    crop = images.crop(img, region)
    res = session.ocr.recognize(_bright_text(crop), scale=2.5, pad=16)
    return [l.text for l in res.lines], img


def run(session, commands, keep_open=False, read=True):
    """Run console commands in order. Returns [{"command", "response": [new console lines]}]."""
    if isinstance(commands, str):
        commands = [commands]
    results = []
    session.park_cursor()            # a tooltip left open by a hover covers the console frame
    time.sleep(0.3)
    # a side panel's dark frame (Recruit & Deploy) reads as the console's: close panels first (seen live in
    # phase 4: the console "did not close" and the effect never ran)
    from . import menu, panels
    try:
        panels.to_map(session)
    except ToolError:
        pass
    try:
        how = open_console(session)
    except ToolError as exc:
        if exc.details.get("error") != "console_not_open":
            raise
        # a panel the title strip does not know (an open sea region, a mod's window) can sit over the console:
        # Esc closes windows one at a time, and clear_windows closes the pause menu it ends on
        menu.clear_windows(session)
        how = open_console(session)
    before, _ = read_output(session) if read else ([], None)
    with clipboard.Preserved():
        for cmd in commands:
            session.check_cancel()
            session.input.key("end")
            session.input.key("backspace", times=40, delay=0.008)   # clear any leftover input
            clipboard.set_text(cmd)
            time.sleep(0.05)
            session.input.key("ctrl+v")
            time.sleep(0.25)
            session.input.key("enter")
            time.sleep(0.7)
            entry = {"command": cmd}
            if read:
                after, _ = read_output(session)
                entry["response"] = _new_lines(before, after, cmd)
                before = after
            results.append(entry)
    if how == "blind":
        close_console(session, blind=True)
        if keep_open:
            raise ToolError("the console opened but its frame cannot be seen, so keep_open cannot be tracked; it was "
                            "closed again", {"error": "console_blind_keep_open", "results": results})
    elif not keep_open:
        close_console(session)
    return results


def _new_lines(before, after, cmd):
    """Console lines that appeared after the command (best effort: OCR text is compared loosely)."""
    from difflib import SequenceMatcher
    norm = lambda s: re.sub(r"\W+", "", s.lower())
    same = lambda x, y: x == y or SequenceMatcher(None, x, y).ratio() >= 0.75
    b = [norm(x) for x in before]
    a = [norm(x) for x in after]
    out = []
    # find the longest suffix of `before` that is a prefix-aligned part of `after`; red error lines OCR a little
    # differently on every read ("Unknown command", "I-Inknown conunand"), so lines are compared loosely
    start = 0
    for k in range(min(len(b), len(a)), 0, -1):
        if all(same(x, y) for x, y in zip(a[:k], b[-k:])):
            start = k
            break
    for line in after[start:]:
        if norm(line) and norm(line) != norm(cmd):
            out.append(line)
    return out[-12:]
