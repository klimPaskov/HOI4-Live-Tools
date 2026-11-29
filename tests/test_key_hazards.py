"""The chords the desktops take before the game sees them are refused by the Python input layers."""
import unittest

from hoi4_live.platform.key_hazards import reserved


class KeyHazards(unittest.TestCase):
    def test_a_function_key_with_any_modifier_is_reserved(self):
        # macOS Control+F2 moved the focus to the menu bar and stopped the game (bu4e, 29 Nov 2026)
        self.assertIsNotNone(reserved(["ctrl"], "f2"))
        self.assertIsNotNone(reserved(["shift"], "f5"))
        self.assertIsNotNone(reserved(["alt"], "f4"))
        self.assertIsNone(reserved([], "f2"))

    def test_command_and_desktop_chords_are_reserved_and_game_chords_are_free(self):
        self.assertIsNotNone(reserved(["cmd"], "q"))
        self.assertIsNotNone(reserved(["ctrl"], "left"))
        self.assertIsNotNone(reserved(["ctrl"], "space"))
        self.assertIsNone(reserved(["ctrl"], "f"))
        self.assertIsNone(reserved(["ctrl"], "v"))
        self.assertIsNone(reserved(["shift"], "a"))


if __name__ == "__main__":
    unittest.main()
