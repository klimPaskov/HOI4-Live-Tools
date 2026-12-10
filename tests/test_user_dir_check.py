"""The folder the server reads against the folder the game uses (gameDataPath in launcher-settings.json)."""

import json
import os
import tempfile
import unittest
from unittest import mock

import helpers  # noqa: F401
from hoi4_live.game import process


def game_with(path):
    d = tempfile.mkdtemp(prefix="hoi4live_gd_")
    with open(os.path.join(d, "launcher-settings.json"), "w", encoding="utf-8") as f:
        json.dump({"gameDataPath": path} if path is not None else {}, f)
    return d


class UserDirCheckTests(unittest.TestCase):
    def test_same_folder_gives_no_warning(self):
        user = tempfile.mkdtemp(prefix="hoi4live_ud_")
        self.assertIsNone(process.user_dir_check(game_with(user.replace("\\", "/")), user))

    def test_a_scratch_folder_the_game_does_not_follow_is_reported(self):
        user, other = tempfile.mkdtemp(prefix="hoi4live_ud_"), tempfile.mkdtemp(prefix="hoi4live_other_")
        out = process.user_dir_check(game_with(other.replace("\\", "/")), user)
        self.assertEqual(out["game_reads"], os.path.normpath(other))
        self.assertEqual(out["server_reads"], os.path.normpath(user))
        self.assertIn("gameDataPath", out["warning"])

    def test_the_documents_token_is_expanded(self):
        with mock.patch.object(process.platform, "current") as cur:
            cur.return_value.user_dir.return_value = os.path.join("D", "Documents", "Paradox Interactive", "HOI4")
            got = process.game_data_path(game_with("%USER_DOCUMENTS%/Paradox Interactive/HOI4"))
        self.assertEqual(got, os.path.normpath(os.path.join("D", "Documents", "Paradox Interactive", "HOI4")))

    def test_missing_file_or_key_says_nothing(self):
        self.assertIsNone(process.user_dir_check(tempfile.mkdtemp(prefix="hoi4live_gd_"), "x"))
        self.assertIsNone(process.user_dir_check(game_with(None), "x"))


if __name__ == "__main__":
    unittest.main()
