"""Series signals for the army idle at war, the flat force and own surrender; the rules are plan keys; the planner
packet and the triggers read them and every read is logged (RA1-63/65/66, CAMP39: 128 divisions flat, the army idle)."""
import json
import os
import tempfile
import unittest

from hoi4_live.analytics import series
from hoi4_live.planner import packet, triggers as tg, worker

FIX = os.path.join(os.path.dirname(__file__), "fixtures", "camp39_live_run", "series_points.jsonl")


def points():
    with open(FIX, encoding="utf-8") as f:
        return [json.loads(line) for line in f]


def ids(pts, rule=None):
    return {s["id"]: s for s in series.signals(pts, None, rule)}


class WarSignalsTest(unittest.TestCase):
    def test_camp39_idle_army_and_flat_force_raise_the_signals(self):
        got = ids([p for p in points() if p["date"] <= "1940.05.21"])
        self.assertEqual(got["army.idle_at_war"]["suggests"], "assign_idle_divisions_to_fronts")
        self.assertGreaterEqual(got["army.idle_at_war"]["value"], 100)
        self.assertGreater(got["army.idle_at_war"]["basis"]["idle_for_days"], 30)
        self.assertEqual(got["force.flat_growth"]["suggests"], "raise_divisions_from_free_manpower_and_equipment")
        self.assertEqual(got["force.flat_growth"]["value"], 0)

    def test_growth_or_no_manpower_is_not_flat(self):
        pts = [p for p in points() if p["date"] <= "1940.05.21"]
        grown = [dict(p) for p in pts]
        grown[-1]["divs"] += 5
        self.assertEqual(ids(grown)["force.flat_growth"]["suggests"], "hold")
        for p in pts:
            p.pop("mp", None)
        self.assertEqual(ids(pts)["force.flat_growth"]["suggests"], "hold")

    def test_the_sidecars_own_idle_count_wins_and_own_surrender_is_a_signal(self):
        pts = [dict(p) for p in points() if p["date"] <= "1940.05.21"]
        pts[-1].update(idle=3.0, own_surrender=0.4)
        got = ids(pts)
        self.assertEqual(got["army.idle_at_war"]["value"], 3.0)
        self.assertEqual(got["army.idle_at_war"]["basis"]["idle_basis"], "read")
        self.assertEqual(got["war.own_surrender"]["suggests"], "defend_or_sue_for_peace")

    def test_the_thresholds_come_from_the_plan(self):
        pts = [p for p in points() if p["date"] <= "1940.05.21"]
        self.assertEqual(ids(pts, series.rules({"signal_rules": {"idle_divisions": 500}}))["army.idle_at_war"]
                         ["suggests"], "hold")
        self.assertEqual(series.rules({"signal_rules": {"supply_min": 95}})["supply_min"], 95)
        self.assertEqual(series.rules(None)["supply_min"], series.DEFAULT_RULES["supply_min"])
        low = [dict(pts[-1], supply=80.0)]
        self.assertEqual(ids(low, series.rules({"signal_rules": {"supply_min": 95}}))["supply.mean"]["suggests"],
                         "railways_or_hubs_behind_front")

    def test_writer_reads_the_runs_plan_and_the_packet_and_triggers_read_and_log(self):
        with tempfile.TemporaryDirectory() as tmp:
            run, bed = os.path.join(tmp, "RUN"), os.path.join(tmp, "BED")
            os.makedirs(run)
            os.makedirs(bed)
            with open(os.path.join(run, "plan.json"), "w") as f:
                json.dump({"signal_rules": {"flat_days": 30}}, f)
            w = series.Writer(bed, "GER", run_dir=run)
            for p in [p for p in points() if p["date"] <= "1940.05.21"]:
                w.points.append(p)
            w.publish()
            view = packet.military_view({"date": "1940.05.21.12"}, run)
            self.assertIn("army.idle_at_war", {s["id"] for s in view["analytics"]["signals"]})
            rows = worker.read_series_signals(run, "1940.05.21.12")
            self.assertEqual({r["id"] for r in rows}, {"army.idle_at_war", "force.flat_growth"})
            with open(os.path.join(run, "analytics", "signals_read.jsonl")) as f:
                logged = [json.loads(line) for line in f]
            self.assertEqual({r["reader"] for r in logged}, {"planner.packet", "planner.triggers"})
            t = tg.Triggers(None)
            fired = t.evaluate({}, {"day": 100, "series_signals": rows}, {}, [])
            kinds = {x["id"] for x in fired}
            self.assertIn("series_signal:army.idle_at_war", kinds)
            self.assertIn("series_signal:force.flat_growth", kinds)


if __name__ == "__main__":
    unittest.main()
