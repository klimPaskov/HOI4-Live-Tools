"""Resolve the active Clausewitz interface and key profile, without editing either."""

import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import zipfile

from .platform.key_hazards import reserved
from .testplan.clausewitz import parse


_MODIFIERS = ("ctrl", "alt", "shift")
_KEY = re.compile(r"[A-Z0-9]|F(?:[1-9]|1[0-2])|KP_(?:[0-9]|PLUS|MINUS|ENTER|DIVIDE|MULTIPLY|DECIMAL)"
                  r"|ESCAPE|RETURN|SPACE|TAB|BACKSPACE|GRAVE|UP|DOWN|LEFT|RIGHT|HOME|END|INSERT|DELETE"
                  r"|PAGEUP|PAGEDOWN|MINUS|EQUALS|[.,/'\[\]\\;=\-]")
_ALIASES = {"ESC": "ESCAPE", "ENTER": "RETURN", "PLUS": "KP_PLUS", "ADD": "KP_PLUS",
            "SUBTRACT": "KP_MINUS", "BACKQUOTE": "GRAVE", "DEL": "DELETE",
            "PAGE_UP": "PAGEUP", "PAGE_DOWN": "PAGEDOWN"}


def chord(raw):
    """Keep unknown keys visible to the caller, but never press a partial or reserved chord."""
    parts = [s.strip().lower() for s in raw.split("+")]
    key = parts.pop().upper()
    key = _ALIASES.get(key, key)
    if "control" in parts:
        parts = ["ctrl" if p == "control" else p for p in parts]
    mods = [m for m in _MODIFIERS if m in parts]
    if (len(mods) != len(parts) or not _KEY.fullmatch(key) or reserved(mods, key)
            or ("alt" in mods and key in ("TAB", "ESCAPE", "RETURN", "SPACE"))
            or ("ctrl" in mods and key in ("ESCAPE", "DELETE"))):
        return None, []
    return key, mods


def catalogue_id(catalogue):
    h = hashlib.sha256()
    fields = [catalogue["game_version"], catalogue["profile"]]
    for mod in catalogue["mod_set"]:
        fields.extend(mod[k] for k in ("id", "name", "version"))
    for value in fields:
        h.update(value.encode("utf-8") + b"\0")
    return h.hexdigest()


def _relative(value):
    path = PurePosixPath(value.replace("\\", "/"))
    if not path.parts or path.is_absolute() or ":" in str(path) or ".." in path.parts or "\0" in str(path):
        raise ValueError("A playset path is outside its data directory.")
    return path.as_posix()


def _props(nodes):
    return {n.key.lower(): n for n in nodes if n.op == "=" and not n.is_block()}


def _value(props, key):
    return props[key].value if key in props else ""


def _text(data):
    return data.decode("utf-8-sig", "replace")


def _inside(path, parent):
    try:
        path.resolve().relative_to(parent.resolve())
    except ValueError as exc:
        raise ValueError("A shortcut source points outside its data layer.") from exc
    return path


def _file_kind(rel, profile):
    parts = PurePosixPath(rel).parts
    if len(parts) < 2:
        return False
    return ((parts[0] == "interface" and rel.lower().endswith(".gui"))
            or (parts[0] == "keybinds" and rel.lower().endswith(".txt"))
            or (profile and rel == "keybind_profiles/" + profile + ".txt"))


def _sources(root, profile, dependencies):
    dependencies.add(root)
    if root.is_file() and root.suffix.lower() == ".zip":
        with zipfile.ZipFile(root) as archive:
            for entry in archive.infolist():
                if entry.is_dir():
                    continue
                rel = _relative(entry.filename)
                if _file_kind(rel, profile):
                    yield rel, archive.read(entry)
        return
    if not root.is_dir():
        raise ValueError("An enabled mod is unavailable. Check the launcher playset.")
    for sub in ("interface", "keybinds", "keybind_profiles"):
        folder = root / sub
        dependencies.add(folder)
        if not folder.is_dir():
            continue
        # A private installation may link each data directory to the corresponding
        # original game directory. Individual files must remain inside that tree.
        resolved = folder.resolve()
        for directory, _, filenames in os.walk(folder, onerror=_raise_io):
            dependencies.add(Path(directory))
            for name in filenames:
                file = Path(directory) / name
                rel = file.relative_to(root).as_posix()
                if _file_kind(rel, profile):
                    file.resolve().relative_to(resolved)
                    dependencies.add(file)
                    yield rel, file.read_bytes()


def _raise_io(error):
    raise error


def _descriptor(user, name):
    mod_id = _relative(name)
    if not mod_id.lower().endswith(".mod"):
        raise ValueError("Expected an enabled mod descriptor.")
    descriptor = _inside(user / mod_id, user)
    fields = parse(_text(descriptor.read_bytes()))
    props = _props(fields)
    root = _value(props, "path") or _value(props, "archive")
    if not root:
        raise ValueError("An enabled mod descriptor has no data path.")
    path = Path(root.replace("\\", "/"))
    if not path.is_absolute():
        path = user / _relative(root)
    replaced = [_relative(n.value).rstrip("/") for n in fields
                if n.key.lower() == "replace_path" and n.op == "=" and not n.is_block()]
    meta = {"id": mod_id, "name": _value(props, "name"), "version": _value(props, "version")}
    return meta, path, replaced


def _profile(user):
    settings = user / "settings.txt"
    if not settings.is_file():
        return ""
    name = _value(_props(parse(_text(settings.read_bytes()))), "keybind_profile")
    if name.lower().endswith(".txt"):
        name = name[:-4]
    if name and ("/" in _relative(name) or name in (".", "..")):
        raise ValueError("Invalid keybind profile name.")
    return name


