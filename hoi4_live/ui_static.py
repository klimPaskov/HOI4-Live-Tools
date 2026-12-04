"""hoi4_ui_static: what a mod's interface files show as broken before the game starts (files only, no game).

The files are layered as the game loads them: the game folder, its DLC folders (`dlc/*`, `integrated_dlc/*`, loose
files and `.zip` archives), then the mod (a mod file with the same relative path replaces the game's, and the
mod's `replace_path` folders hide the game's files directly in them). Over that merged set:

    undefined_sprite       a sprite a .gui element names (spriteType, quadTextureSprite, ...) that no .gfx defines
    missing_texture        a sprite the mod defines whose texturefile is in no layer (game, DLC, mod)
    missing_localisation   a .gui `text` / `pdx_tooltip` / `buttonText` key with no definition in any localisation
                           file of the language (default english; compared without case, so fewer candidates)
    unnamed_sprite         a sprite block of the mod with an empty name
    duplicate_sprite       one sprite name defined twice by the mod (the later definition wins)
    duplicate_window       one top-level window name defined by two of the mod's .gui files
    duplicate_loc_key      one localisation key defined twice in the mod's files of the language
    scripted_gui_target    a scripted GUI `window_name` / `parent_window_name` no .gui element has (`_instance`
                           names are matched without that suffix)

Every finding is a CANDIDATE until the game confirms it live (error.log, hoi4_ui_text, a screenshot): DLC assets in
other archives, names built at runtime (`[...]`) and textures the game falls back on are not knowable from files.
Only files of the mod are reported; the game's own files are the reference. Stdlib only, read-only.
"""

import collections
import os
import re
import zipfile

SPRITE_BLOCKS = ("spritetype", "corneredtilespritetype", "frameanimatedspritetype", "progressbartype",
                 "maskedshieldtype", "textspritetype", "pietype", "linecharttype", "circularprogressbartype")
SPRITE_REF = re.compile(r'\b(spriteType|quadTextureSprite|frameAnimatedSprite|maskedShield|progressbartype)\s*=\s*'
                        r'"?([A-Za-z0-9_.\-]+)"?', re.I)
TEXT_REF = re.compile(r'\b(text|pdx_tooltip|pdx_tooltip_delayed|buttonText|tooltip)\s*=\s*"?([A-Za-z0-9_.\-]+)"?',
                      re.I)
NAME = re.compile(r'\bname\s*=\s*"([^"\n]*)"|\bname\s*=\s*([A-Za-z0-9_.\-]+)', re.I)
TEXTURE = re.compile(r'\btexturefile\s*=\s*"([^"]+)"', re.I)
LOC_KEY = re.compile(r'^\s*([A-Za-z0-9_.\-]+):\d*\s*"', re.M)
SG_TARGET = re.compile(r'\b(window_name|parent_window_name)\s*=\s*"?([A-Za-z0-9_.\-]+)"?', re.I)
LAYERED = ("interface", "localisation", "localization", "gfx", "common/scripted_guis")
EXAMPLES = 20


def read(path):
    try:
        with open(path, encoding="utf-8-sig", errors="replace") as f:
            return f.read()
    except OSError:
        return ""


def strip_comments(text):
    return re.sub(r"#[^\n]*", "", text)


def blocks(text, keys):
    """(key, body) of every `key = { ... }` block (braces balanced), keys compared without case."""
    out = []
    for m in re.finditer(r"\b([A-Za-z]+)\s*=\s*\{", text):
        if m.group(1).lower() not in keys:
            continue
        depth, i = 1, m.end()
        while i < len(text) and depth:
            depth += {"{": 1, "}": -1}.get(text[i], 0)
            i += 1
        out.append((m.group(1).lower(), text[m.end():i - 1]))
    return out


