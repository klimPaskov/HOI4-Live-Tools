"""Urgent facts reach the planner and always get their update (owner, 13 Dec): a change of government, a lost state, a
plan key the game refuses, an idle slot. While a model update is in flight an urgent fact gets its computed default
at once in the default-only lane (F4). Invented names."""

import json
import os
import tempfile
import threading
import unittest

from hoi4_live.planner import keys, triggers as tg, worker as pw
from hoi4_live.planner.state import StateBuilder, day_of

PLAN = {"_meta": {"version": 1}, "focus_path": ["F_old_a", "F_old_b"], "research_path": [],
        "production": [{"equipment": "tank_x_1", "factories": 5}], "war": {"enemies": []}, "checkpoints": [],
        "politics_auto": {"order": [{"category": "military_staff", "slot": 2, "ideas": ["adv_gone"]}]}}


def overview(country, date="1941.09.21.04"):
    return {"date": {"text": date}, "paused": False, "player": "AAA", "country": country,
            "research": [{"slot": 0, "researching": "t1"}], "focus": {"key": None}}


class Facts(unittest.TestCase):
    def test_a_new_government_is_one_event(self):
        s = StateBuilder()
        s.feed("hoi4_overview", overview("Kingdom of Aland"))
        self.assertEqual(s.take_events(), [])
        s.feed("hoi4_overview", overview("Aland Republic", "1941.09.21.05"))
        ev = s.take_events()
        self.assertEqual([e["kind"] for e in ev], ["government_changed"])
        self.assertEqual(s.snapshot()["country"], "Aland Republic")
        fired = tg.Triggers().evaluate(PLAN, s.snapshot(), {}, ev)
        self.assertEqual(fired[0]["kind"], "regime_changed")
        self.assertIn("regime_changed", tg.urgent_kinds(fired))

    def test_snapshot_ideology(self):
        s = StateBuilder()
        s.feed("hoi4_state_snapshot", {"reads": {"overview": overview("A"), "intelligence": {"ruling_ideology": "x"}}})
        s.take_events()
        s.feed("hoi4_state_snapshot", {"reads": {"overview": overview("A"), "intelligence": {"ruling_ideology": "y"}}})
        self.assertEqual([e["kind"] for e in s.take_events()], ["government_changed"])

    def test_lost_state_idle_slot_and_refused_key_fire_urgent(self):
        day = day_of("1941.01.01")
        events = [{"kind": "own_state_lost", "day": day, "detail": {"state": 7}},
                  {"kind": "alert_raised", "day": day, "detail": {"alert": "no_national_focus"}},
                  {"kind": "plan_key_refused", "day": day, "detail": {"domain": "focus", "key": "F_old_a"}}]
        fired = tg.Triggers().evaluate(PLAN, {"day": day, "wars": []}, {}, events)
        kinds = {t["kind"] for t in fired}
        self.assertTrue({"state_lost", "slot_idle", "key_refused"} <= kinds, kinds)
        self.assertEqual(tg.value(fired), 9)

    def test_refused_plan_keys_from_the_executors_memory(self):
        pstate = {"failures": {'hoi4_focus_start {"focus":"F_old_a"}': [1, 2, 3],
                               'hoi4_production_add {"equipment":"tank_x_1","factories":5}': [4, 5],
                               'hoi4_focus_start {"focus":"F_not_in_plan"}': [1, 2],
                               'hoi4_research_start {"tech":"t9"}': [1]},
                  "repeats_stopped": {'hoi4_politics_choose {"category":"military_staff","idea":"adv_gone","slot":2}':
                                      {"by_ledger": 30, "by_lesson": 0}}}
        got = {(k["domain"], k["key"]) for k in keys.refused(PLAN, pstate)}
        self.assertEqual(got, {("focus", "F_old_a"), ("production", "tank_x_1"), ("politics", "adv_gone")})


class Game:
    def __init__(self):
        self.country = "Kingdom of Aland"

    def call(self, name, args):
        if name == "hoi4_overview":
            return False, overview(self.country)
        if name == "hoi4_observe":
            return False, {"seq": 0, "changes": []}
        return True, {"error": {"code": "unsupported"}}


class Slow:
    name = "model"

    def __init__(self):
        self.release, self.started = threading.Event(), threading.Event()

    def propose(self, folder, escalated):
        self.started.set()
        self.release.wait(5)
        return {"patch": {"ops": []}, "seconds": 1.0, "tokens": 1, "role": "planner"}


class FastLane(unittest.TestCase):
    def test_an_urgent_fact_during_a_model_call_gets_a_default_only_update(self):
        d = tempfile.mkdtemp()
        with open(os.path.join(d, "plan.json"), "w") as f:
            json.dump(PLAN, f)
        g = Game()
        slow = Slow()
        now = [0.0]
        w = pw.PlannerWorker(d, g.call, clock=lambda: now[0], proposer=slow)
        w.read()
        w.updater.deferred = []
        # a model update in flight
        w.thread = threading.Thread(target=slow.propose, args=(d, False))
        w.thread.start()
        self.assertTrue(slow.started.wait(5))
        g.country = "Aland Republic"
        w.read()
        fired = w.step()
        self.assertEqual([t["kind"] for t in fired], ["regime_changed"])
        w.fast.join(5)
        with open(os.path.join(d, "planner", "journal.jsonl")) as f:
            entry = json.loads(f.readline())
        self.assertFalse(entry["model"])                     # default only, no model wait
        self.assertEqual([t["id"] for t in w.updater.deferred], [fired[0]["id"]])   # the model gets it next
        slow.release.set()
        w.thread.join(5)


if __name__ == "__main__":
    unittest.main()
