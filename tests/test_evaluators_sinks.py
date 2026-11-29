"""evaluators/sinks.py: the plan's idle_sinks from the evaluators (owner, 29 Nov 2026: a piling resource with no row due
is spent by the evaluators' ranking; a pool no evaluator ranks is held with the reason)."""
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import evaluators_fixture as fx  # noqa: E402
import test_evaluators_force as tf  # noqa: E402

from hoi4facts.evaluators import sinks  # noqa: E402


class IdleSinksTest(unittest.TestCase):
    def situation(self):
        return fx.situation(state={"techs": ["e_inf"]}, extra={
            "common/doctrines/tracks/land_doctrine_tracks.txt": tf.TRACKS,
            "common/doctrines/subdoctrines/land/e121.txt": tf.SUBDOCTRINES,
            "common/units/infantry.txt": tf.UNITS, "common/units/equipment/zz_e121_inf.txt": tf.EQUIPMENT})

    def test_army_experience_is_ranked_by_the_subdoctrine_evaluator_and_other_pools_are_held(self):
        r = sinks.build(self.situation(), ["BBB"])
        army = r["army_experience"]
        self.assertEqual(army["evaluator"], "force.subdoctrines")
        rows = army["rank"]["land"]
        ids = [x["id"] for x in rows]
        self.assertNotIn("e_locked", ids, "a gated subdoctrine is not offered: not ranked")
        self.assertEqual([x["value"] for x in rows], sorted((x["value"] for x in rows), reverse=True))
        self.assertTrue(all(x["value"] > 0 and x["track"] for x in rows))
        for pool in ("navy_experience", "air_experience", "command_power", "mio_points", "operatives"):
            self.assertIn("no evaluator", r[pool]["held"])
        self.assertNotIn("rank", r["political_power"])

    def test_the_ranking_keeps_only_positive_open_candidates(self):
        sub = {"tracks": [{"track": "infantry", "candidates": [
            {"subdoctrine": "a", "gate": None, "value": 0.02, "not_valued": []},
            {"subdoctrine": "b", "gate": None, "value": 0.0, "not_valued": ["x"]},
            {"subdoctrine": "c", "gate": "special_project", "value": 0.5}]},
            {"track": "support", "candidates": [{"subdoctrine": "d", "gate": None, "value": 0.05,
                                                 "not_valued": ["enable_tactic"]}]}]}
        rows = sinks.land_ranking(sub)
        self.assertEqual([x["id"] for x in rows], ["d", "a"])
        self.assertIn("not valued: enable_tactic", rows[0]["why"])

    def test_merge_keeps_the_plan_engineers_dated_saving(self):
        built = {"army_experience": {"evaluator": "e", "rank": {"land": []}}, "navy_experience": {"held": "h"}}
        cur = {"army_experience": {"saving_for": {"what": "swap", "until": "1938.6.1"}, "rank": {"land": [{"id": "old"}]}}}
        out = sinks.merge(cur, built)
        self.assertEqual(out["army_experience"]["saving_for"]["until"], "1938.6.1")
        self.assertEqual(out["army_experience"]["rank"], {"land": []}, "the ranking is rebuilt")
        self.assertEqual(out["navy_experience"], {"held": "h"})


if __name__ == "__main__":
    unittest.main()
