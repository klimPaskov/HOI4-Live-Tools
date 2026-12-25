"""Faults of the first live run on Windows with game 1.20.3.0: what the game drew and wrote there, and what the
readers must make of it. Text, boxes and log lines are the recorded ones; the mod's lines are invented."""
import needs  # noqa: E402
needs.require_cv2()  # the tool registry and the screen readers import cv2

import json
import os
import sys
import tempfile
import unittest
from types import SimpleNamespace as NS
from unittest import mock

import numpy as np

import helpers  # noqa: F401
from hoi4_live import doctor, logprefix
from hoi4_live.analytics.importers import game_log
from hoi4_live.errors import ToolError
from hoi4_live.game import focusview, logs, menu, ui
from hoi4_live.ocr.models import OcrLine, OcrResult
from hoi4_live.perception import screen
from hoi4_live.platform import display_fit
from hoi4_live.state import capital
from hoi4_live.telemetry import parser
from hoi4_live.testplan import runner
from hoi4_live.tools import understanding


def line(text, x, y, w=100, h=12):
    return OcrLine(text, [x, y, w, h], [])


class FocusButtonTests(unittest.TestCase):
    def button(self, text):
        session = NS(ocr=NS(recognize=lambda *a, **k: OcrResult([line(text, 0, 0)], None, 2.0)))
        with mock.patch.object(focusview, "_button_region", return_value=[0, 0, 10, 10]):
            return focusview.read_button(session, img=object())["current"]

    def test_the_empty_button_is_no_focus_whatever_dots_ocr_adds(self):
        self.assertIsNone(self.button("Select:a .National Focus"))
        self.assertIsNone(self.button("Select a National Focus"))
        self.assertEqual(self.button("Rhineland"), "Rhineland")


# the first prefix carries the time and date of an older line
DAY = ('[15:39:17][1936.01.01.12]: [15:39:41][1936.01.01.24]: HOI4LIVE "k":"day","v":3,"g":"20000101120000-abcdef",'
       '"t":"GER","n":706640,"pp":122.32,"civ":35,"mil":28')
MOD = "[15:38:52][1936.01.01.12]: [15:39:17][1936.02.03.04]: EXAMPLE factories civ=35 mil=28"
OLD_MOD = "[15:39:17][1936.02.03.04][effectbase.cpp:1783]: EXAMPLE factories civ=35 mil=28"
ENGINE = "[15:38:04][1936.01.01.12]: Start RestoreDeviceObjects"


