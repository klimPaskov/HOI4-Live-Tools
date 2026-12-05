"""Who answers a review: the model through the strategist launcher on the subscription, or a fake.

ModelReviewer runs `scripts/strategist/run.py --role reviewer` (provider-neutral: the launcher's adapter picks the
CLI; the model id is the `reviewer` role's setting, default the Opus alias) with ANTHROPIC_API_KEY and
ANTHROPIC_BASE_URL removed from the child's environment, so the Claude CLI uses its subscription login and never a
key. The packet goes to FOLDER/packet.json, the instructions to FOLDER/prompt.md; the answer is FOLDER/patch.json.

FakeReviewer answers from a function of the packet (tests, replays): nothing in tests or CI calls a model.
"""

import json
import os
import subprocess
import sys
import time

KEY_ENV = ("ANTHROPIC_API_KEY", "ANTHROPIC_BASE_URL")
TIMEOUT = 300

PROMPT = """You are the campaign reviewer of a running Hearts of Iron IV campaign. The game keeps running while you
think; the plan in force and the executor keep acting. Read FOLDER/packet.json (built by code from the
event that woke you: an operation failing, a missed checkpoint that says revise, a goal at risk, a war begun or
ended, or a revision request).

Write ONE file, FOLDER/patch.json, and nothing else. It changes rows of the declared plan lists (by id, or by
key where packet.answer.write says so) and keys of the declared sections, nothing else:
{"base_version": <packet.plan_version>, "operation": <the operation id or null>,
 "reasoning": ["<line 1: what is wrong, from the evidence>", "<line 2: what the change does about it>"],
 "expect": {"by_days": <game days after it lands>, "operation": <id or null>,
            "progress_at_least": <0..1> | "lag_days_at_most": <days> | "verdict_not": "failing" | "quiet": true},
 "rows": [{"list": "operations", "op": "change", "id": "<id>", "set": {"<dotted key in the row>": <value>}},
          {"list": "production", "op": "change", "key": {"equipment": "<e>", "from": "<date>"}, "set": {...}},
          {"list": "contingencies", "op": "add", "row": {"id": "<new id>", ...}},
          {"list": "checkpoints", "op": "remove", "id": "<id>"},
          {"section": "stockpile_targets", "op": "set", "set": {"<dotted key>": <value>}}]}
Lists and sections you may change: packet.answer.write names them; packet.plan_rows shows the ones on this subject
as the plan has them now. Ids and keys stay stable. Never orders, the goal, the play mode's rules, war enemies or
diplomacy, never console or test tools. Keep the plan's own vocabulary: use the keys its rows already use.
Use "quiet": true when the request is not about an operation (the patch is kept when the same subject is not raised
again before by_days).
If the plan already asks for what the request wants and the executor simply does not do it, that is a fault of the
executor, not of the plan: write {"no_change": true, "executor_fault": {"lane": "<lane>", "why": "<one line>"},
"reasoning": ["...", "..."]}.
If FOLDER/refusal.json exists, your earlier patch was refused for the reasons in it: answer once more.
If nothing should change, write {"no_change": true, "reasoning": ["...", "..."]}.
"""


def write_json(path, obj):
    tmp = path + ".tmp"
    with open(tmp, "w", encoding="utf-8") as f:
        json.dump(obj, f, indent=1, ensure_ascii=False)
    os.replace(tmp, path)


def read_json(path):
    try:
        with open(path, encoding="utf-8") as f:
            return json.load(f)
    except (OSError, ValueError):
        return None


def subscription_env(env=None):
    """The child's environment: no API key, no key-routing base URL."""
    out = dict(os.environ if env is None else env)
    for k in KEY_ENV:
        out.pop(k, None)
    return out


def command(tools_dir, folder, timeout=TIMEOUT, provider=None, model=None, effort=None, python=None):
    argv = [python or sys.executable, os.path.join(tools_dir, "strategist", "run.py"), "--role", "reviewer",
            "--run", folder, "--prompt", os.path.join(folder, "prompt.md"), "--timeout", str(int(timeout))]
    for flag, v in (("--provider", provider), ("--model", model), ("--effort", effort)):
        if v:
            argv += [flag, v]
    return argv


def prepare(folder, packet, refusal=None):
    os.makedirs(folder, exist_ok=True)
    write_json(os.path.join(folder, "packet.json"), packet)
    with open(os.path.join(folder, "prompt.md"), "w", encoding="utf-8") as f:
        f.write(PROMPT.replace("FOLDER", os.path.abspath(folder)))
    if refusal:
        write_json(os.path.join(folder, "refusal.json"), {"refused": refusal})
    answer = os.path.join(folder, "patch.json")
    if os.path.exists(answer):
        os.replace(answer, answer + ".refused-%d" % int(time.time()))


class ModelReviewer:
    name = "model"

    def __init__(self, tools_dir, provider=None, model=None, effort=None, timeout=TIMEOUT, runner=None):
        self.tools, self.provider, self.model, self.effort, self.timeout = tools_dir, provider, model, effort, timeout
        self.runner = runner or self._run

    def _run(self, argv):
        try:
            return subprocess.run(argv, env=subscription_env(), capture_output=True, text=True,
                                  timeout=self.timeout + 30).returncode
        except subprocess.TimeoutExpired:
            return 124

    def review(self, folder, packet, refusal=None):
        prepare(folder, packet, refusal)
        t0 = time.time()
        code = self.runner(command(self.tools, folder, self.timeout, self.provider, self.model, self.effort))
        manifest = read_json(os.path.join(folder, "agents-manifest.json")) or {}
        entry = (manifest.get("roles") or {}).get("reviewer") or {}
        return {"patch": read_json(os.path.join(folder, "patch.json")), "seconds": round(time.time() - t0, 1),
                "exit": code, "model": entry.get("resolved_model") or entry.get("model_alias")}


class FakeReviewer:
    """Answers with answer(packet, refusal) -> patch; records every packet it was given."""

    name = "fake"

    def __init__(self, answer, seconds=0.0):
        self.answer, self.seconds, self.packets = answer, seconds, []

    def review(self, folder, packet, refusal=None):
        if folder:
            prepare(folder, packet, refusal)
        self.packets.append((packet, refusal))
        patch = self.answer(packet, refusal)
        if folder and patch is not None:
            write_json(os.path.join(folder, "patch.json"), patch)
        return {"patch": patch, "seconds": self.seconds, "exit": 0, "model": "fake"}
