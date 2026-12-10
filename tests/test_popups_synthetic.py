"""Popup detection on drawn windows (no game art): a vanilla-coloured event window and a recoloured one.

The recoloured window stands for a total conversion mod that draws its own event window (cool paper, a different
option bar). It is found once the interface profile of a playset with that look is active (issue #616).
"""

import os
import shutil
import tempfile
import unittest

import numpy as np

import helpers  # noqa: F401
from hoi4_live.perception import popups, uiprofile
import test_popups_style as style

W, H = 1920, 1080


def draw_window(paper, rim_hi, rim_lo, bar, buttons=2, box=(560, 200, 800, 620)):
    rng = np.random.RandomState(7)
    img = np.clip(rng.normal(70, 12, (H, W, 3)), 0, 255).astype(np.uint8)
    x, y, w, h = box
    img[y - 6:y + h + 6, x - 6:x + w + 6] = (25, 22, 20)             # frame
    img[y:y + h, x:x + w] = paper
    for t in range(6):                                              # a few text-like strokes
        img[y + 60 + t * 40:y + 66 + t * 40, x + 40:x + w - 40:3] = (60, 50, 40)
    by = y + h - 60 - buttons * 52
    for i in range(buttons):
        top = by + i * 52
        bx0, bx1 = x + 60, x + w - 60
        img[top, bx0:bx1] = rim_hi
        img[top + 1, bx0:bx1] = (20, 20, 20)
        img[top + 2, bx0:bx1] = rim_hi
        img[top + 3:top + 40, bx0:bx1] = bar
        img[top + 40, bx0:bx1] = (4, 4, 4)
        img[top + 41, bx0:bx1] = rim_lo
        img[top + 42, bx0:bx1] = (4, 4, 4)
        img[top + 12:top + 28, bx0 + 200:bx1 - 200:4] = (225, 225, 215)   # light label strokes
    return img


VANILLA = dict(paper=(205, 170, 120), rim_hi=(120, 120, 120), rim_lo=(33, 33, 33), bar=(52, 58, 40))
RECOLOURED = dict(paper=(150, 175, 215), rim_hi=(120, 130, 175), rim_lo=(33, 38, 60), bar=(30, 40, 90))


class SyntheticPopupTests(unittest.TestCase):
    def test_a_vanilla_coloured_window_with_two_options_is_found(self):
        found = popups.detect(draw_window(**VANILLA))
        self.assertEqual(len(found), 1)
        self.assertEqual(len(found[0].buttons), 2)

    def test_a_recoloured_window_returns_a_list_without_raising(self):
        # the expected failure below would also pass on a crash, so the plain contract is tested on its own
        self.assertIsInstance(popups.detect(draw_window(**RECOLOURED)), list)

    def test_a_recoloured_window_with_two_options_is_found_with_its_playset(self):
        tmp = tempfile.mkdtemp(prefix="hoi4live_popfix_")
        self.addCleanup(shutil.rmtree, tmp, ignore_errors=True)
        self.addCleanup(uiprofile.reset)
        r = RECOLOURED
        mod = style.make_root(os.path.join(tmp, "mod"), style.paper_sprite(r["paper"]),
                              style.option_sprite(style.rimmed_rows(r["rim_hi"], r["rim_lo"], r["bar"])), "inv")
        uiprofile.activate(style.profile_for(style.vanilla_game(tmp), [mod]))
        found = popups.detect(draw_window(**RECOLOURED))
        self.assertEqual([len(p.buttons) for p in found], [2])


if __name__ == "__main__":
    unittest.main()