class DoubledLogPrefixTests(unittest.TestCase):
    def test_telemetry_reads_the_line_with_its_own_date(self):
        rec = parser.parse_line(DAY)
        self.assertEqual((rec["k"], rec["civ"], rec["_date"], rec["_clock"]), ("day", 35, "1936.1.1.24", "15:39:41"))
        store = parser.TelemetryStore()
        store.feed(DAY + "\n")
        self.assertEqual(store.player(), "GER")

    def test_every_reader_of_mod_lines_takes_both_forms(self):
        for text in (MOD, OLD_MOD):
            self.assertEqual(logprefix.text(text), "EXAMPLE factories civ=35 mil=28")
            self.assertEqual(runner._norm_line(text), "EXAMPLE factories civ=35 mil=28")
            wall, hour, message = game_log.engine_prefix(text)
            self.assertEqual((wall, message), (15 * 3600 + 39 * 60 + 17, "EXAMPLE factories civ=35 mil=28"))
            self.assertEqual(hour, game_log.date_hour("1936.2.3.4"))
        session = NS(logs=NS(tail=lambda *a: [ENGINE, DAY, MOD, OLD_MOD]))
        self.assertEqual(understanding._log_notes(session), ["EXAMPLE factories civ=35 mil=28"])

    def test_single_dated_prefix_keeps_script_notes_outside_the_engine_trace(self):
        # macOS 1.20.3.0 can write one dated prefix without a source filename.
        lines = [ENGINE, "[14:14:51][1936.01.01.12]: End RestoreDeviceObjects",
                 "[14:14:34][1936.01.01.12]: Executing History from 2.1.1.1 to  1936.1.1.12",
                 "[14:15:54][1936.01.01.12]: HLTf00_0 TRUE",
                 "[14:16:31][1936.01.14.05]: planes triggered",
                 "[14:18:31][1936.02.17.17]: events/example.txt:123: random_list: Enumerating effects:",
                 "[14:18:31][1936.02.17.17]: events/example.txt:126: 10 SumSoFar=0",
                 "[14:18:32][1936.02.17.18]: [demo][stage]: ready",
                 "[14:18:33][no_game_date]: Resetting game", "[a][b]: no date"]
        self.assertEqual(understanding._log_notes(NS(logs=NS(tail=lambda *a: lines))),
                         ["planes triggered", "[demo][stage]: ready"])

    def test_the_briefing_finds_a_mod_message_behind_weeks_of_telemetry(self):
        # recorded: the mod wrote on 1 January, the briefing came on 21 January, 450 telemetry lines later
        answer = "[16:36:20][1936.01.01.12]: [16:36:25][1936.01.21.24]: HLT982_1 TRUE"
        with tempfile.TemporaryDirectory() as folder:
            with open(os.path.join(folder, "game.log"), "w", encoding="utf-8") as f:
                f.write("\n".join([MOD] + [DAY] * 450 + [answer]) + "\n")
            log = logs.Logs.__new__(logs.Logs)
            log.path = lambda name: os.path.join(folder, name + ".log")
            self.assertEqual(understanding._log_notes(NS(logs=log), limit=10), ["EXAMPLE factories civ=35 mil=28"])
            self.assertEqual(len(log.tail("game", 40)), 40)

    def test_notes_are_ordered_by_the_last_occurrence_of_each_message(self):
        log = mock.Mock()
        log.tail.return_value = [MOD.replace("EXAMPLE", name) for name in ("OLD", "A", "B", "A")] + [DAY]
        session = NS(logs=log)
        self.assertEqual(understanding._log_notes(session, limit=0), [])
        log.tail.assert_not_called()
        self.assertEqual(understanding._log_notes(session, limit=2),
                         ["B factories civ=35 mil=28", "A factories civ=35 mil=28"])

    def test_repeats_fold_whatever_time_the_first_prefix_carries(self):
        later = MOD.replace("15:38:52", "15:41:00").replace("15:39:17", "15:42:00")
        self.assertEqual(logs._strip_time(MOD), logs._strip_time(later))


ROWS = [("hoi41ive Bl", "12:00, 1 January, 1936"), ("hoi41ive A2", "12:00, 1 February, 1936"),
        ("autosave", "2:00, 1 February, 1936"), ("hoi41ive A1", "12:00, 1 January, 1936")]
SAVES = ["hoi4live_B1", "hoi4live_A2", "autosave", "hoi4live_A1"]


class SaveList:
    """The in-game load dialog: four rows, and the tooltip a resting cursor opens over the rows beside it."""

    def __init__(self, rows=ROWS):
        self.rows, self.cursor, self.clicked = rows, (150, 640), None
        self.input = NS(move=self.move, click=self.click, drag=mock.Mock(), scroll=lambda x, y, n: self.move(x, y))
        self.ocr = NS(recognize=self.recognize)

    def move(self, x, y, glide=0):
        self.cursor = (x, y)

    def click(self, x, y):
        self.clicked = (y - 568) // 55

    def grab(self, focus=True):
        return np.zeros((1080, 1920, 3), np.uint8)

    def lines(self):
        x, y = self.cursor
        out = [line("Local", 72, 526, 36), line("Back", 78, 1033, 40)]
        tip = 14 < x < 322 and 568 <= y < 568 + 55 * len(self.rows)
        if tip:
            out.append(line("Date: 12:00, 1 Jan, 1936", x + 18, y + 40, 150))
        for i, (name, date) in enumerate(self.rows):
            for text, top in ((name, 573 + 55 * i), (date, 592 + 55 * i)):
                if not (tip and y < top < y + 150):
                    out.append(line(text, 68, top, 128))
        return out

    def recognize(self, img, region=None, scale=None):
        x, y, w, h = region or [0, 0, 1920, 1080]
        return OcrResult([l for l in self.lines() if x <= l.box[0] < x + w and y <= l.center[1] < y + h], region, scale)

    def session(self):
        return NS(input=self.input, ocr=self.ocr, grab=self.grab, check_cancel=lambda: None, sleep=lambda s: None,
                  park_cursor=lambda: None)


