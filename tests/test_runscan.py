"""The run scan (python -m hoi4_live.observe postmortem RUN): one pass over an invented run folder gives the
refusal classes, orders per year and per game day, loops, undone pairs, re-sends with an unchanged cause and
their epoch key, steps per build, repeated reads, pauses with their maker, alert spans, event latency,
planner outcomes, states lost, and one line per fundamental. Invented records only."""
import io
import json
import os
import shutil
import tempfile
import unittest
from contextlib import redirect_stdout

from hoi4_live.observe import runscan
from hoi4_live.observe.__main__ import main as observe_main

T0 = 1_000_000.0


def jl(rows):
    return "".join(json.dumps(r) + "\n" for r in rows)


def act(t, tool, ok=True, error=None, executor=True, pb=False, pa=False, self_pause=False, ms=5):
    return "[action] " + json.dumps({"error": error, "executor": executor, "ms": ms, "ok": ok, "paused_after": pa,
                                     "paused_before": pb, "self_pause": self_pause, "tool": tool,
                                     "unix_ms": int(t * 1000)}) + "\n"


def step(t, ms, actions=()):
    return "[step] " + json.dumps({"actions": list(actions), "ms": ms, "reason": "yield",
                                   "unix_ms": int(t * 1000)}) + "\n"


def order(t, action, status, detail=None):
    return {"id": f"o{t}", "action": action, "status": status, "detail": detail, "unix_ms": int(t * 1000)}


