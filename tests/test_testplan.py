"""Test plans (hoi4_live/testplan): the mod index, validation, the derived exploration list, the runner against a
fake server, crash handling, the report and the CLI. Fixtures: tests/fixtures/testplan (an invented mod)."""

import needs  # noqa: E402  (tests that need cv2 skip without it)
import json
import os
import shutil
import tempfile
import unittest

from hoi4_live.testplan import clausewitz as cw
from hoi4_live.testplan import modindex
from hoi4_live.testplan.report import set_verdict
from hoi4_live.testplan.runner import Runner, clean_loc
from hoi4_live.testplan.validate import derive, validate_plan

HERE = os.path.join(os.path.dirname(__file__), "fixtures", "testplan")
MOD = os.path.join(HERE, "mod", "plan_sample")
GAME = os.path.join(HERE, "game")
NATIVE_TOOLS = ["hoi4_console", "hoi4_eval_effect", "hoi4_fire_event", "hoi4_event_choose", "hoi4_events",
                "hoi4_check_trigger", "hoi4_logs", "hoi4_screenshot", "hoi4_economy", "hoi4_overview", "hoi4_time",
                "hoi4_map_mode"]
MAP_SCHEMA = {"hoi4_map_mode": {"name": "hoi4_map_mode", "inputSchema": {"properties": {
    "mode": {"enum": ["political", "air", "supply"]}}}}}


def load_plan():
    with open(os.path.join(HERE, "plan.json"), encoding="utf-8") as f:
        return json.load(f)


class FakeNative:
    """A stand-in for the native server: events from the fixture's files, the flag and PP as state, log lines kept
    per mark, pls.2's title shown as its raw key (no loc), an error line naming the mod when pls.2.a is chosen."""

    def __init__(self, idx, shot, crash_on_mode=None):
        self.idx, self.shot, self.crash_on_mode = idx, shot, crash_on_mode
        self.flags, self.pp, self.open, self.log, self.marks = set(), 100 * 100000, [], [], {"session": 0}
        self.dead = False
        self.calls = []

    def show(self, eid):
        ev = self.idx.events[eid]
        loc = self.idx.loc["english"]
        t = loc.get(ev["title"], {}).get("value", ev["title"])
        return {"event": eid, "title": t, "answerable": True,
                "options": [loc.get(o["name"], {}).get("value", o["name"]) for o in ev["options"]]}

    def __call__(self, tool, args):
        self.calls.append((tool, args))
        if self.dead:
            return {"ok": False, "body": {}, "text": "game_exited: the game process is gone"}
        if tool == "hoi4_logs":
            if "set_mark" in args:
                self.marks[args["set_mark"]] = len(self.log)
                return {"ok": True, "body": {"mark": args["set_mark"]}, "text": "mark"}
            if "tail" in args:
                return {"ok": True, "body": {"lines": [{"line": "tail line", "count": 1}]}, "text": "tail"}
            if args.get("log") == "system_debug":
                return {"ok": True, "body": {"lines": [{"line": "[x][y]: interface/pls.gui(line 9): Object "
                                                                "\"pls_icon\" has illegal position with x: 500",
                                                        "count": 1}]}, "text": ""}
            start = self.marks.get(args.get("since", "session"), 0)
            return {"ok": True, "body": {"lines": [{"line": x, "count": 1} for x in self.log[start:]]}, "text": ""}
        if tool == "hoi4_fire_event":
            self.open.append(args["event"])
            return {"ok": True, "body": {"events_open": {"events": [self.show(e) for e in self.open]}}, "text": "fired"}
        if tool == "hoi4_events":
            return {"ok": True, "body": {"events": [self.show(e) for e in self.open]}, "text": ""}
        if tool == "hoi4_event_choose":
            eid = args["event"]
            if eid not in self.open:
                return {"ok": False, "body": {}, "text": "event_not_open"}
            ev = self.idx.events[eid]
            opt = args["option"]
            i = opt if isinstance(opt, int) else next(n for n, o in enumerate(ev["options"])
                                                      if o["name"].endswith("." + opt) or o["name"] == opt)
            self.open.remove(eid)
            if eid == "pls.1" and i == 0:
                self.flags.add("pls_rearm_chosen")
                self.pp += 50 * 100000
            if eid == "pls.1" and i == 1:
                self.open.append("pls.2")
            if eid == "pls.2":
                self.log.append("[12:00:00][1936.01.02.12]: events/pls_events.txt:34: Unknown event pls.9")
            return {"ok": True, "body": {"chosen": i}, "text": "chosen"}
        if tool == "hoi4_eval_effect":
            if args["effect"].startswith("clr_country_flag"):
                self.flags.discard(args["effect"].split("=")[1].strip())
            return {"ok": True, "body": {}, "text": "ok"}
        if tool == "hoi4_check_trigger":
            t = args["trigger"]
            res = (t.split("=")[1].strip().rstrip("}").strip() in self.flags) if "has_country_flag" in t else \
                (False if t.startswith("is_debug") else True)
            return {"ok": True, "body": {"check": {"result": res, "unmet": [] if res else [{"condition": t}]}},
                    "text": str(res)}
        if tool == "hoi4_economy":
            return {"ok": True, "body": {"political_power": {"raw_signed": self.pp}}, "text": ""}
        if tool == "hoi4_screenshot":
            return {"ok": True, "body": {"file": self.shot}, "text": "shot"}
        if tool == "hoi4_map_mode":
            if args["mode"] == self.crash_on_mode:
                self.dead = True
                return {"ok": False, "body": {}, "text": "socket closed"}
            return {"ok": True, "body": {"mode": args["mode"]}, "text": "ok"}
        if tool in ("hoi4_overview", "hoi4_time"):
            return {"ok": True, "body": {"paused": True}, "text": "ok"}
        return {"ok": False, "body": {}, "text": f"unknown tool {tool}"}


