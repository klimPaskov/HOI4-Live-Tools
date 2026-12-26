"""Where the map mode buttons are, read from the interface files of the active playset.

`interface/mapmodes_interface.gui` defines the window MapmodesInterface_Ingame (its position, anchored to a screen
corner) and the buttons in it (each with a position and a function-key shortcut). A mod that moves or rebuilds the
panel ships its own copy of that file; the last enabled mod holding one wins, and the game's own file is the
fallback. The result replaces the vanilla constants of mapview.py. When nothing can be read the caller keeps them.
"""

import functools
import os
import re

_TOK = re.compile(r'"([^"]*)"|([{}=])|#[^\n]*|([^\s{}="#;]+)')
WINDOW = "mapmodesinterface_ingame"
FILE = ("interface", "mapmodes_interface.gui")


def _read(path):
    try:
        with open(path, "rb") as f:
            data = f.read()
    except OSError:
        return None
    if data.startswith(b"\xef\xbb\xbf"):
        data = data[3:]
    return data.decode("utf-8", "replace")


def _tokens(text):
    out = []
    for m in _TOK.finditer(text):
        if m.group(1) is not None:
            out.append(("q", m.group(1)))
        elif m.group(2) is not None:
            out.append(("p", m.group(2)))
        elif m.group(3) is not None:
            out.append(("w", m.group(3)))
    return out


def _parse_block(toks, i):
    """Parse the body after an opening brace at toks[i-1]. Returns (props, children, next index): props maps a
    lowercase key to a string or a {key: number} dict, children are (kind, props, children) triples."""
    props, children = {}, []
    n = len(toks)
    while i < n:
        kind, v = toks[i]
        if kind == "p" and v == "}":
            return props, children, i + 1
        if i + 2 < n and toks[i + 1] == ("p", "="):
            vk, vv = toks[i + 2]
            if vk == "p" and vv == "{":
                sub_props, sub_children, j = _parse_block(toks, i + 3)
                if v.lower().endswith("type"):
                    children.append((v.lower(), sub_props, sub_children))
                else:
                    props[v.lower()] = sub_props
                i = j
                continue
            props[v.lower()] = vv
            i += 3
            continue
        # a bare number pair inside position = { x=.. y=.. } is handled by the key = value branch above
        i += 1
    return props, children, i


def _num(d, key):
    try:
        return int(float(d.get(key)))
    except (TypeError, ValueError):
        return None


def _roots(text):
    toks = _tokens(text)
    i = 0
    n = len(toks)
    while i < n:
        if i + 2 < n and toks[i + 1] == ("p", "=") and toks[i + 2] == ("p", "{"):
            props, children, j = _parse_block(toks, i + 3)
            yield toks[i][1].lower(), props, children
            i = j
        else:
            i += 1


def parse(text):
    """{"orientation", "position": (x, y), "buttons": {"F1": (x, y)}} of the map mode window, or None."""
    return _find_window(_roots(text))


@functools.lru_cache(maxsize=3)
def _button_positions(text, root, w, h):
    """Clickable controls at GUI scale 1. Ignore ambiguous names and unsupported anchors."""
    out = {}

    def visit(blocks, ox, oy, width, height, inside=False):
        for kind, props, children in blocks:
            name = props.get("name")
            if not inside and name != root:
                visit(children, ox, oy, width, height)
                continue
            pos = props.get("position") or {}
            if not isinstance(pos, dict):
                continue
            x, y = _num(pos, "x"), _num(pos, "y")
            if x is None or y is None:
                continue
            rel = origin({"position": (x, y), "orientation": str(props.get("orientation", "upper_left")).lower()},
                         width, height)
            if rel is None:
                continue
            x, y = ox + rel[0], oy + rel[1]
            if kind == "containerwindowtype":
                size = props.get("size") or {}
                if isinstance(size, dict):
                    visit(children, x, y, _num(size, "width") or width, _num(size, "height") or height, True)
            elif kind in ("buttontype", "guibuttontype") and isinstance(name, str):
                out[name] = None if name in out else (x, y)

    visit(_roots(text), 0, 0, w, h)
    return out


