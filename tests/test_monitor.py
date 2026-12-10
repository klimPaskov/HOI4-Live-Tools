"""The run monitor (hoi4_live/observe): issue detection, the response path, escalation packets,
lessons and costs, over fixtures cut from real runs (tests/fixtures/monitor/)."""
import json
import os
import shutil
import sys
import tempfile
import unittest
from pathlib import Path

from hoi4_live.observe import issue_rules as R
from hoi4_live.observe.escalation import ACTED, MAX_PACKET_CHARS, Escalator, build_packet, gate_kind, validate_answer
from hoi4_live.observe.issues import Detector
from hoi4_live.observe.runlogs import game_days
from hoi4_live.observe.lessons import LessonStore, lessons_from_issue, walk
from hoi4_live.observe.monitor import Monitor
from hoi4_live.observe.runlogs import date_of_days, game_days

FIX = os.path.join(os.path.dirname(__file__), "fixtures", "monitor")
SEED = os.path.join(os.path.dirname(__file__), "..", "hoi4_live", "observe", "lessons_seed.json")


def fixture(name):
    with open(os.path.join(FIX, name), encoding="utf-8") as f:
        return json.load(f)


def snap(date, findings, at_war=True, **extra):
    return dict({"date": date, "utc": 0, "wars": {"at_war": at_war}, "findings": findings}, **extra)


def finding(code, text, subject=None, severity="high", **numbers):
    return {"code": code, "severity": severity, "text": text, "subject": subject, "numbers": numbers}


def events(out):
    with open(os.path.join(out, "issues.jsonl"), encoding="utf-8") as f:
        return [json.loads(line) for line in f]


def write_run(tmp_path, calls=(), actions=(), server=(), snaps=()):
    run = tmp_path / "run"
    (run / "state").mkdir(parents=True)
    with open(run / "calls.jsonl", "w") as f:
        for c in calls:
            f.write(json.dumps(c) + "\n")
    with open(run / "game-actions.jsonl", "w") as f:
        for a in actions:
            f.write(json.dumps(a) + "\n")
    with open(run / "mcp.stderr", "w") as f:
        for a in server:
            f.write("[action] " + json.dumps(a) + "\n")
    for i, s in enumerate(snaps):
        (run / "state" / f"{i:05d}.json").write_text(json.dumps(s))
    return str(run)


def overdue_issue(tmp_path, code="province_overstacked"):
    det = Detector(str(tmp_path))
    det.snapshot(snap("1940.05.10.00", [finding(code, "63 divisions on 4 provinces, supply 21-30%", "3230")]))
    det.snapshot(snap("1940.05.20.00", [finding(code, "63 divisions on 4 provinces, supply 21-30%", "3230")]))
    return det, det.issues[f"{code}:3230"]



