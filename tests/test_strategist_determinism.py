"""The route is a function of the files: two fresh processes with different hash seeds write the same bytes."""
import os
import subprocess
import sys
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
GAME = os.environ.get("HOI4_GAME_DIR")


@unittest.skipUnless(GAME and os.path.isdir(GAME), "HOI4_GAME_DIR not set: the route reads the game files")
class RouteDeterminism(unittest.TestCase):
    def test_same_bytes_across_hash_seeds(self):
        tag = os.environ.get("HOI4_ROUTE_TEST_TAG", "GER")
        outs = []
        procs = []
        for seed in ("1", "2"):
            d = tempfile.mkdtemp(prefix=f"route-seed{seed}-")
            env = dict(os.environ, PYTHONHASHSEED=seed)
            procs.append(subprocess.Popen([sys.executable, os.path.join(ROOT, "scripts", "strategist", "route.py"),
                                           "--tag", tag, "--game", GAME, "--out", d],
                                          env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
            outs.append(os.path.join(d, f"route-{tag}.json"))
        for p in procs:
            self.assertEqual(p.wait(timeout=1800), 0)
        with open(outs[0], "rb") as a, open(outs[1], "rb") as b:
            self.assertEqual(a.read(), b.read(), "route output differs between hash seeds")


if __name__ == "__main__":
    unittest.main()
