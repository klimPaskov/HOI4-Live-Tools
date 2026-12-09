"""Issue pipeline integrity (class C4): an issue's end needs a cause, credit needs a matching target,
and only a cause-matched fix teaches "worked"."""
import os
import shutil
import tempfile
import unittest

from hoi4_live.observe.issues import Detector
from hoi4_live.observe.lessons import LessonStore, lessons_from_issue

CODE = "threatened_state_undefended"


class ClosureRule(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def _snap(self, date, findings, wars=None, **extra):
        return dict({"date": date, "utc": 0, "wars": dict({"at_war": True}, **(wars or {})), "findings": findings},
                    **extra)

    def test_a_threatened_state_defended_is_resolved_and_one_held_by_the_enemy_failed(self):
        det = Detector(self.tmp, write=False)
        f = [{"code": CODE, "subject": "7", "text": "x"}, {"code": CODE, "subject": "8", "text": "y"}]
        det.snapshot(self._snap("1940.01.01.00", f, {"states_controlled": [7, 8, 9]}))
        det.snapshot(self._snap("1940.01.03.00", [], {
            "states_controlled": [7, 9], "own_states_lost": [{"state": 8}],
            "threatened": [{"state": 7, "defended": True}]}))
        self.assertEqual((det.issues[CODE + ":7"]["state"], det.issues[CODE + ":7"]["cause"]), ("resolved", "defended"))
        self.assertEqual((det.issues[CODE + ":8"]["state"], det.issues[CODE + ":8"]["cause"]), ("failed", "lost"))

    def test_an_unreadable_end_and_an_undeclared_class_close_as_ended_unknown(self):
        det = Detector(self.tmp, write=False)
        det.snapshot(self._snap("1940.01.01.00", [{"code": CODE, "subject": "7", "text": "x"},
                                                  {"code": "supply_collapsing", "text": "z"}]))
        det.snapshot({"date": "1940.01.02.00", "utc": 0, "findings": []})
        self.assertEqual(det.issues[CODE + ":7"]["state"], "ended_unknown")
        self.assertEqual(det.issues["supply_collapsing"]["state"], "ended_unknown")
        self.assertEqual(det.issues["supply_collapsing"]["cause"], "undeclared")

    def test_an_army_that_vanished_is_failed_unless_our_order_merged_it(self):
        det = Detector(self.tmp, write=False)
        fs = [{"code": "army_without_order", "subject": "A1", "text": "a"},
              {"code": "army_without_order", "subject": "A2", "text": "b"}]
        armies = {"armies": [{"army": "A1"}, {"army": "A2"}, {"army": "A3"}]}
        det.snapshot(self._snap("1940.01.01.00", fs, land=armies))
        det.action({"id": "m1", "status": "Verified", "action": {"kind": "army_merge", "source": "A2", "target": "A3"}})
        det.snapshot(self._snap("1940.01.02.00", [], land={"armies": [{"army": "A3"}]}))
        self.assertEqual(det.issues["army_without_order:A1"]["state"], "failed")
        self.assertEqual(det.issues["army_without_order:A2"]["state"], "resolved")
        self.assertEqual(det.issues["army_without_order:A2"]["cause"], "reorganised")

    def test_an_order_is_credited_only_to_the_issue_whose_subject_it_names(self):
        det = Detector(self.tmp, write=False)
        f = [{"code": CODE, "subject": "7", "text": "x"}, {"code": CODE, "subject": "8", "text": "y"},
             {"code": "research_slot_idle", "text": "r"}]
        det.snapshot(self._snap("1940.01.01.00", f, {"states_controlled": [7, 8]}))
        det.action({"id": "a", "status": "Verified", "action": {"kind": "army_move", "army": "A", "state_id": 8}})
        det.action({"id": "b", "status": "Verified", "action": {"kind": "air_rebase", "wing": "W", "state_id": 99}})
        det.action({"id": "c", "status": "Verified", "action": {"kind": "research_start", "technology": "t"}})
        self.assertEqual(det.issues[CODE + ":7"]["acts"], 0)
        self.assertEqual(det.issues[CODE + ":8"]["acts"], 1)
        self.assertEqual(det.issues[CODE + ":8"]["state"], "acted")
        # a pool has no target to name: the owning lane's order kind is the match
        self.assertEqual(det.issues["research_slot_idle"]["acts"], 1)

    def test_worked_needs_a_fix_cause_and_a_matching_order(self):
        store = LessonStore(os.path.join(self.tmp, "learned"))
        base = {"code": CODE, "key": CODE + ":7", "class": "gameplay", "origin": "snapshot", "lane": "war",
                "text": "x", "acts": 2, "overdue": True, "tried": ["ok {}"], "subject": "7",
                "first_seen": "1940.01.01.00", "resolved_at": "1940.01.05.00"}
        self.assertIsNone(lessons_from_issue(store, dict(base, cause="threat_gone"), "resolved", "r"))
        self.assertIsNone(lessons_from_issue(store, dict(base, cause="defended", acts=0), "resolved", "r"))
        le = lessons_from_issue(store, dict(base, cause="defended"), "resolved", "r")
        self.assertEqual(le["outcome"], "worked")
        fail = lessons_from_issue(store, dict(base, cause="lost", acts=0, tried=[]), "failed", "r2")
        self.assertEqual(fail["outcome"], "failed")
        self.assertIn("lost", fail["statement"])
        # the failure contradicts the worked lesson of the same situation
        self.assertEqual(store.get(le["id"])["contradictions"], 1)
        self.assertIsNone(lessons_from_issue(store, dict(base, cause="unreadable"), "ended_unknown", "r"))

    def test_bed_lessons_carry_the_beds_preconditions(self):
        store = LessonStore(os.path.join(self.tmp, "learned"))
        it = {"code": CODE, "key": CODE + ":7", "class": "gameplay", "origin": "snapshot", "lane": "war",
              "text": "x", "acts": 1, "overdue": True, "tried": [], "subject": "7", "cause": "defended",
              "first_seen": "1940.01.01.00", "resolved_at": "1940.01.05.00"}
        bed = {"name": "bed1", "preconditions": ["at_war_with:X", "own_state_threatened"]}
        le = lessons_from_issue(store, it, "resolved", "bed1", bed=bed)
        self.assertEqual(le["beds"], [{"run": "bed1", "preconditions": bed["preconditions"]}])

    def test_echo_rows_fold_into_their_parent(self):
        det = Detector(self.tmp, write=False)
        det.snapshot(self._snap("1940.01.01.00", [{"code": "research_slot_idle", "text": "r"}]))
        det.snapshot(self._snap("1940.01.02.00", [
            {"code": "research_slot_idle", "text": "r"},
            {"code": "issue:research_slot_idle", "text": "echo", "owner": "server omissions"},
            {"code": "lane_wait_outlived", "subject": "issue:research_slot_idle", "text": "echo 2"},
            {"code": "issue:never_seen_parent", "text": "echo 3", "owner": "server omissions"}]))
        self.assertEqual(sorted(det.issues), ["research_slot_idle"])
        self.assertEqual(det.issues["research_slot_idle"]["echoes"], 2)


class Relearn(unittest.TestCase):
    def test_a_stored_worked_lesson_from_a_lost_state_is_not_admitted_and_the_old_store_is_untouched(self):
        import json
        from hoi4_live.observe.relearn import audit
        tmp = tempfile.mkdtemp()
        try:
            old = os.path.join(tmp, "learned")
            LessonStore(old).learn({"code": CODE, "when": "any"}, "cleared after the war lane acted", "worked",
                                   "runx 1940.01.01.00..1940.01.09.00: x", "run:runx", tried="ok {}")
            path = os.path.join(old, "lessons", CODE + "_worked.json")

            def text():
                with open(path, encoding="utf-8") as f:
                    return f.read()
            before = text()
            run = os.path.join(tmp, "runs", "runx")
            os.makedirs(os.path.join(run, "state"))
            for name in ("calls.jsonl", "game-actions.jsonl"):
                open(os.path.join(run, name), "w").close()
            # the state is threatened for ten days past its deadline, an unrelated war order
            # passes, then the state falls
            for i, (date, wars) in enumerate([
                    ("1940.01.01.00", {"states_controlled": [7, 9], "threatened": [{"state": 7, "defended": False}]}),
                    ("1940.01.06.00", {"states_controlled": [7, 9], "threatened": [{"state": 7, "defended": False}]}),
                    ("1940.01.09.00", {"states_controlled": [9], "own_states_lost": [{"state": 7}]})]):
                snap = {"date": date, "utc": 1000 + i * 100, "wars": dict({"at_war": True}, **wars)}
                with open(os.path.join(run, "state", date + ".json"), "w", encoding="utf-8") as f:
                    json.dump(snap, f)
            with open(os.path.join(run, "game-actions.jsonl"), "w", encoding="utf-8") as f:
                f.write(json.dumps({"id": "a1", "status": "Verified", "unix_ms": 1150000,
                                    "action": {"kind": "air_rebase", "wing": "W", "state_id": 9}}) + "\n")
            s = audit(old, os.path.join(tmp, "learned-new"), [run])
            self.assertEqual(s["per_run"]["runx"]["not_admitted"], [CODE + "_worked"])
            self.assertEqual(s["runs_rederived"]["runx"]["closes"], {"failed": 1})
            self.assertEqual(text(), before)
        finally:
            shutil.rmtree(tmp, ignore_errors=True)
