"""What a mod's files define, with file and line, for test plans (nothing hardcoded: every id comes from the files).

`build(mod_dir, game_dir=None, other_mods=())` reads the game (if given), the other mods of the playset, then the mod
under test, with the game's override rule (a later file of the same relative path replaces an earlier one; a mod's
`replace_path` drops the earlier files of that folder). Each entry says `in_mod` when its file is the mod's own.

Kinds: events (options, title/desc keys, picture, events it fires), focuses (prerequisites, mutually exclusive,
icon, `available` text), decisions and their categories, ideas, sprites (.gfx, with the texture's presence), GUI
windows and the loc keys their elements show, localisation per language, flags set and read, defines.
"""

import os
import re

from . import clausewitz as cw

EVENT_TYPES = ("country_event", "news_event", "state_event", "unit_leader_event", "operative_leader_event",
               "character_event")
SPRITE_TYPES = ("spriteType", "corneredTileSpriteType", "frameAnimatedSpriteType", "progressbartype",
                "maskedShieldType", "textSpriteType")
FLAG_SET = ("set_country_flag", "set_global_flag", "set_state_flag", "set_character_flag")
FLAG_CLR = ("clr_country_flag", "clr_global_flag", "clr_state_flag", "clr_character_flag")
FLAG_HAS = ("has_country_flag", "has_global_flag", "has_state_flag", "has_character_flag")
_LOC_LINE = re.compile(r'^\s*([A-Za-z0-9_.\-]+):\d*\s*"(.*)"\s*(?:#.*)?$')
_LOC_HEAD = re.compile(r'^\s*l_([a-z_]+)\s*:\s*$')


def _descriptor_replace_paths(mod_dir):
    path = os.path.join(mod_dir, "descriptor.mod")
    return [n.value.strip("/") for n in cw.read(path) if n.key == "replace_path" and isinstance(n.value, str)]


def roots(mod_dir, game_dir=None, other_mods=()):
    out = []
    if game_dir:
        out.append({"path": game_dir, "replace_path": [], "is_mod": False})
    for m in other_mods:
        if m and os.path.abspath(m) != os.path.abspath(mod_dir):
            out.append({"path": m, "replace_path": _descriptor_replace_paths(m), "is_mod": False})
    out.append({"path": mod_dir, "replace_path": _descriptor_replace_paths(mod_dir), "is_mod": True})
    return out


def effective_files(rts, folder, ext=(".txt",), recursive=False):
    """[(relpath, abspath, in_mod)] of a folder after overrides, sorted by relative path (the load order)."""
    files = {}
    for r in rts:
        if folder in r["replace_path"]:
            files = {}
        base = os.path.join(r["path"], *folder.split("/"))
        if not os.path.isdir(base):
            continue
        if recursive:
            walker = ((d, sorted(ns)) for d, _, ns in os.walk(base))
        else:
            walker = [(base, sorted(n for n in os.listdir(base) if os.path.isfile(os.path.join(base, n))))]
        for d, names in walker:
            for n in names:
                if n.lower().endswith(ext):
                    p = os.path.join(d, n)
                    rel = os.path.relpath(p, r["path"]).replace("\\", "/")
                    files[rel.lower()] = (rel, p, r["is_mod"])
    return [files[k] for k in sorted(files)]


def _flag_name(n):
    if isinstance(n.value, str):
        return n.value
    if n.is_block():
        v = cw.get(n.value, "flag")
        return v if isinstance(v, str) else None
    return None


def _text_key(v, nodes_key="text"):
    """A title/desc/name value: a key, or a block `{ text = key trigger = {...} }` (the first text)."""
    if isinstance(v, str):
        return v
    if isinstance(v, list):
        t = cw.get(v, nodes_key)
        return t if isinstance(t, str) else None
    return None


