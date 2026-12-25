"""The lobby's START: pressed only once it is really lit, held like a person's click, pressed again while it stays up.

Screens are the recorded front-end picture (tests/fixtures/screens/load_screen.jpg); "dim" is that picture darkened,
as a button that is greyed or still fading in is drawn."""

import needs  # noqa: E402
needs.require_cv2()  # the screen readers import cv2

import os
import unittest
from types import SimpleNamespace
from unittest import mock

import cv2
import numpy as np

import helpers  # noqa: F401
from hoi4_live.errors import ToolError
from hoi4_live.game import menu

LIT = cv2.cvtColor(cv2.imread(os.path.join(os.path.dirname(__file__), "fixtures", "screens", "load_screen.jpg")),
                   cv2.COLOR_BGR2RGB)
DIM = (LIT * 0.55).astype(np.uint8)
LOADING = np.zeros_like(LIT)


def line(text, box):
    return SimpleNamespace(text=text, box=box, center=(box[0] + box[2] // 2, box[1] + box[3] // 2))


START = line("START", (1744, 1029, 70, 20))
BACK = line("Back to Menu", (46, 1029, 96, 19))


class Lobby:
    """A stand-in session and game on the ready screen. frames: what the screen shows before any press.
    takes: the number of the press the game reacts to (None: never). readable: whether OCR still reads START
    after the first press."""

    def __init__(self, frames=(LIT,), takes=1, readable=True):
        self.frames, self.takes, self.readable = list(frames), takes, readable
        self.now, self.presses, self.events = 0.0, [], []
        self.input = SimpleNamespace(move=lambda x, y: self.events.append("move"), click=self.click)
        self.ocr = None

    def click(self, x, y, button="left", clicks=1, hold=None, settle=None):
        self.presses.append({"at": (x, y), "hold": hold, "lit": self.screen() is LIT, "hovered": "move" in self.events})
        self.events = []

    def screen(self):
        if self.takes and len(self.presses) >= self.takes:
            return LOADING
        return self.frames[0]

    def grab(self):
        return self.screen()

    def ocr_screen(self, _session, img=None, region=None, scale=None):
        img = self.screen() if img is None else img
        if len(self.frames) > 1 and not self.presses:
            self.frames.pop(0)
        lines = [] if img is LOADING else [BACK] + ([START] if self.readable or not self.presses else [])
        return img, SimpleNamespace(lines=lines)

    def read_date(self, img, _ocr):
        return {"hoi4": "1936.1.1.12"} if img is LOADING else {"error": "no date"}

    def sleep(self, seconds):
        self.now += max(seconds, 0.001)

    def check_cancel(self):
        pass

    def park_cursor(self):
        pass

    def report(self, *_args):
        pass


class LobbyStartTests(unittest.TestCase):
    def start(self, lobby):
        with mock.patch.object(menu.ui, "classify", return_value=({"screen": "unknown"}, None)), \
                mock.patch.object(menu.ui, "ocr_screen", side_effect=lobby.ocr_screen), \
                mock.patch.object(menu.time, "time", lambda: lobby.now), \
                mock.patch.object(menu.time, "sleep", lobby.sleep), \
                mock.patch("hoi4_live.game.gamemode.begin_run"), \
                mock.patch("hoi4_live.perception.topbar.read_date", side_effect=lobby.read_date):
            return menu.new_game(lobby)

    def test_it_waits_for_the_lit_button(self):
        lobby = Lobby(frames=[DIM, DIM, DIM, DIM, LIT])
        self.start(lobby)
        self.assertEqual([p["lit"] for p in lobby.presses], [True])

    def test_the_press_hovers_and_holds_like_a_person(self):
        lobby = Lobby()
        self.start(lobby)
        press = lobby.presses[0]
        self.assertTrue(press["hovered"])
        self.assertGreaterEqual(press["hold"] or 0, 0.15)

    def test_an_ignored_press_is_repeated_even_when_start_is_no_longer_read(self):
        lobby = Lobby(takes=2, readable=False)
        out = self.start(lobby)
        self.assertEqual((len(lobby.presses), out["start_retries"]), (2, 1))

    def test_after_the_third_ignored_press_it_stops_with_a_clear_message(self):
        lobby = Lobby(takes=None)
        with self.assertRaises(ToolError) as cm:
            self.start(lobby)
        self.assertEqual(len(lobby.presses), 3)
        self.assertEqual(cm.exception.details["error"], "start_not_registered")
        self.assertIn("pressed 3 times", str(cm.exception))

    def test_a_button_that_never_lights_is_not_pressed(self):
        lobby = Lobby(frames=[DIM])
        with self.assertRaises(ToolError) as cm:
            self.start(lobby)
        self.assertEqual(lobby.presses, [])
        self.assertEqual(cm.exception.details["error"], "start_not_lit")


if __name__ == "__main__":
    unittest.main()
