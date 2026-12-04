"""Testing mode through the hoi4-live-play proxy (play/testing.py): no game, no runtime, every effect faked."""

import io
import json
import os
import tempfile
import unittest

from hoi4_live.play import proxy, runs, testing

TOOLS = [
    {"name": "hoi4_input_lease", "inputSchema": {"type": "object", "properties": {"op": {}, "lease_token": {}}}},
    {"name": "hoi4_overview", "inputSchema": {"type": "object", "properties": {}}},
    {"name": "hoi4_console", "inputSchema": {"type": "object", "properties": {
        "commands": {}, "lease_token": {}, "request_id": {}}, "required": ["lease_token", "request_id"]}},
    {"name": "hoi4_screenshot", "inputSchema": {"type": "object", "properties": {"panel": {}}}},
]
IMAGE = {"type": "image", "data": "iVBORw0KGgo=", "mimeType": "image/png"}


class FakeNative:
    def __init__(self, alive=True):
        self._alive = alive
        self.calls = []
        self.closed = False

    def initialize(self):
        return {}

    def tools(self):
        return TOOLS

    def alive(self):
        return self._alive and not self.closed

    def call(self, name, args, timeout=None):
        self.calls.append((name, args))
        if name == "hoi4_input_lease" and args.get("op") == "acquire":
            return False, {"lease_token": "tok"}
        return False, {}

    def rpc(self, method, params, timeout=None):
        name, args = params["name"], params["arguments"]
        self.calls.append((name, args))
        content = [{"type": "text", "text": json.dumps({"tool": name, "args": args})}]
        if name == "hoi4_screenshot":
            content.append(IMAGE)
        return {"content": content, "isError": False}

    def close(self):
        self.closed = True


class TestingSessionTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.prefix = self.tmp.name
        self.user = os.path.join(self.prefix, "user")
        os.makedirs(os.path.join(self.user, "logs"))
        with open(os.path.join(self.user, "logs", "exceptions.log"), "w") as f:
            f.write("line 1\nassert failed in map.cpp\n")
        self.binary = os.path.join(self.prefix, "native-bin")
        open(self.binary, "w").close()
        self.pids = [4242]
        self.live = {4242}
        self.natives = []
        self.attached = []

        def factory(_binary, run):
            native = FakeNative()
            self.natives.append(native)
            return native

        def attacher(_binary, pid, run):
            self.attached.append((pid, run))
            return True, "attached"

        self.session = testing.TestingSession(
            self.prefix, self.binary, "/game/hoi4", self.user, finder=lambda _exe: list(self.pids),
            attacher=attacher, factory=factory, alive=lambda pid: pid in self.live, clock=lambda: 1000.0)

    def tearDown(self):
        self.tmp.cleanup()

    def body(self, result):
        return json.loads(result["content"][0]["text"])

    def test_no_game_answers_the_step(self):
        self.pids = []
        out = self.session.call("hoi4_overview", {})
        self.assertTrue(out["isError"])
        self.assertEqual(self.body(out)["error"]["code"], "no_game")
        self.assertEqual(self.attached, [])

    def test_attaches_once_with_no_plan_and_passes_images_through(self):
        out = self.session.call("hoi4_screenshot", {"panel": "console"})
        self.assertFalse(out["isError"])
        self.assertIn(IMAGE, out["content"])
        self.session.call("hoi4_overview", {})
        self.assertEqual(len(self.attached), 1)
        run = self.attached[0][1]
        self.assertFalse(os.path.exists(os.path.join(run, "plan.json")))
        self.assertEqual(runs.read_json(os.path.join(run, "testing.json"))["kind"], "testing")

    def test_lease_and_request_id_added_to_actions_only(self):
        self.session.call("hoi4_console", {"commands": ["tag"]})
        self.session.call("hoi4_overview", {})
        sent = dict((n, a) for n, a in self.natives[0].calls if n in ("hoi4_console", "hoi4_overview"))
        self.assertEqual(sent["hoi4_console"]["lease_token"], "tok")
        self.assertTrue(sent["hoi4_console"]["request_id"])
        self.assertNotIn("lease_token", sent["hoi4_overview"])

    def test_game_gone_is_one_finding_with_last_actions_and_crash_log_then_reattach(self):
        self.session.call("hoi4_console", {"commands": ["tag"]})
        self.live = set()
        out = self.session.call("hoi4_overview", {})
        finding = self.body(out)["error"]["finding"]
        self.assertEqual(self.body(out)["error"]["code"], "game_exited")
        self.assertEqual(finding["last_actions"][0]["tool"], "hoi4_console")
        self.assertIn("assert failed in map.cpp", finding["logs"]["exceptions.log"])
        self.assertTrue(os.path.isfile(os.path.join(finding["run"], "game_exited.json")))
        self.assertTrue(self.natives[0].closed)
        self.pids, self.live = [5151], {5151}
        again = self.session.call("hoi4_overview", {})
        self.assertFalse(again["isError"])
        self.assertEqual([p for p, _ in self.attached], [4242, 5151])

    def test_batch_keeps_images_and_run_status(self):
        out = self.session.call("hoi4_batch", {"calls": [["hoi4_overview", {}], ["hoi4_screenshot", {}]]})
        self.assertFalse(out["isError"])
        self.assertEqual(len(self.body(out)["results"]), 2)
        self.assertIn(IMAGE, out["content"])
        status = self.body(self.session.call("hoi4_run", {"op": "status"}))
        self.assertEqual((status["mode"], status["state"]), ("testing", "serving"))

    def test_proxy_routes_to_testing_without_a_campaign(self):
        p = proxy.Proxy(self.prefix, connect=lambda _p: None, catalogue=lambda _p: [], testing=self.session)
        out = p.call("hoi4_screenshot", {})
        self.assertIn(IMAGE, out["content"])
        self.assertIn("hoi4_console", [t["name"] for t in p.tools()])


class LaunchTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.prefix = self.tmp.name
        self.user = os.path.join(self.prefix, "user")
        os.makedirs(self.user)
        with open(os.path.join(self.user, "settings.txt"), "w") as f:
            f.write("before")
        self.exe = os.path.join(self.prefix, "hoi4")
        open(self.exe, "w").close()

    def tearDown(self):
        self.tmp.cleanup()

    def test_refuses_while_steam_runs_and_never_starts_anything(self):
        started = []
        code = testing.launch_for_testing(self.prefix, self.exe, self.user, io.StringIO(), system="macos",
                                          processes=[(1, 501, "/Applications/Steam.app/Contents/MacOS/steam_osx")],
                                          popen=lambda *a, **k: started.append(a), finder=lambda _e: [])
        self.assertEqual(code, 3)
        self.assertEqual(started, [])

    def test_starts_with_debug_owns_the_process_and_puts_settings_back(self):
        user = self.user

        class Process:
            pid = 777

            def wait(self):
                with open(os.path.join(user, "settings.txt"), "w") as f:
                    f.write("changed by the game")
                return 0

        seen = {}

        def popen(args, **kw):
            seen["args"] = args
            return Process()

        out = io.StringIO()
        code = testing.launch_for_testing(self.prefix, self.exe, self.user, out, extra=["-start_tag=GER"],
                                          system="macos", processes=[], popen=popen, finder=lambda _e: [])
        self.assertEqual(code, 0)
        self.assertEqual(seen["args"], [self.exe, "-debug", "-start_tag=GER"])
        with open(os.path.join(self.user, "settings.txt")) as f:
            self.assertEqual(f.read(), "before")
        self.assertIn("settings.txt", out.getvalue())

    def test_a_running_game_needs_no_launch(self):
        code = testing.launch_for_testing(self.prefix, self.exe, self.user, io.StringIO(), system="macos",
                                          processes=[], popen=None, finder=lambda _e: [99])
        self.assertEqual(code, 0)


if __name__ == "__main__":
    unittest.main()


class SweepTest(unittest.TestCase):
    def run_sweep(self, crash_after=None):
        from hoi4_live.play import sweep
        tools = [{"name": n} for n in ("hoi4_screenshot", "hoi4_ui_text", "hoi4_logs", "hoi4_ui_act",
                                       "hoi4_ui_inspect")]
        tools.append({"name": "hoi4_map_mode", "inputSchema": {"properties": {"mode": {"enum": ["political",
                                                                                             "supply"]}}}})
        sent = []
        alive = {"v": True}

        def call(name, args):
            sent.append((name, args))
            if crash_after and len(sent) >= crash_after:
                alive["v"] = False
            body = {}
            if name == "hoi4_ui_inspect":
                body = {"windows": [{"window": "topbar", "widgets": [
                    {"id": "topbar/trade_button", "kind": "button", "at": [1, 1, 5, 5]},
                    {"id": "topbar/grey", "kind": "button", "at": [1, 1, 5, 5], "enabled": False},
                    {"id": "topbar/label", "kind": "text", "at": [1, 1, 5, 5]}]}]}
            if name == "hoi4_ui_act":
                body = {"changed": {"windows_opened": ["trade"]}}
            if name == "hoi4_ui_text":
                body = {"findings": [{"kind": "unresolved_variable", "found": "$X$"}]}
            if name == "hoi4_screenshot":
                body = {"file": "/run/screenshots/1.png"}
            return {"content": [{"type": "text", "text": json.dumps(body)}], "isError": False}

        body, _ = sweep.sweep(call, tools, {}, lambda: alive["v"], sleep=lambda _s: None)
        return body, sent

    def test_every_mode_and_enabled_topbar_button_with_a_look_each(self):
        body, sent = self.run_sweep()
        self.assertEqual([s["step"] for s in body["steps"]], ["map_political", "map_supply", "topbar_trade_button"])
        self.assertEqual(body["steps"][2]["opened"], ["trade"])
        self.assertTrue(body["steps"][2]["closed_again"])
        self.assertIn(("hoi4_screenshot", {"name": "topbar_trade_button", "panel": "trade"}), sent)
        self.assertEqual(body["counts"]["findings"], 3)

    def test_a_crash_stops_the_sweep_at_its_step(self):
        body, _ = self.run_sweep(crash_after=3)
        self.assertEqual(body["stopped"], {"stopped": "game_exited", "at_step": "map_political"})
        self.assertEqual(len(body["steps"]), 1)