class SaveListTests(unittest.TestCase):
    def test_each_save_of_the_session_is_found_under_a_resting_cursor(self):
        for i, (name, date) in enumerate(zip(SAVES, ("1936.1.1.12", "1936.2.1.12", "1936.2.1.2", "1936.1.1.12"))):
            dialog = SaveList()
            menu.pick_save_in_dialog(dialog.session(), name, date, others=SAVES)
            self.assertEqual(dialog.clicked, i, name)

    def test_a_name_read_with_a_wrong_letter_goes_to_the_nearest_save(self):
        dialog = SaveList([(n.replace("hoi41ive", "ho14lve"), d) for n, d in ROWS])
        menu.pick_save_in_dialog(dialog.session(), "hoi4live_A1", "1936.1.1.12", others=SAVES)
        self.assertEqual(dialog.clicked, 3)

    def test_a_save_that_is_not_listed_is_never_replaced_by_a_similar_one(self):
        dialog = SaveList()
        with mock.patch.object(menu, "_row_filename", return_value=(None, "")), self.assertRaises(ToolError) as caught:
            menu.pick_save_in_dialog(dialog.session(), "hoi4live_C1", "1936.1.1.12", others=SAVES)
        self.assertIsNone(dialog.clicked)
        self.assertIn("hoi41ive A1", caught.exception.details["names_read"])

    def test_a_confusable_row_must_not_beat_the_saved_name_and_date(self):
        target = "hoi4live_A1"
        right = "12:00, 1 January, 1936"
        for other, read, date in (("hoi4live_Al", "hoi4live_Al", right),
                                  ("hoi4live_A10", "hoi4live_A1Q", right),
                                  ("hoi4live_A2", target, "12:00, 1 February, 1936"),
                                  ("hoi4live_A2", target, "12:00, 1 January, 1937")):
            with self.subTest(other=other):
                dialog = SaveList([(read, date), (target, right)])
                menu.pick_save_in_dialog(dialog.session(), target, "1936.1.1.12", others=[other, target])
                self.assertEqual(dialog.clicked, 1)

    def test_a_confusable_name_alone_does_not_identify_a_save(self):
        target = "hoi4live_A1"
        for other, read in (("hoi4live_Al", "hoi4live_Al"), ("hoi4live_A10", "hoi4live_A1Q")):
            with self.subTest(other=other):
                dialog = SaveList([(read, "12:00, 1 January, 1936")])
                with mock.patch.object(menu, "_row_filename", return_value=(other, "")), self.assertRaises(ToolError):
                    menu.pick_save_in_dialog(dialog.session(), target, "1936.1.1.12", others=[other, target])
                self.assertIsNone(dialog.clicked)

    def test_an_enlarged_guess_cannot_beat_an_exact_name_or_break_a_tie(self):
        class ZoomOnly(SaveList):
            def recognize(self, img, region=None, scale=None):
                result = super().recognize(img, region, scale)
                if scale != 3:  # the names appear only on the enlarged crop
                    result.lines = [l for l in result.lines if l.text not in {n for n, _ in self.rows}]
                return result

        target, guess, date = "hoi4live_A1", "hoi4lve_A1", "12:00, 1 January, 1936"
        dialog = ZoomOnly([(guess, date), (target, date)])
        menu.pick_save_in_dialog(dialog.session(), target, "1936.1.1.12", others=SAVES)
        self.assertEqual(dialog.clicked, 1)
        for ambiguous in (guess, target):
            dialog = ZoomOnly([(ambiguous, date), (ambiguous, date)])
            with mock.patch.object(menu, "_row_filename", return_value=(None, "")), self.assertRaises(ToolError):
                menu.pick_save_in_dialog(dialog.session(), target, "1936.1.1.12", others=SAVES)
            self.assertIsNone(dialog.clicked)

    def test_pages_of_saves_made_at_the_same_time_are_distinct(self):
        names = ["hoi4live_A1", "hoi4live_A2", "hoi4live_A3"]
        date = "12:00, 1 January, 1936"
        dialog = SaveList([(names[0], date)])
        pages = iter(names[1:])
        dialog.input.scroll = lambda *a: setattr(dialog, "rows", [(next(pages), date)])
        with mock.patch.object(menu, "_row_filename", return_value=(None, "")):
            picked = menu.pick_save_in_dialog(dialog.session(), names[-1], "1936.1.1.12", others=names)
        self.assertEqual(picked["scrolls"], 2)

    def test_a_padded_hour_and_a_wrapped_year_still_match(self):
        dialog = SaveList([("hoi4live_A1", "02:00, 01 January")])
        menu.pick_save_in_dialog(dialog.session(), "hoi4live_A1", "1936.1.1.2", others=SAVES)
        self.assertEqual(dialog.clicked, 0)

    def test_letters_read_for_digits_in_a_date(self):
        self.assertEqual(menu._date_text("S:OO, 6 March, 1936"), "5:00, 6 March, 1936")


