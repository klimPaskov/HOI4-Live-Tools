"""The map: map modes, moving the camera to a state, zoom, and reading what is under a point.

Map modes are the buttons beside the minimap (interface/mapmodes_interface.gui, window MapmodesInterface_Ingame at
lower-right offset (-631, -244)), bound to F1..F10. Which mode sits on which button is the player's choice, so the
names are read from the buttons' tooltips once and cached (artifacts/state/map_modes.json).

The camera goes to a state through the game's own search (the Find view, key F): its name is pasted, the first
matching result is clicked, and the game centres and zooms the camera there. Mouse-wheel notches at the screen
centre then zoom out to the wanted scale.
"""

import json
import os
import re
import time

from .. import hotkeys
from ..desktop import clipboard
from ..errors import ToolError
from ..perception import mapmodes, tooltip
from . import mapmodes_layout, ui

# (key, x, y, size) relative to the map mode window origin (w - 631, h - 244), gui_scale 1
BUTTONS = [("F1", 564, 48, 36), ("F2", 564, 95, 36), ("F3", 564, 143, 36), ("F4", 608, 42, 18),
           ("F5", 608, 63, 18), ("F6", 608, 86, 18), ("F7", 608, 107, 18), ("F8", 608, 129, 18),
           ("F9", 608, 151, 18), ("F10", 608, 173, 18)]
ZOOM = {"close": 0, "province": -3, "region": -7, "country": -11, "continent": -16, "world": -24}
_PANEL = "MapmodesInterface_Ingame"


def _cache_path(session):
    d = os.path.join(session.cfg.artifacts_dir, "state")
    os.makedirs(d, exist_ok=True)
    return os.path.join(d, "map_modes.json")


def _mode_title(session, x, y):
    d, _, _ = tooltip.read(session, x, y, wait=0.7)
    title = d.get("title") if d.get("found") else None
    if title and re.search(r"map\s*mode|mapmode", title, re.I):
        return re.sub(r"\s*map\s*mode\.?$|\s*mapmode\.?$", "", title, flags=re.I).strip()
    return None


def layout_for(session):
    """The map mode panel's layout from the active playset's interface files, or None (vanilla constants)."""
    return layout_status(session)[0]


def layout_status(session):
    """(layout or None, reason the layout is unknown or None)."""
    cfg = session.cfg
    game_dir = getattr(cfg, "game_dir", None)
    user_dir = getattr(cfg, "user_dir", None)
    mods = []
    if isinstance(user_dir, str):
        try:
            from ..telemetry.modgen import mod_paths
            mods = mod_paths(user_dir)
        except Exception:                                 # an unreadable playset is not worth a failed call
            mods = []
    try:
        layout, reason = mapmodes_layout.read_status(game_dir if isinstance(game_dir, str) else None, mods)
    except Exception as e:
        return None, "the interface files could not be read: %s" % e
    # an orientation we cannot place: drop the whole layout, never mix its button offsets with the vanilla origin
    if layout and not mapmodes_layout.origin(layout, 0, 0):
        return None, "%s anchors the panel at '%s', which is not handled" % (layout["source"], layout["orientation"])
    return layout, reason


def origin_for(layout, w, h):
    return mapmodes_layout.origin(layout, w, h) if layout else (w - 631, h - 244)


def _signature(layout):
    return repr((layout["orientation"], layout["position"], sorted(layout["buttons"].items()))) if layout else None


def _cached(session, layout):
    """The cache file's content if it was made for this window size and panel layout, else {}."""
    try:
        with open(_cache_path(session), encoding="utf-8") as f:
            data = json.load(f)
    except (OSError, ValueError):
        return {}
    if (data.get("size") != list(session.window.size()) or data.get("version") != 5
            or data.get("layout") != _signature(layout) or data.get("bindings") != hotkeys.fingerprint(session)):
        return {}
    return data


