"""Owner, 11 Dec: when Claude usage runs out, the planner and the strategist switch to DeepSeek by themselves, try
Claude again every 30 minutes, and the stream says so (RUN/model_fallback.json). No network: a fake launcher and a
fake DeepSeek reply; the key is an invented string in a temp file and must appear nowhere it is written."""

import json
import os
import tempfile
import unittest

from hoi4_live.planner import fallback as fb
from hoi4_live.planner import update

KEY = "sk-invented-test-key-0000"
PATCH = {"summary": "focus F_b", "reason": "r", "escalated": False,
         "ops": [{"op": "extend", "key": "focus_path", "items": ["F_b"]}]}
LIMIT_OUT = json.dumps({"type": "result", "is_error": True,
                        "result": "Claude AI usage limit reached|1797000000", "total_cost_usd": 0})


class Clock:
    def __init__(self):
        self.t = 1000.0

    def __call__(self):
        return self.t


def fake_http(calls, reply=PATCH):
    def post(url, headers, body, timeout):
        calls.append((url, headers, json.loads(body)))
        return {"choices": [{"message": {"content": json.dumps(reply)}}],
                "usage": {"prompt_tokens": 1200, "completion_tokens": 300}, "model": "deepseek-flash"}
    return post


class Fallback(unittest.TestCase):
    def setUp(self):
        self.root = tempfile.mkdtemp()
        self.run = os.path.join(self.root, "run")
        self.folder = os.path.join(self.run, "planner", "update-1")
        os.makedirs(os.path.join(self.folder, "agents"))
        with open(os.path.join(self.folder, "prompt.md"), "w") as f:
            f.write("Write the patch as JSON.")
        with open(os.path.join(self.folder, "packet.json"), "w") as f:
            json.dump({"triggers": []}, f)
        self.key = os.path.join(self.root, "deepseek.key")
        self.clock = Clock()
        self.http = []
        self.claude_out = LIMIT_OUT
        self.claude_calls = 0

    def runner(self, argv, timeout):
        self.claude_calls += 1
        out = os.path.join(self.folder, "agents", "planner-x.out")
        with open(out, "w") as f:
            f.write(self.claude_out)
        ok = "usage limit" not in self.claude_out
        if ok:
            with open(os.path.join(self.folder, "patch.json"), "w") as f:
                json.dump(PATCH, f)
        with open(os.path.join(self.folder, "agents-manifest.json"), "w") as f:
            json.dump({"roles": {"planner": {"output_file": out, "exit_code": 0 if ok else 1, "is_error": not ok,
                                             "resolved_model": "claude-x", "usage": {}}}}, f)
        return 0 if ok else 1

    def proposer(self):
        fall = fb.Fallback(self.run, key_path=self.key, clock=self.clock, http=fake_http(self.http))
        return update.ModelProposer("/tools", runner=self.runner, fallback=fall)

    def marker(self):
        with open(os.path.join(self.run, "model_fallback.json")) as f:
            return json.load(f)

    def test_usage_limit_switches_to_deepseek_and_back_after_30_minutes(self):
        with open(self.key, "w") as f:
            f.write(KEY + "\n")
        p = self.proposer()
        got = p.propose(self.folder, False)
        self.assertEqual((got["provider"], got["model"]), ("deepseek", "deepseek-flash"))
        self.assertEqual(got["patch"], PATCH)
        self.assertEqual(got["tokens"], 1500)
        m = self.marker()
        self.assertEqual((m["provider"], m["roles"]), ("deepseek", ["planner"]))
        self.assertIn("usage", m["reason"])
        url, headers, body = self.http[0]
        self.assertEqual(url, "https://api.deepseek.com/chat/completions")
        self.assertEqual(body["response_format"], {"type": "json_object"})
        self.assertEqual(headers["Authorization"], "Bearer " + KEY)
        # within 30 minutes Claude is not tried again
        p.propose(self.folder, False)
        self.assertEqual(self.claude_calls, 1)
        # after 30 minutes it is, and a good answer switches back
        self.clock.t += 31 * 60
        self.claude_out = json.dumps({"type": "result", "is_error": False, "result": "ok"})
        got = p.propose(self.folder, False)
        self.assertEqual(got["provider"], "claude")
        self.assertEqual(self.marker()["provider"], "claude")
        # the key is written nowhere in the run
        for dirpath, _d, files in os.walk(self.run):
            for n in files:
                with open(os.path.join(dirpath, n), errors="replace") as f:
                    self.assertNotIn(KEY, f.read(), n)

    def test_without_a_key_file_the_role_keeps_the_default(self):
        p = self.proposer()
        got = p.propose(self.folder, False)
        self.assertIsNone(got["patch"])
        self.assertIn("no DeepSeek key", got["note"])
        self.assertEqual(self.http, [])
        self.assertEqual(self.marker()["provider"], "deepseek")

    def test_two_failures_that_are_not_timeouts_count_without_a_known_message(self):
        self.claude_out = json.dumps({"type": "result", "is_error": True, "result": "something new"})
        f = fb.Fallback(self.run, key_path=self.key, clock=self.clock, http=fake_http(self.http))
        self.assertFalse(f.exhausted(1, self.claude_out, timed_out=False))
        self.assertTrue(f.exhausted(1, self.claude_out, timed_out=False))
        f2 = fb.Fallback(self.run, key_path=self.key, clock=self.clock)
        self.assertFalse(f2.exhausted(124, "", timed_out=True))
        self.assertFalse(f2.exhausted(124, "", timed_out=True))


if __name__ == "__main__":
    unittest.main()