def children(text):
    """(key, body) of the blocks directly in `text` (not nested deeper)."""
    out, depth, i = [], 0, 0
    opener = re.compile(r"([A-Za-z_]+)\s*=\s*\{")
    while i < len(text):
        if depth == 0:
            m = opener.match(text, i)
            if m:
                j, d = m.end(), 1
                while j < len(text) and d:
                    d += {"{": 1, "}": -1}.get(text[j], 0)
                    j += 1
                out.append((m.group(1).lower(), text[m.end():j - 1]))
                i = j
                continue
        depth += {"{": 1, "}": -1}.get(text[i], 0)
        i += 1
    return out


def walk(root, rel=""):
    base = os.path.join(root, rel) if rel else root
    for dirpath, _dirs, names in os.walk(base):
        for name in names:
            full = os.path.join(dirpath, name)
            yield os.path.relpath(full, root).replace(os.sep, "/"), full


def descriptor(mod):
    """replace_path entries of the mod's descriptor.mod."""
    text = strip_comments(read(os.path.join(mod, "descriptor.mod")))
    return [m.group(1).strip("/") for m in re.finditer(r'replace_path\s*=\s*"([^"]+)"', text)]


def extra_roots(game):
    roots = []
    for sub in ("dlc", "integrated_dlc"):
        base = os.path.join(game, sub)
        try:
            names = sorted(os.listdir(base))
        except OSError:
            continue
        roots += [os.path.join(base, n) for n in names if os.path.isdir(os.path.join(base, n))]
    return roots


def archive_names(roots):
    """Relative paths inside the DLC .zip archives (lower case), for texture lookups."""
    names = set()
    for root in roots:
        for rel, full in walk(root):
            if rel.lower().endswith(".zip"):
                try:
                    with zipfile.ZipFile(full) as z:
                        names.update(n.lower() for n in z.namelist())
                except (OSError, zipfile.BadZipFile):
                    continue
    return names


def merged(game, mod):
    """rel path -> (full path, layer) for the layered folders: game, DLC, then the mod."""
    files = {}
    for root, layer in [(game, "game")] + [(r, "dlc") for r in extra_roots(game)]:
        for top in LAYERED:
            for rel, full in walk(root, top):
                files[rel] = (full, layer)
    for r in descriptor(mod):
        prefix = r + "/"
        for rel in [k for k in files if k.startswith(prefix) and "/" not in k[len(prefix):]]:
            del files[rel]
    for top in LAYERED:
        for rel, full in walk(mod, top):
            files[rel] = (full, "mod")
    return files


