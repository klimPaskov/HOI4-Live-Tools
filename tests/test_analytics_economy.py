"""The one-call economy analysis, against a test double of the series interface (the Mac's series store binds
to the same two methods; the end-to-end proof on a real record is not run here)."""

import datetime
import os
import sys
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, ROOT)

from hoi4_live.analytics import economy  # noqa: E402


def days(start, n, fn, skip=()):
    d0 = datetime.date(*start)
    out = {}
    for i in range(n):
        if i in skip:
            continue
        d = d0 + datetime.timedelta(days=i)
        out["%04d.%02d.%02d" % (d.year, d.month, d.day)] = fn(i)
    return out


class Double:
    def __init__(self, data):
        self.data = data  # {record: {tag: {name: {date: value}}}}

    def countries(self, record):
        return list(self.data.get(record, {}))

    def daily(self, record, country, name):
        return self.data.get(record, {}).get(country, {}).get(name, {})

    def source(self, record, country, name):
        return "own" if country == "GER" else "intel_screen"


class Economy(unittest.TestCase):
    def setUp(self):
        self.r = Double({
            "run": {"GER": {"ind.ic.mil": days((1936, 1, 1), 60, lambda i: 100 + i),
                            "ind.ic.nav": days((1936, 1, 1), 60, lambda i: 10.0)},
                    "ENG": {"ind.ic.mil": days((1936, 1, 1), 60, lambda i: 80.0, skip=(5, 6)),
                            "ind.ic.nav": {}}},
            "base": {"GER": {"ind.ic.mil": days((1936, 1, 1), 60, lambda i: 100.0),
                             "ind.ic.nav": days((1936, 1, 1), 60, lambda i: 10.0)}}})

    def test_summary_and_sources(self):
        out = economy.economy_analysis(self.r, "run")
        ger = out["countries"]["GER"]["ind.ic.mil"]
        self.assertEqual((ger["status"], ger["days"], ger["first"], ger["last"]), ("ok", 60, "1936.01.01", "1936.02.29"))
        self.assertEqual(ger["source"], "own")
        self.assertEqual(out["countries"]["ENG"]["ind.ic.mil"]["source"], "intel_screen")

    def test_missing_days_are_named_and_empty_is_not_zero(self):
        out = economy.economy_analysis(self.r, "run")
        eng = out["countries"]["ENG"]
        self.assertEqual(eng["ind.ic.mil"]["status"], "gaps")
        self.assertEqual(eng["ind.ic.mil"]["missing_days"], ["1936.01.06", "1936.01.07"])
        self.assertEqual(eng["ind.ic.nav"]["status"], "empty")
        self.assertNotIn("mean", eng["ind.ic.nav"])
        self.assertIn("ENG ind.ic.nav: empty", out["problems"])

    def test_baseline_comparison(self):
        out = economy.economy_analysis(self.r, "run", baseline="base", countries=["GER"])
        cmp_ = out["countries"]["GER"]["ind.ic.mil"]["vs_baseline"]
        self.assertEqual(cmp_["status"], "ok")
        self.assertEqual(cmp_["first_divergence"], "1936.01.03")   # 102 vs 100 is past 1 percent
        self.assertGreater(cmp_["mean_difference"], 0)
        same = out["countries"]["GER"]["ind.ic.nav"]["vs_baseline"]
        self.assertIsNone(same["first_divergence"])

    def test_record_without_series_is_a_problem_not_an_empty_answer(self):
        out = economy.economy_analysis(self.r, "nothing")
        self.assertEqual(out["countries"], {})
        self.assertTrue(out["problems"])

    def test_tool_call(self):
        ok = economy.call(economy.TOOL, {"record": "run"}, self.r)
        self.assertFalse(ok["isError"])
        bad = economy.call("other", {}, self.r)
        self.assertTrue(bad["isError"])
        self.assertEqual(economy.TOOLS[0]["name"], economy.TOOL)

    def test_register_binds_the_reader(self):
        from unittest import mock
        seen = {}

        def fake_tool(name, description, **kw):
            def deco(fn):
                seen["fn"] = fn
                return fn
            return deco
        with mock.patch("hoi4_live.tools.registry.tool", fake_tool):
            economy.register(lambda session: self.r)
        body = seen["fn"](None, {"record": "run"})
        self.assertIn("GER", body["countries"])


if __name__ == "__main__":
    unittest.main()
