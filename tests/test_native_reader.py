"""A real server session with no game, desktop input or installed runtime required."""

import json
from pathlib import Path
import tempfile
import time
import unittest
from unittest.mock import Mock, patch

from helpers import make_session
from hoi4_live import __version__
from hoi4_live.errors import ToolError
from hoi4_live.platform import native_reader
from hoi4_live.platform.identity import ProcessIdentity
from hoi4_live.state import assemble
from hoi4_live.tools.dispatch import call


def overview(**changes):
    row = {"player": "GER", "country": "Germany", "speed": 2, "paused": True, "build_id": "game",
           "research_slots": 4, "date": {"year": 1936, "month": 2, "day": 9, "display_hour": 1,
                                         "raw": 60760296, "text": "1936.02.09.01"}}
    row.update(changes)
    return row


def economy():
    return dict(player="GER", build_id="game", date=overview()["date"],
                factory_trigger_count={"civilian": 37, "military": 28, "naval": 10},
                political_power={"raw_signed": 13056000, "raw_units_per_point": 100000},
                stability=0.81, war_support=0.36, civilian_factories_available_for_projects=22)


class NativeReaderTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.session = s = make_session(tmp.name)
        self.addCleanup(s.native_reader.close)
        s.mode = "test"
        s.owned_process_only = False
        s.platform = Mock()
        s.platform.name = "windows"
        s.window = Mock(pid=23)
        s.window.process_ids.return_value = [23]
        self.bind_game(100)
        self.reader = s.native_reader = native_reader.Reader(s, self.root)
        self.reader.binary = str(self.root / "hoi4-live-native.exe")
        self.addCleanup(self.reader.close)
        start = patch.object(native_reader, "Native")
        self.native = start.start()
        self.addCleanup(start.stop)
        self.client = self.native.return_value
        self.client.initialize.return_value = {"serverInfo": {"name": "hoi4-live-native", "version": __version__}}
        s.grab = Mock(side_effect=AssertionError("unnecessary screen capture"))
        s._telemetry = Mock(generation=1)
        s._telemetry.player.return_value = s._telemetry.snapshot.return_value = None

    def bind_game(self, created):
        identity = ProcessIdentity(23, created, r"C:\Game Files\hoi4.exe")
        self.session.platform.capture_process_identity.return_value = self.session.window.identity = identity

    def test_installed_binary_requires_matching_install_record(self):
        for system in ("windows", "linux"):
            path = self.root / "native" / ("hoi4-live-native.exe" if system == "windows" else "hoi4-live-native")
            path.parent.mkdir(exist_ok=True)
            path.touch()
            record = {"version": __version__, "native": {"version": __version__, "path": str(path),
                      "platform": system + "-x86_64", "status": "installed"}}
            for status, expected in (("installed", str(path)), ("failed", None)):
                record["native"]["status"] = status
                (self.root / "install.json").write_text(json.dumps(record), encoding="utf-8")
                self.assertEqual(native_reader.installed_binary(self.root, system), expected)
            record["native"].update(version="old", status="installed")
            (self.root / "install.json").write_text(json.dumps(record), encoding="utf-8")
            self.assertIsNone(native_reader.installed_binary(self.root, system))

    def test_clock_reuses_only_an_exact_game_and_mode(self):
        self.client.call.return_value = (False, overview())
        for _ in range(2):
            answer = call(self.session, "hoi4_time", {"action": "status"})["structuredContent"]
            self.assertEqual((answer["source"], answer["speed"], answer["running"]), ("native", 3, False))
        self.native.assert_called_once()
        self.assertEqual(self.native.call_args.args[0][1:], ["--windows-read", "23", "100", r"C:\Game Files\hoi4.exe"])
        self.bind_game(101)
        self.reader.read("hoi4_overview")
        self.client.close.assert_called_once()
        self.session.mode = "play"
        self.reader.read("hoi4_overview")
        self.assertEqual(self.native.call_count, 3)
        self.session.window.process_ids.return_value = [23, 45]
        with self.assertRaisesRegex(ToolError, "one Hearts"):
            self.reader.read("hoi4_overview")
        self.assertEqual(self.client.call.call_count, 4)

    def test_completed_membership_joins_all_pages_in_one_tool_call(self):
        for query, tool, field in (("research", "hoi4_research", "researched"),
                                   ("focus", "hoi4_focus_completed", "completed")):
            with self.subTest(query=query):
                ids = [f"entry{i:03}" for i in range(121)]
                rows = [{"id": key} for key in ids] if query == "research" else ids
                base = {"date": overview()["date"], "build_id": "game", field + "_count": len(rows)}
                first = dict(base, offset=0, next_offset=100, **{field: rows[:100]})
                last = dict(base, offset=100, next_offset=None, **{field: rows[100:]})
                self.client.call.side_effect = [(False, first), (False, last)]
                data = call(self.session, "hoi4_memory", {"query": query})["structuredContent"]
                self.assertEqual(data[field], rows)
                self.assertIsNone(data["next_offset"])
                self.assertEqual(self.client.call.call_args.args, (tool, {"offset": 100}))

    def test_completed_membership_rejects_mixed_or_incomplete_pages(self):
        base = dict(date=overview()["date"], build_id="game", researched_count=2)
        first = dict(base, offset=0, next_offset=1, researched=[{"id": "a"}])
        last = dict(base, offset=1, next_offset=None, researched=[{"id": "b"}])
        for change in ({"date": {"raw": 60760297}}, {"build_id": "other"}, {"researched_count": 3},
                       {"next_offset": 1}, {"offset": 2}, {"researched": []}, {"researched": [{"id": "a"}]}):
            with self.subTest(change=change):
                self.client.call.side_effect = [(False, first), (False, dict(last, **change))]
                result = call(self.session, "hoi4_memory", {"query": "research"})
                self.assertTrue(result["isError"])
                self.assertEqual(result["structuredContent"]["error"], "torn_read")
                self.assertNotIn("researched", result["structuredContent"])

    def test_completed_membership_rejects_a_replaced_process_in_the_same_game_hour(self):
        def replaced(tool, args, **kwargs):
            offset = args.get("offset", 0)
            if not offset:
                self.bind_game(101)
            return False, dict(date=overview()["date"], build_id="game", offset=offset,
                               next_offset=None if offset else 1, completed_count=2, completed=[str(offset)])

        self.client.call.side_effect = replaced
        result = call(self.session, "hoi4_memory", {"query": "focus"})
        self.assertTrue(result["isError"])
        self.assertEqual(result["structuredContent"]["error"], "torn_read")

    def test_refused_build_falls_back_on_screen_but_never_in_direct_reads(self):
        self.client.call.return_value = True, {"error": {"code": "unsupported_build", "message": "Unknown executable"}}
        self.session.grab = Mock()
        with patch("hoi4_live.game.timectl.probe_running", return_value=(False, {"text": "Jan", "hoi4": "1936.1.1.12"}, {})), \
                patch("hoi4_live.perception.topbar.speed_level", return_value=2):
            data = call(self.session, "hoi4_time", {"action": "status"})["structuredContent"]
        self.assertEqual((data["source"], data["native_note"]), ("screen", "Unknown executable"))
        reply = call(self.session, "hoi4_memory", {"query": "overview"})
        self.assertTrue(reply["isError"])
        self.assertEqual(reply["structuredContent"]["error"], "unsupported_build")
        self.client.call.assert_called_once()
        self.bind_game(101)
        self.client.call.return_value = False, overview()
        self.assertEqual(self.reader.read("hoi4_overview")["player"], "GER")

    def test_dead_owned_launch_does_not_block_a_single_new_player_window(self):
        s = self.session
        s.launched_identity = ProcessIdentity(42, 17, "old.exe")
        s.launched_pid = 42
        s.platform.pid_alive.return_value = False
        self.client.call.return_value = False, overview()
        self.assertEqual(self.reader.read("hoi4_overview")["player"], "GER")
        self.assertEqual(self.native.call_args.args[0][2], "23")
        s.owned_process_only = True
        with self.assertRaisesRegex(ToolError, "does not belong"):
            self.reader.read("hoi4_overview")

    def test_same_client_recovers_from_menu_and_changed_campaign(self):
        self.client.call.side_effect = [(True, {"error": {"code": "no_session", "message": "Menu"}}),
                                        (False, overview()),
                                        (True, {"error": {"code": "single_player_required", "message": "Changed"}}),
                                        (False, overview(player="FRA"))]
        with self.assertRaises(ToolError):
            self.reader.read("hoi4_overview")
        for expected in ("GER", "FRA"):
            self.assertEqual(self.reader.read("hoi4_overview")["player"], expected)
        self.assertEqual(self.native.call_count, 3)

    def test_new_reader_must_also_prove_single_player_and_never_loops(self):
        refusal = True, {"error": {"code": "single_player_required", "message": "Multiplayer"}}
        self.client.call.side_effect = [(False, overview()), refusal, refusal]
        self.reader.read("hoi4_overview")
        with self.assertRaisesRegex(ToolError, "Multiplayer"):
            self.reader.read("hoi4_overview")
        self.assertEqual(self.native.call_count, 2)
        self.assertEqual(self.client.call.call_count, 3)

    def test_snapshot_omits_changed_hour_country_process_and_build(self):
        for correction in ({"date": {"raw": 60760297}}, {"player": "FRA"}, {"build_id": "other"}):
            self.client.call.side_effect = [(False, overview()), (False, dict(economy(), **correction)),
                                            (False, dict(overview(), count=30))]
            data = self.session.memory_snapshot()
            self.assertNotIn("factories", data["country"])
            self.assertEqual(data["country"]["division_count"], 30)

        def during_restart(name, args, timeout):
            if name == "hoi4_overview":
                self.bind_game(102)
                return False, overview()
            return False, economy()

        self.client.call.side_effect = during_restart
        data = native_reader.player_snapshot(self.session, divisions=False)
        self.assertNotIn("factories", data["country"])

    def test_player_fields_keep_source_and_do_not_override_explicit_save_or_another_tag(self):
        self.session._telemetry.snapshot.return_value = {"day": {"civ": 35, "civ_free": 6, "pp": 90},
                                                         "wall": time.time(), "date": "1936.2.8.1"}
        self.client.call.side_effect = [(False, overview()), (False, economy()), (False, dict(overview(), count=30))]
        data = assemble.collect(self.session, sections=("overview", "economy", "military"), save="none")
        self.assertEqual(data["tag"], "GER")
        self.assertEqual(data["overview"]["political_power"], 130.56)
        self.assertEqual(data["military"]["divisions"], 30)
        self.assertEqual(data["economy"]["factories"]["civilian"], 37)
        self.assertEqual(data["economy"]["factories"]["civilian_free"], 6)
        self.assertIn("factories.civilian_free", data["economy"]["_sources"]["telemetry"]["fields"])
        self.assertNotIn("civilian_free", data["_raw"]["native"]["country"]["factories"])
        self.client.call.side_effect = [(False, overview()), (False, economy())]
        foreign = assemble.collect(self.session, tag="FRA", sections=("economy",), save="none")
        self.assertNotIn("native", foreign["sources"])
        with patch.object(assemble, "find_save", side_effect=ToolError("missing")):
            named = assemble.collect(self.session, tag="GER", sections=("economy",), save="my_game")
        self.assertNotIn("native", named["sources"])

    def test_test_only_reads_cannot_escape_play(self):
        self.session.mode = "play"
        for name in ("hoi4_flags", "hoi4_factories"):
            result = call(self.session, name, {})
            self.assertTrue(result["isError"])
            self.assertNotEqual(result["structuredContent"]["error"], "internal")
        self.native.assert_not_called()
        self.session.mode = "test"
        def world(*args, **kwargs):
            return False, {"countries": [{"tag": "BBB", "owned": {"military": 2}},
                                          {"tag": "AAA", "owned": {"military": 3}}]}
        self.client.call.side_effect = world
        result = call(self.session, "hoi4_factories", {"limit": 1})["structuredContent"]
        self.assertEqual(result["countries"], [{"tag": "AAA", "owned": {"military": 3}}])
        one = call(self.session, "hoi4_factories", {"country": "bbb"})["structuredContent"]
        self.assertEqual(one["countries"], [{"tag": "BBB", "owned": {"military": 2}}])
        absent = call(self.session, "hoi4_factories", {"country": "ZZZ"})["structuredContent"]
        self.assertFalse(absent["owns_states"])
        self.client.call.side_effect = None
        self.client.call.return_value = False, {"countries": [], "visibility": {"countries_hidden": 1}}
        self.assertTrue(call(self.session, "hoi4_factories", {})["isError"])

    def test_broken_process_and_invalid_calendar_never_supply_a_date(self):
        self.client.call.side_effect = BrokenPipeError()
        with self.assertRaises(ToolError):
            self.reader.read("hoi4_overview")
        self.client.close.assert_called_once()
        bad = overview()
        bad["date"]["day"] = 29
        with self.assertRaises(ToolError):
            native_reader.clock(bad)

    def test_multiplayer_or_unknown_mode_fails_closed_even_after_a_valid_sample(self):
        error = True, {"error": {"code": "single_player_required", "message": "Single player only"}}
        self.client.call.side_effect = [error, (False, overview()), error, error, error]
        with patch("hoi4_live.game.timectl.probe_running") as screen:
            reply = call(self.session, "hoi4_time", {"action": "status"})
            self.assertEqual(reply["structuredContent"]["error"], "single_player_required")
            screen.assert_not_called()
        with self.assertRaisesRegex(ToolError, "Single player"):
            self.session.memory_snapshot()
        with self.assertRaisesRegex(ToolError, "Single player"):
            assemble.collect(self.session, save="none")
