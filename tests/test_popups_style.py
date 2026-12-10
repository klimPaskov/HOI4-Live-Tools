"""Popups of a mod that draws its own event window (issue 616): the window's paper and option-button look come from
the active playset's interface files (eventwindow .gui, its .gfx sprite definitions and the sprite images), the
game's own files first and the mods after them in load order. Everything here is invented: drawn windows, an
invented mod folder with its own .gui, .gfx and .dds files, no game art and no text of any real mod.

The recoloured window uses the same drawing and colours as the drawn-window fixture of issue 616, so a test that
expects that window to fail can activate `profile_for(...)` and expect it to be found."""

import os
import shutil
import struct
import tempfile
import unittest

import numpy as np

import helpers  # noqa: F401
from hoi4_live.perception import popup_style, popups, uiprofile

W, H = 1920, 1080

VANILLA = dict(paper=(205, 170, 120), rim_hi=(120, 120, 120), rim_lo=(33, 33, 33), bar=(52, 58, 40))
RECOLOURED = dict(paper=(150, 175, 215), rim_hi=(120, 130, 175), rim_lo=(33, 38, 60), bar=(30, 40, 90))
# a flat option bar with a thin dark border and no vanilla-like rims, on dark slate paper
FLAT = dict(paper=(82, 96, 112), border=(150, 40, 40), bar=(222, 210, 170))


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


def draw_flat_window(paper, border, bar, buttons=2, box=(560, 200, 800, 620), with_buttons=True):
    rng = np.random.RandomState(11)
    img = np.clip(rng.normal(70, 12, (H, W, 3)), 0, 255).astype(np.uint8)
    x, y, w, h = box
    img[y - 6:y + h + 6, x - 6:x + w + 6] = (230, 225, 210)         # a light frame
    img[y:y + h, x:x + w] = paper
    for t in range(6):
        img[y + 60 + t * 40:y + 66 + t * 40, x + 40:x + w - 40:3] = (200, 205, 210)
    if with_buttons:
        by = y + h - 60 - buttons * 52
        for i in range(buttons):
            top = by + i * 52
            bx0, bx1 = x + 60, x + w - 60
            img[top:top + 2, bx0:bx1] = border
            img[top + 2:top + 38, bx0:bx1] = bar
            img[top + 38:top + 40, bx0:bx1] = border
            img[top + 12:top + 26, bx0 + 200:bx1 - 200:4] = (40, 30, 30)
    return img


# ---------------------------------------------------------------------------------------- invented playset files
def write_dds(path, rgba):
    """An uncompressed 32-bit DDS (the format a mod may ship; Pillow reads it)."""
    h, w = rgba.shape[:2]
    os.makedirs(os.path.dirname(path), exist_ok=True)
    header = struct.pack("<4s7I44x", b"DDS ", 124, 0x1 | 0x2 | 0x4 | 0x1000 | 0x8, h, w, w * 4, 0, 1)
    pf = struct.pack("<2I4s5I", 32, 0x41, b"\0\0\0\0", 32,
                     0x00FF0000, 0x0000FF00, 0x000000FF, 0xFF000000)
    caps = struct.pack("<4I4x", 0x1000, 0, 0, 0)
    bgra = rgba[..., [2, 1, 0, 3]].astype(np.uint8)
    with open(path, "wb") as f:
        f.write(header + pf + caps + bgra.tobytes())


def paper_sprite(rgb, w=120, h=60):
    a = np.zeros((h, w, 4), np.uint8)
    a[..., :3] = rgb
    a[..., 3] = 255
    a[4:h - 4:9, 10:w - 10:3, :3] = (60, 50, 40)                     # a little grain
    return a


def option_sprite(rows, w=160):
    a = np.zeros((len(rows) + 4, w, 4), np.uint8)
    for i, rgb in enumerate(rows):
        a[i + 2, :, :3] = rgb
        a[i + 2, :, 3] = 255
    a[0, :, 3] = a[-1, :, 3] = 40                                   # soft transparent edge, as sprites have
    return a


def rimmed_rows(rim_hi, rim_lo, bar):
    return [rim_hi, (20, 20, 20), rim_hi] + [bar] * 37 + [(4, 4, 4), rim_lo, (4, 4, 4)]


def flat_rows(border, bar):
    return [border] * 2 + [bar] * 36 + [border] * 2


GUI = """guiTypes = {
	containerWindowType = {
		name = "EventWindow"
		background = { name = "Background" spriteType = "%(paper)s" }
		containerWindowType = { name = "midsection" background = { name = "Background" quadTextureSprite = "%(paper)s" } }
	}
	containerWindowType = {
		name = "event_option_entry"
		background = { name = "event_option_background" spriteType = "%(option)s" }
	}
}
"""
GFX = """spriteTypes = {
	spriteType = { name = "%(paper)s" texturefile = "gfx/interface/%(paper_file)s" }
	spriteType = { name = "%(option)s" texturefile = "gfx/interface/%(option_file)s" }
}
"""


def make_root(root, paper_rgba, option_rgba, tag, gui_name="eventwindow.gui"):
    names = {"paper": f"GFX_{tag}_paper", "option": f"GFX_{tag}_option",
             "paper_file": f"{tag}_paper.dds", "option_file": f"{tag}_option.dds"}
    os.makedirs(os.path.join(root, "interface"), exist_ok=True)
    with open(os.path.join(root, "interface", gui_name), "w", encoding="utf-8") as f:
        f.write(GUI % names)
    with open(os.path.join(root, "interface", f"{tag}.gfx"), "w", encoding="utf-8") as f:
        f.write(GFX % names)
    write_dds(os.path.join(root, "gfx", "interface", names["paper_file"]), paper_rgba)
    write_dds(os.path.join(root, "gfx", "interface", names["option_file"]), option_rgba)
    return root


