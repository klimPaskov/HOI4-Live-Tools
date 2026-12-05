"""The revision loop during play (builder 264), from the 18 `revision_requested` rows of runs pr193a (1936) and
pr193b (1938.09-1939.03), which nothing read: tests/fixtures/pr193_revision_requests.jsonl. The plan rows are the
pr193a plan's own (army_group, stockpile_targets, production, checkpoints), shortened. A fake reviewer only."""

import json
import os
import tempfile
import unittest

from hoi4_live.reviewer import core, model, packet, rows, triggers

HERE = os.path.dirname(os.path.abspath(__file__))
DAY = 24


def requests():
    with open(os.path.join(HERE, "fixtures", "pr193_revision_requests.jsonl"), encoding="utf-8") as f:
        return [json.loads(x) for x in f if x.strip()]


def by_date(prefix):
    return next(r for r in requests() if r["date"].startswith(prefix))


def plan():
    return {"_meta": {"version": 1},
            "goal": {"summary": "capitulate POL, FRA"},
            "army_group": [{"armies": ["Armee Pommern", "Armee Mitte", "Armee Süd"], "id": "ag_ost",
                            "name": "Heeresgruppe Ost"}],
            "army_layout": [{"id": "L_sued", "name_hint": "Armee Süd", "state": 67, "count": 2,
                             "role": "strike"},
                            {"id": "L_ost_k", "name_hint": "Armee Ost", "state": 66, "count": 14,
                             "role": "strike"}],
            "stockpile_targets": {"artillery_equipment": 20, "infantry_equipment": 30, "motorized_equipment": 30,
                                  "support_equipment": 20},
            "production": [{"equipment": "motorized_equipment_1", "from": "1936.1.1", "factories": 3},
                           {"equipment": "support_equipment_1", "from": "1936.1.1", "factories": 4}],
            "checkpoints": [{"id": "cp_b2_q_1936_4_1", "by": "1936.4.1", "else": "revise",
                             "must": ["divisions:Infanterie-Division >= 46", "fuel_ratio >= 0.6"]},
                            {"id": "cp_b2_q_1936_7_1", "by": "1936.7.1", "else": "revise",
                             "must": ["divisions:Infanterie-Division >= 51", "fuel_ratio >= 0.6"]},
                            {"id": "cp_b2_q_1936_10_1", "by": "1936.10.1", "else": "revise",
                             "must": ["divisions:Infanterie-Division >= 56", "fuel_ratio >= 0.6"]},
                            {"id": "cp_e111_factories_1936_10", "by": "1936.10.1", "else": "revise",
                             "must": ["factories:GER >= 86"]}],
            "operations": [{"id": "op_poland", "enemies": ["POL"]}]}


class Clean:
    """validate/lint counts: the same for every plan (no new error)."""

    game = None

    def counts(self, p):
        return {"validate": 0, "lint": {}}


class Worse:
    """A candidate with a lower motorized floor than the plan in force gets one more lint error."""

    game = None

    def counts(self, p):
        low = (p.get("stockpile_targets") or {}).get("motorized_equipment", 30) < 30
        return {"validate": 0, "lint": {"production.cover": 1 if low else 0}}


def floor_patch(value=15):
    return {"operation": None,
            "reasoning": ["motorized cover 0 days with no idle factory: the 30-day floor cannot be met in 1936",
                          "lower the motorized floor to what the three lines give"],
            "expect": {"by_days": 30, "quiet": True},
            "rows": [{"section": "stockpile_targets", "op": "set", "set": {"motorized_equipment": value}}]}


class Subjects(unittest.TestCase):
    def test_eighteen_requests_are_fourteen_subjects(self):
        groups = []
        for r in requests():
            s = triggers.subject_tokens(r["detail"]["reason"])
            for g in groups:
                if triggers.same_subject(g[0], s):
                    g[1].append(r["date"][:10])
                    break
            else:
                groups.append([s, [r["date"][:10]]])
        self.assertEqual(len(requests()), 18)
        self.assertEqual(len(groups), 14)
        sizes = {tuple(sorted(g[0])): len(g[1]) for g in groups}
        self.assertEqual(sizes[("cp_b2_q", "fuel_ratio")], 4, "four quarterly misses of one checkpoint family")
        self.assertEqual(sizes[("province_overstacked", "state:66")], 2, "the same stack asked twice")

    def test_budget_is_computed_from_the_plan(self):
        p = plan()
        calls, source = triggers.calls_per_year(p, 1936)
        # families cp_b2_q and cp_e111_factories, one operation, one for the player
        self.assertEqual(calls, 4)
        self.assertIn("computed", source)
        p["reviewer"] = {"calls_per_year": 9}
        self.assertEqual(triggers.calls_per_year(p, 1936), (9, "plan reviewer.calls_per_year"))


