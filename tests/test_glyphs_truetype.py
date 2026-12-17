"""Glyph templates from a TrueType definition: the game ships no .fnt from 1.20.3.0 (fonts are `truetypefont` blocks in
interface/*.gfx and the files are listed in gfx/fonts/truetype_fonts.font). Offline checks on invented definitions and a
font Pillow ships; the game's own rasterising is settled by a live check."""
import needs  # noqa: E402
needs.require_cv2()  # glyphs imports cv2

import os
import tempfile
import unittest

import numpy as np

from hoi4_live.perception import glyphs

GFX = '''spriteTypes = { }
fonts = {
	truetypefont = {
		name = "num_big"
		fontfiles = "face_bold"
		size = 14
		hinting = native
		line_height = 18
		baseline = 15
		outline = { blur = 0.72 spread = 4.2 }
		shadow = { offset = { 0.4 1.15 } blur = 0.8 spread = 2.0 }
	}
	truetypefont = {
		name = "num_small"
		fontfiles = "face_plain"
		size = 12
		line_height = 16
		baseline = 12
		textcolors = {
			G = { 86 172 91 }
		}
	}
}
'''
FONT_FILES = '''fontfiles = {
	name = "face_plain"
	group = {
		languages = { "l_german" }
		files = { "gfx/fonts/x/Other.ttf" }
	}
	group = {
		languages = { "l_english" "l_french" }
		files = { "gfx/fonts/x/Plain.ttf" }
	}
}
fontfiles = {
	name = "face_bold"
	group = {
		languages = { "l_english" }
		files = { "gfx/fonts/x/Bold.ttf" "gfx/fonts/x/Other.ttf" }
	}
}
'''


def game_folder(root, with_files=True):
    os.makedirs(os.path.join(root, "interface"))
    os.makedirs(os.path.join(root, "gfx", "fonts", "x"))
    with open(os.path.join(root, "interface", "core.gfx"), "w", encoding="utf-8") as f:
        f.write(GFX)
    with open(os.path.join(root, "gfx", "fonts", "truetype_fonts.font"), "w", encoding="utf-8") as f:
        f.write(FONT_FILES)
    if with_files:
        for n in ("Bold.ttf", "Plain.ttf", "Other.ttf"):
            open(os.path.join(root, "gfx", "fonts", "x", n), "wb").close()


class DefinitionTests(unittest.TestCase):
    def test_block_values_and_nested_braces(self):
        with tempfile.TemporaryDirectory() as g:
            game_folder(g)
            self.assertEqual(glyphs.truetype_definition(g, "num_big"),
                             {"fontfiles": "face_bold", "size": 14, "line_height": 18, "baseline": 15})
            self.assertEqual(glyphs.truetype_definition(g, "num_small")["baseline"], 12)
            self.assertIsNone(glyphs.truetype_definition(g, "missing"))

    def test_english_group_and_first_file(self):
        with tempfile.TemporaryDirectory() as g:
            game_folder(g)
            self.assertEqual(os.path.basename(glyphs.truetype_file(g, "face_plain")), "Plain.ttf")
            self.assertEqual(os.path.basename(glyphs.truetype_file(g, "face_bold")), "Bold.ttf")
            self.assertIsNone(glyphs.truetype_file(g, "nothing"))

    def test_missing_font_file_gives_none(self):
        with tempfile.TemporaryDirectory() as g:
            game_folder(g, with_files=False)
            self.assertIsNone(glyphs.truetype_file(g, "face_bold"))
            glyphs._FONTS.pop((g, "num_big"), None)
            self.assertIsNone(glyphs.font(g, "num_big"))

    def test_no_interface_folder(self):
        with tempfile.TemporaryDirectory() as g:
            self.assertIsNone(glyphs.truetype_definition(g, "num_big"))
            self.assertIsNone(glyphs.font(g, "num_big"))


class ReadTests(unittest.TestCase):
    def setUp(self):
        from PIL import ImageFont
        self.face = ImageFont.load_default(14)

    def draw(self, text):
        from PIL import Image, ImageDraw
        img = Image.new("RGB", (120, 28), (24, 28, 34))
        ImageDraw.Draw(img).text((8, 20), text, font=self.face, fill=(235, 235, 235), anchor="ls")
        return np.asarray(img)

    def test_templates_cover_the_charset(self):
        fnt = glyphs.TrueTypeFont(self.face, 18, 15)
        for ch in "0123456789%.,-+/:KMBdh":
            self.assertIn(ch, fnt.templates)
            self.assertGreater(fnt.templates[ch]["t"].max(), 0.5)

    def test_reads_a_drawn_number(self):
        fnt = glyphs.TrueTypeFont(self.face, 18, 15)
        self.assertEqual(glyphs.read(self.draw("1728"), fnt, charset="0123456789"), "1728")
        self.assertEqual(glyphs.read(self.draw("52"), fnt, charset="0123456789"), "52")


@unittest.skipUnless(os.path.exists(r"C:\Program Files (x86)\Steam\steamapps\common\Hearts of Iron IV\gfx\fonts\truetype_fonts.font"),
                     "needs the 1.20.3.0 game files")
class GameFilesTests(unittest.TestCase):
    G = r"C:\Program Files (x86)\Steam\steamapps\common\Hearts of Iron IV"

    def test_top_bar_font_comes_from_the_truetype_block(self):
        glyphs._FONTS.pop((self.G, "hoi_18mbs"), None)
        fnt = glyphs.font(self.G, "hoi_18mbs")
        self.assertIsNotNone(fnt)
        self.assertEqual(sorted(set("0123456789") - set(fnt.templates)), [])


if __name__ == "__main__":
    unittest.main()
