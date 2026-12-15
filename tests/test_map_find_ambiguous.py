"""hoi4_map view by name never reports success on one of several rows named like the target (issue #310)."""

import unittest
from types import SimpleNamespace
from unittest import mock

import helpers  # noqa: F401
from hoi4_live.errors import ToolError
from hoi4_live.game import mapview


def line(text, y):
    return SimpleNamespace(text=text, box=(1700, y, 120, 18), center=(1760, y + 9))


class FakeSession:
    def __init__(self):
        self.clicks = []
        self.input = SimpleNamespace(click=lambda x, y: self.clicks.append((x, y)))

    def park_cursor(self):
        pass


class FindTests(unittest.TestCase):
    def go(self, hits, check=None):
        s = FakeSession()
        with mock.patch.object(mapview, "_find_hits", return_value=(hits, SimpleNamespace(lines=hits))), \
                mock.patch.object(mapview, "_find_open", return_value=(False, None)), \
                mock.patch.object(mapview.time, "sleep"):
            try:
                return s, mapview.go_to(s, "Tigray", check=check)
            except ToolError as e:
                return s, e

    def test_two_rows_named_like_the_target_are_an_ambiguity_not_a_success(self):
        s, out = self.go([line("Tigray", 600), line("Tigray", 640)])
        self.assertIsInstance(out, ToolError)
        self.assertEqual(out.details["code"], "ambiguous_target")
        self.assertEqual([c["text"] for c in out.details["candidates"]], ["Tigray", "Tigray"])
        self.assertEqual(s.clicks, [])                       # nothing was clicked

    def test_one_row_is_clicked(self):
        s, out = self.go([line("Tigray", 600)])
        self.assertEqual((out["result"], out["results"]), (1, 1))
        self.assertEqual(s.clicks, [(1760, 609)])

    def test_with_a_check_the_rows_are_tried_in_turn(self):
        verdicts = iter([False, True])
        s, out = self.go([line("Georgia", 600), line("Georgia", 640)], check=lambda: next(verdicts))
        self.assertEqual((out["result"], out["results"]), (2, 2))


if __name__ == "__main__":
    unittest.main()
