"""Row 13 (stream 2): the monitor re-evaluates its issues when the war state, the government or the country's
existence changes; an issue whose subject is gone stops being raised and closes; the rows the executor keeps
sending anyway are one technical issue; the list a model or a person reads is the short list. Invented
snapshots only."""
import os
import shutil
import tempfile
import unittest

from hoi4_live.observe import relevance, sitrep
from hoi4_live.observe.issues import Detector


def snap(date, country="Reich", at_war=True, armies=("A1",), battles=(11,), enemies=("XXX",), divisions=10,
         states=(1, 2), omissions=(), findings=None):
    s = {"date": date, "utc": 0, "country": country,
         "wars": {"at_war": at_war, "enemies": list(enemies), "states_controlled": list(states),
                  "own_states_lost": [], "threatened": [], "per_enemy": {}},
         "land": {"armies": [{"army": a, "divisions": 5, "orders": []} for a in armies], "groups": [],
                  "division_count": divisions},
         "battles": {"readable": True, "list": [{"province": p} for p in battles]},
         "omissions": list(omissions), "alerts": []}
    if findings is not None:
        s["findings"] = findings
    return s


def duty(cls, subject, days=3):
    return {"item": f"duty:{cls}:{subject}", "todo": f"{cls} {subject}", "days_open": days, "severity": "high"}


WAR_ROWS = [duty("battle_being_lost", 11), duty("losing_exchange", "XXX"), duty("threatened_state_undefended", 2)]


class Moot(unittest.TestCase):
    def test_split_and_the_causes(self):
        self.assertEqual(relevance.split("duty:battle_being_lost:11"), ("battle_being_lost", "11"))
        self.assertEqual(relevance.split("game_alert:mio_traits:mio_traits"), ("mio_traits", None))
        self.assertEqual(relevance.split("army_without_order", "A1"), ("army_without_order", "A1"))
        peace = snap("1941.10.01.00", at_war=False, armies=(), battles=(), enemies=(), divisions=0)
        self.assertEqual(relevance.moot("duty:battle_being_lost:11", None, peace, False), "war_ended")
        war = snap("1941.10.01.00", armies=("A2",), battles=(12,))
        self.assertEqual(relevance.moot("duty:battle_being_lost:11", None, war, True), "subject_gone")
        self.assertEqual(relevance.moot("army_without_order", "A1", war, True), "subject_gone")
        self.assertIsNone(relevance.moot("army_without_order", "A2", war, True))
        self.assertEqual(relevance.moot("checkpoint_missed", "cp1", war, True, reg_changed=True), "regime_changed")
        gone = snap("1941.10.01.00", at_war=False, states=(), divisions=0)
        self.assertEqual(relevance.moot("research_slot_idle", None, gone, False), "country_gone")
        # an absent read is never taken as a loss
        blind = {"date": "1941.10.01.00", "land": {}, "wars": {}}
        self.assertIsNone(relevance.moot("army_without_order", "A1", blind, False))
        self.assertIsNone(relevance.moot("duty:battle_being_lost:11", None, blind, False))


class AfterThePeace(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def test_war_rows_close_at_the_peace_and_the_stale_ones_are_one_issue(self):
        det = Detector(self.tmp, write=False)
        s1 = snap("1941.09.01.00", omissions=WAR_ROWS)
        det.snapshot(s1, [])
        self.assertTrue(all(k in det.issues for k in ("duty:battle_being_lost:11", "duty:losing_exchange:XXX")))
        # the country capitulates and takes a new name; the executor keeps listing its war rows
        s2 = snap("1941.09.25.00", country="Republic", at_war=False, armies=(), battles=(), enemies=(),
                  divisions=0, omissions=WAR_ROWS)
        det.snapshot(s2, [s1])
        open_keys = {i["key"] for i in det.open_issues()}
        self.assertFalse(open_keys & {"duty:battle_being_lost:11", "duty:losing_exchange:XXX",
                                      "duty:threatened_state_undefended:2"})
        self.assertIn("stale_rows", open_keys)
        st = det.issues["stale_rows"]
        self.assertEqual(st["numbers"]["rows"], 3)
        self.assertEqual(st["numbers"]["by_cause"], {"war_ended": 3})
        self.assertEqual(st["class"], "technical")
        # a later snapshot with the same rows raises nothing new
        n = len(det.issues)
        det.snapshot(snap("1942.01.01.00", country="Republic", at_war=False, armies=(), battles=(), enemies=(),
                          divisions=0, omissions=WAR_ROWS), [s2])
        self.assertEqual(len(det.issues), n)
        # the executor stops listing them: the stale issue closes too
        det.snapshot(snap("1942.02.01.00", country="Republic", at_war=False, armies=(), battles=(), enemies=(),
                          divisions=0), [s2])
        self.assertNotIn("stale_rows", {i["key"] for i in det.open_issues()})

    def test_a_regime_change_closes_the_old_plans_checkpoints(self):
        det = Detector(self.tmp, write=False)
        cp = [{"item": "checkpoint_missed:cp_x", "todo": "checkpoint cp_x is past", "days_open": 40}]
        s1 = snap("1941.09.01.00", omissions=cp)
        det.snapshot(s1, [])
        self.assertIn("checkpoint_missed:cp_x", {i["key"] for i in det.open_issues()})
        det.snapshot(snap("1941.09.25.00", country="Republic", at_war=False, battles=(), enemies=(), omissions=cp),
                     [s1])
        it = det.issues["checkpoint_missed:cp_x"]
        self.assertEqual((it["state"], it["cause"]), ("ended_unknown", "regime_changed"))
        self.assertEqual(det.regime, ("Republic", False))

    def test_the_short_list_is_one_row_per_class_worst_first(self):
        det = Detector(self.tmp, write=False)
        rows = [duty("province_overstacked", p) for p in range(1, 30)] + [duty("battle_being_lost", 11)]
        det.snapshot(snap("1940.01.01.00", omissions=rows), [])
        now, classes = det.now_rows()
        duties = [r for r in now if r["key"].startswith("duty:")]
        self.assertEqual(len(duties), 2)                      # 30 duty rows, two classes
        self.assertEqual(classes, len(now))
        over = [r for r in now if r["key"].startswith("duty:province_overstacked")][0]
        self.assertEqual(over["stands_for"], 29)
        text = det.render()
        self.assertLess(len(text.splitlines()), 12)
        self.assertIn("(+28 more of it)", text)


class SitrepShortList(unittest.TestCase):
    def test_moot_findings_are_left_out_and_the_list_is_cut(self):
        fs = [{"code": f"duty:battle_being_lost:{p}", "severity": "high", "text": f"battle {p}"} for p in range(5)]
        fs += [{"code": f"thing_{i}", "severity": "medium", "text": f"thing {i}"} for i in range(20)]
        peace = snap("1942.01.01.00", at_war=False, battles=(), enemies=())
        rows, gone, more = sitrep.short_list(peace, fs)
        self.assertEqual(gone, 5)
        self.assertEqual(len(rows), sitrep.WRONG_ROWS)
        self.assertEqual(more, 20 - sitrep.WRONG_ROWS)


if __name__ == "__main__":
    unittest.main()
