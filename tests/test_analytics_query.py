"""Bounded queries, CSV export and the CLI (INCREMENT-1 sections 1, 6, 7 and 8.2)."""

import csv
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, ROOT)

from hoi4_live.analytics import (STORE_SCHEMA, export_csv, gamehour, get_series, import_run, list_metrics,  # noqa: E402
                                 open_store, query_events, registry, store)
from hoi4_live.analytics.export import HEADER, number  # noqa: E402

FIXTURE = os.path.join(ROOT, "tests", "fixtures", "analytics", "synthetic_mini")

GOLDEN = (
    "date,series,metric,daily,cumulative,hour,unit,quality,session\n"
    "1939-05-10,country:GER,ind.factories.mil,61,,60788753,count,0,1\n"
    "1939-12-07,country:GER,ind.factories.mil,74,,60793814,count,0,1\n"
    "1940-11-17,country:GER,ind.factories.mil,88,,60802089,count,0,1\n"
)


class Queries(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.dir = tempfile.mkdtemp()
        cls.db = os.path.join(cls.dir, "library.sqlite")
        cls.conn = open_store(cls.db, role="analyst")
        import_run(cls.conn, FIXTURE)
        cls.reg = registry.load()

    @classmethod
    def tearDownClass(cls):
        cls.conn.close()
        shutil.rmtree(cls.dir, ignore_errors=True)

    # ---- metrics
    def test_metric_list_is_bounded_and_paged(self):
        self.assertEqual(STORE_SCHEMA, 1)
        page = list_metrics(self.conn, self.reg, limit=500)
        self.assertLessEqual(len(page["metrics"]), 50)
        self.assertEqual(page["total"], len(self.reg))
        seen = [m["id"] for m in page["metrics"]]
        off = page["next_offset"]
        while off is not None:
            nxt = list_metrics(self.conn, self.reg, limit=50, offset=off)
            seen += [m["id"] for m in nxt["metrics"]]
            off = nxt["next_offset"]
        self.assertEqual(sorted(seen), sorted(self.reg))
        self.assertEqual(len(list_metrics(self.conn, self.reg, limit=0)["metrics"]), 1)

    def test_metric_rows_carry_coverage_and_registry_fields(self):
        rows = list_metrics(self.conn, self.reg, text="ind.factories.mil")["metrics"]
        self.assertEqual(len(rows), 1)
        r = rows[0]
        self.assertEqual((r["unit"], r["kind"], r["visibility"], r["status"]), ("count", "stock", "OWN", "active"))
        self.assertEqual((r["points"], r["series"], r["first_hour"], r["last_hour"]), (3, 1, 60788753, 60802089))
        empty = list_metrics(self.conn, self.reg, text="ind.ic.construction")["metrics"][0]
        self.assertEqual((empty["points"], empty["status"]), (0, "needs_binding"))
        ops = list_metrics(self.conn, self.reg, visibility="OPS", limit=50)["metrics"]
        self.assertTrue(ops and all(m["visibility"] == "OPS" for m in ops))
        dom = list_metrics(self.conn, self.reg, domain="air")["metrics"]
        self.assertTrue(dom and all(m["domain"] == "air" for m in dom))

    def test_unregistered_store_metrics_are_listed(self):
        reg = {k: v for k, v in self.reg.items() if k != "pol.pp"}
        row = [m for m in list_metrics(self.conn, reg, text="pol.pp")["metrics"] if m["id"] == "pol.pp"]
        self.assertEqual(row[0]["status"], "unregistered")
        self.assertEqual(row[0]["points"], 3)

    def test_player_role_never_lists_omni_metrics(self):
        player = open_store(self.db, role="player")
        try:
            rows = list_metrics(player, self.reg, visibility="OMNI")["metrics"]
            self.assertEqual(rows, [])
            self.assertTrue(list_metrics(self.conn, self.reg, visibility="OMNI")["metrics"])
        finally:
            player.close()

    # ---- series
    def test_raw_series(self):
        s = get_series(self.conn, "ind.factories.mil")
        self.assertEqual((s["metric"], s["unit"], s["visibility"]), ("ind.factories.mil", "count", "OWN"))
        self.assertFalse(s["downsampled"] or s["truncated"])
        pts = s["series"][0]["points"]
        self.assertEqual(pts[0], [60788753, "1939.05.10.18", 61.0, 0])
        self.assertEqual(s["provenance"]["build_id"], "0F1E2D3C-4B5A-4697-8877-665544332211")
        self.assertEqual(s["provenance"]["sources"], 1)

    def test_month_step_leaves_empty_months_empty(self):
        s = get_series(self.conn, "ind.factories.mil", step="month")
        pts = s["series"][0]["points"]
        self.assertEqual([p[1] for p in pts], ["1939.05.01.01", "1939.12.01.01", "1940.11.01.01"])
        self.assertEqual([p[2] for p in pts], [61.0, 74.0, 88.0])

    def test_aggregates_over_present_samples(self):
        mil = get_series(self.conn, "ind.ic.mil", step="month", agg="mean")["series"][0]["points"]
        by_month = {p[1][:7]: p[2] for p in mil}
        self.assertEqual(sorted(by_month), ["1939.05", "1939.07", "1939.10", "1939.11", "1940.10"])
        self.assertAlmostEqual(by_month["1939.05"], 333.7)
        week = get_series(self.conn, "ind.ic.mil", step="week", agg="max")["series"][0]["points"]
        self.assertEqual(len(week), 5)
        total = get_series(self.conn, "ind.ic.mil", step="month", agg="sum")["series"][0]["points"]
        self.assertEqual(len(total), 5)

    def test_max_points_forces_downsampling(self):
        s = get_series(self.conn, "ind.ic.mil", max_points=2)
        self.assertTrue(s["downsampled"])
        self.assertLessEqual(sum(len(x["points"]) for x in s["series"]), 2)
        self.assertTrue(s["truncated"])  # five months of samples cannot fit in two points
        big = get_series(self.conn, "ind.ic.mil", max_points=10 ** 6)
        self.assertFalse(big["downsampled"])

    def test_entity_prefix_and_series_cap(self):
        s = get_series(self.conn, "line.ic", entity="equipment:")
        self.assertTrue(all(x["entity"].startswith("equipment:") for x in s["series"]))
        self.assertLessEqual(len(s["series"]), 16)
        one = get_series(self.conn, "line.ic", entity="equipment:infantry_equipment_1")
        self.assertEqual([x["entity"] for x in one["series"]], ["equipment:infantry_equipment_1"])
        armies = get_series(self.conn, "army.divisions", entity="army:")
        n_armies = self.conn.execute(
            "SELECT count(*) FROM series s JOIN metric m ON s.metric_id=m.id WHERE m.key='army.divisions'"
        ).fetchone()[0]
        self.assertEqual(len(armies["series"]), min(16, n_armies))
        self.assertEqual(armies["truncated"], n_armies > 16)

    def test_time_window_and_rounding(self):
        s = get_series(self.conn, "pol.pp", from_hour=gamehour.hour("1939.06.01.01"))
        self.assertEqual([p[0] for p in s["series"][0]["points"]], [60793814, 60802089])
        self.assertEqual(s["series"][0]["points"][-1][2], 140.1)  # 140.06 shown with 4 significant digits

    def test_bad_arguments(self):
        with self.assertRaises(KeyError):
            get_series(self.conn, "no.such.metric")
        with self.assertRaises(ValueError):
            get_series(self.conn, "pol.pp", step="year")
        with self.assertRaises(ValueError):
            get_series(self.conn, "pol.pp", agg="median")

    # ---- events
    def test_events_bounded_without_detail(self):
        r = query_events(self.conn, limit=1000)
        self.assertEqual(len(r["events"]), 100)
        self.assertIsNotNone(r["next_cursor"])
        self.assertEqual(set(r["events"][0]), {"id", "hour", "date", "kind", "summary"})
        self.assertTrue(all(len(e["summary"] or "") <= 200 for e in r["events"]))

    def test_event_cursor_walks_everything_once(self):
        ids, cursor = [], None
        while True:
            r = query_events(self.conn, kind_prefix="decision.", limit=100, cursor=cursor)
            ids += [e["id"] for e in r["events"]]
            cursor = r["next_cursor"]
            if not cursor:
                break
        self.assertEqual(len(ids), 200)
        self.assertEqual(len(set(ids)), 200)
        hours = [e["hour"] for e in query_events(self.conn, kind_prefix="decision.", limit=100)["events"]]
        self.assertEqual(hours, sorted(hours))

    def test_event_filters(self):
        r = query_events(self.conn, kind_prefix="issue_outcome.cannot", limit=5)
        self.assertTrue(all(e["kind"] == "issue_outcome.cannot" for e in r["events"]))
        h0 = gamehour.hour("1939.05.10.01")
        r = query_events(self.conn, from_hour=h0, to_hour=h0 + 48, limit=100)
        self.assertTrue(r["events"] and all(h0 <= e["hour"] <= h0 + 48 for e in r["events"]))
        r = query_events(self.conn, text="synthetic issue 1", limit=100)
        self.assertTrue(r["events"] and all("synthetic issue 1" in e["summary"].lower() for e in r["events"]))
        self.assertEqual(query_events(self.conn, kind_prefix="decision%", limit=5)["events"], [])

    # ---- export
    def test_export_golden(self):
        out = os.path.join(self.dir, "mil.csv")
        res = export_csv(self.conn, out, ["ind.factories.mil"])
        with open(out, "r", encoding="utf-8") as f:
            text = f.read()
        self.assertEqual(text.split("\n")[0], ",".join(HEADER))
        self.assertEqual(text, GOLDEN)
        self.assertEqual(res, {"rows": 3, "series": 1})

    def test_export_entities_and_flows(self):
        out = os.path.join(self.dir, "ic.csv")
        export_csv(self.conn, out, ["ind.ic.mil", "line.ic"], entity_keys=["country:GER", "equipment:convoy_1"])
        with open(out, "r", encoding="utf-8") as f:
            rows = list(csv.DictReader(f))
        self.assertEqual({r["series"] for r in rows}, {"country:GER", "equipment:convoy_1"})
        # flows sampled sparser than daily get no cumulative column
        self.assertTrue(all(r["cumulative"] == "" for r in rows))
        self.assertEqual(rows[0]["daily"], "333.654")
        self.assertEqual(rows[0]["quality"], "2")

    def test_number_format(self):
        self.assertEqual(number(687.6355239999999), "687.635524")
        self.assertEqual(number(2.0), "2")
        self.assertEqual(number(0.0), "0")
        self.assertEqual(number(0.1 + 0.2), "0.3")

    # ---- CLI
    def _cli(self, *args):
        p = subprocess.run([sys.executable, "-m", "hoi4_live.analytics"] + list(args), cwd=ROOT,
                           stdout=subprocess.PIPE, stderr=subprocess.PIPE, universal_newlines=True, timeout=60)
        lines = [ln for ln in p.stdout.splitlines() if ln.strip()]
        self.assertEqual(len(lines), 1, p.stdout + p.stderr)
        return p.returncode, json.loads(lines[0])

    def test_cli_outputs_one_json_document(self):
        code, doc = self._cli("metrics", "--store", self.db, "--domain", "industry")
        self.assertEqual(code, 0)
        self.assertTrue(doc["metrics"])
        code, doc = self._cli("series", "--store", self.db, "--metric", "ind.factories.mil", "--from",
                              "1939.06.01.01", "--step", "month")
        self.assertEqual((code, len(doc["series"][0]["points"])), (0, 2))
        code, doc = self._cli("events", "--store", self.db, "--kind", "escalation", "--limit", "3")
        self.assertEqual((code, len(doc["events"])), (0, 3))
        out = os.path.join(self.dir, "cli.csv")
        code, doc = self._cli("export-csv", "--store", self.db, "--metric", "ind.factories.mil", "--out", out)
        self.assertEqual((code, doc["rows"]), (0, 3))
        code, doc = self._cli("series", "--store", self.db, "--metric", "nope")
        self.assertEqual((code, doc["error"]), (1, "KeyError"))

    def test_cli_import(self):
        db = os.path.join(self.dir, "cli.sqlite")
        code, doc = self._cli("import", FIXTURE, "--store", db, "--label", "mini")
        self.assertEqual((code, doc["timelines"], doc["hour_replacements"]), (0, 1, 2))
        conn = open_store(db, role="analyst")
        try:
            self.assertEqual(conn.execute("SELECT label FROM campaign").fetchone()[0], "mini")
        finally:
            conn.close()


class DailyFlowExport(unittest.TestCase):
    """cumulative is filled only for a flow sampled every day."""

    def test_daily_flow_gets_a_running_sum(self):
        d = tempfile.mkdtemp()
        try:
            conn = open_store(os.path.join(d, "s.sqlite"), role="analyst")
            reg = registry.load()
            conn.execute("BEGIN")
            camp = store.get_or_create_campaign(conn, None, "ITA")
            sess = conn.execute("INSERT INTO session(campaign_id, run_name, status, clean, imported_utc, importer) "
                                "VALUES(?,?,?,?,?,?)", (camp, "r", "complete", 1, 0.0, "t")).lastrowid
            tl = conn.execute("INSERT INTO timeline(session_id, reason) VALUES(?, 'start')", (sess,)).lastrowid
            src = conn.execute("INSERT INTO source(session_id, kind, path, sha256, bytes) VALUES(?,?,?,?,?)",
                               (sess, "tool_log", "calls.jsonl", "0" * 64, 0)).lastrowid
            e = reg["ind.ic.mil"]
            sid = store.get_or_create_series(conn, store.get_or_create_metric(conn, e, registry.definition_sha256(e)),
                                             store.get_or_create_entity(conn, "country:ITA"), tl, src)
            h0 = gamehour.hour("1936.01.01.01")
            store.put_points(conn, sid, [(h0, 10.5, 2), (h0 + 24, 11.25, 2), (h0 + 48, 12.0, 2)])
            conn.execute("COMMIT")
            buf = os.path.join(d, "x.csv")
            export_csv(conn, buf, ["ind.ic.mil"])
            with open(buf, "r", encoding="utf-8") as f:
                rows = list(csv.DictReader(io.StringIO(f.read())))
            self.assertEqual([r["cumulative"] for r in rows], ["10.5", "21.75", "33.75"])
            self.assertEqual([r["date"] for r in rows], ["1936-01-01", "1936-01-02", "1936-01-03"])
            conn.close()
        finally:
            shutil.rmtree(d, ignore_errors=True)


if __name__ == "__main__":
    unittest.main()
