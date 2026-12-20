"""Read short numbers drawn in a known game font by template matching (no OCR).

Windows OCR misses lone digits ("0" experience, "9" political power) and reads "%" as "0/0" in the small top-bar
boxes. The top bar always draws its values with the bitmap font hoi_18mbs (interface/topbar.gui), whose glyphs ship
with the game as a BMFont table (gfx/fonts/<font>.fnt) and a texture (.dds): the alpha channel of each glyph cell
is an exact template of what the game draws at gui_scale 1. Matching every template against the text's brightness
(any colour: white, green, red, yellow) and keeping the best non-overlapping hits gives the string.
"""

import os
import re

import cv2
import numpy as np

CHARSET = "0123456789%.,KMBdh-+/:"
SMALL = ".,-:"


class Font:
    def __init__(self, fnt_path):
        from PIL import Image
        with open(fnt_path, "rb") as f:
            text = f.read().decode("latin-1")
        page = re.search(r'page id=0 file="([^"]+)"', text)
        tex = os.path.join(os.path.dirname(fnt_path), page.group(1)) if page else fnt_path[:-4] + ".dds"
        if not os.path.exists(tex):
            tex = fnt_path[:-4] + ".dds"
        img = Image.open(tex).convert("RGBA")
        alpha = np.asarray(img)[..., 3].astype(np.float32) / 255.0
        self.templates = {}
        for m in re.finditer(r"char id=(\d+)\s+x=(\d+)\s+y=(\d+)\s+width=(\d+)\s+height=(\d+)\s+xoffset=(-?\d+)\s+"
                             r"yoffset=(-?\d+)\s+xadvance=(\d+)", text):
            cid, x, y, w, h, xo, yo, adv = [int(v) for v in m.groups()]
            ch = chr(cid)
            if ch not in CHARSET or w == 0 or h == 0:
                continue
            t = alpha[y:y + h, x:x + w]
            rows = np.flatnonzero(t.max(1) > 0.15)
            cols = np.flatnonzero(t.max(0) > 0.15)
            if rows.size == 0 or cols.size == 0:
                continue
            t = t[rows[0]:rows[-1] + 1, cols[0]:cols[-1] + 1]
            self.templates[ch] = {"t": t, "top": yo + rows[0], "adv": adv}


class TrueTypeFont:
    """The same templates for a font the game draws from a TrueType file (game 1.20.3.0 and later, which ship no .fnt).

    The glyph is rendered white on black at the font's size with the baseline on the font's baseline row. The game adds
    an outline and a shadow around it; both are darker than the text, so the brightness the matcher uses ignores them.
    `face` is a Pillow FreeTypeFont. Only the shapes can be checked without the game: whether the game's rasteriser
    gives the same weight as FreeType is settled by the live check.
    """

    def __init__(self, face, line_height, baseline):
        from PIL import Image, ImageDraw
        self.templates = {}
        for ch in CHARSET:
            w = max(int(face.getlength(ch)) + 8, 8)
            img = Image.new("L", (w, line_height * 2), 0)
            ImageDraw.Draw(img).text((4, baseline), ch, font=face, fill=255, anchor="ls")
            a = np.asarray(img).astype(np.float32) / 255.0
            rows = np.flatnonzero(a.max(1) > 0.15)
            cols = np.flatnonzero(a.max(0) > 0.15)
            if rows.size == 0 or cols.size == 0:
                continue
            t = a[rows[0]:rows[-1] + 1, cols[0]:cols[-1] + 1]
            self.templates[ch] = {"t": t, "top": int(rows[0]) - baseline, "adv": int(round(face.getlength(ch)))}


def _number(block, key):
    m = re.search(r"\b" + key + r"\s*=\s*(-?\d+(?:\.\d+)?)", block)
    return float(m.group(1)) if m else None