def _source(kind, rel, line, mod):
    return {"kind": kind, "file": rel, "line": line, "mod": mod}


def binding(screen, action, raw, source, slot="primary", **extra):
    key, modifiers = chord(raw)
    return dict(screen=screen, action=action, key=key, modifiers=modifiers, raw=raw, slot=slot,
                source=source, last_checked=None, result="unchecked", own=False, **extra)


def _bind_definitions(text, rel, mod, kind):
    for item in parse(text):
        if not item.is_block() or not item.key:
            continue
        props = _props(item.value)
        slots = [(slot, props[slot]) for slot in ("primary", "secondary") if slot in props]
        # An action block replaces all its earlier slots, even if it explicitly clears both.
        yield item.key, [(slot, node.value, _source(kind, rel, node.line, mod)) for slot, node in slots] or [
            ("primary", "", _source(kind, rel, item.line, mod))]


def _widgets(nodes, path=()):
    for n in nodes:
        if not n.is_block():
            continue
        props = _props(n.value)
        name = _value(props, "name")
        current = path + (name,) if name else path
        if name and ("shortcut" in props or "keybind" in props or "button" in n.key.lower()):
            yield current, props
        yield from _widgets(n.value, current)


def _entries(files):
    definitions = {}
    for kind, prefix in (("keybind", "keybinds/"), ("profile", "keybind_profiles/")):
        for rel, mod, text in files:
            if rel.startswith(prefix):
                definitions.update(_bind_definitions(text, rel, mod, kind))
    for action, slots in definitions.items():
        for slot, raw, source in slots:
            yield binding("@engine", action, raw, source, slot)
    widgets = {}
    screens = set()
    for rel, mod, text in files:
        if not rel.startswith("interface/"):
            continue
        # A file with no bindings can still clear an earlier widget on the same
        # screen. Most interface files have neither bindings nor such a root.
        lower = text.lower()
        if "shortcut" not in lower and "keybind" not in lower and not any(s in text for s in screens):
            continue
        # Preserve ambiguous duplicate widgets within a file. A later file's
        # definition supersedes all earlier widgets with that screen and name.
        batch = {}
        for path, props in _widgets(parse(text)):
            batch.setdefault((path[0], path[-1]), []).append((path, props))
        for pair, matches in batch.items():
            rows = []
            for path, props in matches:
                if "shortcut" in props:
                    node = props["shortcut"]
                    rows.append(binding(*pair, node.value, _source("shortcut", rel, node.line, mod), path=list(path)))
                elif "keybind" in props:
                    node = props["keybind"]
                    via = _source("keybind", rel, node.line, mod)
                    for slot, raw, source in definitions.get(node.value, [("primary", "", via)]):
                        rows.append(binding(*pair, raw, source, slot, binding=node.value, via=via, path=list(path)))
                elif pair in widgets or any("shortcut" in other or "keybind" in other for _, other in matches):
                    rows.append(binding(*pair, "", _source("shortcut", rel, props["name"].line, mod), path=list(path)))
            if rows:
                widgets[pair] = rows
                screens.add(pair[0])
    for rows in widgets.values():
        yield from rows


def discover(game, user, *, playset=None, vanilla=False, dependencies=None):
    """Return the shared catalogue plus winning GUI files for run-owned test overlays."""
    game, user = Path(game), Path(user)
    if dependencies is None:
        dependencies = set()
    version = json.loads(_text((game / "launcher-settings.json").read_bytes()))["version"]
    if not isinstance(version, str) or not version:
        raise ValueError("The launcher's full version is required to identify game shortcuts.")
    profile = _profile(user)
    play = Path(playset) if playset else user / "dlc_load.json"
    selection = {} if vanilla or not play.exists() else json.loads(_text(play.read_bytes()))
    if not isinstance(selection, dict):
        raise ValueError("The active mod list is unreadable.")
    enabled = selection.get("enabled_mods", [])
    if not isinstance(enabled, list) or not all(isinstance(item, str) for item in enabled):
        raise ValueError("The active mod list is unreadable.")
    if playset and not vanilla and not play.is_file():
        raise ValueError("The selected playset is missing.")
    layers = [(None, game, [])] + [_descriptor(play.parent, name) for name in enabled]
    dependencies.update(play.parent / _relative(name) for name in enabled)
    effective = {}
    for rank, (meta, root, replaced) in enumerate(layers):
        for folder in replaced:
            effective = {p: v for p, v in effective.items() if p != folder and not p.startswith(folder + "/")}
        for rel, data in _sources(root, profile, dependencies):
            effective[rel] = rank, meta["id"] if meta else None, data
    if profile:
        rel = "keybind_profiles/" + profile + ".txt"
        selected = _inside(user / rel, user)
        dependencies.add(selected)
        if selected.is_file():
            effective[rel] = len(layers), None, selected.read_bytes()
        if rel not in effective:
            raise ValueError("The selected keyboard profile cannot be read.")
    catalogue = dict(schema=1, game_version=version, mod_set=[m for m, _, _ in layers if m], profile=profile)
    h = hashlib.sha256(catalogue_id(catalogue).encode("ascii"))
    files = []
    for rel, (rank, mod, data) in sorted(effective.items(), key=lambda item: (item[1][0], item[0])):
        h.update(str(rank).encode() + b"\0" + rel.encode() + b"\0" + hashlib.sha256(data).digest())
        files.append((rel, mod, _text(data)))
    catalogue["fingerprint"] = h.hexdigest()
    catalogue["entries"] = list(_entries(files))
    return catalogue, {rel: text for rel, _, text in files if rel.startswith("interface/")}