class Index:
    def __init__(self, mod_dir, game_dir=None):
        self.mod_dir = mod_dir
        self.game_dir = game_dir
        self.events, self.focuses, self.decisions, self.categories, self.ideas = {}, {}, {}, {}, {}
        self.sprites, self.windows = {}, {}
        self.gui_texts = {}          # loc key -> [{file, line, element}]
        self.gui_sprite_refs = []    # [{name, file, line, in_mod}]
        self.loc = {}                # lang -> key -> {value, file, line, in_mod}
        self.mod_langs = set()
        self.flags_set, self.flags_read = {}, {}   # flag -> [{kind, id, file, line, in_mod}]
        self.event_calls = []        # [{from_kind, from_id, event, file, line, in_mod}]
        self.defines = {}            # NGroup.NAME -> {file, line, value, in_mod}
        self.mod_files = set()       # relative paths the mod ships

    # -- lookups ---------------------------------------------------------------------------------------------------
    def has(self, kind, ident):
        table = {"events": self.events, "focuses": self.focuses, "decisions": self.decisions,
                 "ideas": self.ideas, "gui_windows": self.windows, "defines": self.defines,
                 "categories": self.categories}.get(kind)
        if table is not None:
            return ident in table
        if kind == "loc_keys":
            return any(ident in keys for keys in self.loc.values())
        if kind == "flags":
            return ident in self.flags_set or ident in self.flags_read
        if kind == "files":
            return ident.replace("\\", "/").lower() in {f.lower() for f in self.mod_files}
        return False

    def loc_value(self, key, lang="english"):
        e = self.loc.get(lang, {}).get(key)
        return e["value"] if e else None

    def mod_lang_counts(self):
        return {lang: sum(1 for e in self.loc.get(lang, {}).values() if e["in_mod"]) for lang in self.mod_langs}

    def languages(self):
        """Languages to check key by key: the mod's own that hold at least half the keys of its fullest language
        (a stub language of a few keys is reported once as partial, not as thousands of missing keys); else
        English."""
        counts = self.mod_lang_counts()
        top = max(counts.values(), default=0)
        return sorted(lang for lang, n in counts.items() if top and n * 2 >= top) or ["english"]

    def partial_languages(self):
        counts = self.mod_lang_counts()
        full = set(self.languages())
        top = max(counts.values(), default=0)
        return {lang: (n, top) for lang, n in counts.items() if lang not in full}


def _add_flags(idx, kind, ident, body, rel, in_mod):
    for n in cw.walk(body):
        if n.key in FLAG_SET or n.key in FLAG_CLR:
            f = _flag_name(n)
            if f:
                idx.flags_set.setdefault(f, []).append({"kind": kind, "id": ident, "file": rel, "line": n.line,
                                                        "in_mod": in_mod, "op": "clear" if n.key in FLAG_CLR else "set"})
        elif n.key in FLAG_HAS:
            f = _flag_name(n)
            if f:
                idx.flags_read.setdefault(f, []).append({"kind": kind, "id": ident, "file": rel, "line": n.line,
                                                         "in_mod": in_mod})


def _add_calls(idx, kind, ident, body, rel, in_mod):
    for n in cw.walk(body):
        if n.key in EVENT_TYPES and n.op == "=":
            target = n.value if isinstance(n.value, str) else (cw.get(n.value, "id") if n.is_block() else None)
            if isinstance(target, str):
                idx.event_calls.append({"from_kind": kind, "from_id": ident, "event": target, "file": rel,
                                        "line": n.line, "in_mod": in_mod})


def _events(idx, rts):
    for rel, p, in_mod in effective_files(rts, "events"):
        for n in cw.read(p):
            if n.key not in EVENT_TYPES or not n.is_block():
                continue
            ev = n.value
            ident = cw.get(ev, "id")
            if not isinstance(ident, str):
                continue
            options = []
            for o in cw.all_of(ev, "option"):
                if o.is_block():
                    trig = cw.get(o.value, "trigger")
                    options.append({"name": _text_key(cw.get(o.value, "name")), "line": o.line,
                                    "has_trigger": trig is not None,
                                    "trigger": cw.to_text(trig) if isinstance(trig, list) else None})
            idx.events[ident] = {
                "id": ident, "type": n.key, "file": rel, "line": n.line, "in_mod": in_mod,
                "title": _text_key(cw.get(ev, "title")), "desc": _text_key(cw.get(ev, "desc")),
                "title_conditional": isinstance(cw.get(ev, "title"), list) or len(cw.all_of(ev, "title")) > 1,
                "picture": cw.get(ev, "picture") if isinstance(cw.get(ev, "picture"), str) else None,
                "hidden": cw.get(ev, "hidden") == "yes", "options": options}
            body = [o for o in ev if o.key in ("option", "immediate", "after")]
            _add_calls(idx, "event", ident, body, rel, in_mod)
            _add_flags(idx, "event", ident, ev, rel, in_mod)