class SplitTitleTests(unittest.TestCase):
    LINES = [line("STEELWORKS", 869, 401, 107), line("LEDGER", 991, 401, 62), line("Close ledger", 919, 653, 82, 14),
             line("Danzig", 1358, 384, 48), line("Military Factories: 28", 741, 458, 141, 14)]

    def test_a_pattern_across_a_wide_gap_finds_the_title(self):
        found = screen.find_text(OcrResult(self.LINES, None, 1.0), "Steelworks Ledger")
        self.assertEqual([(l.text, l.box) for l in found], [("STEELWORKS LEDGER", [869, 401, 184, 12])])
        self.assertEqual([l.text for l in screen.find_text(OcrResult(self.LINES, None, 1.0), "ledger")],
                         ["LEDGER", "Close ledger"])
        self.assertEqual(screen.find_text(OcrResult(self.LINES, None, 1.0), "Ledger Danzig"), [])

    def test_an_exact_search_joins_the_row_too(self):
        with mock.patch.object(ui, "ocr_screen", return_value=(None, OcrResult(self.LINES, None, 1.0))):
            _, found, _ = ui.find_text(None, "steelworks ledger", exact=True)
        self.assertEqual(len(found), 1)


class CapitalWithoutSaveTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        game, user = os.path.join(self.tmp.name, "game"), os.path.join(self.tmp.name, "user")
        for folder in (os.path.join(game, "history", "countries"), os.path.join(game, "localisation", "english"), user):
            os.makedirs(folder)
        with open(os.path.join(game, "history", "countries", "EXA - Example.txt"), "w") as f:
            f.write("capital = 64\noob = \"EXA_1936\"\n")
        with open(os.path.join(game, "localisation", "english", "countries_l_english.yml"), "w", encoding="utf-8-sig") as f:
            f.write('l_english:\n EXA_neutrality:0 "Example Realm"\n EXA_neutrality_DEF:0 "the Example Realm"\n')
        with open(os.path.join(user, "dlc_load.json"), "w") as f:
            json.dump({"enabled_mods": [], "disabled_dlcs": []}, f)
        self.session = NS(cfg=NS(game_dir=game, user_dir=user, saves_dir=os.path.join(user, "save games")),
                          telemetry=NS(player=lambda: None, snapshot=lambda tag=None: None),
                          grab=mock.Mock(side_effect=ToolError("no picture")))

    def test_from_the_telemetry_the_tag_or_the_country_name(self):
        self.session.telemetry.player = lambda: "EXA"
        self.assertEqual(capital.of_player(self.session), 64)
        self.session.telemetry.player = lambda: None
        self.session.started_as = "EXA"
        self.assertEqual(capital.of_player(self.session), 64)
        self.session.started_as, self.session.started_country = None, "Example Realm"
        self.assertEqual(capital.of_player(self.session), 64)

    def test_an_unknown_player_is_named_as_the_reason(self):
        with self.assertRaisesRegex(ToolError, "player's country is not known"):
            capital.of_player(self.session)

    def game(self):
        from hoi4_live.session import Session
        session = Session.__new__(Session)
        session.cfg = self.session.cfg
        session.cfg.logs_dir = self.tmp.name
        session.logs = logs.Logs(self.tmp.name)
        os.makedirs(session.cfg.saves_dir)
        session.mode, session.image_mode = "test", "none"
        session._telemetry, session._ocr = None, mock.Mock()
        session.window = mock.Mock()
        session.window.find.return_value = None
        session.park_cursor = session.check_cancel = session.sleep = session.report = session.grab = mock.Mock()
        session.started_as, session.started_country = "EXA", "Example Realm"
        session.country_via = {"EXA": "91"}
        with open(session.logs.path("game"), "w") as f:
            f.write(DAY + "\n")
        self.assertEqual(session.telemetry.player(), "GER")
        return session

    def load(self, session, date="1936.1.2.12"):
        from hoi4_live.tools import session_tools
        from hoi4_live.game import saves
        d = dict(hoi4=date, year=1936, month=1, day=int(date.split(".")[2]), hour=12)
        with mock.patch("hoi4_live.game.panels.dismiss_notices"), \
                mock.patch.object(ui, "classify", return_value=({"screen": "load_screen"}, None)), \
                mock.patch.object(menu, "pick_save_in_dialog", return_value={}), \
                mock.patch.object(menu, "press_load_button"), \
                mock.patch.object(saves.topbar, "read_date", side_effect=[{"error": "loading"}, d]), \
                mock.patch.object(saves, "time", NS(time=mock.Mock(side_effect=range(0, 60, 2)))):
            return session_tools.hoi4_load.__wrapped__(session, {"save": "chosen", "timeout_s": 30}).data

    def test_only_a_verified_load_supplies_a_player_and_capital(self):
        from pathlib import Path
        session = self.game()
        folder = Path(session.cfg.saves_dir)
        chosen = folder / "chosen.hoi4"
        text = 'HOI4txt\nplayer="EXA"\ndate="1936.1.2.12"\ncountries={\n EXA={ capital=72 }\n}\n'
        chosen.write_text(text)
        (folder / "other.hoi4").write_text(text.replace("72", "91"))
        # The next save has to be the newest one even when the clock stands still between two writes.
        for save in (chosen, folder / "other.hoi4"):
            os.utime(save, (save.stat().st_mtime - 10,) * 2)
        self.assertTrue(self.load(session)["date_matches"])
        self.assertFalse(session.country_via)
        self.assertEqual(capital.of_player(session), 72)
        moved = folder / "autosave.hoi4"
        moved.write_text(text.replace("72", "73"))
        # Between the load and now, also where the wall clock moves in steps of 16 ms (Python 3.9 on Windows).
        signature, bound = session._game_mode_save
        session._game_mode_save = signature, bound - 2
        os.utime(moved, (bound - 1,) * 2)
        self.assertEqual(capital.of_player(session), 73)
        self.assertFalse(self.load(session, "1936.1.8.12")["date_matches"])
        with self.assertRaisesRegex(ToolError, "player's country is not known"):
            capital.of_player(session)
        chosen.write_bytes(b"HOI4bin")
        self.load(session)
        with self.assertRaisesRegex(ToolError, "player's country is not known"):
            capital.of_player(session)
        with open(session.logs.path("game"), "a") as f:
            f.write(DAY.replace("GER", "EXA") + "\n")
        self.assertEqual(capital.of_player(session), 64)

    def test_failed_load_before_selection_keeps_the_running_game(self):
        session = self.game()
        with self.assertRaisesRegex(ToolError, "save not found"):
            self.load(session)
        self.assertEqual(capital.player_tag(session), "GER")

    def test_ready_screen_does_not_apply_the_requested_country(self):
        session = self.game()
        lines = NS(lines=[NS(text="START"), NS(text="Back to menu")])
        with mock.patch.object(ui, "classify", return_value=({"screen": "unknown"}, None)), \
                mock.patch.object(ui, "ocr_screen", return_value=(None, lines)), \
                mock.patch.object(ui, "click_text"), \
                mock.patch("hoi4_live.perception.topbar.read_date", return_value={"hoi4": "1936.1.2.12"}):
            menu.new_game(session, country="Example Realm")
        self.assertIsNone(capital.player_tag(session))

    def test_selected_country_uses_history_in_a_new_game(self):
        from pathlib import Path
        session = self.game()
        stale = Path(session.cfg.saves_dir) / "old.hoi4"
        stale.write_text('HOI4txt\nplayer="EXA"\ndate="1936.1.1.12"\ncountries={ EXA={ capital=91 } }\n')
        lines = NS(lines=[NS(text="Select Country"), NS(text="Other countries")])
        with mock.patch.object(ui, "classify", return_value=({"screen": "unknown"}, None)), \
                mock.patch.object(ui, "ocr_screen", return_value=(None, lines)), \
                mock.patch.object(ui, "click_text"), mock.patch.object(menu, "_wait_text"), \
                mock.patch("hoi4_live.perception.topbar.read_date", return_value={"hoi4": "1936.1.2.12"}):
            menu.new_game(session, country="Example Realm")
        self.assertEqual(capital.of_player(session), 64)