class TestSchemaCopies(unittest.TestCase):
    def test_the_native_crate_keeps_the_same_schema(self):
        """native/ is built on its own (the macOS 1.20 variant copies only native/), so it keeps a copy of the
        schema; both servers must read the same one."""
        root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
        with open(os.path.join(root, "hoi4_live", "testplan", "test_plan.schema.json"), "rb") as f:
            py = f.read()
        with open(os.path.join(root, "native", "src", "testplan", "test_plan.schema.json"), "rb") as f:
            native = f.read()
        self.assertEqual(py, native)


class TestReader(unittest.TestCase):
    def test_lines_and_blocks(self):
        nodes = cw.parse('a = 1\n# c\nb = { c = "x y" d > 2 }\ne = { f g }\n')
        self.assertEqual([(n.key, n.line) for n in nodes], [("a", 1), ("b", 3), ("e", 4)])
        self.assertEqual(cw.to_text(nodes[1].value), 'c = "x y" d > 2')
        self.assertEqual([n.key for n in nodes[2].value], ["f", "g"])

    def test_broken_file_does_not_raise(self):
        self.assertEqual(cw.parse("a = { b = 1")[0].value[0].value, "1")


class TestIndex(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.idx = modindex.build(MOD, GAME)

    def test_what_the_files_define(self):
        i = self.idx
        self.assertEqual([o["name"] for o in i.events["pls.1"]["options"]], ["pls.1.a", "pls.1.b"])
        self.assertTrue(i.events["pls.1"]["in_mod"])
        self.assertFalse(i.events["van.1"]["in_mod"])
        self.assertEqual(i.events["pls.1"]["line"], 4)
        self.assertEqual(i.focuses["PLS_rearm_more"]["prerequisites"], ["PLS_rearm"])
        self.assertEqual(i.focuses["PLS_peace"]["mutually_exclusive"], ["PLS_rearm"])
        self.assertEqual(i.focuses["PLS_rearm"]["available"], "has_country_flag = pls_rearm_chosen")
        self.assertFalse(i.sprites["GFX_pls_rearm_icon"]["texture_exists"])
        self.assertTrue(i.sprites["GFX_report_event_generic"]["texture_exists"])
        self.assertIn("pls_window", i.windows)
        self.assertEqual(i.gui_texts["pls_window_title"][0]["element"], "pls_window_title")
        self.assertEqual(i.mod_langs, {"english"})
        self.assertEqual(i.loc_value("pls.1.t"), "The Rearmament Debate")
        self.assertIn({"from_kind": "event", "from_id": "pls.2", "event": "pls.9", "file": "events/pls_events.txt",
                       "line": 31, "in_mod": True}, i.event_calls)
        self.assertIn("pls_rearm_chosen", i.flags_set)
        self.assertIn("pls_peace_vote", i.flags_read)


class TestValidation(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.idx = modindex.build(MOD, GAME)

    def test_sample_plan_is_valid_and_names_what_it_cannot_cover(self):
        res, plan = validate_plan(load_plan(), self.idx, NATIVE_TOOLS)
        self.assertTrue(res["ok"], res)
        self.assertEqual(res["server"], "native")
        self.assertEqual(res["refused"], [])
        self.assertIn("launch mode normal", res["not_covered"][0]["item"])

    def test_unknown_ids_and_bad_steps_are_refused_up_front(self):
        p = load_plan()
        p["changed"]["events"].append("pls.77")
        p["claims"].append({"id": "C5", "says": "x", "act": [{"days": 5}], "expect": [{"trigger": "always = yes"}]})
        p["claims"].append({"id": "C6", "says": "x", "act": [{"console": ["set_var x = $y$"]}],
                            "expect": [{"trigger": "always = yes"}]})
        p["claims"].append({"id": "C7", "says": "x", "act": [{"choose": {"event": "pls.1", "option": "z"}}],
                            "expect": [{"trigger": "always = yes"}]})
        p["claims"].append({"id": "C8", "says": "x", "expect": [{"screenshot": {"panel": "pls_window"},
                                                                 "look_for": "title"}]})
        res, _ = validate_plan(p, self.idx, NATIVE_TOOLS)
        self.assertFalse(res["ok"])
        self.assertEqual(res["changed_missing"][0]["id"], "pls.77")
        refused = {r["claim"]: r["code"] for r in res["refused"]}
        self.assertEqual(refused, {"C5": "not_built", "C6": "untypable", "C8": "not_built"})
        res_py, _ = validate_plan(p, self.idx, NATIVE_TOOLS + ["hoi4_popups"], "python")
        self.assertEqual({r["claim"]: r["code"] for r in res_py["refused"]}["C7"], "unknown_option")

    def test_a_missing_tool_refuses_the_claim(self):
        res, _ = validate_plan(load_plan(), self.idx, [t for t in NATIVE_TOOLS if t != "hoi4_check_trigger"])
        self.assertEqual([(r["claim"], r["code"]) for r in res["refused"]], [("C2", "tool_missing")])

    def test_schema_errors(self):
        res, plan = validate_plan({"format": "hoi4-test-plan/1", "id": "x", "claims": [{"id": "C1"}]})
        self.assertFalse(res["ok"])
        self.assertIsNone(plan)

    def test_derived_list_follows_the_files(self):
        _, plan = validate_plan(load_plan(), self.idx, NATIVE_TOOLS)
        items, cut = derive(plan, self.idx)
        about = {(i["kind"], i["about"]) for i in items}
        for want in [("event_option", "pls.1 option 1"), ("event_option", "pls.1 option 2"),
                     ("event_option", "pls.2 option 1"), ("unknown_event_call", "pls.9"),
                     ("loc", "PLS_peace_desc"), ("loc", "PLS_rearm_more"), ("trigger_fact", "focus PLS_rearm available"),
                     ("sprite", "GFX_pls_missing_picture"), ("flag", "pls_rearm_chosen"), ("sweep", "map_modes")]:
            self.assertIn(want, about)
        self.assertEqual(len([i for i in items if (i["kind"], i["about"]) == ("loc", "pls.1.t")]), 1)
        self.assertEqual(cut, [])
        plan["explore"]["depth"] = 0
        items0, _ = derive(plan, self.idx)
        self.assertNotIn(("event_option", "pls.2 option 1"), {(i["kind"], i["about"]) for i in items0})
        plan["explore"]["max_items"] = 1
        _, cut = derive(plan, self.idx)
        self.assertTrue(cut and all("cap" in c["reason"] for c in cut))


class TestRunner(unittest.TestCase):
    def setUp(self):
        self.idx = modindex.build(MOD, GAME)
        self.tmp = tempfile.mkdtemp()
        self.shot = os.path.join(self.tmp, "shot.png")
        with open(self.shot, "wb") as f:
            f.write(b"\x89PNG fake")
        self.clock = [0.0]

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def now(self):
        self.clock[0] += 0.1
        return self.clock[0]

    def run_plan(self, plan, fake):
        out = os.path.join(self.tmp, "out")
        return Runner(fake, self.idx, plan, out, NATIVE_TOOLS, now=self.now,
                      sleep=lambda s: self.clock.__setitem__(0, self.clock[0] + s), tool_schemas=MAP_SCHEMA).run(), out

    def test_sample_plan_end_to_end(self):
        fake = FakeNative(self.idx, self.shot)
        rep, out = self.run_plan(load_plan(), fake)
        verdicts = {c["id"]: c["verdict"] for c in rep["claims"]}
        self.assertEqual(verdicts, {"C1": "PASS", "C2": "PASS", "C3": "PASS", "C4": "PENDING_LOOK"})
        self.assertEqual(rep["game"]["mode"], "normal")
        kinds = {(f["kind"], f["where"].get("key") or f["where"].get("element")) for f in rep["findings"]}
        for want in [("missing_loc", "pls.2.t"), ("missing_loc", "PLS_peace_desc"),
                     ("missing_sprite", "GFX_pls_missing_picture"), ("unknown_id", "pls.9"),
                     ("missing_texture", "GFX_pls_rearm_icon"), ("loc_format", "pls.1.d"),
                     ("raw_loc_key", "pls.2.t"), ("flag_never_set", "pls_peace_vote"),
                     ("illegal_position", "pls_icon")]:
            self.assertIn(want, kinds)
        err = [f for f in rep["findings"] if f["kind"] == "error_log_line"]
        self.assertEqual(len(err), 1)
        self.assertEqual(err[0]["count"], 1)
        self.assertEqual(err[0]["where"]["file"], "events/pls_events.txt")
        self.assertTrue(err[0]["repro"])
        for f in rep["findings"]:
            self.assertTrue(f["where"].get("file") or f["evidence"], f)
        nc = " ".join(n["item"] for n in rep["not_covered"])
        for want in ("launch mode normal", "topbar_windows", "old_save"):
            self.assertIn(want, nc)
        self.assertEqual(rep["exploration"]["covered"], rep["exploration"]["derived"] - 2)  # topbar_windows, old_save
        self.assertEqual(rep["verdict"], "PENDING_LOOK")      # every claim passed but C4 waits for the agent's look
        with open(os.path.join(out, "report.md"), encoding="utf-8") as f:
            md = f.read()
        self.assertIn("## Not covered", md)
        self.assertTrue(os.path.exists(os.path.join(out, "screens", "001_C4_screenshot.png")))
        modes = [a["mode"] for t, a in fake.calls if t == "hoi4_map_mode"]
        self.assertEqual(modes, ["political", "air", "supply", "political"])
        self.assertEqual(sum(1 for t, a in fake.calls if t == "hoi4_time"), 2)

    def test_same_report_as_the_native_runner(self):
        """The native runner (native/src/testplan, test same_report_as_the_python_runner) must write this same
        report for this plan and fake game. HOI4_TESTPLAN_WRITE_GOLDEN=1 rewrites the file from Python."""
        fake = FakeNative(self.idx, self.shot)
        rep, _ = self.run_plan(load_plan(), fake)

        def norm(v):
            if isinstance(v, dict):
                return {k: norm(x) for k, x in v.items() if k not in ("written", "seconds", "paths")}
            if isinstance(v, list):
                return [norm(x) for x in v]
            if isinstance(v, (int, float)) and not isinstance(v, bool):
                return float(v)
            return v
        got = norm(json.loads(json.dumps({"report": rep, "calls": [[t, a] for t, a in fake.calls]}, default=str)))
        path = os.path.join(HERE, "expected_report.json")
        if os.environ.get("HOI4_TESTPLAN_WRITE_GOLDEN"):
            with open(path, "w", encoding="utf-8") as f:
                json.dump(got, f, indent=1, sort_keys=True)
                f.write("\n")
        with open(path, encoding="utf-8") as f:
            want = norm(json.load(f))
        self.assertEqual(got, want)

    def test_agent_verdict_settles_the_screenshot_claim(self):
        rep, out = self.run_plan(load_plan(), FakeNative(self.idx, self.shot))
        rep2 = set_verdict(out, "C4", 0, True, "picture shown")
        self.assertEqual(next(c["verdict"] for c in rep2["claims"] if c["id"] == "C4"), "PASS")

    def test_a_failed_blocker_stops_the_rest(self):
        plan = load_plan()
        plan["claims"][0]["expect"][0]["options"] = 3
        rep, _ = self.run_plan(plan, FakeNative(self.idx, self.shot))
        v = {c["id"]: c["verdict"] for c in rep["claims"]}
        self.assertEqual(v["C1"], "FAIL")
        self.assertEqual({v["C2"], v["C3"], v["C4"]}, {"NOT_RUN"})
        self.assertEqual(rep["stopped"], "blocker claim C1 failed")
        self.assertEqual(rep["findings"][0]["severity"], "blocker")

    def test_a_crash_is_a_blocker_with_the_crash_log_and_last_actions(self):
        fake = FakeNative(self.idx, self.shot, crash_on_mode="air")
        rep, _ = self.run_plan(load_plan(), fake)
        crash = [f for f in rep["findings"] if f["kind"] == "crash"]
        self.assertEqual(len(crash), 1)
        self.assertEqual(crash[0]["severity"], "blocker")
        self.assertIn("map mode air", crash[0]["what"])
        self.assertIn("last_actions", crash[0]["evidence"])
        self.assertIn({"tool": "hoi4_map_mode", "args": {"mode": "air"}}, crash[0]["repro"])
        self.assertTrue(rep["stopped"].startswith("crash"))

    def test_a_failed_claim_does_not_stop_the_others(self):
        plan = load_plan()
        plan["claims"][1]["expect"][1]["delta"] = 60
        rep, _ = self.run_plan(plan, FakeNative(self.idx, self.shot))
        v = {c["id"]: c["verdict"] for c in rep["claims"]}
        self.assertEqual((v["C2"], v["C3"]), ("FAIL", "PASS"))
        c2 = next(c for c in rep["claims"] if c["id"] == "C2")
        self.assertEqual(c2["checks"][1]["observed"], 50)

    def test_clean_loc(self):
        self.assertEqual(clean_loc("§YRearm§! now"), "Rearm now")
        self.assertIsNone(clean_loc("[ROOT.GetName]"))


class TestServerTool(unittest.TestCase):
    @needs.needs_cv2
    def test_registered_and_test_only(self):
        from hoi4_live.tools import registry
        t = registry.get("hoi4_test")
        self.assertIsNotNone(t)
        self.assertTrue(t.test_only)
        self.assertEqual(t.schema["properties"]["op"]["enum"], ["validate", "run", "status", "report", "verdict"])


if __name__ == "__main__":
    unittest.main()
