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
                                                  {"code": "resistance_above_target", "text": "z"}]))
        det.snapshot({"date": "1940.01.02.00", "utc": 0, "findings": []})
        self.assertEqual(det.issues[CODE + ":7"]["state"], "ended_unknown")
        self.assertEqual(det.issues["resistance_above_target"]["state"], "ended_unknown")
        self.assertEqual(det.issues["resistance_above_target"]["cause"], "undeclared")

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
                "text": "x", "acts": 2, "overdue": True, "tried": ["ok {}"], "subject": "7", "fix_kinds": ["army_move"],
                "first_seen": "1940.01.01.00", "resolved_at": "1940.01.05.00"}
        self.assertIsNone(lessons_from_issue(store, dict(base, cause="threat_gone"), "resolved", "r"))
        self.assertIsNone(lessons_from_issue(store, dict(base, cause="defended", acts=0), "resolved", "r"))
        # an order naming the state that cannot defend it (an air rebase) is credit, not a fix
        self.assertIsNone(lessons_from_issue(store, dict(base, cause="defended", fix_kinds=["air_rebase"]),
                                             "resolved", "r"))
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
              "fix_kinds": ["army_move"],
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


def _div(i, army, province=1, state=1, supply=80.0):
    return {"id": f"D{i}", "army": army, "province": province, "state": state, "supply": supply}


