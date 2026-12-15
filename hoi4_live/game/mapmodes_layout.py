"""Where the map mode buttons are, read from the interface files of the active playset.

`interface/mapmodes_interface.gui` defines the window MapmodesInterface_Ingame (its position, anchored to a screen
corner) and the buttons in it (each with a position and a function-key shortcut). A mod that moves or rebuilds the
panel ships its own copy of that file; the last enabled mod holding one wins, and the game's own file is the
fallback. The result replaces the vanilla constants of mapview.py. When nothing can be read the caller keeps them.
"""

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


def parse(text):
    """{"orientation", "position": (x, y), "buttons": {"F1": (x, y)}} of the map mode window, or None."""
    toks = _tokens(text)
    i = 0
    n = len(toks)
    while i < n:
        if i + 2 < n and toks[i + 1] == ("p", "=") and toks[i + 2] == ("p", "{"):
            props, children, j = _parse_block(toks, i + 3)
            top = [(toks[i][1].lower(), props, children)]
            found = _find_window(top)
            if found:
                return found
            i = j
        else:
            i += 1
    return None


def _find_window(blocks):
    for kind, props, children in blocks:
        if kind == "containerwindowtype" and str(props.get("name", "")).lower() == WINDOW:
            pos = props.get("position") if isinstance(props.get("position"), dict) else {}
            x, y = _num(pos, "x"), _num(pos, "y")
            if x is None or y is None:
                return None
            buttons = {}
            _collect(children, 0, 0, buttons)
            if not buttons:
                return None
            return {"orientation": str(props.get("orientation", "upper_left")).lower(), "position": (x, y),
                    "buttons": buttons}
        found = _find_window(children)
        if found:
            return found
    return None


def _collect(children, ox, oy, out):
    for kind, props, sub in children:
        pos = props.get("position") if isinstance(props.get("position"), dict) else {}
        x, y = _num(pos, "x") or 0, _num(pos, "y") or 0
        if kind == "containerwindowtype":
            _collect(sub, ox + x, oy + y, out)
        elif kind in ("buttontype", "guibuttontype"):
            key = str(props.get("shortcut", "")).strip()
            if re.fullmatch(r"F\d{1,2}", key, re.I) and key.upper() not in out:
                out[key.upper()] = (ox + x, oy + y)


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