class WindowAsLargeAsTheScreenTests(unittest.TestCase):
    def test_the_problem_and_its_cure(self):
        full = {"mode": "windowed", "resolution": (1920, 1080)}
        self.assertIn("1920x1080", display_fit.problem(full, (1920, 1080)))
        self.assertIsNone(display_fit.problem(full, (2560, 1440)))
        self.assertIsNone(display_fit.problem(dict(full, mode="borderless_fullscreen"), (1920, 1080)))
        self.assertIn("Borderless", display_fit.CURE)

    def test_the_doctor_asks_for_borderless_and_the_launch_warns(self):
        facts = {"system": "windows", "server": {"installed": True}, "screen": (1920, 1080),
                 "display": {"mode": "windowed", "resolution": (1920, 1080), "gui_scale": 1.0}}
        fix = [i for i in doctor.check_display(facts) if i["status"] == doctor.FIX]
        self.assertEqual([i["fix"] for i in fix], [display_fit.CURE])
        with mock.patch.object(display_fit, "screen_size", return_value=(1920, 1080)), \
                mock.patch.object(doctor, "read_display", return_value=facts["display"]):
            self.assertIn("Display mode: Borderless", display_fit.warning("anywhere"))

    @unittest.skipUnless(sys.platform == "win32", "Windows capture backend")
    def test_capture_moves_the_title_bar_off_the_screen_or_names_the_cure(self):
        from hoi4_live.platform import windows_capture
        window = mock.Mock(pin=True)
        capturer = windows_capture.Capturer(window)
        frame = NS(returncode=0, stdout=bytes(1920 * 1080 * 4), stderr=b"")
        with mock.patch.object(windows_capture.win32, "monitor_of", return_value=(0, (0, 0, 1920, 1080))), \
                mock.patch.object(windows_capture.win32, "client_rect") as client, \
                mock.patch.object(windows_capture.subprocess, "run", return_value=frame):
            client.side_effect = [(1, 31, 1920, 1080), (0, 0, 1920, 1080)]
            self.assertEqual(capturer._ddagrab(1).shape, (1080, 1920, 3))
            window.pin_client.assert_called_once_with()
            client.side_effect = [(1, 31, 1920, 1080)] * 2
            with self.assertRaisesRegex(ToolError, "Display mode: Borderless"):
                capturer._ddagrab(1)


if __name__ == "__main__":
    unittest.main()