class UnitKinds(unittest.TestCase):
    """Fleets, air wings, division equipment, overstacked provinces and supply under the one closing
    rule (closure.judge): the kind's reader names the cause, the cause gives the outcome."""

    def setUp(self):
        self.tmp = tempfile.mkdtemp()

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def _run(self, first, second, findings, actions=()):
        det = Detector(self.tmp, write=False)
        det.snapshot(dict(first, date="1940.01.01.00", utc=0, findings=findings), [])
        for a in actions:
            det.action(a)
        det.snapshot(dict(second, date="1940.01.02.00", utc=0, findings=[]), [dict(first, date="1940.01.01.00")])
        return det

    @staticmethod
    def _navy(*tfs):
        return {"navy": {"fleets": [{"fleet": "F", "task_forces": [{"name": n, "ships": s, "mission": m}
                                                                    for n, s, m in tfs]}]}}

    def _end(self, det, key):
        it = det.issues[key]
        return it["state"], it["cause"]

    def test_fleets_used_sunk_and_merged(self):
        f = [{"code": "naval_task_force_idle", "text": "x", "numbers": {"members": ["TF1"]}},
             {"code": "fleet_training_at_war", "text": "y", "numbers": {"members": ["TF2"]}},
             {"code": "reserve_fleet_ships", "text": "z", "numbers": {"members": ["R1"]}}]
        det = self._run(self._navy(("TF1", 5, "hold"), ("TF2", 6, "training"), ("R1", 3, "reserve")),
                        self._navy(("TF1", 5, "patrol"), ("F2", 3, "patrol")), f,
                        [{"id": "m", "status": "Verified",
                          "action": {"kind": "fleet_merge", "subject": "F2", "task_forces": ["R1"]}}])
        self.assertEqual(self._end(det, "naval_task_force_idle"), ("resolved", "answered"))
        self.assertEqual(self._end(det, "fleet_training_at_war"), ("failed", "sunk"))
        self.assertEqual(self._end(det, "reserve_fleet_ships"), ("resolved", "reorganised"))

    def test_a_task_force_whose_ships_are_still_ours_under_another_name_is_not_sunk(self):
        f = [{"code": "naval_task_force_idle", "text": "x", "numbers": {"members": ["TF1"]}}]
        det = self._run(self._navy(("TF1", 5, "hold"), ("TF2", 6, "patrol")),
                        self._navy(("TF2", 11, "patrol")), f)
        self.assertEqual(self._end(det, "naval_task_force_idle"), ("resolved", "reorganised"))

    def test_air_wings_used_and_shot_down(self):
        air = {"air": {"wings": [{"wing": "W1", "aircraft": 100}, {"wing": "W2", "aircraft": 100}]}}
        det = self._run(air, {"air": {"wings": [{"wing": "W1", "aircraft": 100}]}},
                        [{"code": "air_wings_without_mission", "text": "x", "numbers": {"members": ["W1"]}},
                         {"code": "air_away_from_front", "subject": "6", "text": "y", "numbers": {"members": ["W2"]}}])
        self.assertEqual(self._end(det, "air_wings_without_mission"), ("resolved", "answered"))
        self.assertEqual(self._end(det, "air_away_from_front:6"), ("failed", "shot_down"))

    def test_an_unnamed_aggregate_is_used_only_with_as_many_units_as_before(self):
        air = {"air": {"wings": [{"wing": "W1", "aircraft": 100}, {"wing": "W2", "aircraft": 100}]}}
        det = self._run(air, air, [{"code": "air_wings_without_mission", "text": "x"}])
        self.assertEqual(self._end(det, "air_wings_without_mission"), ("resolved", "used"))
        det = self._run(air, {"air": {"wings": [{"wing": "W1", "aircraft": 100}]}},
                        [{"code": "air_wings_without_mission", "text": "x"}])
        self.assertEqual(self._end(det, "air_wings_without_mission"), ("ended_unknown", "fewer_units"))

    def test_unnamed_task_forces_merged_without_a_ship_lost_and_a_game_alert_named_after_itself(self):
        f = [{"code": "reserve_fleet_ships", "text": "z"},
             {"code": "game_alert:admiral_assignable", "subject": "admiral_assignable", "text": "a"}]
        det = self._run(self._navy(("R1", 3, "reserve"), ("R2", 2, "reserve"), ("TF", 5, "patrol")),
                        self._navy(("R1", 5, "patrol"), ("TF", 5, "patrol")), f)
        self.assertEqual(self._end(det, "reserve_fleet_ships"), ("resolved", "reorganised"))
        # the alert's subject is its own name, not a task force that was sunk
        self.assertEqual(self._end(det, "game_alert:admiral_assignable:admiral_assignable"),
                         ("resolved", "reorganised"))

    def test_the_games_aggregate_equipment_alert(self):
        def stock(short, n):
            return {"production": {"stockpile": [{"archetype": "a", "stockpile": 0, "fielded_short": short}]},
                    "land": {"division_count": n}}
        f = [{"code": "game_alert:division_no_equipment", "subject": "division_no_equipment", "text": "x"}]
        self.assertEqual(self._end(self._run(stock(40, 30), stock(0, 30), f),
                                   "game_alert:division_no_equipment:division_no_equipment"), ("resolved", "supplied"))
        self.assertEqual(self._end(self._run(stock(40, 30), stock(0, 25), f),
                                   "game_alert:division_no_equipment:division_no_equipment"), ("failed", "need_lost"))

    def test_division_equipment_supplied_ran_out_and_need_lost(self):
        def stock(rows, n):
            return {"production": {"stockpile": [dict(archetype=a, stockpile=s, fielded_short=sh) for a, s, sh in rows]},
                    "land": {"division_count": n}}
        f = [{"code": "equipment_short", "subject": "art", "text": "a"},
             {"code": "equipment_depleting", "subject": "inf", "text": "b"},
             {"code": "equipment_short", "subject": "sup", "text": "c"}]
        first = stock([("art", 0, 50), ("inf", 100, 0), ("sup", 0, 20)], 40)
        det = self._run(first, stock([("art", 30, 0), ("inf", 0, 10), ("sup", 0, 0)], 40), f)
        self.assertEqual(self._end(det, "equipment_short:art"), ("resolved", "supplied"))
        self.assertEqual(self._end(det, "equipment_depleting:inf"), ("failed", "ran_out"))
        self.assertEqual(self._end(det, "equipment_short:sup"), ("resolved", "supplied"))
        det = self._run(first, stock([("art", 30, 0), ("inf", 100, 0), ("sup", 0, 0)], 31), f)
        self.assertEqual(self._end(det, "equipment_short:sup"), ("failed", "need_lost"))

    def test_an_overstacked_province_spread_destroyed_or_lost(self):
        f = [{"code": "province_overstacked", "subject": "100", "text": "x"},
             {"code": "province_overstacked", "subject": "200", "text": "y"},
             {"code": "province_overstacked", "subject": "300", "text": "z"}]
        first = {"stacking": {"provinces": [{"province": 100, "state": 1, "divisions": 2},
                                            {"province": 200, "state": 2, "divisions": 2},
                                            {"province": 300, "state": 3, "divisions": 1}]},
                 "land": {"divisions": [_div(1, "A", 100), _div(2, "A", 100), _div(3, "B", 200), _div(4, "B", 200),
                                        _div(5, "C", 300, 3)]},
                 "wars": {"at_war": True, "states_controlled": [1, 2, 3]}}
        second = {"stacking": {"provinces": []},
                  "land": {"divisions": [_div(1, "A", 101), _div(2, "A", 102), _div(5, "C", 301, 4)]},
                  "wars": {"at_war": True, "states_controlled": [1, 2], "own_states_lost": [{"state": 3}]}}
        det = self._run(first, second, f)
        self.assertEqual(self._end(det, "province_overstacked:100"), ("resolved", "spread"))
        self.assertEqual(self._end(det, "province_overstacked:200"), ("failed", "destroyed"))
        self.assertEqual(self._end(det, "province_overstacked:300"), ("failed", "lost"))

    def test_supply_recovered_halted_or_starved_out(self):
        def land(divs, mean, executing=()):
            armies = {}
            for d in divs:
                armies.setdefault(d["army"], []).append(d["supply"])
            return {"land": {"divisions": divs, "armies": [{"army": a, "supply_mean": sum(v) / len(v),
                                                            "executing": a in executing}
                                                           for a, v in armies.items()]},
                    "stacking": {"supply_mean": mean}}
        first = land([_div(1, "A", supply=20), _div(2, "A", supply=30), _div(3, "B", supply=10),
                      _div(4, "B", supply=80), _div(5, "C", supply=40), _div(6, "E", supply=40)], 36,
                     executing=("C", "E"))
        second = land([_div(1, "A", supply=70), _div(2, "A", supply=70), _div(4, "B", supply=80),
                       _div(5, "C", supply=40), _div(6, "E", supply=40)], 65, executing=("E",))
        f = [{"code": "starving_hubs_low", "subject": "A", "text": "a"},
             {"code": "starving_hubs_low", "subject": "B", "text": "b"},
             {"code": "starving_hubs_low", "subject": "C", "text": "c"},
             {"code": "starving_hubs_low", "subject": "E", "text": "e"}]
        det = self._run(first, second, f)
        self.assertEqual(self._end(det, "starving_hubs_low:A"), ("resolved", "supplied"))
        self.assertEqual(self._end(det, "starving_hubs_low:B"), ("failed", "starved_out"))
        self.assertEqual(self._end(det, "starving_hubs_low:C"), ("resolved", "halted"))
        self.assertEqual(self._end(det, "starving_hubs_low:E"), ("ended_unknown", "supply_flat"))
        det = self._run(first, second, [{"code": "supply_collapsing", "text": "s"}])
        self.assertEqual(self._end(det, "supply_collapsing"), ("resolved", "supplied"))  # survivors better
        third = land([_div(1, "A", supply=20), _div(2, "A", supply=30), _div(4, "B", supply=80),
                      _div(5, "C", supply=40), _div(6, "E", supply=40)], 42)
        det = self._run(first, third, [{"code": "supply_collapsing", "text": "s"}])
        self.assertEqual(self._end(det, "supply_collapsing"), ("failed", "starved_out"))

    def test_an_order_naming_a_member_is_credited(self):
        det = Detector(self.tmp, write=False)
        det.snapshot({"date": "1940.01.01.00", "utc": 0, "findings": [
            {"code": "naval_task_force_idle", "text": "x", "numbers": {"members": ["TF1"]}}]})
        det.action({"id": "a", "status": "Verified", "action": {"kind": "fleet_mission", "task_force": "TF9"}})
        self.assertEqual(det.issues["naval_task_force_idle"]["acts"], 0)
        det.action({"id": "b", "status": "Verified", "action": {"kind": "fleet_mission", "task_force": "TF1"}})
        self.assertEqual(det.issues["naval_task_force_idle"]["acts"], 1)


