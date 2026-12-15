"""The campaign series: written live from sidecar rows, read by the deciders, the MCP tools, the score and history."""
import io
import json
import os
import tempfile
import unittest

from hoi4_live.analytics import mcp, series
from hoi4_live.planner import packet, strategic


def row(date, war=False, mil=50, lines=40, civ_free=10, cq=0, res_idle=1, fuel=100.0, own=None, enemy=None, air=None):
    r = {"date": date, "enemies": ["ENE"] if war else [],
         "eco": {"fac": {"civilian": 60, "military": mil, "naval": 5}, "active": {"military": lines, "naval": 5},
                 "ind": {"civilian_available_for_projects": civ_free}, "res_slots": 5, "res_idle": res_idle,
                 "cq": {"lines": cq}, "manpower": 100000.0, "fuel": fuel, "supply": 80.0},
         "ar": {"divs": 40, "unassigned": 2}}
    if war:
        r["ws"] = {"rel": [["OWN", own, "ENE", enemy]]}
        r["air"] = [[7, air, 10, 20]]
        r["logi"] = {"short": {"infantry_equipment": 500}, "made": {"infantry_equipment": 10}, "fill": 0.8}
    return r


ROWS = [row("1939.%02d.%02d.12" % (8 + d // 31, 1 + d % 31)) for d in range(0, 28)] + [
    row("1939.09.%02d.12" % d, war=True, own=1000 * d, enemy=500 * d, air=30, fuel=100.0 - 9 * d) for d in range(1, 12)]


class SeriesTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.bed = os.path.join(self.tmp.name, "run1", "BED")
        self.run = os.path.join(self.tmp.name, "RUN")
        os.makedirs(self.bed)
        os.makedirs(self.run)

    def tearDown(self):
        self.tmp.cleanup()

    def write(self, rows=ROWS):
        w = series.Writer(self.bed, "OWN", run_dir=self.run, store_path=os.path.join(self.run, "analytics.sqlite"))
        for r in rows:
            w.add(r)
        return w

    def test_weekly_in_peace_daily_in_war(self):
        w = self.write()
        peace = [p for p in w.points if not p["war"]]
        war = [p for p in w.points if p["war"]]
        self.assertEqual(len(war), 11)
        self.assertLessEqual(len(peace), 5)
        self.assertEqual(w.store_errors, 0)
        self.assertEqual(len(series.load(self.bed)), len(w.points))

    def test_signals_name_the_deciding_lane(self):
        self.write()
        with open(os.path.join(self.run, "analytics", "signals.json")) as f:
            doc = json.load(f)
        ids = {s["id"]: s for s in doc["signals"]}
        self.assertEqual(ids["war.exchange_7d:ENE"]["suggests"], "reinforce_or_break_off")
        self.assertEqual(ids["industry.idle_military_factories"]["value"], 10)
        self.assertEqual(ids["air.contested_regions"]["suggests"], "assign_fighters:7")
        self.assertTrue(ids["equipment.projected_short_30d"]["suggests"].startswith("add_lines:"))
        self.assertIn("fuel.days_to_empty", ids)

    def test_the_planner_packet_reads_the_signals_and_counts_the_read(self):
        self.write()
        view = packet.military_view({"date": "1939.09.11.12"}, self.run)
        got = {s["id"] for s in view["analytics"]["signals"]}
        self.assertIn("war.exchange_7d:ENE", got)
        with open(os.path.join(self.run, "analytics", "signals_read.jsonl")) as f:
            reads = f.read().splitlines()
        self.assertEqual(json.loads(reads[-1])["reader"], "planner.packet")

    def test_a_query_during_the_bed_returns_the_current_series(self):
        self.write(ROWS[:30])
        out = io.StringIO()
        req = {"name": "hoi4_series", "arguments": {"metrics": ["ind.factories.mil", "war.casualties_own"]}}
        env = dict(os.environ)
        os.environ.pop("HOI4_ANALYTICS_STORE", None)
        try:
            mcp.main(["--run", self.run], stdin=io.StringIO(json.dumps(req)), stdout=out)
        finally:
            os.environ.clear()
            os.environ.update(env)
        body = json.loads(out.getvalue())["body"]
        last = body["results"][1]["series"][0]["points"][-1]
        self.assertEqual(last[1][:10], "1939.09.02")
        self.write(ROWS[30:])                                    # the game goes on: the next query sees the new day
        out = io.StringIO()
        os.environ.pop("HOI4_ANALYTICS_STORE", None)
        try:
            mcp.main(["--run", self.run], stdin=io.StringIO(json.dumps(req)), stdout=out)
        finally:
            os.environ.clear()
            os.environ.update(env)
        last = json.loads(out.getvalue())["body"]["results"][1]["series"][0]["points"][-1]
        self.assertEqual(last[1][:10], "1939.09.11")

    def test_measures_inefficiencies_lessons_and_history(self):
        self.write()
        bench = {"mil_1939_09": {"skilled": 60}, "divisions_1939_09": {"skilled": 40}}
        s = series.report(self.bed, bench)
        self.assertEqual(s["measures"]["mil_1939_09"], 50)
        self.assertEqual(s["measures"]["loss_ratio_enemy_per_own"], 0.5)
        kinds = [r["kind"] for r in s["inefficiencies"]]
        self.assertIn("idle_military_factory_days", kinds)
        le = {x["id"]: x for x in s["lessons"]}
        self.assertEqual(le["idle_military_factory_days"]["cause"]["lane"], "economy.production")
        out = os.path.join(self.run, "campaign_lessons.jsonl")
        series.write_lessons(self.tmp.name, out)
        view = strategic.view(self.run, {})
        self.assertTrue(any(x["id"] == "idle_military_factory_days" for x in view["campaign_lessons"]))

    def test_compare_two_runs_at_the_same_dates(self):
        self.write()
        a = series.summary(series.load(self.bed), run="a")
        b = json.loads(json.dumps(a))
        b["run"] = "b"
        for m in b["curves"].values():
            m["fac.mil"] = m.get("fac.mil", 0) + 10
        out = series.compare(a, b)
        self.assertEqual(out["curves"][0]["key"], "fac.mil")
        self.assertEqual(out["curves"][0]["diff"], 10)


if __name__ == "__main__":
    unittest.main()