def vanilla_game(tmp):
    """A game folder whose event window looks like the vanilla one (sprite values measured from the game)."""
    return make_root(os.path.join(tmp, "game"), paper_sprite((224, 200, 152)),
                     option_sprite(rimmed_rows((137, 137, 137), (32, 32, 32), (66, 64, 47))), "event")


def profile_for(game_dir, mod_dirs):
    """The interface profile of an invented playset (what a session activates), for tests of other modules."""
    return uiprofile.build(game_dir, [{"path": m} for m in mod_dirs])


class Derive(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="hoi4live_popstyle_")
        self.game = vanilla_game(self.tmp)
        self.addCleanup(uiprofile.reset)

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def recoloured_mod(self, name="mod_a"):
        r = RECOLOURED
        return make_root(os.path.join(self.tmp, name), paper_sprite(r["paper"]),
                         option_sprite(rimmed_rows(r["rim_hi"], r["rim_lo"], r["bar"])), "inv")

    def flat_mod(self, name="mod_b"):
        return make_root(os.path.join(self.tmp, name), paper_sprite(FLAT["paper"]),
                         option_sprite(flat_rows(FLAT["border"], FLAT["bar"])), "flat")

    def test_the_vanilla_look_needs_no_style(self):
        self.assertIsNone(popup_style.derive(self.game, []))
        self.assertIsNone(profile_for(self.game, []).popup_style)

    def test_a_recoloured_window_is_found_with_the_style_of_its_playset_only(self):
        img = draw_window(**RECOLOURED)
        self.assertEqual(popups.detect(img), [])                              # issue 616 as it was
        style = popup_style.derive(self.game, [{"path": self.recoloured_mod()}])
        self.assertIsNotNone(style)
        found = popups.detect(img, style=style)
        self.assertEqual([(p.kind, len(p.buttons)) for p in found], [("event", 2)])

    def test_the_active_profile_carries_the_style(self):
        img = draw_window(**RECOLOURED)
        uiprofile.activate(profile_for(self.game, [self.recoloured_mod()]))
        self.assertEqual([(p.kind, len(p.buttons)) for p in popups.detect(img)], [("event", 2)])
        uiprofile.reset()
        self.assertEqual(popups.detect(img), [])

    def test_a_button_unlike_the_vanilla_one_is_found_from_its_sprite(self):
        img = draw_flat_window(**FLAT)
        self.assertEqual(popups.detect(img), [])
        style = popup_style.derive(self.game, [{"path": self.flat_mod()}])
        found = popups.detect(img, style=style)
        self.assertEqual([(p.kind, len(p.buttons)) for p in found], [("event", 2)])
        b = found[0].buttons[0].box
        self.assertLessEqual(abs(b[3] - 40), 4)                                 # the bar's own height

    def test_no_window_where_there_is_none(self):
        style = popup_style.derive(self.game, [{"path": self.flat_mod()}, {"path": self.recoloured_mod()}])
        rng = np.random.RandomState(3)
        noise = np.clip(rng.normal(90, 40, (H, W, 3)), 0, 255).astype(np.uint8)
        self.assertEqual(popups.detect(noise, style=style), [])
        self.assertEqual(popups.detect(draw_flat_window(**FLAT, with_buttons=False), style=style), [])
        plain = draw_window(**RECOLOURED)
        plain[:] = plain[0, 0]
        plain[200:820, 560:1360] = RECOLOURED["paper"]                         # paper alone, no option
        self.assertEqual(popups.detect(plain, style=style), [])

    def test_the_vanilla_window_is_still_found_with_a_mod_style_active(self):
        style = popup_style.derive(self.game, [{"path": self.recoloured_mod()}])
        found = popups.detect(draw_window(**VANILLA), style=style)
        self.assertEqual([(p.kind, len(p.buttons)) for p in found], [("event", 2)])

    def test_load_order_a_later_mod_wins(self):
        first, last = self.recoloured_mod("mod_1"), self.flat_mod("mod_2")
        # both define EventWindow: the flat look of the later mod is the one the game shows
        style = popup_style.derive(self.game, [{"path": first}, {"path": last}])
        self.assertEqual([(p.kind, len(p.buttons)) for p in popups.detect(draw_flat_window(**FLAT), style=style)],
                         [("event", 2)])
        self.assertEqual(popups.detect(draw_window(**RECOLOURED), style=style), [])
        self.assertTrue(any("mod_2" in s for s in style.sources))

    def test_unreadable_files_fall_back_to_vanilla(self):
        broken = os.path.join(self.tmp, "broken")
        os.makedirs(os.path.join(broken, "interface"))
        with open(os.path.join(broken, "interface", "eventwindow.gui"), "w") as f:
            f.write('guiTypes = { containerWindowType = { name = "EventWindow" background = { spriteType = "GFX_none" }')
        self.assertIsNone(popup_style.derive(self.game, [{"path": broken}]))


@unittest.skipUnless(os.path.isdir(os.path.join(os.environ.get("HOI4_LIVE_GAME_DIR", ""), "interface")),
                     "HOI4_LIVE_GAME_DIR (a game folder) not set")
class RealGame(unittest.TestCase):
    def test_the_game_files_give_the_vanilla_look(self):
        self.assertIsNone(popup_style.derive(os.environ["HOI4_LIVE_GAME_DIR"], []))


if __name__ == "__main__":
    unittest.main()
