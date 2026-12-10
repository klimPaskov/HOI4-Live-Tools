"""The look of the playset's event windows, for popup detection (perception/popups.py), read from the game's and the
enabled mods' own interface files the way the game resolves them.

The engine opens its event windows by name (`EventWindow`, `EventWindow_News`, ... and the option entry
`event_option_entry`), so a mod that draws its own event window redefines those windows in its `interface/*.gui`,
points them at its own sprites in `interface/*.gfx`, and ships the images. Here:

1. the effective `interface/*.gui` and `*.gfx` files are taken in load order (game first, then the enabled mods,
   a later file of the same path replacing an earlier one, `replace_path` honoured), and a later definition of a
   window or sprite name wins, as in the game;
2. paper: the dominant colour of each opaque background sprite of the event windows becomes a colour box;
3. option button: the luma of the first and last three opaque rows of the option entry's sprite become the
   button's top and bottom edge patterns, and the luma of its inside the fill the button must show.

Only what a mod changes counts (its window, sprite definition or image), and a part that the vanilla detection
already accepts adds nothing, so the vanilla game (and a mod that keeps the vanilla look) gives no style at all and
detection is exactly the vanilla one. Unreadable files are skipped.
"""

import os

import numpy as np

from ..testplan import clausewitz as cw
from ..testplan.modindex import _descriptor_replace_paths, effective_files

OPTION_WINDOWS = ("event_option_entry",)
SPRITE_KEYS = ("spriteType", "quadTextureSprite")


class Paper:
    __slots__ = ("kind", "lo", "hi", "source")

    def __init__(self, kind, lo, hi, source):
        self.kind = kind                      # "event" or "news"
        self.lo = [int(v) for v in lo]
        self.hi = [int(v) for v in hi]
        self.source = source

    def mask(self, a):
        m = np.ones(a.shape[:2], bool)
        for c in range(3):
            ch = a[..., c]
            m &= (ch >= self.lo[c]) & (ch <= self.hi[c])
        return m


class Rim:
    __slots__ = ("top", "bottom", "inner", "source")

    def __init__(self, top, bottom, inner, source):
        self.top = [int(v) for v in top]
        self.bottom = [int(v) for v in bottom]
        self.inner = int(inner)
        self.source = source

    @staticmethod
    def _tol(triple):
        return max(14, int(0.18 * (max(triple) - min(triple))))

    def rows(self, l0, l1, l2, which):
        t = self.top if which == "top" else self.bottom
        tol = self._tol(t)
        return (np.abs(l0 - t[0]) <= tol) & (np.abs(l1 - t[1]) <= tol) & (np.abs(l2 - t[2]) <= tol)

    def inner_ok(self, inner):
        return float((np.abs(inner - self.inner) <= max(30, int(0.2 * self.inner))).mean()) >= 0.5


class Style:
    def __init__(self, papers, rims, sources):
        self.papers = papers
        self.rims = rims
        self.sources = sources

    def summary(self):
        return {"papers": [{"kind": p.kind, "lo": p.lo, "hi": p.hi, "from": p.source} for p in self.papers],
                "option_edges": [{"top": r.top, "bottom": r.bottom, "inner": r.inner, "from": r.source}
                                 for r in self.rims]}


# --------------------------------------------------------------------------------------------- the files
def _roots(game_dir, mods):
    out = []
    if game_dir:
        out.append({"path": game_dir, "replace_path": [], "is_mod": False})
    for m in mods:
        p = m["path"] if isinstance(m, dict) else m
        if p and os.path.isdir(p):
            try:
                rp = _descriptor_replace_paths(p)
            except Exception:  # a broken descriptor replaces nothing
                rp = []
            out.append({"path": p, "replace_path": rp, "is_mod": True})
    return out


def _sprite_refs(nodes, out):
    for n in nodes:
        if n.is_block():
            _sprite_refs(n.value, out)
        elif n.key in SPRITE_KEYS and isinstance(n.value, str) and n.value.startswith("GFX_"):
            out.append(n.value)
    return out


def _windows(rts):
    """{window name: (sprite names in its background blocks, where, from a mod)} for the event windows, later files
    winning."""
    found = {}
    for rel, path, in_mod in effective_files(rts, "interface", ext=(".gui",), recursive=True):
        try:
            nodes = cw.read(path)
        except Exception:
            continue

        def visit(ns):
            for n in ns:
                if not n.is_block():
                    continue
                name = cw.get(n.value, "name")
                if n.key == "containerWindowType" and isinstance(name, str) and \
                        (name.startswith("EventWindow") or name in OPTION_WINDOWS):
                    sprites = []
                    for b in cw.walk(n.value):
                        if b.is_block() and b.key == "background":
                            _sprite_refs(b.value, sprites)
                    found[name] = (sprites, _where(rts, path, rel), in_mod)
                    continue
                visit(n.value)
        visit(nodes)
    return found


def _sprites(rts):
    out = {}
    for rel, path, in_mod in effective_files(rts, "interface", ext=(".gfx",), recursive=True):
        try:
            nodes = cw.read(path)
        except Exception:
            continue
        for n in cw.walk(nodes):
            if n.is_block() and n.key in ("spriteType", "corneredTileSpriteType"):
                name = cw.get(n.value, "name")
                tex = cw.get(n.value, "texturefile") or cw.get(n.value, "textureFile")
                if isinstance(name, str) and isinstance(tex, str):
                    out[name] = (tex, in_mod)
    return out