def click_button(session, file, root, action, inset=(12, 12)):
    """Use only the active GUI file and a unique, on-screen button. The caller verifies the result."""
    from .. import hotkeys
    text = hotkeys.gui_text(session, "interface/" + file + ".gui")
    if not text:
        return False
    w, h = session.window.size()
    pos = _button_positions(text, root, w, h).get(action)
    if not pos:
        return False
    x, y = pos[0] + inset[0], pos[1] + inset[1]
    if not (0 <= x < w and 0 <= y < h):
        return False
    session.input.click(x, y)
    session.park_cursor()
    return True


def _find_window(blocks):
    for kind, props, children in blocks:
        if kind == "containerwindowtype" and str(props.get("name", "")).lower() == WINDOW:
            pos = props.get("position") if isinstance(props.get("position"), dict) else {}
            x, y = _num(pos, "x"), _num(pos, "y")
            if x is None or y is None:
                return None
            buttons, widgets, variants = {}, {}, {}
            _collect(children, 0, 0, buttons, widgets, variants)
            if not buttons:
                return None
            return {"orientation": str(props.get("orientation", "upper_left")).lower(), "position": (x, y),
                    "buttons": buttons, "widgets": widgets, "variants": variants}
        found = _find_window(children)
        if found:
            return found
    return None


def _collect(children, ox, oy, out, widgets, variants):
    for kind, props, sub in children:
        pos = props.get("position") if isinstance(props.get("position"), dict) else {}
        x, y = _num(pos, "x") or 0, _num(pos, "y") or 0
        if kind == "containerwindowtype":
            _collect(sub, ox + x, oy + y, out, widgets, variants)
        elif kind in ("buttontype", "guibuttontype"):
            widget = str(props.get("name", ""))
            if widget.endswith("_s"):
                continue                      # selected sprite of this same control
            key = str(props.get("shortcut", "")).strip().upper()
            slot = re.fullmatch(r"mapmode_button_(\d+)", widget)
            if slot:
                # F1..F10 remain the public slot names even if a mod uses a non-function key.
                number = int(slot[1])
                if number == 4 or number > 11:
                    continue                  # optional extra mode, found by its tooltip
                key = "F%d" % (number if number < 4 else number - 1)
            if re.fullmatch(r"F\d{1,2}", key):
                xy = ox + x, oy + y
                out.setdefault(key, xy)
                widgets.setdefault(key, widget)
                candidates = variants.setdefault(key, [])
                if xy not in candidates:
                    candidates.append(xy)


def origin(layout, w, h):
    """Client coordinates of the window origin for a client of w x h, or None for an orientation not handled."""
    x, y = layout["position"]
    o = layout["orientation"]
    if o == "lower_right":
        return w + x, h + y
    if o == "upper_left":
        return x, y
    if o == "upper_right":
        return w + x, y
    if o == "lower_left":
        return x, h + y
    return None


def read(game_dir, mods=()):
    """The layout from the last file of the playset that holds it, or None (see read_status for the reason)."""
    return read_status(game_dir, mods)[0]


def read_status(game_dir, mods=()):
    """(layout, reason). The file of the last mod that ships one replaces every earlier one, so that file alone
    decides: when it does not parse into the window, the layout is unknown (reason names the file) and the game's
    own file is not used, because the running game shows the mod's panel. mods are [{path, replace_path}] in load
    order (telemetry.modgen.mod_paths); a mod that replaces the interface folder drops every file before it."""
    candidates = [os.path.join(game_dir, *FILE)] if game_dir else []
    for mod in mods:
        if FILE[0] in mod.get("replace_path", ()):
            candidates = []
        candidates.append(os.path.join(mod["path"], *FILE))
    for path in reversed(candidates):
        text = _read(path)
        if text is None:
            continue
        layout = parse(text)
        if layout:
            layout["source"] = path
            return layout, None
        return None, "%s does not define the window MapmodesInterface_Ingame with its buttons" % path
    return None, None
