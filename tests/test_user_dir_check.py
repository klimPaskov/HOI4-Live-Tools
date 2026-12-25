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

    def test_the_linux_token_is_expanded(self):
        data_home = tempfile.mkdtemp(prefix="hoi4live_xdg_")
        user = os.path.join(data_home, "Paradox Interactive", "Hearts of Iron IV")
        with mock.patch.object(process.platform, "current") as cur:
            cur.return_value.user_dir.return_value = user
            game = game_with("$LINUX_DATA_HOME/Paradox Interactive/Hearts of Iron IV")
            self.assertIsNone(process.user_dir_check(game, user))

    def test_an_unknown_token_says_nothing(self):
        for raw in ("%OTHER_PLACE%/HOI4", "$OTHER_PLACE/HOI4", "${OTHER_PLACE}/HOI4"):
            self.assertIsNone(process.user_dir_check(game_with(raw), "x"), raw)

    def test_a_link_to_the_same_folder_gives_no_warning(self):
        target = tempfile.mkdtemp(prefix="hoi4live_ud_")
        link = os.path.join(tempfile.mkdtemp(prefix="hoi4live_ln_"), "link")
        try:
            os.symlink(target, link, target_is_directory=True)
        except (OSError, NotImplementedError):
            self.skipTest("this account cannot create links")
        self.assertIsNone(process.user_dir_check(game_with(link.replace("\\", "/")), target))

    def test_missing_file_or_key_says_nothing(self):
        self.assertIsNone(process.user_dir_check(tempfile.mkdtemp(prefix="hoi4live_gd_"), "x"))
        self.assertIsNone(process.user_dir_check(game_with(None), "x"))
        self.assertIsNone(process.user_dir_check(None, "x"))          # no install found


def on(name):
    system = mock.Mock()
    system.name = name
    return mock.patch.object(process.platform, "current", return_value=system)


class UserDirArgumentTests(unittest.TestCase):
    def test_a_userdir_argument_that_matches_wins_over_the_setting(self):
        user, other = tempfile.mkdtemp(prefix="hoi4live_ud_"), tempfile.mkdtemp(prefix="hoi4live_other_")
        game = game_with(other.replace("\\", "/"))
        for name in ("macos", "linux"):
            with on(name):
                self.assertIsNone(process.user_dir_check(game, user, ["-nolog", "-userdir=" + user]))

    def test_the_windows_game_goes_by_the_setting_whatever_the_argument_says(self):
        user, other = tempfile.mkdtemp(prefix="hoi4live_ud_"), tempfile.mkdtemp(prefix="hoi4live_other_")
        with on("windows"):
            out = process.user_dir_check(game_with(other.replace("\\", "/")), user, ["-userdir=" + user])
            self.assertEqual(out["game_reads"], os.path.normpath(other))
            self.assertIn("Set gameDataPath", out["warning"])
            self.assertIn("ignored", out["warning"])
            self.assertIsNone(process.user_dir_check(game_with(user.replace("\\", "/")), user, ["-userdir=" + other]))

    def test_a_userdir_argument_that_differs_is_reported_even_when_the_setting_matches(self):
        user, other = tempfile.mkdtemp(prefix="hoi4live_ud_"), tempfile.mkdtemp(prefix="hoi4live_other_")
        game = game_with(user.replace("\\", "/"))
        with on("macos"):
            out = process.user_dir_check(game, user, ['-userdir="%s"' % other])
        self.assertEqual(out["game_reads"], os.path.normpath(other))


if __name__ == "__main__":
    unittest.main()