def _image(rts, texture):
    """(RGBA array, from a mod) of the sprite image in the last root that has the file (case-insensitive), or
    (None, False)."""
    from PIL import Image
    rel = texture.replace("\\", "/").lstrip("/").split("/")
    for r in reversed(rts):
        d = os.path.join(r["path"], *rel[:-1])
        if not os.path.isdir(d):
            continue
        hit = next((n for n in sorted(os.listdir(d)) if n.lower() == rel[-1].lower()), None)
        if hit is None:
            continue
        try:
            return np.asarray(Image.open(os.path.join(d, hit)).convert("RGBA")), r["is_mod"]
        except Exception:
            return None, False
    return None, False


def _where(rts, path, rel):
    """'<mod folder name>:<relative path>' of a file, for the profile's sources (no absolute path)."""
    for r in reversed(rts):
        if r["is_mod"] and os.path.abspath(path).startswith(os.path.abspath(r["path"]) + os.sep):
            return f"{os.path.basename(os.path.normpath(r['path']))}:{rel}"
    return f"game:{rel}"


# --------------------------------------------------------------------------------------------- the look
def _luma(a):
    a = a.astype(np.int32)
    return (a[..., 0] * 3 + a[..., 1] * 6 + a[..., 2]) // 10


def _paper(img, kind, source):
    """The dominant colour of an opaque background sprite as a colour box, or None."""
    opaque = img[..., 3] > 200
    if opaque.mean() < 0.4:
        return None                                   # a transparent or decorative layer
    rgb = img[..., :3][opaque].astype(np.int32)
    q = rgb // 16
    keys = q[:, 0] * 256 + q[:, 1] * 16 + q[:, 2]
    top = np.bincount(keys).argmax()
    centre = np.array([top // 256, (top // 16) % 16, top % 16]) * 16 + 8
    near = rgb[np.abs(rgb - centre).max(1) <= 40]
    if near.shape[0] < 0.3 * rgb.shape[0]:
        return None                                   # no dominant paper colour (a picture, a pattern)
    lo = np.clip(np.percentile(near, 2, 0) - 10, 0, 255)
    hi = np.clip(np.percentile(near, 98, 0) + 10, 0, 255)
    return Paper(kind, lo, hi, source), near


def _rim(img, source):
    """The option sprite's edge patterns: (top three rows, bottom three rows, inside) by luma, or None."""
    h, w = img.shape[:2]
    mid = slice(w // 4, max(w // 4 + 1, 3 * w // 4))
    alpha = np.median(img[:, mid, 3], 1)
    rows = np.flatnonzero(alpha > 200)
    if rows.size < 9:
        return None
    lum = np.median(_luma(img[:, mid, :3]), 1)
    r0, r1 = int(rows[0]), int(rows[-1])
    top = [lum[r0], lum[r0 + 1], lum[r0 + 2]]
    bottom = [lum[r1 - 2], lum[r1 - 1], lum[r1]]
    if max(top) - min(top) < 30 or max(bottom) - min(bottom) < 30:
        return None                                   # an edge with no contrast cannot be found on screen
    inner = float(np.median(lum[r0 + 3:r1 - 2]))
    return Rim(top, bottom, inner, source)


def _vanilla_rim(rim):
    """True when the vanilla row tests (popups.find_buttons) already accept these edge patterns and fill."""
    l0, l1, l2 = rim.top
    top = 88 < l0 < 165 and l1 < 48 and 80 < l2 < 150 and l0 - l1 > 45 and l2 - l1 > 40
    b0, b1, b2 = rim.bottom
    bottom = b0 < 24 and 20 < b1 < 52 and b2 < 24 and b1 - b0 > 12 and b1 - b2 > 12
    return top and bottom and rim.inner < 120


def derive(game_dir, mods=()):
    """The playset's event-window look (Style), or None when it is the vanilla look."""
    from .popups import _paper_masks
    rts = _roots(game_dir, list(mods))
    if not rts:
        return None
    windows = _windows(rts)
    sprites = _sprites(rts)
    papers, rims, sources = [], [], []
    for name, (refs, rel, win_mod) in sorted(windows.items()):
        option = name in OPTION_WINDOWS
        kind = "news" if "news" in name.lower() else "event"
        for ref in dict.fromkeys(refs):
            tex, gfx_mod = sprites.get(ref, (None, False))
            img, img_mod = _image(rts, tex) if tex else (None, False)
            if img is None or img.ndim != 3 or not (win_mod or gfx_mod or img_mod):
                continue                              # missing, or wholly the game's own (the vanilla look)
            where = f"{rel} {name} {ref} ({tex})"
            if option:
                rim = _rim(img, where)
                if rim and not _vanilla_rim(rim) and not any(r.top == rim.top and r.bottom == rim.bottom
                                                             for r in rims):
                    rims.append(rim)
                    sources.append(where)
                continue
            got = _paper(img, kind, where)
            if not got:
                continue
            paper, near = got
            warm, grey = _paper_masks(near.reshape(-1, 1, 3).astype(np.uint8))
            if float((warm | grey).mean()) >= 0.8:
                continue                              # the vanilla paper masks already cover it
            if any(p.lo == paper.lo and p.hi == paper.hi for p in papers):
                continue
            papers.append(paper)
            sources.append(where)
    if not papers and not rims:
        return None
    return Style(papers, rims, sources)
