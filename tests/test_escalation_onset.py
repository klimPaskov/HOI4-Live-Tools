"""D4 (c8 decisions): the monitor escalates and wakes only on news: a condition's first appearance, a
severity rise, a worsening past the last seen value (more open issues of the condition, or the
issue's own measure grown) or a responder outcome `worse`; a standing condition does not escalate
again (live1206b: 684 escalations, most of them the same conditions again)."""
import unittest

from hoi4_live.observe.escalation import Escalator


def _issue(iid, key, sev="high", numbers=None, **kw):
    return dict({"id": iid, "key": key, "code": key.split(":")[0], "class": "gameplay", "severity": sev,
                 "lane": "war", "text": key, "numbers": numbers or {}, "acts": 0}, **kw)


class Onset(unittest.TestCase):
    def setUp(self):
        self.esc = Escalator("/nonexistent", live=False)

    def test_first_appearance_then_standing_then_spread_then_severity(self):
        n = self.esc.news
        a = _issue("I1", "own_state_enemy_held:7")
        self.assertEqual(n("overdue", a, open_same=1), "first appearance")
        self.assertIsNone(n("recurred", a, open_same=1))                      # standing
        b = _issue("I2", "own_state_enemy_held:8")
        self.assertIsNone(n("overdue", b, open_same=1))                      # the same condition, same extent
        self.assertTrue(n("overdue", b, open_same=2).startswith("worsened"))  # spread past the last seen
        self.assertIsNone(n("stale", b, open_same=2))
        c = _issue("I3", "losing_exchange:POL", sev="medium", numbers={"lost": 1000})
        self.assertEqual(n("overdue", c, open_same=1), "first appearance")
        c2 = dict(c, severity="high")
        self.assertEqual(n("overdue", c2, open_same=1), "severity rose")
        c3 = dict(c2, numbers={"lost": 900})
        self.assertIsNone(n("overdue", c3, open_same=1))
        c4 = dict(c2, numbers={"lost": 5000})
        self.assertTrue(n("overdue", c4, open_same=1).startswith("worsened"))

    def test_a_responder_outcome_worse_is_news_once(self):
        a = _issue("I1", "threatened_state_undefended:7")
        self.assertEqual(self.esc.news("overdue", a, open_same=1), "first appearance")
        w = dict(a, lane_outcome={"outcome": "worse"})
        self.assertEqual(self.esc.news("worse", w, open_same=1), "responder outcome worse")
        self.assertIsNone(self.esc.news("worse", w, open_same=1))


if __name__ == "__main__":
    unittest.main()