class RunScan(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        self.run = os.path.join(self.tmp, "bed")
        os.makedirs(os.path.join(self.run, "planner"))
        # one game day per 100 s, from 1936.01.01; the clock is paused from T0+900 on
        clock = []
        for i in range(12):
            d = 1 + i
            clock.append({"unix": T0 + 100 * i, "date": f"1936.01.{d:02d}.12", "paused": i >= 9})
        clock.append({"unix": T0 + 20000, "date": "1937.01.05.12", "paused": False})
        self.w("clock.jsonl", jl(clock))
        self.w("supervisor.log", jl([{"t": T0, "event": "ready", "date": "1936.01.01.12"},
                                     {"t": T0 + 500, "event": "ready", "date": "1936.01.06.12"}]))
        rail = "construction plan cp_rail_x rail_way in 6: false route_not_controlled: no leg can be laid"
        err = []
        # segment 1: two steps of 3000 / 1000 ms; three reads of one tool in the first
        err += [act(T0 + 10, "hoi4_states"), act(T0 + 11, "hoi4_states"), act(T0 + 12, "hoi4_states"),
                act(T0 + 13, "hoi4_production_add", executor=True), "[order] {\"tool\":\"hoi4_production_add\"}\n",
                step(T0 + 14, 3000), act(T0 + 20, "hoi4_railway_build", ok=False, error="route_not_controlled"),
                step(T0 + 21, 1000, [rail])]
        # segment 2 (after the second ready): the same refusal after an alert changed, then twice in the pause
        err += [act(T0 + 600, "hoi4_railway_build", ok=False, error="route_not_controlled"),
                step(T0 + 601, 500, [rail]),
                # an order route that pauses and restores (agent), then the game pauses between two reads
                act(T0 + 650, "hoi4_design_create", pb=False, pa=True, self_pause=True, ms=2000),
                act(T0 + 651, "hoi4_states", pb=True, pa=False),
                act(T0 + 895, "hoi4_states", pb=False, pa=False),
                act(T0 + 905, "hoi4_states", pb=True, pa=True),
                act(T0 + 950, "hoi4_railway_build", ok=False, error="route_not_controlled", pb=True, pa=True),
                step(T0 + 951, 400, [rail]),
                act(T0 + 960, "hoi4_railway_build", ok=False, error="route_not_controlled", pb=True, pa=True),
                step(T0 + 961, 400, [rail]),
                act(T0 + 970, "hoi4_states", ok=False, error="process_absent", pb=True, pa=True)]
        self.w("native.stderr", "".join(err))
        ga = [order(T0 + 30, {"kind": "production_add", "equipment": "gun", "factories": 5}, "Dispatching"),
              order(T0 + 31, {"kind": "production_add", "equipment": "gun", "factories": 5}, "Verified"),
              order(T0 + 130, {"kind": "production_set", "equipment": "gun", "factories": 0}, "Dispatching"),
              order(T0 + 131, {"kind": "production_set", "equipment": "gun", "factories": 0}, "Verified")]
        for i in range(3):  # one order three times in 15 minutes: a loop
            ga.append(order(T0 + 200 + i * 60, {"kind": "army_move", "army": "A", "state_id": 7}, "Dispatching"))
            ga.append(order(T0 + 201 + i * 60, {"kind": "army_move", "army": "A", "state_id": 7}, "NotApplied",
                            {"error": "action_not_applied"}))
        self.w("game-actions.jsonl", jl(ga))
        dec = [{"date": "1936.01.02.12", "kind": "alert_raised", "detail": {"alert": "no_focus"}, "poll_unix": T0 + 100},
               {"date": "1936.01.05.12", "kind": "alert_cleared", "detail": {"alert": "no_focus"}, "poll_unix": T0 + 400},
               {"date": "1936.01.08.00", "kind": "alert_raised", "detail": {"alert": "idle_xp"}, "poll_unix": T0 + 700},
               {"date": "1936.01.02.00", "kind": "event_opened", "detail": {"event": "e.1"}, "poll_unix": T0 + 100},
               {"date": "1936.01.02.12", "kind": "event_closed", "detail": {"event": "e.1"}, "poll_unix": T0 + 150},
               {"date": "1936.01.03.00", "kind": "event_opened", "detail": {"event": "e.2"}, "poll_unix": T0 + 200},
               {"date": "1936.01.06.00", "kind": "autopilot_action", "poll_unix": T0 + 500,
                "detail": {"action": "event e.2 option 0 (unanswered 3 game days: the game's own timeout choice): true Verified"}},
               {"date": "1936.01.06.00", "kind": "event_closed", "detail": {"event": "e.2"}, "poll_unix": T0 + 500},
               {"date": "1936.01.07.00", "kind": "own_state_lost", "detail": {"state_id": 3}, "poll_unix": T0 + 600},
               {"date": "1936.01.07.00", "kind": "own_province_lost", "detail": {}, "poll_unix": T0 + 600}]
        self.w("decisions.jsonl", jl(dec))
        m = lambda i, resp, eff, cls="c": {"id": i, "responder": resp, "effect": eff, "class": cls,  # noqa: E731
                                           "outcome": "measured", "hour": 60759371 + 24 * int(i[1:])}
        self.w("issue_outcomes.jsonl", jl([
            {"id": "I1", "outcome": "waiting", "reason": "x", "hour": 1},
            m("I1", "lane:war", "not_improved", "battle_being_lost"), m("I1", "lane:war", "improved", "battle_being_lost"),
            m("I2", "lane:war", "not_improved", "battle_being_lost")]
            + [m(f"C{i}", "lane:construction", "not_improved", "civilian_factories_idle") for i in range(5)]))
        self.w(os.path.join("planner", "journal.jsonl"), jl([
            {"update": 1, "proposals": [{"proposer": "model", "model": "m1", "result": "no change"}]},
            {"update": 2, "proposals": [{"proposer": "model", "model": "m1", "result": "skipped: 6 model calls in the last hour (ceiling 6)"}]},
            {"update": 3, "proposals": [{"proposer": "model", "model": "m2", "result": "applied v4"}]},
            {"date": "1936.01.04", "error": "boom", "triggers": []}]))
        self.out = os.path.join(self.tmp, "out")

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def w(self, name, text):
        with open(os.path.join(self.run, name), "w", encoding="utf-8") as f:
            f.write(text)

    def scan(self, builds=None):
        o, out = runscan.scan_run(self.run, self.out, builds)
        return o

    def test_refusal_classes_with_game_dates_and_process_absent_left_out(self):
        o = self.scan()
        rows = {r["class"]: r for r in o["refusals"]["rows"]}
        self.assertEqual(set(rows), {"hoi4_railway_build:route_not_controlled"})
        r = rows["hoi4_railway_build:route_not_controlled"]
        self.assertEqual((r["count"], r["first_date"], r["last_date"]), (4, "1936.01.01.12", "1936.01.10.12"))

    def test_orders_by_year_per_game_day_loops_and_an_undone_pair(self):
        o = self.scan()
        self.assertEqual(o["orders"]["by_year"]["1936"], {"Verified": 2, "NotApplied": 3})
        self.assertEqual(o["orders"]["verified"], 2)
        self.assertEqual(o["loops"]["by_kind"], {"army_move": 3})
        self.assertEqual(o["undone"]["by_kind"], {"production_add then production_set": 1})

    def test_a_resend_in_the_pause_is_unchanged_one_after_an_alert_is_not(self):
        o = self.scan()
        with open(os.path.join(self.out, "refusals.jsonl"), encoding="utf-8") as f:
            rows = [json.loads(l) for l in f]
        self.assertEqual(len(rows), 4)
        self.assertNotIn("since_last", rows[0])
        self.assertFalse(rows[1]["unchanged"])                       # an alert changed, days passed
        self.assertTrue(rows[1]["since_last"]["alert_changes"] >= 1)
        self.assertTrue(rows[3]["unchanged"])                        # the paused clock: nothing moved
        self.assertEqual(rows[3]["since_last"]["game_days"], 0)
        self.assertFalse(rows[2]["unchanged"])                       # a day passed and idle_xp was raised
        self.assertEqual(o["resent_unchanged"]["n"], 1)
        self.assertEqual(o["resent_unchanged"]["tool_calls"]["n"], 1)

    def test_steps_per_segment_and_repeated_reads(self):
        o = self.scan()
        segs = o["steps"]["segments"]
        self.assertEqual([s["n"] for s in segs], [2, 3])
        self.assertEqual(segs[0]["p95_ms"], 3000)
        # 2 repeats in the first step, 2 in the step that ends at T0+951; order routes never count
        self.assertEqual(o["reads"]["top_tools"], {"hoi4_states": 4})
        o = self.scan(builds=[(0.0, "old"), (T0 + 900, "new")])
        self.assertEqual([(s["segment"], s["n"]) for s in o["steps"]["segments"]], [("old", 3), ("new", 2)])

    def test_pauses_name_their_maker(self):
        o = self.scan()
        makers = [(p["maker"], p["open_at_end"]) for p in o["pauses"]["spans"]]
        self.assertIn(("agent:hoi4_design_create", False), makers)
        self.assertIn(("unknown:not ours", True), makers)
        os.makedirs(os.path.join(self.run, "userdata", "save games"))
        save = os.path.join(self.run, "userdata", "save games", "autosave.hoi4")
        open(save, "w").close()
        os.utime(save, (T0 + 904, T0 + 904))
        o = self.scan()
        self.assertIn(("game:autosave", True), [(p["maker"], p["open_at_end"]) for p in o["pauses"]["spans"]])

    def test_alerts_events_planner_states(self):
        o = self.scan()
        al = {a["alert"]: a for a in o["alerts"]}
        self.assertEqual(al["no_focus"]["days"], 3.0)
        self.assertTrue(al["idle_xp"]["open_at_end"])
        self.assertEqual(o["events"]["all"]["n"], 2)
        self.assertEqual(o["events"]["timeout_answers"], 1)
        self.assertEqual(o["planner"]["updates"], 3)
        self.assertEqual(o["planner"]["error_rows"], 1)
        self.assertEqual(o["planner"]["applied_by_proposer"], {"model": 1})
        self.assertEqual((o["states"]["lost"], o["states"]["provinces_lost"]), (1, 1))

    def test_the_command_prints_one_line_per_fundamental_and_writes_its_files(self):
        buf = io.StringIO()
        with redirect_stdout(buf):
            rc = observe_main(["postmortem", self.run, "--out", self.out, "--no-capabilities"])
        self.assertEqual(rc, 0)
        lines = buf.getvalue().splitlines()
        self.assertEqual([l.split(" ")[0] for l in lines], ["CAPTURE", "REACTION", "ORDERS", "RELIABILITY",
                                                            "RELIABILITY", "RELIABILITY", "WAITS", "TOOL",
                                                            "CLASSES", "DRAFTS", "DECISIONS"])
        self.assertTrue(os.path.exists(os.path.join(self.out, "drafts", "INDEX.json")))
        for name in ("scan.json", "fundamentals.json", "SCAN.md", "FAULT-DRAFT.md", "refusals.jsonl"):
            self.assertTrue(os.path.exists(os.path.join(self.out, name)), name)
        with open(os.path.join(self.out, "FAULT-DRAFT.md"), encoding="utf-8") as f:
            draft = f.read()
        self.assertIn("refused orders", draft)
        self.assertIn("orders undone", draft)

    def test_responder_effectiveness_per_responder_and_class(self):
        o, _ = runscan.scan_run(self.run, self.out)
        rp = o["responders"]
        self.assertEqual((rp["pairs"], rp["ever_improved"]), (7, 1))
        self.assertEqual(rp["by_responder"]["lane:war"]["ever_improved"], 1)
        self.assertEqual(rp["by_responder"]["lane:war"]["pairs"], 2)
        self.assertEqual(rp["never_helped"], ["lane:construction"])
        self.assertEqual(rp["by_class"]["civilian_factories_idle / lane:construction"]["pairs"], 5)
        never = [r for r in o["faults"] if r["class"] == "responder never helps"][0]
        self.assertEqual((never["first_date"], never["first_issue"]), ("1936.01.01.12", "C0"))
        with open(os.path.join(self.out, "drafts", "INDEX.json"), encoding="utf-8") as f:
            idx = json.load(f)
        row = [r for r in idx["drafts"] if r["class"] == "responder never helps"][0]
        self.assertEqual(row["scenario"]["from"], "1935.12.30")    # cut around its first issue left unimproved

    def test_an_empty_run_folder_still_scans(self):
        empty = os.path.join(self.tmp, "empty")
        os.makedirs(empty)
        o, _ = runscan.scan_run(empty, os.path.join(self.tmp, "o2"))
        self.assertEqual(o["orders"]["verified"], 0)
        self.assertTrue(o["notes"])


if __name__ == "__main__":
    unittest.main()