def truetype_definition(game_dir, name):
    """{fontfiles, size, line_height, baseline} of a `truetypefont` block named `name` in interface/*.gfx, or None."""
    folder = os.path.join(game_dir or "", "interface")
    try:
        names = sorted(n for n in os.listdir(folder) if n.endswith(".gfx"))
    except OSError:
        return None
    for fname in names:
        try:
            with open(os.path.join(folder, fname), encoding="utf-8-sig", errors="replace") as f:
                text = f.read()
        except OSError:
            continue
        for m in re.finditer(r"truetypefont\s*=\s*\{", text):
            depth, i = 1, m.end()
            while i < len(text) and depth:
                depth += {"{": 1, "}": -1}.get(text[i], 0)
                i += 1
            block = text[m.end():i - 1]
            if not re.search(r'\bname\s*=\s*"' + re.escape(name) + '"', block):
                continue
            ff = re.search(r'fontfiles\s*=\s*"([^"]+)"', block)
            size, lh, base = _number(block, "size"), _number(block, "line_height"), _number(block, "baseline")
            if ff and size and lh and base is not None:
                return {"fontfiles": ff.group(1), "size": int(size), "line_height": int(lh), "baseline": int(base)}
    return None


def truetype_file(game_dir, fontfiles, language="l_english"):
    """Path of the first file of the group for `language` in gfx/fonts/truetype_fonts.font, or None."""
    try:
        with open(os.path.join(game_dir or "", "gfx", "fonts", "truetype_fonts.font"), encoding="utf-8-sig", errors="replace") as f:
            text = f.read()
    except OSError:
        return None
    for m in re.finditer(r"fontfiles\s*=\s*\{", text):
        depth, i = 1, m.end()
        while i < len(text) and depth:
            depth += {"{": 1, "}": -1}.get(text[i], 0)
            i += 1
        block = text[m.end():i - 1]
        if not re.search(r'\bname\s*=\s*"' + re.escape(fontfiles) + '"', block):
            continue
        groups = re.findall(r"group\s*=\s*\{(.*?)files\s*=\s*\{(.*?)\}", block, re.S)
        for langs, files in groups:
            if language in langs:
                first = re.search(r'"([^"]+)"', files)
                if first:
                    path = os.path.join(game_dir, first.group(1))
                    return path if os.path.exists(path) else None
    return None


_FONTS = {}


def bitmap_fonts_absent(game_dir):
    """True when the game folder has a gfx/fonts folder without any BMFont table (*.fnt): the build draws its text
    with TrueType fonts (the 1.20.3 open beta onward) and nothing here can be matched as glyph templates."""
    d = os.path.join(game_dir or "", "gfx", "fonts")
    if not game_dir or not os.path.isdir(d):
        return False
    return not any(f.endswith(".fnt") for f in os.listdir(d))


def font(game_dir, name="hoi_18mbs"):
    """The bitmap font's templates (a .fnt file, game 1.20.2 and earlier), else the TrueType definition's (1.20.3.0 on)."""
    key = (game_dir, name)
    if key not in _FONTS:
        p = os.path.join(game_dir or "", "gfx", "fonts", name + ".fnt")
        if os.path.exists(p):
            _FONTS[key] = Font(p)
        else:
            _FONTS[key] = _truetype(game_dir, name)
    if _FONTS[key] is None and bitmap_fonts_absent(game_dir) and truetype_definition(game_dir, name) is None:
        # a build without bitmap fonts and without a TrueType definition for this font: the reader that needs
        # the game's glyphs fails by name instead of silently reading nothing
        import sys
        from ..errors import CapabilityUnavailable
        raise CapabilityUnavailable(
            "game font glyphs (%s)" % name, sys.platform,
            "this game build ships no bitmap fonts (gfx/fonts/*.fnt) and no TrueType definition for this "
            "font, so the glyph templates this reader matches do not exist",
            "read the value through OCR or the memory tools on this build")
    return _FONTS[key]