class MonitorTest(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp, True)

    # --- the calendar ----------------------------------------------------------------------------------

    def test_judge_rows_reach_the_watcher_output(self):
        # w215a: the judge's raise was in mcp.stderr and the feed, but watch.out held only its stop line
        import contextlib
        import io
        row = {"schema": 1, "kind": "operation_failing", "state": "raised", "operation": "op_france",
               "verdict": "failing", "severity": "high", "game_hour": 60797823, "since_hour": 60797823,
               "day": 8.67, "checkpoint": None, "summary": "operation op_france day 8.67: progress 0.0",
               "evidence": {"progress": 0.0}, "source": "operational_judge"}
        run = write_run(self.tmp, server=[{"unix_ms": 1, "kind": "x"}])
        with open(os.path.join(run, "mcp.stderr"), "a") as f:
            f.write("[judge] " + json.dumps(row) + "\n")
            f.write("[ops] {\"notes\": {}}\n")
        mon = Monitor(run, history={})
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            mon.poll()
            mon.poll()  # read once: a second poll prints nothing new
        lines = [l for l in out.getvalue().splitlines() if " judge " in l]
        self.assertEqual(len(lines), 1, out.getvalue())
        got = json.loads(lines[0][lines[0].index("{"):])
        self.assertEqual(got, row)
        with open(os.path.join(run, "judge.jsonl")) as f:
            self.assertEqual([json.loads(l) for l in f], [row])

    def test_game_days_round_trip_and_order(self):
        d = game_days("1940.05.10.21")
        assert date_of_days(d) == "1940.05.10"
        assert game_days("1941.01.01") - game_days("1940.12.31") == 1
        assert game_days("1940.03.01") - game_days("1940.02.28") == 1  # the game has no leap days


    # --- detection: state issues (snapshot findings) -----------------------------------------------------

    def test_air_force_left_over_a_pacified_region_is_a_gameplay_issue_with_a_war_deadline(self):
        tmp_path = self.tmp
        # g17n, January 1940: 11 fighter wings over Western Poland three months after its capitulation
        det = Detector(str(tmp_path))
        det.snapshot(snap("1940.01.02.12", [finding(
            "air_away_from_front", "11 wings (1100 planes) fly air_superiority over Western Poland, no enemy there",
            subject="Western Poland", wings=11)]))
        it = det.issues["air_away_from_front:Western Poland"]
        assert (it["class"], it["lane"], it["severity"]) == ("gameplay", "air_plan", "high")
        assert it["deadline"] == "1940.01.05"  # 3 days at war
        assert "air_plan" in det.render()


    def test_planning_at_the_declaration_counts_only_attacking_armies(self):
        # s7n (24 Nov 2026): the Westwall hold (area defence, a front with no offensive) was
        # counted as an attacker with 0 planning
        det = Detector(str(self.tmp))
        armies = [
            {"army": "Hold", "divisions": 24, "planning": {"mean": 0.0},
             "orders": [{"kind": "area_defense", "offensives": []}]},
            {"army": "West", "divisions": 16, "planning": {"mean": 0.0},
             "orders": [{"kind": "front", "offensives": []}]},
            {"army": "Nord", "divisions": 23, "planning": {"mean": 0.36},
             "orders": [{"kind": "front", "offensives": [{"id": 1}]}]},
        ]
        det.snapshot(snap("1939.09.01.01", [], trigger="war_declared:POL", land={"armies": armies}))
        assert not [k for k in det.issues if k.startswith("planning_low_at_declaration")]
        armies[2]["planning"]["mean"] = 0.02
        det.snapshot(snap("1939.09.01.02", [], trigger="war_declared:POL", land={"armies": armies}))
        assert [k for k in det.issues if k.startswith("planning_low_at_declaration")]

    def test_transport_wings_standing_by_are_not_idle(self):
        from hoi4_live.observe import findings as fm
        a = {"wings": [{"wing": "LG Greifswald", "airframe": "transport_plane_equipment_1", "missions": []},
                       {"wing": "KG 1", "airframe": "medium_plane_airframe_1", "missions": []}],
             "wings_without_mission": ["LG Greifswald", "KG 1"]}
        out = fm.air({"air": a}, None)
        hit = [f for f in out if f["code"] == "air_wings_without_mission"]
        assert len(hit) == 1 and hit[0]["numbers"]["wings"] == 1 and "KG 1" in hit[0]["text"]

    def test_group_without_field_marshal_is_idling_owned_by_the_command_lane(self):
        tmp_path = self.tmp
        det = Detector(str(tmp_path))
        det.snapshot(snap("1939.10.01.00", [finding("army_group_without_field_marshal",
                                                    "Heeresgruppe Nord: 3 armies, no field marshal", "Heeresgruppe Nord")]))
        it = det.issues["army_group_without_field_marshal:Heeresgruppe Nord"]
        assert (it["class"], it["lane"]) == ("idling", "command")


    def test_divisions_waiting_in_reserve_open_a_battle_issue_and_resolve_when_gone(self):
        tmp_path = self.tmp
        # West bed, May 1940: 23 divisions attack one forest province, 4 engaged, 19 in reserve
        det = Detector(str(tmp_path))
        f = finding("battle_reserve_waiting", "Armee Pommern: 23 divisions attack Neufchateau, 4 engaged, 19 in reserve",
                    "Neufchateau", divisions=23, reserve=19)
        det.snapshot(snap("1940.05.14.06", [f]))
        det.snapshot(snap("1940.05.15.06", [f]))
        it = det.issues["battle_reserve_waiting:Neufchateau"]
        assert it["state"] == "open" and it["seen"] == 2 and it["lane"] == "war"
        # the battle goes on with the reserve spread: answered
        det.snapshot(snap("1940.05.16.06", [], battles={"readable": True, "list": [{"province": "Neufchateau"}]}))
        assert it["state"] == "resolved" and it["cause"] == "answered"
        det.flush()
        kinds = [e["event"] for e in events(str(tmp_path))]
        assert kinds == ["open", "resolved"]
        # gone with the battle and no read of how it ended: the end has no known cause
        det.snapshot(snap("1940.05.17.06", [f]))
        det.snapshot(snap("1940.05.18.06", []))
        assert it["state"] == "ended_unknown" and it["cause"] == "unreadable"


    def test_idle_dockyards_from_a_real_snapshot_go_overdue_after_a_week_at_peace(self):
        tmp_path = self.tmp
        snaps = fixture("w53a_snapshots.json")
        det = Detector(str(tmp_path))
        first = dict(snaps[0], wars={"at_war": False})
        det.snapshot(first)
        it = det.issues["dockyards_unassigned"]
        assert it["lane"] == "dockyards" and it["class"] == "idling"
        det.snapshot(dict(first, date="1940.05.20.00"))
        assert it["overdue"] and it["state"] == "open"
        assert any(e["event"] == "overdue" and e["key"] == "dockyards_unassigned" for e in det.pending)


    def test_real_snapshot_overhead_is_measured_and_small(self):
        tmp_path = self.tmp
        det = Detector(str(tmp_path))
        for s in fixture("w53a_snapshots.json"):
            det.snapshot(s)
        assert len(det.overhead_ms) == 3
        assert max(det.overhead_ms) < 100  # milliseconds a snapshot; the real runs measured 1-5 ms


    def test_game_alert_frames_are_low_and_never_escalated(self):
        tmp_path = self.tmp
        det = Detector(str(tmp_path))
        det.snapshot(snap("1940.05.08.22", [finding("frame_4", "unlabelled alert")]))
        it = det.issues["frame_4"]
        assert it["severity"] == "low" and it["escalate"] is False

    def test_game_alerts_go_to_the_lane_that_owns_them(self):
        # t1939k (24 Nov 2026): with the game_alert: prefix every alert fell to the "alerts" lane
        # no executor lane owns; doctrines, MIO traits, officer corps, decisions, operatives and
        # dockyards stayed flagged through the war
        want = {"doctrines_available": "extras", "mio_traits": "mio_traits",
                "modify_officer_corps": "officer_corps", "decisions_available": "decisions",
                "operative_recruitable": "intelligence", "free_dockyards": "dockyards",
                "admiral_assignable": "navy", "no_divisions_in_training": "training"}
        for name, lane in want.items():
            self.assertEqual(R.lane_of(f"game_alert:{name}:{name}"), lane, name)
        self.assertEqual(R.lane_of("game_alert:some_mod_alert:x"), "alerts")
        det = Detector(str(self.tmp))
        det.snapshot(snap("1940.05.08.22", [finding("game_alert:mio_traits", "the game flags mio_traits",
                                                    subject="mio_traits")]))
        it = det.issues["game_alert:mio_traits:mio_traits"]
        assert it["lane"] == "mio_traits" and it["severity"] == "low" and it["escalate"] is True


    # --- detection: logs (calls, executor orders, refusals) ------------------------------------------------

    def test_saves_failing_from_real_calls(self):
        tmp_path = self.tmp
        calls = [c for c in fixture("g17n_calls.json") if c["tool"] == "hoi4_save"]
        det = Detector(str(tmp_path))
        for c in calls:
            det.call(c)
        it = det.issues["save_failing"]
        failed = sum(1 for c in calls if c["isError"])
        assert failed >= 5 and it["lane"] == "saves"
        assert it["numbers"]["failed"] == failed


    def test_player_argument_faults_from_real_calls_are_tool_use(self):
        tmp_path = self.tmp
        calls = [c for c in fixture("g17n_calls.json") if c["tool"] in ("hoi4_event_choose", "hoi4_politics_options")]
        det = Detector(str(tmp_path))
        for c in calls:
            det.call(c)
        keys = [k for k, i in det.issues.items() if i["class"] == "tool_use"]
        assert any(k.startswith("invalid_arguments:hoi4_event_choose") or
                   k.startswith("refusal_retried_unchanged:player") for k in keys)


    def test_executor_refusal_retried_six_times_from_real_logs(self):
        tmp_path = self.tmp
        # g17n: one air rebase sent again and again to a full base
        acts = [a for a in fixture("executor_actions.json") if a["run"] == "g17n"]
        srv = [a for a in fixture("executor_server.json") if a["run"] == "g17n"]
        det = Detector(str(tmp_path))
        rows = sorted([(a["unix_ms"], -1 if a["status"] == "Dispatching" else 1, "a", a) for a in acts] + [(a["unix_ms"] or 0, 0, "s", a) for a in srv],
                      key=lambda r: r[:2])
        for _, _, kind, rec in rows:
            (det.action if kind == "a" else det.server_action)(rec)
        worst = max((i for i in det.issues.values() if i["code"] == "refusal_retried_unchanged"),
                    key=lambda i: i["numbers"]["times"])
        assert worst["numbers"]["times"] >= 6
        assert worst["actor"] == "executor" and worst["escalate"] is False  # the ledger's, not a model's
        assert worst["numbers"]["code"] in ("air_base_full", "rebase_refused")


    def test_convoy_line_over_the_cap_refused_unchanged(self):
        tmp_path = self.tmp
        det = Detector(str(tmp_path))
        det.clock("1939.11.01.00", False, 0)
        order = {"kind": "production_set", "line": "convoy_1", "dockyards": 18}
        for n in range(3):
            rid = f"plan-conv-{n}"
            det.action({"id": rid, "action": order, "status": "Dispatching"})
            det.server_action({"executor": True, "tool": "hoi4_production_set", "ok": False,
                               "error": "dockyards_over_cap", "request_id": rid, "ms": 900})
            det.action({"id": rid, "action": order, "status": "NotApplied"})
        it = det.issues[next(k for k in det.issues if k.startswith("refusal_retried_unchanged:executor"))]
        assert it["numbers"] == {"times": 3, "code": "dockyards_over_cap"}
        assert it["lane"] in ("production", "dockyards", "convoys")


    def test_duplicate_verified_orders_within_a_week(self):
        tmp_path = self.tmp
        det = Detector(str(tmp_path))
        det.clock("1940.05.12.00", False, 0)
        for n in range(3):
            det.action({"id": f"p{n}", "action": {"kind": "army_plan", "army": "Army Group 1", "execute": True},
                        "status": "Verified"})
        it = next(i for i in det.issues.values() if i["code"] == "duplicate_action")
        assert it["class"] == "duplicate" and it["numbers"]["times"] == 3


    def test_game_not_advancing_while_unpaused(self):
        tmp_path = self.tmp
        det = Detector(str(tmp_path))
        det.clock("1940.05.12.00", False, 1000.0)
        det.clock("1940.05.12.00", False, 1200.0)
        assert det.issues["game_not_advancing"]["class"] == "technical"


    # --- the response path ---------------------------------------------------------------------------

    def test_every_rule_lane_is_an_executor_lane_or_a_reporting_lane(self):
        reporting = {"gate", "strategy", "plan", "alerts", "ledger", "executor", "saves", "player", "server"}
        for code, (cls, lane, *_rest) in R.RULES.items():
            assert cls in R.CLASSES, code
            # None: the tool's lane decides (R.lane_of)
        assert lane is None or lane in R.LANE_KINDS or lane in reporting, (code, lane)


    def test_an_executor_order_of_the_owning_lane_marks_the_issue_acted(self):
        tmp_path = self.tmp
        det = Detector(str(tmp_path))
        det.snapshot(snap("1939.10.01.00", [finding("dockyards_unassigned", "6 dockyards idle", severity="medium")],
                          at_war=False))
        det.action({"id": "p1", "action": {"kind": "production_add", "equipment": "convoy_1"}, "status": "Verified"})
        it = det.issues["dockyards_unassigned"]
        assert it["acts"] == 1 and it["state"] == "acted"
        det.flush()
        open_rows = json.load(open(tmp_path / "issues_open.json", encoding="utf-8"))["issues"]
        assert open_rows[0]["lane"] == "dockyards"


    # --- escalation (Tier 1) ---------------------------------------------------------------------------

    def test_one_escalation_packet_content_and_size(self):
        tmp_path = self.tmp
        det, it = overdue_issue(tmp_path)
        esc = Escalator(str(tmp_path), lessons=LessonStore(str(tmp_path / "store")))
        esc.lessons.seed(SEED)
        rec = esc.consider("overdue", it, det.date, True)
        assert rec and rec["why"] == "a judgement between named alternatives"
        packet = open(next((tmp_path / "escalations").glob(f"{it['id']}-*.md")), encoding="utf-8").read()
        assert len(packet) <= MAX_PACKET_CHARS and rec["packet_tokens_est"] < 1300
        for part in ("ESCALATION", "WHAT:", "SINCE:", "ALLOWED RESPONSES", "NAMED ALTERNATIVES", "LESSON short_front"):
            assert part in packet, part
        # a second sibling of the same kind within two weeks is covered by the first answer
        _, it2 = overdue_issue(tmp_path / "b")
        assert esc.consider("overdue", it2, "1940.05.21.00", True) is None


    def test_escalation_budget_per_game_year(self):
        tmp_path = self.tmp
        esc = Escalator(str(tmp_path), per_year=2)
        n = 0
        for i, code in enumerate(["province_overstacked", "losing_exchange", "victory_points_flat"]):
            _, it = overdue_issue(tmp_path / str(i), code)
            n += bool(esc.consider("overdue", it, "1940.05.20.00", True))
        assert n == 2
        assert esc.log[-1]["skipped"] == "budget for the game year used"


    def test_executor_refusals_and_gate_codes_never_go_to_tier_1(self):
        tmp_path = self.tmp
        esc = Escalator(str(tmp_path))
        det = Detector(str(tmp_path))
        det.snapshot(snap("1940.05.10.00", [finding("executor_repeated_refusal", "air_mission refused 13 times")]))
        it = det.issues["executor_repeated_refusal"]
        it["severity"] = "high"
        assert esc.trigger("stale", it) is None
        it2 = det.raise_issue("checkpoint_missed:cp", "checkpoint_missed", "cp missed", "high")
        assert it2["lane"] == "gate" and esc.trigger("overdue", it2) is None


    def test_a_missed_checkpoint_goes_to_the_lane_of_its_first_must(self):
        # t1939n (27 Nov 2026): missed focus checkpoints sat in lane "gate" with no reason given
        assert R.checkpoint_lane(["focus_completed:GER_danzig_or_war"]) == "focus"
        assert R.checkpoint_lane(["capitulated:POL", "focus_completed:x"]) == "war"
        assert R.checkpoint_lane(["something_new:1"]) == "gate"
        assert R.checkpoint_lane(None) == "gate"
        plan = {"checkpoints": [{"id": "cp_f", "by": "1939.9.1", "must": ["focus_completed:GER_x"]}]}
        det = Detector(str(self.tmp), plan=plan)
        det.date = "1939.10.01.00"
        det.days = game_days(det.date)
        det._plan_rules({})
        assert det.issues["checkpoint_missed:cp_f"]["lane"] == "focus"

    def test_a_doctrine_counted_done_that_the_game_does_not_hold_is_named(self):
        # build-up 1 (29 Nov 2026): Grand Battleplan counted done from 1936.12, Mobile Warfare read all along
        plan = {"doctrines": [
            {"id": "gbp", "folder": "land", "grand_doctrine": "grand_battleplan", "subdoctrine": "grand_assault",
             "track": "operations"},
            {"id": "inf", "folder": "land", "subdoctrine": "commandos", "track": "infantry"}]}
        state = {"done": {"doc:id:gbp:grand": 1, "doc:id:inf": 1}}
        det = Detector(str(self.tmp), plan=plan, plan_state=state)
        det.date = "1937.06.01.00"
        det.days = game_days(det.date)
        held = {"doctrines": {"folders": [{"folder": "land", "grand_doctrine": "new_mobile_warfare",
                                           "tracks": [{"track": "infantry", "subdoctrine": "commandos"},
                                                      {"track": "operations", "subdoctrine": None}]}]}}
        out = det._plan_rules(held)
        assert out == ["doctrine_done_not_held:gbp"], out
        it = det.issues["doctrine_done_not_held:gbp"]
        assert it["text"].startswith("plan says adopted, game says not") and "grand_battleplan" in it["text"]
        assert it["class"] == "tool_use" and it["lane"] == "extras"
        # once the game holds it nothing is raised; no doctrine read raises nothing
        held["doctrines"]["folders"][0]["grand_doctrine"] = "grand_battleplan"
        det2 = Detector(str(self.tmp / "b"), plan=plan, plan_state=state)
        assert det2._doctrine_done_not_held(held) == []
        assert det2._doctrine_done_not_held({}) == []


    def test_answers_are_constrained_to_allowed_actions(self):
        tmp_path = self.tmp
        _, it = overdue_issue(tmp_path)
        ok, why = validate_answer('{"kind":"plan_edit","path":"operations[0].front","value":[1],"why":"longer"}', it)
        assert ok and why == "ok"
        bad, why = validate_answer('{"kind":"action","tool":"hoi4_save","args":{},"why":"x"}', it)
        assert bad is None and "not allowed" in why
        assert validate_answer("no idea", it)[0] is None


    def test_answer_command_is_logged_with_tokens_and_seconds(self):
        tmp_path = self.tmp
        _, it = overdue_issue(tmp_path)
        env = {"result": '{"kind":"leave","why":"the attack ends tomorrow"}',
               "usage": {"input_tokens": 900, "output_tokens": 30}, "total_cost_usd": 0.0002}
        script = tmp_path / "answer.py"
        script.write_text("import sys\nsys.stdin.read()\nprint(%r)\n" % json.dumps(env))
        cmd = f'"{sys.executable}" "{script}"'
        esc = Escalator(str(tmp_path), answer_cmd=cmd)
        rec = esc.consider("overdue", it, "1940.05.20.00", True)
        assert rec["answered"] and rec["answer"]["kind"] == "leave"
        assert rec["tokens"]["input"] == 900 and rec["seconds"] >= 0


    def test_an_answer_reaches_the_issue_and_a_leave_is_its_written_reason(self):
        # cmps1/cmph1 (27 Nov 2026): 24 answers were logged in escalations.jsonl and reached no one
        tmp_path = self.tmp
        _, it = overdue_issue(tmp_path)
        env = {"result": '{"kind":"leave","why":"the attack ends tomorrow"}',
               "usage": {"input_tokens": 900, "output_tokens": 30}, "total_cost_usd": 0.0002}
        script = tmp_path / "answer.py"
        script.write_text("import sys\nsys.stdin.read()\nprint(%r)\n" % json.dumps(env))
        esc = Escalator(str(tmp_path), answer_cmd=f'"{sys.executable}" "{script}"')
        esc.consider("overdue", it, "1940.05.20.00", True)
        assert it["answer"]["kind"] == "leave"
        assert it["packet"].startswith("MODEL ANSWER: ")
        assert it["lane_reason"] == "model: the attack ends tomorrow"

    def test_acted_is_a_remedy_in_flight_and_reopens_when_the_issue_stays(self):
        det = Detector(str(self.tmp), write=False)
        det._set_date("1939.08.14.12")
        it = det.raise_issue("doctrine_affordable", "doctrine_affordable", "x", "medium")
        det.action({"id": "a1", "action": {"kind": "doctrine_adopt", "folder": "land"}, "status": "Verified"})
        assert it["state"] == "acted"
        det._set_date("1939.08.16.12")
        det.raise_issue("doctrine_affordable", "doctrine_affordable", "x", "medium")
        assert it["state"] == "acted"           # within the effect window
        det._set_date("1939.08.20.12")
        det.raise_issue("doctrine_affordable", "doctrine_affordable", "x", "medium")
        assert it["state"] == "open" and it["no_effect"] == 1
        assert "[acted 1x, no effect]" in det.render()
        packet = build_packet(dict(it, acts=1), date="1939.08.20.12")
        assert "did not fix it" in packet and "is no reason to leave it" in packet

    def test_the_gate_packet_carries_idle_days_per_sink(self):
        from hoi4_live.observe.escalation import gate_packet
        det = Detector(str(self.tmp), write=False)
        det._set_date("1939.08.14.12")
        det.raise_issue("experience_unspent:army", "experience_unspent", "army xp", "medium", subject="army")
        det.raise_issue("game_alert:mio_traits:mio_traits", "game_alert:mio_traits", "mio", "low")
        det._set_date("1939.08.24.12")
        rows = {r[0]: r for r in det.idle.rows()}
        assert rows["army experience"][1] == 10 and rows["navy experience"][1] == 0
        assert rows["MIO points"][1] == 10 and rows["game alerts (any)"][1] == 10
        text = gate_packet("run_end", {"date": "1939.08.24.12"}, det, 0)
        assert "| army experience | 10 | 10 |" in text
        assert "Silent lanes past their deadline (FAIL while any): 0" in text

    def test_each_idle_row_shows_its_lanes_turns_and_answers_and_counts_the_right_issues(self):
        # g92b, 27 Nov 2026: every military factory worked while missing_equipment_production stood
        # open; decisions_available lit for unwanted decisions; the naval HQ admiral sat in task forces
        from hoi4_live.observe.escalation import gate_packet
        from hoi4_live.observe.idle_days import sink_of
        assert sink_of({"code": "missing_equipment_production"}) == "equipment without a line"
        assert sink_of({"code": "decisions_available"}) is None
        assert sink_of({"code": "admiral_assignable"}) == "leaders"
        assert sink_of({"code": "free_military_factories"}) == "military factories"
        # g115a: a failing focus start keeps the focus row idle; a tool no sink fills counts nowhere
        assert sink_of({"code": "tool_failing", "subject": "hoi4_focus_start"}) == "focus"
        assert sink_of({"code": "refusal_retried_unchanged", "tool": "hoi4_fleet_assign"}) == "task forces"
        assert sink_of({"code": "invalid_arguments", "subject": "hoi4_fleet_admiral"}) == "leaders"
        assert sink_of({"code": "tool_failing", "subject": "hoi4_politics_options"}) is None
        # bu161e: a failing production READ is a tool fault, not idle factories; a failing add is
        assert sink_of({"code": "tool_failing", "subject": "hoi4_production_shortages"}) is None
        assert sink_of({"code": "tool_failing", "tool": "hoi4_production_lines"}) is None
        assert sink_of({"code": "tool_failing", "subject": "hoi4_production_add"}) == "military factories"
        det = Detector(str(self.tmp), write=False)
        det._set_date("1936.01.01.12")
        det.raise_issue("modify_officer_corps", "modify_officer_corps", "a spirit can be picked", "medium")
        it = det.issues["modify_officer_corps"]
        it["lane"] = "officer_corps"
        for _ in range(3):
            det.outcome({"id": it["id"], "outcome": "cannot", "lane": "officer_corps",
                         "reason": "lane officer_corps had its turn and found nothing to do or wait for"})
        det.outcome({"id": it["id"], "outcome": "waiting", "lane": "officer_corps",
                     "reason": "waiting: Logistical Focus needs 350 army xp"})
        det._set_date("1936.01.11.12")
        snap_ = {"date": "1936.01.11.12", "lane_turns": [
            {"lane": "officer_corps", "turns": 145, "days_since": 0},
            {"kind": "ticks", "lane": "(ticks)", "ticks": 300}]}
        text = gate_packet("run_end", snap_, det, 0)
        row = next(l for l in text.splitlines() if l.startswith("| officer corps |"))
        assert "officer_corps 145 turns: waiting 1, cannot 3" in row, row
        assert "Logistical Focus" in row

    def test_an_equipment_the_plan_leaves_with_its_why_is_listed_apart_from_idle_days(self):
        # g96a, 28 Nov 2026: the naval bomber line the plan opens on 1939.1.1 counted 153 idle days
        from hoi4_live.observe.escalation import gate_packet
        from hoi4_live.observe.findings import from_omissions
        det = Detector(str(self.tmp), write=False)
        det._set_date("1936.01.01.12")
        note = ("missing equipment: small_plane_naval_bomber_airframe_1 left by the plan "
                "(the plan opens its line on 1939.1.1: not in 1936)")
        fs = from_omissions({"omissions": [{"item": "missing_equipment_production", "days_open": 0,
                                            "owner": "production", "owner_note": note,
                                            "left_by_plan": True}]})
        assert fs[0]["numbers"]["left_by_plan"] is True and fs[0]["text"].startswith("held by the plan: ")
        assert fs[0]["severity"] == "low"
        det.raise_issue("missing_equipment_production", "missing_equipment_production", fs[0]["text"],
                        "medium", fs[0]["numbers"], origin="omission")
        det._set_date("1936.01.11.12")
        rows = {r[0]: r for r in det.idle.rows()}
        assert rows["equipment without a line"][1] == 0
        text = gate_packet("run_end", {"date": "1936.01.11.12"}, det, 0)
        row = next(l for l in text.splitlines() if l.startswith("| equipment without a line |"))
        assert "left by the plan 10 days" in row and "1939.1.1" in row, row
        # the plan wants it now: idle again
        fs[0]["numbers"]["left_by_plan"] = False
        det.raise_issue("missing_equipment_production", "missing_equipment_production", "x", "medium",
                        fs[0]["numbers"], origin="omission")
        det._set_date("1936.01.21.12")
        rows = {r[0]: r for r in det.idle.rows()}
        assert rows["equipment without a line"][1] == 10

    def test_a_declaration_gate_lists_equipment_fill_per_army(self):
        # w92b, 28 Nov 2026: a template edit at war left the West's infantry at fill 0.27
        from hoi4_live.observe.escalation import gate_packet
        det = Detector(str(self.tmp), write=False)
        land = {"armies": [{"army": "1. Armee"}, {"army": "6. Armee", "equipment_fill_min": 0.9}],
                "divisions": [{"army": "1. Armee", "equipment_fill": 0.27},
                              {"army": "1. Armee", "equipment_fill": 0.31}],
                "division_count": 2}
        text = gate_packet("war_declared", {"date": "1939.09.01.00", "trigger": "war_declared:POL",
                                            "land": land}, det, 0)
        lines = text.splitlines()
        at = lines.index("Equipment fill per army (lowest first):")
        assert lines[at + 1] == "- 1. Armee: equipment fill mean 0.29, lowest 0.27, 2 of 2 division(s) below 0.75"
        assert lines[at + 2].startswith("- 6. Armee: equipment fill lowest 0.90")
        assert "Equipment fill" not in gate_packet("run_end", {"date": "1939.09.01.00", "land": land}, det, 0)

    def test_the_gate_packet_counts_a_silent_lane_and_the_issue_goes_to_the_row_owner(self):
        from hoi4_live.observe.escalation import gate_packet
        det = Detector(str(self.tmp), write=False)
        det.snapshot(snap("1939.10.01.00", [finding(
            "lane_silent", "no_divisions_in_training open 40 days, past its 14-day deadline, and lane "
            "training states no reason", subject="no_divisions_in_training", owner="training"), finding(
            "operative_recruitable", "an operative can be recruited", owner_rule="intelligence")]))
        it = det.issues["lane_silent:no_divisions_in_training"]
        assert it["lane"] == "training" and it["class"] == "technical"
        assert det.issues["operative_recruitable"]["lane"] == "intelligence"
        text = gate_packet("run_end", {"date": "1939.10.01.00"}, det, 0)
        assert "Silent lanes past their deadline (FAIL while any): 1" in text
        assert "SILENT " in text and "lane training" in text

    def test_every_acted_but_open_issue_and_every_overdue_high_one_is_asked_once(self):
        tmp_path = self.tmp
        esc = Escalator(str(tmp_path), live=False)
        base = {"class": "tool_use", "severity": "low", "lane": "construction", "state": "open", "text": "x"}
        acted = [dict(base, id=f"I{i}", key=f"k{i}", code="construction_refused", acts=2,
                      fix_kinds=["construction_add"]) for i in range(3)]
        recs = [esc.consider("overdue", it, "1940.05.20.00") for it in acted]
        assert all(r and r["why"] == ACTED and r["tier"] == 1 for r in recs)
        assert esc.consider("overdue", acted[0], "1940.05.21.00") is None   # one answer per issue
        high = dict(base, id="I9", key="k9", code="supply_short", severity="high", lane="construction")
        rec = esc.consider("overdue", high, "1940.05.20.00")
        assert rec["tier"] == 2 and rec["why"] == "high severity and past its deadline"

    def test_a_gate_every_60_game_days_between_the_event_gates(self):
        assert gate_kind("1940.03.01.00", {"date": "1940.03.02.00"}, last_gate="1940.01.01.00") == "days_60"
        assert gate_kind("1940.03.01.00", {"date": "1940.03.02.00"}, last_gate="1940.02.02.00") is None
        assert gate_kind("1940.03.01.00", {"date": "1940.03.02.00"}) is None

    def test_the_segment_review_reads_issues_gate_and_the_runs_lessons(self):
        from hoi4_live.observe import segment_review as SR
        run = self.tmp / "runs" / "t1"
        run.mkdir(parents=True)
        (run / "ISSUES.md").write_text("# Issues\n- I1 overdue supply_short", encoding="utf-8")
        (run / "GATE.md").write_text("# GATE capitulated at 1939.10.14.02", encoding="utf-8")
        les = self.tmp / "learned" / "lessons"
        les.mkdir(parents=True)
        (les / "l1.json").write_text(json.dumps({"id": "l1", "statement": "spread the stack", "confidence": 0.6,
                                                 "evidence": ["t1 1939.10.01 3 tries"]}), encoding="utf-8")
        (les / "l2.json").write_text(json.dumps({"id": "l2", "statement": "other run", "evidence": ["t0 x"]}),
                                     encoding="utf-8")
        packet = SR.build_packet(str(run))
        assert "I1 overdue supply_short" in packet and "GATE capitulated" in packet
        assert "spread the stack" in packet and "other run" not in packet
        calls = []

        def ask(packet, tier, run, role):
            calls.append((tier, run, role))
            return {"result": "1. PLAN supply", "usage": {"input_tokens": 900, "output_tokens": 300},
                    "model": "claude-opus-5-5", "usd": 0.02, "seconds": 3.0}
        path, row = SR.review(str(run), ask=ask)
        assert calls == [(3, "t1", "segment_review")] and row["usd"] == 0.02
        assert "1. PLAN supply" in Path(path).read_text(encoding="utf-8")

    def test_gate_kinds(self):
        assert gate_kind("1939.12.30.00", {"date": "1940.01.01.00"}) == "new_year"
        assert gate_kind("1940.05.09", {"date": "1940.05.10", "trigger": "war_declared:HOL"}) == "war_declared"
        assert gate_kind(None, {"date": "1940.05.10"}, failure="crash") == "failure"


    # --- lessons -----------------------------------------------------------------------------------------

    def test_seeded_lessons_are_valid_and_general(self):
        rows = json.load(open(SEED, encoding="utf-8"))
        assert len(rows) >= 30
        ids = [r["id"] for r in rows]
        assert len(ids) == len(set(ids))
        for r in rows:
            assert r["statement"] and r["evidence"] and r["situation"] and r["checked"], r["id"]
            assert "/Users/" not in json.dumps(r)
            ex = r.get("executor")
            if ex:
                assert ex["treat_as"] in ("transient", "permanent", "wait") and r["situation"].get("cause")


    def test_a_lesson_written_from_a_run_is_applied_on_the_next_occurrence(self):
        tmp_path = self.tmp
        store = LessonStore(str(tmp_path / "store"))
        det = Detector(str(tmp_path))
        det.lessons = store
        det.clock("1939.12.01.00", False, 0)
        order = {"kind": "air_mission", "wing": "JG 1", "mission": "air_superiority", "region": 39}

        def refuse(n, cause="events_open"):
            rid = f"plan-air-{n}"
            det.action({"id": rid, "action": order, "status": "Dispatching"})
            det.server_action({"executor": True, "tool": "hoi4_air_mission", "ok": False, "error": cause,
                               "request_id": rid, "ms": 800})
            det.action({"id": rid, "action": order, "status": "NotApplied"})

        refuse(1)
        refuse(2)
        it = det.issues[next(k for k in det.issues if k.startswith("refusal_retried_unchanged"))]
        assert "lesson" not in it  # nothing known yet
        det.action({"id": "plan-air-3", "action": order, "status": "Verified"})
        assert it["state"] == "resolved" and it["passed_after"] == 2
        le = lessons_from_issue(store, it, "resolved", "run-a")
        assert le["executor"]["treat_as"] == "transient" and le["scope"] == "any"
        # the executor's lookup (mirrored in Python) applies it to the same cause from now on
        assert store.executor_advice("hoi4_air_mission", "events_open")["id"] == le["id"]
        # next occurrence: the issue carries the lesson for the executor and the player
        det.clock("1940.02.01.00", False, 10)
        refuse(4)
        refuse(5)
        it2 = det.issues[it["key"]]
        assert it2["lesson"]["id"] == le["id"] and it2["lesson"]["treat_as"] == "transient"
        det.flush()
        row = json.load(open(tmp_path / "issues_open.json", encoding="utf-8"))["issues"][0]
        assert row["lesson"]["treat_as"] == "transient" and row["cause"] == "events_open"
        # confirmed again: its confidence rises
        det.action({"id": "plan-air-6", "action": order, "status": "Verified"})
        le2 = lessons_from_issue(store, det.issues[it["key"]], "resolved", "run-b")
        assert le2["confidence"] > le["confidence"] and le2["confirmations"] == 1


    def test_technical_causes_write_no_executor_lesson(self):
        tmp_path = self.tmp
        store = LessonStore(str(tmp_path))
        it = {"code": "refusal_retried_unchanged", "class": "tool_use", "tool": "hoi4_air_mission", "passed_after": 3,
              "numbers": {"code": "input_readback_failed", "times": 3}, "text": "x"}
        assert lessons_from_issue(store, it, "resolved", "r") is None


    def test_contradicted_lessons_lose_confidence_and_retire(self):
        tmp_path = self.tmp
        store = LessonStore(str(tmp_path))
        sit = {"code": "dockyards_unassigned"}
        store.learn(sit, "convoys cleared it", "worked", "e1", "any", confidence=0.4)
        for i in range(3):
            store.learn(sit, "it came back", "failed", f"e{i}", "any")
        worked = store.get("dockyards_unassigned_worked")
        assert worked["status"] == "retired" and worked["contradictions"] == 3


    def test_lessons_from_another_game_version_are_not_used(self):
        tmp_path = self.tmp
        old = LessonStore(str(tmp_path), game_version="1.18.0")
        old.learn({"tool": "hoi4_save", "cause": "events_open"}, "s", "worked", "e", "any",
                  executor={"treat_as": "transient"}, confidence=0.9)
        assert LessonStore(str(tmp_path), game_version="1.19.4.1").executor_advice("hoi4_save", "events_open") is None
        assert LessonStore(str(tmp_path), game_version="1.18.0").executor_advice("hoi4_save", "events_open")


    def test_plan_lint_warns_on_a_row_a_lesson_contradicts(self):
        tmp_path = self.tmp
        store = LessonStore(str(tmp_path))
        store.seed(SEED)
        plan = {"operations": [{"formations": [{"offensive": {"target_line": [6]}},
                                               {"offensive": {"target_line": [6, 7]}}]}]}
        warns = store.lint_plan(plan)
        assert [w["where"] for w in warns if w["lesson"] == "one_state_spear_line_stops"] == \
            ["operations[0].formations[0].offensive.target_line"]
        assert list(walk({"a": [{"b": 1}, {"b": 2}]}, "a[*].b")) == [("a[0].b", 1), ("a[1].b", 2)]


    # --- the whole monitor over a run folder -----------------------------------------------------------

    def test_monitor_replay_writes_every_report(self):
        tmp_path = self.tmp
        snaps = [dict(s, utc=1700000000 + i * 600) for i, s in enumerate(fixture("w53a_snapshots.json"))]
        calls = [dict(c, utc=1700000000 + i) for i, c in enumerate(fixture("g17n_calls.json"))]
        run = write_run(tmp_path, calls=calls, snaps=snaps)
        out = str(tmp_path / "out")
        mon = Monitor(run, out, replay=True, store=str(tmp_path / "store"))
        evs = mon.replay()
        assert any(e["event"] == "open" for e in evs)
        for name in ("issues.jsonl", "issues_open.json", "issues_counts.json", "ISSUES.md", "COSTS.md", "COVERAGE.md",
                     "GATE.md", "monitor_stats.json"):
            assert os.path.exists(os.path.join(out, name)), name
        counts = json.load(open(os.path.join(out, "issues_counts.json"), encoding="utf-8"))
        assert "1940" in counts
        gate = open(os.path.join(out, "GATE.md"), encoding="utf-8").read()
        assert len(gate) < 8000
        cov = open(os.path.join(out, "COVERAGE.md"), encoding="utf-8").read()
        assert "hoi4_save" in cov


    def test_monitor_survives_bad_lines(self):
        tmp_path = self.tmp
        for i, bad in enumerate(["", "{not json", '{"date": null}']):
            base = tmp_path / str(i)
            run = write_run(base)
            with open(os.path.join(run, "calls.jsonl"), "a") as f:
                f.write(bad + "\n")
            Monitor(run, str(base / "out"), replay=True, store=str(base / "s")).replay()


    def test_a_clock_stopped_by_our_key_is_an_issue_whoever_sent_it(self):
        det = Detector(str(self.tmp))
        det.clock("1939.02.19.23", False, 0)
        det.server_action({"executor": False, "tool": "hoi4_fleet_mission", "ok": False,
                           "error": "input_readback_failed", "ms": 3500,
                           "input_health": {"code": "input_menu_tracking", "stalled_ms": 4200,
                                            "menu_tracking": True, "escape_sent": True,
                                            "clock_moved": True, "detail": "menu tracking; one Escape"}})
        it = det.issues["input_menu_tracking"]
        assert it["class"] == "technical" and it["severity"] == "high"
        assert it["numbers"]["escape_sent"] is True
        # an action line without a stall raises nothing
        det.server_action({"executor": False, "tool": "hoi4_time", "ok": True, "input_health": None})
        assert list(det.issues) == ["input_menu_tracking"]


