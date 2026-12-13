"""The monitor escalates and wakes only on news: a condition's first appearance, a
severity rise, a worsening past the last seen value (more open issues of the condition, or the
issue's own measure grown) or a responder outcome `worse`; a standing condition does not escalate
again (one live run had 684 escalations, most of them the same conditions again)."""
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


class _Det:
    """The detector's part the monitor's flush reads: open issues, the date, war, and the emitted events."""

    def __init__(self):
        self.issues, self.date, self.at_war, self.emitted = {}, None, True, []

    def _emit(self, event, issue, **extra):
        self.emitted.append(dict(extra, event=event, id=issue["id"], date=self.date))


def _monitor(out):
    from hoi4_live.observe.monitor import Monitor
    m = Monitor.__new__(Monitor)
    from hoi4_live.observe.lessons import LessonStore
    m.esc, m.det, m.onset_only, m._esc_queue = Escalator(out, live=False), _Det(), True, []
    m.lessons, m.run, m.out, m.name, m.plan_name, m.country, m.bed = LessonStore(out), out, out, "bed", "bed", "GER", None
    m.lesson_events = 0
    return m


def _read(form, d, m, rows):
    """One read of the run: the detector's events at date d, then the monitor's flush."""
    m.det.date = d
    for event, issue in rows:
        if issue.get("state", "open") in ("open", "acted", "recurring"):
            m.det.issues[issue["key"]] = issue
        m._on_event(event, issue)
    m.flush_escalations()
    return [(r["id"], r["why"]) for r in m.esc.log if r["date"] == d and not r.get("skipped")]


class OwnSoilOnset(unittest.TestCase):
    """Built from the live round zr's own-soil window (c9r-zre3, the L3 bed: state 61 lost at the start, its
    neighbour 62 lost three days later and held again by the fifth): the monitor's stream sent the own-soil packet
    11th, 7 game days after the loss, when its deadline passed, and never sent one for 62 (the family cooldown of
    the first). The issue sequence below is that record's shape with invented ids."""

    def setUp(self):
        import tempfile
        self.tmp = tempfile.TemporaryDirectory()
        self.m = _monitor(self.tmp.name)

    def tearDown(self):
        self.tmp.cleanup()

    def test_own_soil_is_sent_on_onset_first_and_again_only_on_changed_facts(self):
        m = self.m
        held61 = _issue("I0002", "own_state_enemy_held:61", text="own state 61 is held by XXA")
        cp = _issue("I0036", "checkpoint_missed:cp_end", lane="gate")
        # day 0: the bed starts with 61 lost, among the other issues the first read opens
        day0 = _read("open", "1939.05.09.03", m, [("open", cp), ("open", _issue("I0015", "no_national_focus",
                                                  sev="low", lane="focus")), ("open", held61)])
        self.assertEqual(day0, [("I0002", "own soil lost: told on onset")])
        # day 3: 62 is lost at a read where other issues pass their deadlines: own soil goes first
        held62 = _issue("I0154", "own_state_enemy_held:62", text="own state 62 is held by XXA")
        over = [_issue("I0029", "fleet_training_at_war", sev="medium", lane="navy", acts=1, fix_kinds=["x"]),
                _issue("I0009", "province_overstacked:6712", sev="medium", lane="war", acts=1, fix_kinds=["x"]),
                _issue("I0149", "army_without_general:Army 1", sev="high", lane="army", acts=1, fix_kinds=["x"])]
        day3 = _read("overdue", "1939.05.12.16", m, [("overdue", over[0]), ("overdue", over[1]),
                                                     ("overdue", over[2]), ("open", held62)])
        self.assertEqual(day3[0], ("I0154", "own soil lost: told on onset"))
        self.assertEqual([i for i, _w in day3[1:]], ["I0149", "I0009", "I0029"])   # then by severity, older first
        # day 6: 62 held again (closed); day 7: 61 passes its deadline with the same facts: not sent again
        held62["state"] = "resolved"
        m.det.issues.pop(held62["key"])
        self.assertEqual(_read("overdue", "1939.05.16.24", m, [("overdue", held61)]), [])
        # a later read where the holder changed: sent again, saying what changed
        moved = dict(held61, text="own state 61 is held by XXB")
        again = _read("overdue", "1939.05.20.01", m, [("stale", moved)])
        self.assertEqual(again, [("I0002", "facts changed: holder")])
        self.assertEqual(len([r for r in m.esc.log if r["key"].startswith("own_state_enemy_held")]), 3)

    def test_each_lost_state_is_its_own_escalation(self):
        m = self.m
        rows = [("open", _issue("I%04d" % i, "own_state_enemy_held:%d" % s)) for i, s in enumerate((763, 5, 66, 67))]
        sent = _read("open", "1939.05.09.03", m, rows)
        self.assertEqual([w for _i, w in sent], ["own soil lost: told on onset"] * 4)


if __name__ == "__main__":
    unittest.main()
