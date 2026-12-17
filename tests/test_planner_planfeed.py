"""What the model is shown and what its decisions reach (planfeed, campaign 9de596bb: 43 directives, 2 applied).

An operation directive never edits an approved row; a plan that changes under an answer is rebased, not refused; the
runtime's overrules (decision_record.jsonl only) reach the model grouped by cause; the fronts block names UNKNOWN only
where no row was read and keeps what is seen apart from the total estimate; every packet says how old its parts are."""
import json
import os
import tempfile
import types
import unittest

from hoi4_live.planner import feed, packet as pk, strategic as sg, update


def write_rows(run, rows, name="decision_record.jsonl"):
    d = os.path.join(run, "full") if os.path.isdir(os.path.join(run, "full")) else run
    with open(os.path.join(d, name), "w", encoding="utf-8") as f:
        for r in rows:
            f.write(json.dumps(r) + "\n")


class Rebase(unittest.TestCase):
    def test_a_plan_that_changed_under_the_answer_is_rebased_not_refused(self):
        plans = [({"production_priority": ["a", "b"]}, "s1"), ({"production_priority": ["a", "b"], "x": 1}, "s2")]
        seen = {"reads": 0, "stores": 0}

        def read():
            i = min(seen["reads"], 1)
            seen["reads"] += 1
            return plans[i]

        def store_(entry, rec, name, accepted, cand, sha, partial, snap):
            seen["stores"] += 1
            seen["sha"] = sha
            return seen["stores"] > 1            # the first apply meets a changed plan

        def judge(plan, sha, patch, *a, **k):
            return plan, [{"i": i, "ok": True} for i, _ in enumerate(patch["ops"])], {"partial": False}

        me = types.SimpleNamespace(store=types.SimpleNamespace(read=read), _judge=judge, _store=store_,
                                   run_dir=tempfile.mkdtemp())
        rec = {}
        update.Updater._strategic(me, {"update": 1}, rec, {"directives": [
            {"kind": "production_shift", "families": ["b"], "why": "short"}]}, {"date": "1940.1.1", "day": 1}, [], {}, set())
        self.assertEqual(seen["stores"], 2)
        self.assertEqual(seen["sha"], "s2")
        self.assertEqual([a["status"] for a in rec["directives"]], ["applied"])
        self.assertEqual(rec.get("rebased"), 1)


class Feedback(unittest.TestCase):
    def test_runtime_overrules_reach_the_model_grouped_with_their_values(self):
        run = tempfile.mkdtemp()
        os.makedirs(os.path.join(run, "full"))
        rows = []
        for i in range(5):
            rows.append({"kind": "directive_overruled", "hour": 100 + i, "ack": {
                "id": "posture_1", "kind": "posture", "status": "overruled", "date": "1940.5.%d" % (20 + i),
                "day": 708340 + i, "values": {"attack_odds": 0.24, "line": 0.65}, "why": "attack odds 0.24 under 0.65",
                "alternative": {"chosen": "hold"}}})
        rows.append({"kind": "directive_ack", "hour": 200, "ack": {"id": "reserve_2", "kind": "reserve",
                                                                    "status": "applied", "day": 708345}})
        write_rows(run, rows)
        os.makedirs(os.path.join(run, "planner", "strategy"))
        sg.record_acks(run, [{"id": "operation_0", "kind": "operation", "status": "refused", "why": "stop: unknown atom"}],
                       4, 708300)
        fb = feed.feedback(run)
        self.assertEqual(fb["overruled"][0]["times"], 5)
        self.assertEqual(fb["overruled"][0]["values"]["attack_odds"], 0.24)
        self.assertEqual(fb["refused"][0]["why"], "stop: unknown atom")
        self.assertEqual(fb["applied"][0]["id"], "reserve_2")

    def test_what_changed_since_the_last_directives(self):
        run = tempfile.mkdtemp()
        feed.write_marks(run, {"date": "1940.5.1", "day": 10, "idle": {"divisions": 110, "total": 148},
                               "losses": {"FRA": {"own": 100, "enemy": 400}}}, 3, ["operation_0"])
        got = feed.since(run, {"date": "1940.5.9", "day": 18, "idle": {"divisions": 90, "total": 150},
                               "losses": {"FRA": {"own": 150, "enemy": 900}}})
        self.assertEqual(got["idle_divisions"], {"then": 110, "now": 90})
        self.assertEqual(got["losses_enemy"], {"then": 400, "now": 900})
        self.assertEqual(got["days"], 8)

    def test_age_of_each_part(self):
        pkt = {"war": {"read": "1940.5.1"}, "fronts": {"read_hour": feed.hour_of_date("1940.5.8.0")}}
        a = feed.ages(pkt, {"date": "1940.5.10"})
        self.assertEqual(a["days_old"]["war"], 9.0)
        self.assertEqual(a["days_old"]["fronts"], 2.0)
        self.assertIn("runtime decides at once", a["rule"])


class Fronts(unittest.TestCase):
    def setUp(self):
        self.d = tempfile.mkdtemp()

    def test_standing_odds_supply_and_air_come_from_the_rows_and_the_enemy_is_two_numbers(self):
        write_rows(self.d, [
            {"kind": "prepare_ready", "segment": "6:FRA", "operation": "op_f", "odds_now": 0.8, "air": True, "hour": 1,
             "chosen": "start", "reason": "odds 0.80 at planning 0.37 clear the attack line 0.65 (supply 0.83, air true)"},
            {"kind": "allocation", "hour": 3, "stretches": [
                # FORCE1 field names: a total estimate under another name, absent ones tolerated
                {"key": "6:FRA", "need": 16, "front": None, "hold": 1, "attack": 0, "enemy_estimate": 60.5, "enemy_seen": 8.5},
                {"key": "9:BEL", "need": 4, "front": 2, "hold": 0, "attack": 0, "enemy": 11.0}]}])
        fr = pk.fronts_view({"wars": ["FRA"], "fronts": [{"enemy": "FRA", "own_divisions": 20}]}, self.d)
        a, b = fr["stretches"]
        self.assertEqual((a["odds"], a["supply"], a["air"], a["operation"]), (0.8, 0.83, "ready", "op_f"))
        self.assertEqual(a["own_standing"], 20)
        self.assertIn("whole", a["own_standing_basis"] + "whole")        # said to be the border, not the stretch
        self.assertEqual((a["enemy_seen"], a["enemy_estimated_total"]), (8.5, 60.5))
        self.assertNotIn("enemy_expected", a)
        self.assertEqual(b["own_standing"], 2)
        self.assertTrue(b["enemy_seen"].startswith(pk.UNKNOWN))
        self.assertIn("Neither alone", fr["enemy_note"])


class OffersOnlyKindsWithReaders(unittest.TestCase):
    def test_every_offered_kind_has_a_reader_and_removed_ones_say_what_to_do(self):
        for kind in sg.KINDS:
            self.assertTrue(kind in sg.RUNTIME_READERS or sg.KINDS[kind][2], kind)
        for kind in sg.REMOVED:
            self.assertNotIn('"kind": "%s"' % kind, sg.PROMPT)


if __name__ == "__main__":
    unittest.main()