def check(mod, game, language="english"):
    """The candidate findings of the mod's interface files. Returns a JSON-ready dict."""
    if not os.path.isdir(mod):
        raise ValueError("mod folder not found: %s" % mod)
    if not os.path.isdir(os.path.join(game, "interface")):
        raise ValueError("game folder not found (no interface/): %s" % game)
    files = merged(game, mod)
    findings = collections.defaultdict(list)
    sprites, mod_sprite_defs, textures = {}, collections.defaultdict(list), {}
    gui_texts, sprite_refs, element_names = [], [], set()
    windows = collections.defaultdict(list)
    for rel, (full, layer) in sorted(files.items()):
        low = rel.lower()
        if low.startswith("interface/") and low.endswith(".gfx"):
            for _key, body in blocks(strip_comments(read(full)), SPRITE_BLOCKS):
                n, t = NAME.search(body), TEXTURE.search(body)
                if not n:
                    continue
                name = n.group(1) or n.group(2)
                if not name:
                    if layer == "mod":
                        findings["unnamed_sprite"].append({"file": rel})
                    continue
                sprites[name] = layer
                if layer == "mod":
                    mod_sprite_defs[name].append(rel)
                    if t:
                        textures[name] = (t.group(1).replace("\\", "/"), rel)
        elif low.startswith("interface/") and low.endswith(".gui"):
            text = strip_comments(read(full))
            for m in NAME.finditer(text):
                element_names.add(m.group(1) or m.group(2))
            if layer != "mod":
                continue
            for key, body in children(text):
                if key != "guitypes":
                    continue
                for wkey, wbody in children(body):
                    n = NAME.search(wbody) if wkey in ("containerwindowtype", "windowtype") else None
                    if n:
                        windows[n.group(1) or n.group(2)].append(rel)
            for m in SPRITE_REF.finditer(text):
                sprite_refs.append((m.group(2), rel))
            for m in TEXT_REF.finditer(text):
                gui_texts.append((m.group(2), rel))
    loc, mod_loc = set(), collections.defaultdict(list)
    for rel, (full, layer) in files.items():
        low = rel.lower()
        if not low.endswith(".yml") or language not in low:
            continue
        for key in LOC_KEY.findall(read(full)):
            loc.add(key)
            if layer == "mod":
                mod_loc[key].append(rel)
    present = {k.lower() for k in files} | archive_names(extra_roots(game))

    def texture_found(path):
        low = path.lower()
        stem = os.path.splitext(low)[0]
        return any(c in present for c in (low, stem + ".dds", stem + ".tga", stem + ".png"))

    loc_lower = {k.lower() for k in loc}
    seen = set()
    for name, rel in sprite_refs:
        if name not in sprites and not name.startswith("[") and (name, rel) not in seen:
            seen.add((name, rel))
            findings["undefined_sprite"].append({"sprite": name, "file": rel})
    for name, (tex, rel) in sorted(textures.items()):
        if not texture_found(tex):
            findings["missing_texture"].append({"sprite": name, "texturefile": tex, "file": rel})
    seen = set()
    for key, rel in gui_texts:
        if key.lower() in loc_lower or (key, rel) in seen or "_" not in key or not re.search(r"[A-Za-z]", key) \
                or key.startswith("GFX_"):
            continue
        seen.add((key, rel))
        findings["missing_localisation"].append({"key": key, "file": rel})
    for name, rels in sorted(mod_sprite_defs.items()):
        if len(rels) > 1:
            findings["duplicate_sprite"].append({"sprite": name, "files": rels})
    for name, rels in sorted(windows.items()):
        if len(set(rels)) > 1:
            findings["duplicate_window"].append({"window": name, "files": sorted(set(rels))})
    for key, rels in sorted(mod_loc.items()):
        if len(rels) > 1:
            findings["duplicate_loc_key"].append({"key": key, "files": rels})
    for rel, (full, layer) in sorted(files.items()):
        if layer != "mod" or not rel.lower().startswith("common/scripted_guis/"):
            continue
        for m in SG_TARGET.finditer(strip_comments(read(full))):
            name = m.group(2)
            base = re.sub(r"_instance$", "", name)
            if name not in element_names and base not in element_names:
                findings["scripted_gui_target"].append({"window": name, "field": m.group(1), "file": rel})
    counts = {k: len(v) for k, v in sorted(findings.items())}
    return {"mod": mod, "game": game, "language": language, "status": "candidate",
            "files": {"gui": sum(1 for r, (_f, l) in files.items() if l == "mod" and r.endswith(".gui")),
                      "gfx": sum(1 for r, (_f, l) in files.items() if l == "mod" and r.endswith(".gfx"))},
            "sprites_defined": len(sprites), "loc_keys": len(loc), "counts": counts,
            "findings": {k: v[:EXAMPLES] for k, v in sorted(findings.items())},
            "note": "Candidates from files only: confirm each live (error.log, hoi4_ui_text, hoi4_screenshot) "
                    "before reporting it as a defect. Lists are cut to %d examples; counts are complete." % EXAMPLES}


def main(argv=None):
    import argparse
    import json
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("mod")
    parser.add_argument("game")
    parser.add_argument("--language", default="english")
    args = parser.parse_args(argv)
    print(json.dumps(check(args.mod, args.game, args.language), indent=1, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