class LaneTurnsAtTheGate(unittest.TestCase):
    def test_a_starved_lane_is_listed_first_with_its_turns(self):
        # t1939o (27 Nov 2026): decisions, resources and intelligence had no turn in 56 days
        from hoi4_live.observe import escalation as E
        line = E.lane_turns_line({"lane_turns": [
            {"lane": "production", "turns": 9, "days_since": 0, "silent": False},
            {"lane": "decisions", "turns": 0, "days_since": None, "silent": True},
            {"lane": "dockyards", "turns": 1, "days_since": 29, "silent": True}]})
        self.assertTrue(line.startswith("Turns per lane"))
        self.assertLess(line.index("decisions 0 (never"), line.index("dockyards 1 (29d ago"))
        self.assertLess(line.index("dockyards"), line.index("production 9"))
        self.assertEqual(E.lane_turns_line({}), "")

    def test_the_pace_and_the_starved_lanes_show(self):
        # e93 (28 Nov 2026): ticks and lane turns per game day, each lane's rate, starved lanes fail
        from hoi4_live.observe import escalation as E
        snap = {"lane_turns": [
            {"lane": "production", "turns": 30, "per_day": 2.5, "input": False, "days_since": 0,
             "starved": False, "silent": False},
            {"lane": "decisions", "turns": 2, "per_day": 0.1, "input": True, "days_since": 9,
             "starved": True, "silent": False},
            {"kind": "ticks", "lane": "(ticks)", "ticks": 120, "ticks_per_day": 10.0,
             "lane_turns": 900, "lane_turns_per_day": 75.0}]}
        line = E.lane_turns_line(snap)
        self.assertTrue(line.startswith("Executor pace: 10.0 ticks and 75.0 lane turns per game day"), line)
        self.assertIn("production 30 (0d ago, 2.5/day)", line)
        self.assertIn("decisions 2 (9d ago, 0.1/day, input)", line)
        self.assertNotIn("(ticks) 120", line)
        self.assertEqual([r["lane"] for r in E.starved_lanes(snap)], ["decisions"])

    def test_a_war_step_idle_past_its_limit_is_a_fail_line_with_what_ran_instead(self):
        # p101b (28 Nov 2026): 353 game hours between two war turns of op_poland
        from hoi4_live.observe import escalation as E
        snap = {"lane_turns": [
            {"lane": "production", "turns": 3, "days_since": 0, "silent": False},
            {"kind": "war_idle", "lane": "(war)", "limit_hours": 24, "over": 2, "longest_hours": 353,
             "from": 60791653, "to": 60792006, "instead": "fair mio_lines 3.9 s, fast factories 3.2 s",
             "longest_acted_hours": 353}]}
        line = E.war_idle_line(snap)
        self.assertTrue(line.startswith(
            "War step idle more than 24 game hours during an executing operation (FAIL while any): 2"), line)
        self.assertIn("longest 353 h", line)
        self.assertIn("fair mio_lines 3.9 s", line)
        self.assertNotIn("(war)", E.lane_turns_line(snap))
        self.assertEqual(E.war_idle_line({"lane_turns": []}), "")


if __name__ == "__main__":
    unittest.main()
