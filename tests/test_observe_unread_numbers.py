"""An unread number (null in a snapshot part) never stops the recorder (F8, bed c9r-b0b: nine polls
failed with TypeError 'unsupported format string passed to NoneType.__format__' and no state was
written). Every site a null reached: a province's supply demand, an archetype's net per day and stock,
a production line's factories."""
import unittest

from hoi4_live.observe import findings, sinks, sitrep


def _snap():
    return {"date": "1940.09.03.06", "player": "GER", "wars": {"at_war": True},
            "politics": {"manpower": 500000.0, "laws": {"conscription": "x"}},
            "land": {"armies": [], "divisions": [{"id": "d1", "province": 1, "supply": 40.0},
                                                  {"id": "d2", "province": 1, "supply": 40.0}],
                     "division_count": 2},
            "stacking": {"provinces": [{"province": 1, "state": 5, "divisions": 2, "supply": 3.0, "demand": None,
                                        "headroom": -1.0}]},
            "production": {"lines": [{"equipment": "infantry_equipment", "factories": None, "efficiency": 50}],
                           "stockpile": [{"archetype": "artillery_equipment", "stockpile": None, "fielded_short": 30.0,
                                          "net_per_day": None, "depleting": True, "days_of_cover": 10.0},
                                         {"archetype": "support_equipment", "stockpile": 5.0, "fielded_short": 0.0,
                                          "net_per_day": None, "depleting": True, "days_of_cover": 3.0}]}}


class UnreadNumbers(unittest.TestCase):
    def test_findings_sinks_and_the_sitrep_take_nulls(self):
        s = _snap()
        fs = findings.findings(s, [], {})
        s["findings"] = fs + sinks.findings(s, [], None)
        text = sitrep.render(s, [], "bed")
        self.assertIn("province_overstacked", {f["code"] for f in fs})
        self.assertIn("equipment_depleting", {f["code"] for f in fs})
        self.assertTrue(text)


if __name__ == "__main__":
    unittest.main()