def _truetype(game_dir, name):
    d = truetype_definition(game_dir, name)
    path = truetype_file(game_dir, d["fontfiles"]) if d else None
    if not path:
        return None
    try:
        from PIL import ImageFont
        return TrueTypeFont(ImageFont.truetype(path, d["size"]), d["line_height"], d["baseline"])
    except (OSError, ValueError):
        return None


def brightness(crop):
    """Text strength 0..1: the brightest channel, stretched between the dark background and the text."""
    v = crop.astype(np.float32).max(2)
    lo, hi = np.percentile(v, 35), np.percentile(v, 99.5)
    if hi - lo < 40:
        return np.zeros_like(v)
    return np.clip((v - lo) / (hi - lo), 0, 1)


def read(crop, fnt, threshold=0.62, charset=CHARSET):
    """String drawn in `fnt` inside crop (RGB array), '' when nothing matches."""
    if fnt is None or crop.size == 0:
        return ""
    v = brightness(crop)
    if not v.any():
        return ""
    v = np.pad(v, 3)
    hits = []
    for ch in charset:
        tpl = fnt.templates.get(ch)
        if tpl is None:
            continue
        t = tpl["t"]
        if t.shape[0] > v.shape[0] or t.shape[1] > v.shape[1]:
            continue
        res = cv2.matchTemplate(v, t, cv2.TM_CCOEFF_NORMED)
        # flat patches (background, solid frame) correlate as 1.0: keep only patches with real contrast
        mean = cv2.blur(v, (t.shape[1], t.shape[0]))
        sq = cv2.blur(v * v, (t.shape[1], t.shape[0]))
        sd = np.sqrt(np.maximum(sq - mean * mean, 0))
        oy, ox = t.shape[0] // 2, t.shape[1] // 2
        sd = sd[oy:oy + res.shape[0], ox:ox + res.shape[1]]
        res = np.where(sd[:res.shape[0], :res.shape[1]] > 0.15, res, 0)
        thr = threshold + (0.18 if ch in SMALL else 0.0)
        ys, xs = np.where(res >= thr)
        for y, x in zip(ys, xs):
            hits.append((float(res[y, x]), int(x), int(y), ch, t.shape[1], t.shape[0]))
    if not hits:
        return ""
    big = sorted((h for h in hits if h[3] not in SMALL), key=lambda h: -h[0])
    small = sorted((h for h in hits if h[3] in SMALL), key=lambda h: -h[0])
    taken = []

    def free(x, w):
        for _, tx, _, _, tw, _ in taken:
            if min(x + w, tx + tw) - max(x, tx) > 0.35 * min(w, tw):
                return False
        return True
    for h in big:
        if free(h[1], h[4]):
            taken.append(h)
    # glyph rows: keep hits on the main text line (big glyphs define it); with no big glyph there is no line,
    # and every small glyph is kept (a crop of only small glyphs used to raise UnboundLocalError on `base`)
    base = None
    if taken:
        base = np.median([h[2] + h[5] for h in taken])
        taken = [h for h in taken if abs(h[2] + h[5] - base) <= 4]
    for h in small:
        if free(h[1], h[4]) and (base is None or abs(h[2] + h[5] - base) <= 5 or h[3] == "-"):
            taken.append(h)
    taken.sort(key=lambda h: h[1])
    clusters, cur = [], []
    for h in taken:
        if cur and h[1] - (cur[-1][1] + cur[-1][4]) > 7:
            clusters.append(cur)
            cur = []
        cur.append(h)
    if cur:
        clusters.append(cur)
    if clusters:
        taken = max(clusters, key=lambda c: (sum(1 for h in c if h[3] not in SMALL), sum(h[0] for h in c)))
    out = ""
    prev_end = None
    for _, x, _, ch, w, _ in taken:
        if prev_end is not None and x - prev_end > 4:
            out += " "
        out += ch
        prev_end = x + w
    return out
