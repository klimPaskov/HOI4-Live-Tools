"""Read a map button's selected state from the active game's own sprite sheets."""

import functools
import os

import numpy as np
from PIL import Image

from ..gamedata import scriptdb


@functools.lru_cache(maxsize=4)
def _templates(files, count):
    sheets = []
    for path, _stamp in files:
        with Image.open(path) as image:
            rgba = np.asarray(image.convert("RGBA"), dtype=np.int16)
        sheets.append(np.stack(np.split(rgba, count, axis=1)))
    normal, selected = sheets
    # Compare only pixels that obscure the background in BOTH states. A transparent placeholder
    # at the end of a sheet must never win the comparison.
    mask = (normal[..., 3] > 220) & (selected[..., 3] > 220)
    return normal[..., :3], selected[..., :3], mask


def templates(session, big):
    size, count = ("big", 4) if big else ("small", 18)
    try:
        paths = scriptdb.effective_files("gfx/interface/mapmode", session.cfg.game_dir,
                                         scriptdb.mods_for(session), ext=(".dds",))
        names = {os.path.basename(path).lower(): path for path in paths}
        pair = [names[f"mapmode_buttons_{state}_{size}.dds"] for state in ("deselected", "selected")]
        return _templates(tuple((path, os.stat(path).st_mtime_ns) for path in pair), count)
    except (OSError, KeyError, ValueError, NotImplementedError):
        return None


def selected(img, positions, sprites):
    """Return (True/False, button centre) only when a single visible layout has a clear sprite match."""
    if sprites is None:
        return None, None
    normal, active, mask = sprites
    h, w = mask.shape[1:]
    valid = mask.sum(axis=(1, 2)) >= 12
    if not valid.any():
        return None, None
    matches = []
    for x, y in positions:
        crop = img[y:y + h, x:x + w, :3]
        if crop.shape != (h, w, 3):
            continue
        scores = []
        for sheet in (normal, active):
            error = (np.abs(sheet - crop) * mask[..., None]).sum(axis=(1, 2, 3))
            scores.append(float((error[valid] / (3 * mask[valid].sum(axis=(1, 2)))).min()))
        # Reject obscured buttons, unrelated UI and near ties instead of guessing the mode.
        if min(scores) < 20 and abs(scores[0] - scores[1]) > 6:
            matches.append((scores[1] < scores[0], (x + w // 2, y + h // 2)))
    return matches[0] if len(matches) == 1 else (None, None)
