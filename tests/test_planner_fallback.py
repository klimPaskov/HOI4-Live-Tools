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
        with open(os.path.join(self.run, "run_spec.json"), "w") as f:
            json.dump({"stream": True}, f)     # only a stream may use the fallback provider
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


# The shape DeepSeek returned on stream 2 for 41 of 67 planner calls (usage recorded in RUN/planner journal rows,
# e.g. a strategist call: prompt 21315, completion 8192 = reasoning 8192, empty content): the old client sent
# max_tokens 8192 for reasoning and answer together.
REASONING_ONLY = {"choices": [{"message": {"content": "", "reasoning_content": "..."}, "finish_reason": "length"}],
                  "usage": {"prompt_tokens": 21315, "completion_tokens": 8192, "total_tokens": 29507,
                            "completion_tokens_details": {"reasoning_tokens": 8192}},
                  "model": "deepseek-v4-pro"}


def scripted_http(calls, replies):
    def post(url, headers, body, timeout):
        calls.append(json.loads(body))
        return replies[min(len(calls), len(replies)) - 1]
    return post


class FallbackShape(Fallback):
    def fall(self, replies):
        with open(self.key, "w") as f:
            f.write(KEY + "\n")
        f = fb.Fallback(self.run, key_path=self.key, clock=self.clock, http=scripted_http(self.http, replies))
        f.provider = "deepseek"
        f.last_claude = self.clock()
        return f

    def test_reasoning_budget_apart_and_one_retry_without_thinking(self):
        good = {"choices": [{"message": {"content": "```json\n" + json.dumps(PATCH) + "\n```"},
                             "finish_reason": "stop"}], "usage": {"prompt_tokens": 9000, "completion_tokens": 400},
                "model": "deepseek-v4-pro"}
        got = self.fall([REASONING_ONLY, good]).propose(self.folder, "strategist", 60)
        self.assertEqual(got["patch"], PATCH)
        first, second = self.http
        self.assertEqual(first["max_tokens"], fb.ANSWER_TOKENS["strategist"] + fb.REASONING_TOKENS["strategist"])
        self.assertEqual(first["reasoning_effort"], "high")
        self.assertEqual(first["response_format"], {"type": "json_object"})
        self.assertEqual(second["thinking"], {"type": "disabled"})
        self.assertEqual(second["max_tokens"], fb.ANSWER_TOKENS["strategist"])
        self.assertIn("cut at max_tokens", got["attempts"][0]["why"])
        self.assertTrue(got["attempts"][1]["usable"])
        self.assertTrue(os.path.exists(os.path.join(self.folder, "answer-deepseek-2.txt")))

    def test_two_unusable_answers_end_with_the_reason(self):
        got = self.fall([REASONING_ONLY, REASONING_ONLY]).propose(self.folder, "planner", 60)
        self.assertIsNone(got["patch"])
        self.assertEqual(len(self.http), 2)
        self.assertIn("cut at max_tokens", got["note"])

    def test_parse_answer_shapes(self):
        self.assertEqual(fb.parse_answer(json.dumps(PATCH))[0], PATCH)
        self.assertEqual(fb.parse_answer("Here it is: " + json.dumps(PATCH) + " done")[0], PATCH)
        self.assertEqual(fb.parse_answer("   ")[1], "empty answer")
        self.assertEqual(fb.parse_answer("[1, 2]")[1], "the answer is JSON but not an object")
        self.assertEqual(fb.parse_answer("no json here")[1], "the answer is not JSON")


class TestRunStops(Fallback):
    def test_usage_out_in_a_test_run_stops_resumably_and_calls_no_fallback(self):
        os.remove(os.path.join(self.run, "run_spec.json"))
        with open(self.key, "w") as f:
            f.write(KEY + "\n")
        p = self.proposer()
        got = p.propose(self.folder, False)
        self.assertIsNone(got["patch"])
        self.assertEqual(self.http, [])
        self.assertIn("usage out", got["note"])
        self.assertTrue(p.stop_requested)
        with open(os.path.join(self.run, "planner", fb.STOP_FILE)) as f:
            doc = json.load(f)
        self.assertIn("resume", doc)
        self.assertFalse(os.path.exists(os.path.join(self.run, "model_fallback.json")))
        # later calls do not call Claude again
        p.propose(self.folder, False)
        self.assertEqual(self.claude_calls, 1)

    def test_stream_marked_by_environment(self):
        os.remove(os.path.join(self.run, "run_spec.json"))
        self.assertFalse(fb.is_stream(self.run))
        os.environ["HOI4_LIVE_STREAM"] = "1"
        try:
            self.assertTrue(fb.is_stream(self.run))
        finally:
            del os.environ["HOI4_LIVE_STREAM"]


GOOD = {"choices": [{"message": {"content": json.dumps({"summary": "no change", "ops": []})}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 900, "completion_tokens": 20}, "model": "deepseek-flash"}


class Canary(FallbackShape):
    """The fallback's format check at the start of a stream run (stream 2: an unusable answer shape was seen only
    after 41 failures)."""

    def test_a_fallback_that_cannot_hold_the_format_is_known_at_once_and_never_waited_on(self):
        f = self.fall([REASONING_ONLY, REASONING_ONLY])
        doc = f.canary()
        self.assertFalse(doc["ok"])
        self.assertEqual(doc["mode"], "unusable")
        with open(os.path.join(self.run, "planner", "canary.json")) as fh:
            self.assertEqual(json.load(fh)["mode"], "unusable")
        n = len(self.http)
        got = f.propose(self.folder, "planner", 60)
        self.assertIsNone(got["patch"])
        self.assertIn("canary", got["note"])
        self.assertEqual(len(self.http), n)                      # no call made, nothing waits

    def test_thinking_that_eats_the_answer_sends_every_update_straight_to_the_answer_only_try(self):
        f = self.fall([REASONING_ONLY, GOOD, GOOD])
        self.assertEqual(f.canary()["mode"], "answer_only")
        f.propose(self.folder, "planner", 60)
        self.assertEqual(self.http[-1]["thinking"], {"type": "disabled"})
        self.assertEqual(len(self.http), 3)                      # one try per update

    def test_a_good_fallback_keeps_both_tries(self):
        f = self.fall([GOOD])
        self.assertEqual(f.canary()["mode"], "full")

    def test_no_canary_outside_a_stream(self):
        os.remove(os.path.join(self.run, "run_spec.json"))
        doc = self.fall([GOOD]).canary()
        self.assertIsNone(doc["ok"])
        self.assertEqual(self.http, [])


if __name__ == "__main__":
    unittest.main()