def _focuses(idx, rts):
    for rel, p, in_mod in effective_files(rts, "common/national_focus"):
        top = cw.read(p)
        blocks = []
        for n in top:
            if n.key == "focus_tree" and n.is_block():
                blocks += [f for f in n.value if f.key == "focus" and f.is_block()]
            elif n.key == "shared_focus" and n.is_block():
                blocks.append(n)
        for f in blocks:
            ident = cw.get(f.value, "id")
            if not isinstance(ident, str):
                continue
            pre = [x.value for b in cw.all_of(f.value, "prerequisite") if b.is_block()
                   for x in b.value if x.key == "focus" and isinstance(x.value, str)]
            mx = [x.value for b in cw.all_of(f.value, "mutually_exclusive") if b.is_block()
                  for x in b.value if x.key == "focus" and isinstance(x.value, str)]
            avail = cw.get(f.value, "available")
            ideas = [x.value for x in cw.walk(f.value) if x.key == "add_ideas" and isinstance(x.value, str)]
            idx.focuses[ident] = {"id": ident, "file": rel, "line": f.line, "in_mod": in_mod, "prerequisites": pre,
                                  "mutually_exclusive": mx, "icon": cw.get(f.value, "icon"),
                                  "available": cw.to_text(avail) if isinstance(avail, list) else None,
                                  "ideas": ideas}
            _add_flags(idx, "focus", ident, f.value, rel, in_mod)
            _add_calls(idx, "focus", ident, f.value, rel, in_mod)


def _decisions(idx, rts):
    for rel, p, in_mod in effective_files(rts, "common/decisions/categories"):
        for n in cw.read(p):
            if n.is_block():
                idx.categories[n.key] = {"id": n.key, "file": rel, "line": n.line, "in_mod": in_mod,
                                         "icon": cw.get(n.value, "icon")}
    for rel, p, in_mod in effective_files(rts, "common/decisions"):
        for cat in cw.read(p):
            if not cat.is_block():
                continue
            for d in cat.value:
                if not d.is_block() or not d.key:
                    continue
                vis, av = cw.get(d.value, "visible"), cw.get(d.value, "available")
                idx.decisions[d.key] = {"id": d.key, "category": cat.key, "file": rel, "line": d.line,
                                        "in_mod": in_mod, "icon": cw.get(d.value, "icon"),
                                        "visible": cw.to_text(vis) if isinstance(vis, list) else None,
                                        "available": cw.to_text(av) if isinstance(av, list) else None}
                _add_flags(idx, "decision", d.key, d.value, rel, in_mod)
                _add_calls(idx, "decision", d.key, d.value, rel, in_mod)


def _ideas(idx, rts):
    for rel, p, in_mod in effective_files(rts, "common/ideas"):
        for top in cw.read(p):
            if top.key != "ideas" or not top.is_block():
                continue
            for slot in top.value:
                if slot.is_block():
                    for i in slot.value:
                        if i.is_block() and i.key:
                            idx.ideas[i.key] = {"id": i.key, "slot": slot.key, "file": rel, "line": i.line,
                                                "in_mod": in_mod}


def _texture_exists(rts, texture):
    if not texture:
        return None
    rel = texture.replace("\\", "/").lstrip("/")
    for r in rts:
        p = os.path.join(r["path"], *rel.split("/"))
        if os.path.isfile(p):
            return True
        d, base = os.path.split(p)
        if os.path.isdir(d) and base.lower() in (n.lower() for n in os.listdir(d)):
            return True
    return False