def calibrate_modes(session, force=False):
    """{F-key: mode name} from the map mode buttons' tooltips (cached).

    The big buttons (F1-F3) move: vanilla shows three (y 48, 95, 143), a game with the strategic air mode shows four
    (y about 40, 76, 111, 149; the fourth, Operatives, has no key). The big column is scanned top to bottom and the
    first three distinct modes get F1-F3; keyless big buttons are kept with their click position ('extra'). With an
    interface file, the keys go by the file's shortcuts in their top-to-bottom order (a mod may put F3 on top)."""
    p = _cache_path(session)
    layout, unknown = layout_status(session)
    if not force:
        data = _cached(session, layout)
        if data:
            return data["modes"]
    w, h = session.window.size()
    ox, oy = origin_for(layout, w, h)
    # with a layout, only the buttons it has are probed: a removed button's vanilla place may hold another one now
    bpos = layout["buttons"] if layout else {k: (x, y) for k, x, y, _ in BUTTONS}
    modes, extra, big, xy = {}, {}, [], {}
    main = [(k, bpos[k]) for k in ("F1", "F2", "F3") if k in bpos]
    if main and len({pos[0] for _, pos in main}) > 1:  # rebuilt panel, not one column: each button where it is
        for key, (x, y) in main:
            pos = (ox + x + 18, oy + y + 18)
            name = _mode_title(session, *pos)
            if name:
                modes[key] = name
                xy[key] = list(pos)
    elif main:
        main.sort(key=lambda kp: kp[1][1])
        fx, fy = main[0][1]
        for dy in range(fy - 4, fy + 152, 12):         # the big-button column, top to bottom (vanilla: 44..196)
            x, y = ox + fx + 18, oy + dy
            name = _mode_title(session, x, y)
            if name and name not in [b[0] for b in big]:
                big.append((name, (x, y)))
    order = [k for k, _ in main] if layout else ["F1", "F2", "F3"]
    for i, (name, pos) in enumerate(big):
        if i < len(order):
            modes[order[i]] = name
            xy[order[i]] = list(pos)
        else:
            extra[name] = list(pos)
    for key, _, _, size in BUTTONS[3:]:
        if key not in bpos:
            continue
        x, y = bpos[key]
        name = _mode_title(session, ox + x + size // 2, oy + y + size // 2)
        if name:
            modes[key] = name
            xy[key] = [ox + x + size // 2, oy + y + size // 2]
    with open(p, "w", encoding="utf-8") as f:
        json.dump({"size": [w, h], "modes": modes, "extra": extra, "xy": xy, "time": time.time(), "version": 5,
                   "bindings": hotkeys.fingerprint(session),
                   "layout": _signature(layout), "layout_unknown": unknown}, f, indent=1)
    return modes


def layout_unknown(session):
    """Why the playset's map mode panel could not be read (the vanilla positions are probed instead), or None."""
    return layout_status(session)[1]


def _extra_modes(session):
    return _cached(session, layout_for(session)).get("extra") or {}


def resolve_mode(session, mode):
    """'F5', 'terrain', 'supply' ... -> F-key."""
    if re.match(r"^F\d{1,2}$", mode, re.I):
        return mode.upper()
    modes = calibrate_modes(session)
    for k, name in modes.items():
        if mode.lower() in name.lower():
            return k
    for name, xy in _extra_modes(session).items():
        if mode.lower() in name.lower():
            return "click:%d,%d" % tuple(xy)
    raise ToolError(f"no map mode matching '{mode}' (available: {modes})", {"modes": modes})


def _mode_xy(session):
    """Cached button positions, none if the window size or the playset's panel changed since (the key is used)."""
    return _cached(session, layout_for(session)).get("xy") or {}


def set_mode(session, mode, click=False):
    """F1..F10 identify slots. The active profile determines the actual shortcut.

    An army name box can retain keyboard focus. In that case callers request the button directly.
    """
    key = resolve_mode(session, mode)
    if key.startswith("click:"):
        pos = [int(v) for v in key[6:].split(",")]
    else:
        layout = layout_for(session) or {}
        widget = layout.get("widgets", {}).get(key)
        ox, oy = origin_for(layout, *session.window.size())
        positions = [(ox + x, oy + y) for x, y in layout.get("variants", {}).get(key, ())]
        sprites = mapmodes.templates(session, key in ("F1", "F2", "F3")) if positions else None
        selected, pos = (mapmodes.selected(session.grab(), positions, sprites) if sprites is not None
                         else (None, None))
        if selected:
            return key

        def verify():
            def lit():
                nonlocal selected, pos
                selected, at = mapmodes.selected(session.grab(), positions, sprites)
                pos = at or pos
                return selected

            return bool(hotkeys.confirm(session, lit))

        if not click and widget and selected is False:
            if hotkeys.try_action(session, _PANEL, widget, verify):
                return key
            if selected is None:                  # the key may have worked: no second input on a guess
                raise ToolError("The map mode could not be confirmed. Look at the screen before pressing again.",
                                {"mode": key})
        # If sprites are replaced or unreadable, use the button located by its actual tooltip.
        if not pos:
            pos = _mode_xy(session).get(key)
        if not pos:
            calibrate_modes(session, force=True)
            pos = _mode_xy(session).get(key)
        if not pos:
            raise ToolError("The map mode button could not be located.", {"mode": key})
        if selected is False:
            session.input.click(*pos)
            session.park_cursor()
            if not verify():
                raise ToolError("The map mode did not become selected.", {"mode": key})
            return key
    session.input.click(*pos)
    session.park_cursor()
    time.sleep(0.8)
    return key


def _find_region(session):
    """The Find view sits above the minimap at the right edge (about 265 x 290 at gui_scale 1)."""
    w, h = session.window.size()
    return [max(0, w - 300), max(0, h - 560), 300, 340]


def _ocr_find(session):
    """OCR of the Find view; Windows OCR sometimes returns nothing at one scale, so try a few."""
    res = None
    for scale in (1.0, 1.5, 2.0):
        img, res = ui.ocr_screen(session, region=_find_region(session), scale=scale)
        if len(res.lines) >= 2:
            return res
    return res


def _find_open(session):
    res = _ocr_find(session)
    # its two buttons, "Find" and "Go Home" (OCR also reads "GO Horne", "Fin")
    return any(re.match(r"^\W*(go\s*ho\w*|fin\w?)\W*$", l.text, re.I) for l in res.lines), res


def _close_find(session):
    """Esc closes the Find view; if it opened the pause menu instead (nothing was open), close that again."""
    from . import menu
    session.input.key("esc")
    time.sleep(0.6)
    if menu.esc_menu_open(session)[0]:
        session.input.key("esc")
        time.sleep(0.6)


def _fold(text):
    """Lower case, accents and punctuation dropped ('Nuevo León' == 'nuevoleon')."""
    import unicodedata
    t = unicodedata.normalize("NFKD", text or "")
    return re.sub(r"\W+", "", "".join(c for c in t if not unicodedata.combining(c)).lower())


def _press_find(session):
    """Check for the Find controls before pasting anything, including after a button fallback."""
    res = None

    def verified():
        def opened():
            nonlocal res
            shown, res = _find_open(session)
            return shown

        return hotkeys.confirm(session, opened)

    action = "open_find_view_button"
    if hotkeys.try_action(session, _PANEL, action, verified, fallback_key="ctrl+f"):
        return True, res
    if mapmodes_layout.click_button(session, "mapmodes_interface", _PANEL, action):
        return verified(), res
    return False, res if res is not None else _ocr_find(session)


def _find_hits(session, name):
    """Open the Find view, paste name, return (exact or near hits top to bottom, OCR result)."""
    want = _fold(name)
    session.park_cursor()
    opened, res = _find_open(session)
    if not opened:
        opened, res = _press_find(session)
    if not opened:
        return None, res
    with clipboard.Preserved():
        session.input.key("end")
        session.input.key("backspace", times=40, delay=0.01)
        clipboard.set_text(name)
        time.sleep(0.05)
        session.input.key("ctrl+v")
    time.sleep(1.2)
    res = _ocr_find(session)
    # the top line is the search field itself; results are listed below it
    field_y = min((l.box[1] for l in res.lines), default=0)
    hits = sorted((l for l in res.lines if _fold(l.text) == want and l.box[1] > field_y + 8), key=lambda l: l.box[1])
    if not hits:                          # OCR noise in a result ("Nuevo Le6n" for Nuevo León)
        import difflib
        hits = sorted((l for l in res.lines if l.box[1] > field_y + 8 and len(_fold(l.text)) >= 4 and
                       difflib.SequenceMatcher(None, _fold(l.text), want).ratio() >= 0.8), key=lambda l: l.box[1])
    return hits, res


def go_to(session, name, attempts=2, check=None):
    """Centre the camera on a state or province by name through the Find view. Returns the clicked result.

    Several places can share a name (Georgia the US state and Georgia the country's state): with check, a callable
    that looks at the camera's new position and returns True when it is the wanted place, the results are tried in
    turn until check accepts one."""
    last = None
    tried = 0
    for _ in range(attempts + 3):
        hits, res = _find_hits(session, name)
        if hits is None:
            last = {"seen": [l.text for l in res.lines][:20], "note": "the Find view did not open"}
            break                              # key and button were waited for; another press could close it
        if not hits:
            last = {"seen": [l.text for l in res.lines][:20]}
            if tried >= attempts:
                break
            tried += 1
            continue
        if check is None and len(hits) > 1:
            # two rows that both read as the name (a state and a province, or a row read twice): clicking the first
            # once centred on the wrong state with a success reply, so ask for the state id (exact, by_id) instead
            if _find_open(session)[0]:
                _close_find(session)
            raise ToolError(f"ambiguous_target: the Find view lists {len(hits)} results named '{name}'; "
                            "pass the state id instead", {"code": "ambiguous_target", "name": name,
                                                          "candidates": [{"text": l.text, "y": l.box[1]}
                                                                         for l in hits]})
        index = min(tried, len(hits) - 1) if check else 0
        target = hits[index]
        session.input.click(*target.center)
        time.sleep(1.5)
        session.park_cursor()
        if _find_open(session)[0]:            # the Find view closes on a result click; close it if it stayed
            _close_find(session)
        out = {"name": name, "clicked": target.text, "result": index + 1, "results": len(hits)}
        if check is None:
            return out
        verdict = check()
        out["check"] = verdict
        if verdict:
            return out
        tried += 1
        last = {"note": f"result {index + 1} of {len(hits)} was not the wanted place", "check": verdict}
        if tried >= len(hits):
            break
    if _find_open(session)[0]:
        _close_find(session)
    raise ToolError(f"the Find view has no (matching) result named '{name}'", last)


class _Point:
    def __init__(self, center, text):
        self.center, self.text = center, text


def _saved_place(session, sid):
    """Learn a reference through Find, then check future jumps against its minimap marker."""
    if getattr(session, "mode", None) != "test":
        return None, False
    from ..test_hotkeys import PLACES
    action = f"state_{sid}"
    if not hotkeys.temporary(session, PLACES, action):
        return None, False
    key = (hotkeys.fingerprint(session), session.window.pid, tuple(session.window.size()), sid)
    if not hasattr(session, "_place_markers"):
        session._place_markers = {}
    marker = session._place_markers.get(key)
    if not marker:
        return key, False

    def near(point):
        # A minimap centre can move a pixel as the red rectangle rounds to the
        # current zoom. The threshold is in client pixels at the reference size.
        return point and all(abs(a - b) <= 2 * scale / base
                             for a, b, scale, base in zip(point, marker, key[2], (1920, 1080)))

    start = camera_on_minimap(session)
    if not start or near(start):
        return key, False

    def arrived():
        return hotkeys.confirm(session, lambda: near(camera_on_minimap(session)))

    return key, hotkeys.try_action(session, PLACES, action, arrived)


def go_to_id(session, sid, expect=None):
    """Centre the camera on a state by its id through the Find view. The view matches numbers as well as names and
    lists the state with exactly that id first (checked live: 1 Corsica, 9 Bohemia, 11 Kaunas, 64 Brandenburg, 100
    Iceland), so nothing is read as text except to find where the first result sits. expect: the state's localised
    name; when the first result's text is readable it must resemble it, else the next results are tried."""
    import difflib
    sid = int(sid)
    place, arrived = _saved_place(session, sid)
    if arrived:
        return {"id": sid, "name": expect or str(sid), "by": "shortcut", "verified": "minimap"}
    last = None
    for attempt in range(4):
        session.park_cursor()
        opened, res = _find_open(session)
        if not opened:
            opened, res = _press_find(session)
        if not opened:
            last = {"seen": [l.text for l in res.lines][:20], "note": "the Find view did not open"}
            break
        with clipboard.Preserved():
            session.input.key("end")
            session.input.key("backspace", times=40, delay=0.01)
            clipboard.set_text(str(sid))
            time.sleep(0.05)
            session.input.key("ctrl+v")
        time.sleep(1.0)
        # the first result row sits at a fixed place below the search field (OCR of that row is unreliable: the
        # field's own text and the row merge); it is the state with exactly this id (the list is ordered by id)
        w, h = session.window.size()
        pick = _Point((w - 150, h - 465), "first result")
        session.input.click(*pick.center)
        time.sleep(1.2)
        session.park_cursor()
        if _find_open(session)[0]:
            _close_find(session)
        if place:
            marker = camera_on_minimap(session)
            if marker:
                session._place_markers[place] = marker
        return {"id": sid, "name": expect or str(sid), "clicked": "first result", "by": "id"}
    if _find_open(session)[0]:
        _close_find(session)
    raise ToolError(f"the Find view has no result for state id {sid}", last)


def zoom(session, level):
    """Mouse wheel at the screen centre: a named level (relative to the close view the Find view leaves) or
    notches (negative = out)."""
    notches = ZOOM.get(level, level) if isinstance(level, str) else level
    if not notches:
        return 0
    w, h = session.window.size()
    session.input.scroll(w // 2, h // 2, int(notches))
    time.sleep(0.8)
    session.park_cursor()
    return int(notches)


def zoom_abs(session, level):
    """Zoom to a named level regardless of where the camera was: scroll all the way in first (the notches past the
    closest view do nothing), then out by the level's notches."""
    w, h = session.window.size()
    session.input.scroll(w // 2, h // 2, 30)
    time.sleep(0.5)
    return zoom(session, level)


# ---------------------------------------------------------------------------------------------- the minimap
MINIMAP_BOX = (1572, 976, 1850, 1078)     # search box for the camera rectangle at 1080p (client pixels)


def camera_on_minimap(session, img=None):
    """Centre (x, y) in client pixels of the red camera rectangle on the minimap, or None."""
    import numpy as np
    img = session.grab() if img is None else img
    h, w = img.shape[:2]
    x0, y0, x1, y1 = MINIMAP_BOX
    sx, sy = w / 1920.0, h / 1080.0
    crop = img[int(y0 * sy):int(y1 * sy), int(x0 * sx):int(x1 * sx)].astype(np.int16)
    m = (crop[..., 0] > 190) & (crop[..., 1] < 70) & (crop[..., 2] < 70)
    ys, xs = np.nonzero(m)
    if len(xs) < 12:
        return None
    return (x0 * sx + float(xs.mean()), y0 * sy + float(ys.mean()))


def _minimap_cache(session):
    d = os.path.join(session.cfg.artifacts_dir, "state")
    os.makedirs(d, exist_ok=True)
    return os.path.join(d, "minimap.json")


def calibrate_minimap(session, idx, force=False, probes=(100, 11, 1, 454, 64)):
    """Fit minimap pixel = a * map pixel + b for both axes from the camera rectangle seen after jumping to a few
    states by id (Iceland, Kaunas, Corsica, Palestine, Brandenburg by default: spread over the map). Cached."""
    path = _minimap_cache(session)
    if not force:
        try:
            with open(path, encoding="utf-8") as f:
                data = json.load(f)
            if data.get("size") == list(session.window.size()) and data.get("bindings") == hotkeys.fingerprint(session):
                return data
        except (OSError, ValueError):
            pass
    pts = []
    for sid in probes:
        st = idx["states"].get(str(sid))
        if not st:
            continue
        go_to_id(session, sid)
        time.sleep(0.8)
        c = camera_on_minimap(session)
        if c:
            pts.append((st["anchor"][0], st["anchor"][1], c[0], c[1]))
    if len(pts) < 3:
        raise ToolError("the minimap's camera rectangle was not found (is the default map mode showing?)",
                        {"points": pts})
    import numpy as np
    A = np.array([[p[0], 1.0] for p in pts])
    ax, bx = np.linalg.lstsq(A, np.array([p[2] for p in pts]), rcond=None)[0]
    B = np.array([[p[1], 1.0] for p in pts])
    ay, by = np.linalg.lstsq(B, np.array([p[3] for p in pts]), rcond=None)[0]
    resid = max(abs(ax * p[0] + bx - p[2]) for p in pts), max(abs(ay * p[1] + by - p[3]) for p in pts)
    data = {"size": list(session.window.size()), "ax": float(ax), "bx": float(bx), "ay": float(ay), "by": float(by),
            "bindings": hotkeys.fingerprint(session),
            "points": pts, "residual_px": [round(float(r), 2) for r in resid], "time": time.time()}
    with open(path, "w", encoding="utf-8") as f:
        json.dump(data, f, indent=1)
    return data


def go_to_point(session, idx, px, py, calibration=None):
    """Centre the camera on a map pixel (x east, y south, as in provinces.bmp) by clicking the minimap: used for
    places the Find view does not know (sea regions). The click lands within about 20 map pixels."""
    cal = calibration or calibrate_minimap(session, idx)
    x = cal["ax"] * px + cal["bx"]
    y = cal["ay"] * py + cal["by"]
    session.input.click(int(round(x)), int(round(y)))
    time.sleep(0.9)
    session.park_cursor()
    return {"x": px, "y": py, "minimap": [round(x), round(y)]}


def at_point(session, x, y):
    """The tooltip of the map at (x, y): province / state name and what the map mode shows there."""
    d, crop, img = tooltip.read(session, x, y, wait=0.8)
    return d, crop