class Loop(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.run = self.tmp.name
        with open(os.path.join(self.run, "plan.json"), "w") as f:
            json.dump(plan(), f)

    def tearDown(self):
        self.tmp.cleanup()

    def current(self):
        with open(os.path.join(self.run, "plan.json")) as f:
            return json.load(f)

    def make(self, answers, tools=Clean(), latency=2):
        it = iter(answers)
        fake = model.FakeReviewer(lambda pkt, ref: next(it))
        rv = core.Reviewer(self.run, fake, tools=tools, require_tools=True, budget=triggers.YearBudget(),
                           latency_days=latency)
        return rv, fake

    def events(self, rv):
        return [e["event"] for e in rv.journal()]

    def test_recorded_request_gives_a_validated_patch_applied_as_a_new_version(self):
        req = by_date("1936.03.28")  # motorized_equipment 0 days of cover, no idle military factory
        h = req["game_hour"]
        rv, fake = self.make([floor_patch()])
        rv.feed(req, h)
        rv.step(h, None)
        self.assertEqual(self.current()["_meta"]["version"], 1, "the game runs on while the review thinks")
        pkt = fake.packets[0][0]
        self.assertIn("motorized_equipment", pkt["plan_rows"]["stockpile_targets"])
        self.assertEqual(pkt["plan_rows"]["production"][0]["equipment"], "motorized_equipment_1")
        rv.step(h + 2 * DAY, None)
        cur = self.current()
        self.assertEqual(cur["_meta"]["version"], 2)
        self.assertEqual(cur["_meta"]["source"], "reviewer")
        self.assertEqual(cur["stockpile_targets"]["motorized_equipment"], 15)
        applied = [e for e in rv.journal() if e["event"] == "applied"][0]
        self.assertIn("motorized_equipment 0 days of cover", applied["evidence"]["reasons"][0])
        rv.step(h + 33 * DAY, None)
        self.assertEqual(self.events(rv)[-1], "kept", "no repeat of the subject before by_days")

    def test_recorded_request_whose_patch_fails_lint_is_refused_and_logged(self):
        req = by_date("1936.03.28")
        h = req["game_hour"]
        rv, fake = self.make([floor_patch(), floor_patch(20)], tools=Worse(), latency=0)
        rv.feed(req, h)
        for i in range(3):
            rv.step(h + i, None)
        refused = [e for e in rv.journal() if e["event"] == "refused"]
        self.assertEqual(len(refused), 2, "refused, sent back once with the reasons, refused again")
        self.assertIn("lint rule production.cover", refused[0]["why"])
        self.assertIsNotNone(fake.packets[1][1])
        self.assertEqual(self.current()["_meta"]["version"], 1)
        self.assertEqual(self.current()["stockpile_targets"]["motorized_equipment"], 30)
        rv.feed(req, h + 5)
        self.assertEqual(self.events(rv)[-1], "folded", "the same subject on the same plan is not asked again")

    def test_no_validator_no_revision(self):
        req = by_date("1936.03.28")
        h = req["game_hour"]
        rv, _ = self.make([floor_patch(), floor_patch()], tools=None, latency=0)
        rv.feed(req, h)
        rv.step(h, None)
        rv.step(h + 1, None)
        self.assertIn("validate/lint unavailable", [e for e in rv.journal() if e["event"] == "refused"][0]["why"])
        self.assertEqual(self.current()["_meta"]["version"], 1)

    def test_a_section_outside_the_declared_set_is_refused(self):
        bad = floor_patch()
        bad["rows"] = [{"section": "goal", "op": "set", "set": {"summary": "x"}}]
        self.assertIn("section 'goal' is not one a review may change", " ".join(rows.shape_errors(bad)))
        bad["rows"] = [{"list": "diplomacy", "op": "remove", "id": "dip_declare_pol"}]
        self.assertIn("not one a review may change", " ".join(rows.shape_errors(bad)))

    def test_plan_already_asks_so_the_answer_is_an_executor_fault(self):
        req = by_date("1936.02.06")  # put Armee Sued into Heeresgruppe Ost: ag_ost already lists it
        h = req["game_hour"]
        fault = {"no_change": True, "executor_fault": {"lane": "army_group",
                                                       "why": "ag_ost lists Armee Süd; the lane did not attach it"},
                 "reasoning": ["the plan already names Armee Süd in ag_ost", "an executor fault, not a plan one"]}
        rv, fake = self.make([fault], latency=0)
        rv.feed(req, h)
        rv.step(h, None)
        rv.step(h + 1, None)
        self.assertIn("ag_ost", json.dumps(fake.packets[0][0]["plan_rows"]["army_group"]))
        self.assertEqual(self.events(rv)[-1], "executor_fault")
        self.assertEqual(self.current()["_meta"]["version"], 1)

    def test_repeats_merge_while_waiting_and_count_against_a_patch_under_watch(self):
        cps = [r for r in requests() if "cp_b2_q" in r["detail"]["reason"]]
        first = cps[0]["game_hour"]
        # a review of another subject is running: the four cp_b2_q requests wait as ONE merged trigger
        rv, _ = self.make([floor_patch(), {"no_change": True, "reasoning": ["a", "b"]}], latency=400)
        rv.feed(by_date("1936.03.28"), first - 1)
        rv.step(first - 1, None)
        for r in cps:
            rv.feed(r, r["game_hour"])
        self.assertEqual(len(rv.waiting), 1)
        self.assertEqual(rv.waiting[0]["merged"], 4)
        self.assertEqual(len(rv.waiting[0]["reasons"]), 4)

    def test_repeat_of_the_subject_rolls_the_patch_back(self):
        a, b = [r for r in requests() if "province_overstacked" in r["detail"]["reason"]]
        h = a["game_hour"]
        spread = {"operation": None, "reasoning": ["14 divisions on province 3545 in state 66 draw 7.6 supply",
                                                   "spread Armee Ost over two states"],
                  "expect": {"by_days": 30, "quiet": True},
                  "rows": [{"list": "army_layout", "op": "change", "id": "L_ost_k", "set": {"count": 7}}]}
        rv, _ = self.make([spread], latency=0)
        rv.feed(a, h)
        rv.step(h, None)
        rv.step(h + 1, None)
        self.assertEqual(self.current()["army_layout"][1]["count"], 7)
        rv.feed(dict(b, game_hour=h + 10 * DAY), h + 10 * DAY)
        self.assertEqual(self.events(rv)[-1], "folded")
        rv.step(h + 31 * DAY, None)
        self.assertEqual(self.events(rv)[-1], "rolled_back")
        self.assertEqual(self.current()["army_layout"][1]["count"], 14)
        self.assertEqual(self.current()["_meta"]["version"], 3)


class KeyedRows(unittest.TestCase):
    def test_production_rows_by_key_and_inverse(self):
        p = plan()
        patch = floor_patch()
        patch["rows"] = [{"list": "production", "op": "change",
                          "key": {"equipment": "motorized_equipment_1", "from": "1936.1.1"}, "set": {"factories": 5}},
                         {"list": "production", "op": "add",
                          "row": {"equipment": "artillery_equipment_1", "from": "1936.4.1", "factories": 2}},
                         {"section": "stockpile_targets", "op": "set", "set": {"motorized_equipment": 15}}]
        out = rows.apply(p, patch)
        self.assertEqual(out["production"][0]["factories"], 5)
        self.assertEqual(len(out["production"]), 3)
        back = rows.apply_inverse(out, rows.inverse(p, patch))
        self.assertEqual(back["production"], p["production"])
        self.assertEqual(back["stockpile_targets"], p["stockpile_targets"])
        moved = rows.shape_errors(dict(patch, rows=[{"list": "production", "op": "change", "key": {
            "equipment": "motorized_equipment_1", "from": "1936.1.1"}, "set": {"equipment": "x"}}]))
        self.assertIn("ids stay stable", " ".join(moved))

    def test_packet_cap_holds_for_a_request(self):
        req = by_date("1936.03.28")
        trig = triggers.classify(req, plan())[0]
        trig["subject"] = triggers.trigger_subject(trig)
        pkt = packet.build(trig, plan(), None, version=1)
        self.assertFalse(pkt["size"]["over_cap"])
        self.assertEqual(pkt["subject"], ["motorized_equipment", "support_equipment"])


if __name__ == "__main__":
    unittest.main()