def _interface(idx, rts):
    for rel, p, in_mod in effective_files(rts, "interface", ext=(".gfx",), recursive=True):
        for n in cw.walk(cw.read(p)):
            if n.key in SPRITE_TYPES and n.is_block():
                name = cw.get(n.value, "name")
                tex = cw.get(n.value, "texturefile") or cw.get(n.value, "textureFile") or \
                    cw.get(n.value, "textureFile1")
                if isinstance(name, str):
                    idx.sprites[name] = {"name": name, "file": rel, "line": n.line, "in_mod": in_mod,
                                         "texture": tex if isinstance(tex, str) else None}
    for name, s in idx.sprites.items():
        s["texture_exists"] = _texture_exists(rts, s["texture"])
    for rel, p, in_mod in effective_files(rts, "interface", ext=(".gui",), recursive=True):
        def visit(nodes, parent):
            for n in nodes:
                if n.is_block():
                    name = cw.get(n.value, "name")
                    if n.key == "containerWindowType" and isinstance(name, str):
                        idx.windows[name] = {"name": name, "file": rel, "line": n.line, "in_mod": in_mod}
                    visit(n.value, name if isinstance(name, str) else parent)
                elif n.key in ("text", "pdx_tooltip", "tooltip") and isinstance(n.value, str) and n.value:
                    idx.gui_texts.setdefault(n.value, []).append({"file": rel, "line": n.line, "element": parent,
                                                                  "in_mod": in_mod})
                elif n.key in ("spriteType", "quadTextureSprite") and isinstance(n.value, str) \
                        and n.value.startswith("GFX_") and "[" not in n.value:
                    idx.gui_sprite_refs.append({"name": n.value, "file": rel, "line": n.line, "element": parent,
                                                "in_mod": in_mod})
        visit(cw.read(p), None)


def _localisation(idx, rts):
    for rel, p, in_mod in effective_files(rts, "localisation", ext=(".yml",), recursive=True):
        try:
            with open(p, "rb") as f:
                text = f.read().decode("utf-8-sig", errors="replace")
        except OSError:
            continue
        lang = None
        for i, line in enumerate(text.splitlines(), 1):
            h = _LOC_HEAD.match(line)
            if h:
                lang = h.group(1)
                if in_mod:
                    idx.mod_langs.add(lang)
                continue
            m = _LOC_LINE.match(line)
            if m and lang:
                idx.loc.setdefault(lang, {})[m.group(1)] = {"value": m.group(2), "file": rel, "line": i,
                                                            "in_mod": in_mod}


def _defines(idx, rts):
    for rel, p, in_mod in effective_files(rts, "common/defines", ext=(".lua",)):
        try:
            with open(p, encoding="utf-8", errors="replace") as f:
                lines = f.read().splitlines()
        except OSError:
            continue
        group = None
        for i, line in enumerate(lines, 1):
            g = re.match(r"^\s*(N[A-Za-z]+)\s*=\s*\{", line)
            if g:
                group = g.group(1)
                continue
            d = re.match(r"^\s*([A-Z][A-Z0-9_]+)\s*=\s*([^,]+?)\s*,?\s*(--.*)?$", line)
            if d and group:
                idx.defines[f"{group}.{d.group(1)}"] = {"file": rel, "line": i, "value": d.group(2), "in_mod": in_mod}
    # a mod's own define overrides (NDefines.NGroup.NAME = value) anywhere in the folder
    for rel, p, in_mod in effective_files(rts, "common/defines", ext=(".lua",)):
        if not in_mod:
            continue
        with open(p, encoding="utf-8", errors="replace") as f:
            for i, line in enumerate(f.read().splitlines(), 1):
                m = re.match(r"^\s*NDefines\.(N[A-Za-z]+)\.([A-Z][A-Z0-9_]+)\s*=\s*([^\s-]+)", line)
                if m:
                    idx.defines[f"{m.group(1)}.{m.group(2)}"] = {"file": rel, "line": i, "value": m.group(3),
                                                                 "in_mod": True}


def build(mod_dir, game_dir=None, other_mods=()):
    rts = roots(mod_dir, game_dir, other_mods)
    idx = Index(mod_dir, game_dir)
    for dirpath, _, names in os.walk(mod_dir):
        for n in names:
            idx.mod_files.add(os.path.relpath(os.path.join(dirpath, n), mod_dir).replace("\\", "/"))
    _events(idx, rts)
    _focuses(idx, rts)
    _decisions(idx, rts)
    _ideas(idx, rts)
    _interface(idx, rts)
    _localisation(idx, rts)
    _defines(idx, rts)
    return idx