class OwnReorganisation(unittest.TestCase):
    """An army that vanishes because of our own merge, rename or disband is not a loss, whoever gave
    the order: the recorded orders (executor ledger or a player tool's call) or the roster say so."""

    def setUp(self):
        self.tmp = tempfile.mkdtemp()

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def _first(self, det, code="army_without_general"):
        land = {"armies": [{"army": "A1"}, {"army": "A2"}],
                "divisions": [_div(1, "A1"), _div(2, "A1"), _div(3, "A2")]}
        snap = {"date": "1940.01.01.00", "utc": 0, "land": land, "wars": {"at_war": True},
                "battles": {"readable": True, "list": [{"province": 1}]},
                "findings": [{"code": code, "subject": "A1", "text": "x"}]}
        det.snapshot(snap, [])
        return snap

    def test_a_merge_by_a_player_tool_call_outside_the_issues_lane(self):
        det = Detector(self.tmp, write=False)
        first = self._first(det)   # lane command: an army_merge is not its order kind
        det.call({"tool": "hoi4_army_merge", "source": "player", "utc": 1,
                  "args": {"source": "A1", "target": "A2", "request_id": "r1"},
                  "body": {"receipt": {"status": "Verified"}}})
        det.snapshot({"date": "1940.01.02.00", "utc": 0, "land": {"armies": [{"army": "A2"}]}, "findings": []},
                     [first])
        it = det.issues["army_without_general:A1"]
        self.assertEqual((it["state"], it["cause"]), ("resolved", "reorganised"))

    def test_a_rename_by_hand_read_from_the_roster(self):
        det = Detector(self.tmp, write=False)
        first = self._first(det)
        land = {"armies": [{"army": "Heer"}, {"army": "A2"}],
                "divisions": [_div(1, "Heer"), _div(2, "Heer"), _div(3, "A2")]}
        det.snapshot({"date": "1940.01.02.00", "utc": 0, "land": land, "findings": []}, [first])
        it = det.issues["army_without_general:A1"]
        self.assertEqual((it["state"], it["cause"]), ("resolved", "reorganised"))

    def test_a_disband_in_the_executor_ledger_and_a_destroyed_army(self):
        det = Detector(self.tmp, write=False)
        first = self._first(det)
        det.action({"id": "d", "status": "Verified",
                    "action": {"kind": "division_disband", "army": "A1", "divisions": ["D1", "D2"]}})
        det.snapshot({"date": "1940.01.02.00", "utc": 0, "findings": [],
                      "land": {"armies": [{"army": "A2"}], "divisions": [_div(3, "A2")]}}, [first])
        self.assertEqual(det.issues["army_without_general:A1"]["cause"], "reorganised")
        det = Detector(self.tmp, write=False)
        first = self._first(det)
        det.snapshot({"date": "1940.01.02.00", "utc": 0, "findings": [],
                      "land": {"armies": [{"army": "A2"}], "divisions": [_div(3, "A2")]}}, [first])
        it = det.issues["army_without_general:A1"]
        self.assertEqual((it["state"], it["cause"]), ("failed", "army_gone"))  # its divisions were in battle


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
