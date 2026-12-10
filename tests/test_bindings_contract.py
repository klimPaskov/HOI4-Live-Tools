"""Per-format contracts: the result carries the contract of its image format, and the module generator refuses an id
whose contract is not the one the module calls."""
import io
import json
import os
import sys
import tempfile
import unittest
from contextlib import redirect_stderr

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts", "bindings"))
import engine  # noqa: E402
import gen_inproc  # noqa: E402


class Contracts(unittest.TestCase):
    def test_per_format(self):
        b = {"contract": {"default": "object_or_null", "pe": "is_live_bool"}}
        self.assertEqual(engine.contract_for(b, "macho"), "object_or_null")
        self.assertEqual(engine.contract_for(b, "pe"), "is_live_bool")
        self.assertIsNone(engine.contract_for({}, "pe"))
        self.assertIsNone(engine.require_contract({"contract": "object_or_null"}, {"object_or_null"}))
        self.assertIn("is_live_bool", engine.require_contract({"contract": "is_live_bool"}, {"object_or_null"}))

    def test_generator_refuses(self):
        d = {"binary": {"format": "macho", "build_id": "U1", "label": "x"},
             "bindings": {"slot.command.auth": {"verdict": "pinned", "value": "0xa0", "contract": "vtable_slot_offset"},
                          "cmd.CA.type_id": {"verdict": "pinned", "value": "7", "contract": "type_id_constant"},
                          "cmd.CB.type_id": {"verdict": "pinned", "value": "8", "contract": "is_live_bool"}}}
        with tempfile.TemporaryDirectory() as t:
            with open(os.path.join(t, "bindings-U1.json"), "w") as f:
                json.dump(d, f)
            err = io.StringIO()
            with redirect_stderr(err):
                rows = gen_inproc.table(t)
        self.assertEqual(rows, [("U1", "x", 0xa0, [("CA", 7)])])
        self.assertIn("refused cmd.CB.type_id", err.getvalue())


if __name__ == "__main__":
    unittest.main()
