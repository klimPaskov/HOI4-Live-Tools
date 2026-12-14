"""The game-font glyph reader on a build without bitmap fonts: a named capability error, never a silent skip."""
import needs  # noqa: F401

import os
import tempfile
import unittest

from hoi4_live.errors import CapabilityUnavailable
from hoi4_live.perception import glyphs


class BitmapFonts(unittest.TestCase):
    def game(self, files):
        d = tempfile.mkdtemp()
        os.makedirs(os.path.join(d, "gfx", "fonts", "liberation"))
        for f in files:
            open(os.path.join(d, "gfx", "fonts", f), "w").close()
        return d

    def test_truetype_build_raises_capability_unavailable(self):
        gd = self.game(["previewer_fonts.font"])
        self.assertTrue(glyphs.bitmap_fonts_absent(gd))
        with self.assertRaises(CapabilityUnavailable) as e:
            glyphs.font(gd, "hoi_18b")
        self.assertEqual(e.exception.details["error"], "capability_unavailable")
        self.assertIn("no bitmap fonts", e.exception.details["reason"])
        self.assertIn("hoi_18b", e.exception.details["capability"])

    def test_bitmap_build_without_this_font_answers_none(self):
        gd = self.game(["hoi_16mbs.fnt"])
        self.assertFalse(glyphs.bitmap_fonts_absent(gd))
        self.assertIsNone(glyphs.font(gd, "hoi_18b"))

    def test_no_game_folder_answers_none(self):
        self.assertFalse(glyphs.bitmap_fonts_absent(None))
        self.assertIsNone(glyphs.font(None))


if __name__ == "__main__":
    unittest.main()