class UiStaticTest(unittest.TestCase):
    def test_candidates_from_files_only(self):
        from hoi4_live import ui_static
        with tempfile.TemporaryDirectory() as tmp:
            game, mod = os.path.join(tmp, "game"), os.path.join(tmp, "mod")

            def put(root, rel, text):
                path = os.path.join(root, rel)
                os.makedirs(os.path.dirname(path), exist_ok=True)
                with open(path, "w", encoding="utf-8") as f:
                    f.write(text)

            put(game, "interface/core.gfx", 'spriteTypes = { spriteType = { name = "GFX_base" texturefile = '
                                            '"gfx/base.dds" } }')
            put(game, "gfx/base.dds", "x")
            put(game, "localisation/english/base_l_english.yml", 'l_english:\n BASE_KEY:0 "Base"\n')
            put(mod, "interface/mine.gfx", 'spriteTypes = {\n spriteType = { name = "GFX_mine" texturefile = '
                                           '"gfx/mine.dds" }\n spriteType = { name = "GFX_mine" texturefile = '
                                           '"gfx/base.dds" }\n spriteType = { name = "GFX_lost" texturefile = "gfx/lost.dds" } }')
            put(mod, "interface/mine.gui", 'guiTypes = {\n containerWindowType = { name = "my_window"\n'
                                           ' iconType = { name = "a" spriteType = "GFX_nowhere" }\n'
                                           ' iconType = { name = "b" spriteType = "GFX_base" }\n'
                                           ' instantTextBoxType = { name = "t" text = "MY_MISSING_KEY" }\n'
                                           ' instantTextBoxType = { name = "u" text = "base_key" } } }')
            put(mod, "interface/other.gui", 'guiTypes = { containerWindowType = { name = "my_window" } }')
            put(mod, "localisation/english/mod_l_english.yml", 'l_english:\n DUP:0 "a"\n DUP:0 "b"\n')
            put(mod, "common/scripted_guis/x.txt", 'scripted_gui = { s = { window_name = "my_window_instance"\n'
                                                   ' } t = { window_name = "not_there" } }')
            out = ui_static.check(mod, game)
        self.assertEqual(out["counts"], {"duplicate_loc_key": 1, "duplicate_sprite": 1, "duplicate_window": 1,
                                         "missing_localisation": 1, "missing_texture": 1,
                                         "scripted_gui_target": 1, "undefined_sprite": 1})
        self.assertEqual(out["findings"]["undefined_sprite"][0]["sprite"], "GFX_nowhere")
        self.assertEqual(out["findings"]["missing_localisation"][0]["key"], "MY_MISSING_KEY")
        self.assertEqual(out["status"], "candidate")


class ChecksTest(unittest.TestCase):
    def test_split_and_explain_a_false_scope_block_by_its_children(self):
        from hoi4_live.play import checks
        self.assertEqual(checks.split_top('a = yes GER = { b = 1 c > 2 } "x" = y'),
                         [("a", "=", "yes"), ("GER", "=", "{ b = 1 c > 2 }"), ('"x"', "=", "y")])
        asked = []

        def call(name, args):
            asked.append(args["trigger"])
            body = {"check": {"result": False, "conditions": [{"condition": "x", "result": False}], "unmet": []}}
            return {"content": [{"type": "text", "text": json.dumps(body)}], "isError": False}

        first = {"content": [{"type": "text", "text": json.dumps({"check": {"result": False, "unmet": [
            {"condition": "any_owned_state = { is_coastal = yes state_population > 5 }", "result": False}]}})}]}
        out = json.loads(checks.explain(call, {"trigger": "t"}, first)["content"][0]["text"])
        self.assertEqual(asked, ["any_owned_state = { is_coastal = yes } any_owned_state = { state_population > 5 }"])
        self.assertEqual(out["explained"][0]["children"][0]["condition"], "x")

    def test_focus_parts_from_the_files(self):
        from hoi4_live.play import checks
        with tempfile.TemporaryDirectory() as game:
            os.makedirs(os.path.join(game, "common", "national_focus"))
            with open(os.path.join(game, "common", "national_focus", "t.txt"), "w") as f:
                f.write("focus_tree = { id = t\n focus = { id = MY_F prerequisite = { focus = A focus = B }\n"
                        " mutually_exclusive = { focus = C }\n available = { has_war = no } } }")
            asked = []

            def call(name, args):
                asked.append(args["trigger"])
                result = args["trigger"] == "has_war = no"
                return {"content": [{"type": "text", "text": json.dumps({"check": {"result": result}})}]}

            out = checks.check_focus(call, [game], "MY_F")
        self.assertEqual(asked, ["OR = { has_completed_focus = A has_completed_focus = B }",
                                 "has_completed_focus = C", "has_war = no", "has_completed_focus = MY_F"])
        self.assertFalse(out["can_take"])
        self.assertEqual(out["blocked_by"], ["prerequisite"])
