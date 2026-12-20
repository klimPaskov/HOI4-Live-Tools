"""The live stream of 11 Dec (c9q-S1936, update 89, game 1940.01.14): 653 political power idle over a cap of 400 and
the planner answered "no change" because its politics menu was empty ("no options for the 653.2 PP"). The packet
now shows the pool, the gain, the cap, the executor's report (empty seats, entries held and why) and the plan's
priced entries not held with their conditions and value notes, and the prompt makes an idle pool above the cap a
failure to answer with computed additions. Fixture: the real packet, answer and executor report (trimmed)."""

import json
import os
import unittest

from hoi4_live.planner import menus, packet
from hoi4_live.planner.state import StateBuilder

FX = json.load(open(os.path.join(os.path.dirname(__file__), "fixtures", "planner_update89_politics.json"),
                    encoding="utf-8"))


def snap():
    s = dict(FX["packet"]["state"], day=708212, politics_report=FX["wake_player"]["detail"]["evidence"])
    return s


class PoliticsView(unittest.TestCase):
    def test_the_answer_had_nothing_to_choose_from(self):
        self.assertEqual(FX["packet"]["menus"]["politics"]["options"], [])
        self.assertEqual(FX["answer"]["ops"], [])

    def test_the_view_shows_pool_cap_seats_and_held_entries(self):
        v = packet.politics_view(FX["plan"], snap())
        self.assertEqual((v["pool"], v["cap"], v["over_cap"]), (653.2, 400, True))
        self.assertIn("military_staff:5", " ".join(v["empty_seats"]))
        self.assertTrue(any("tot_economic_mobilisation" in h for h in v["held"]))
        ids = [e["id"] for e in v["not_held"]]
        self.assertIn("pol_law_total_mobilisation", ids)
        row = next(e for e in v["not_held"] if e["id"] == "pol_law_total_mobilisation")
        self.assertIn("war_support", json.dumps(row["when"]))
        self.assertTrue(row["why"])

    def test_the_menu_offers_the_held_entries_when_the_pool_is_over_the_cap(self):
        m = menus.politics(FX["plan"], snap(), None, None)
        self.assertTrue(m["options"])
        self.assertIn("over the cap", m["need"])

    def test_the_prompt_rule(self):
        text = packet.prompt("p.json", "a.json", False)
        self.assertIn("above the cap", text)

    def test_the_run_state_keeps_the_report(self):
        st = StateBuilder()
        ev = FX["wake_player"]["detail"]
        st._change({"kind": "wake_player", "detail": {"reason": "political_power_idle: 641", "evidence": ev["evidence"]}})
        out = st.snapshot()
        self.assertEqual(out["pp"], 641.0)
        self.assertEqual(out["politics_report"]["offers"], [])


if __name__ == "__main__":
    unittest.main()


DECISION_FILE = """GER_decisions = {
\tinfrastructure_building_slot = {
\t\ticon = generic_construction
\t\tcost = 50
\t\tallowed = { always = yes }
\t\tcomplete_effect = { random_owned_controlled_state = { add_extra_state_shared_building_slots = 1 } }
\t}
}
"""


class UnplannedDecisions(unittest.TestCase):
    """22:49: the executor's alert names the enabled decisions with no plan entry only in its message text; the
    planner's packet now carries them, each with its cost and its effect from the game files."""

    def test_the_names_reach_the_snapshot_and_the_packet_with_cost_and_effect(self):
        import tempfile
        st = StateBuilder()
        d = FX["decisions_alert"]["detail"]
        st._change({"kind": "wake_player", "detail": {"reason": d["reason"], "message": d["message"],
                                                      "evidence": d["evidence"]}})
        names = st.snapshot()["decisions_unplanned"]
        self.assertIn("infrastructure_building_slot", names)
        self.assertIn("HOL_demand_increased_dutch_trade_with_germany", names)
        self.assertEqual(len(names), 10)
        game = tempfile.mkdtemp()
        os.makedirs(os.path.join(game, "common", "decisions"))
        with open(os.path.join(game, "common", "decisions", "x.txt"), "w") as f:
            f.write(DECISION_FILE)
        s = dict(snap(), decisions_unplanned=names)
        v = packet.politics_view(FX["plan"], s, game_dir=game)
        row = next(r for r in v["decisions_unplanned"] if r["decision"] == "infrastructure_building_slot")
        self.assertEqual(row["cost"], "50")
        self.assertIn("add_extra_state_shared_building_slots", row["effect"])
        self.assertIn("decision_rules", packet.prompt("p.json", "a.json", False))
