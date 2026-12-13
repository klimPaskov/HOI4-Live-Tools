"""Judgement calls of the route (J1-J3) and its web research, through the logged-in agent CLI.

Each judgement is one model call made the way the strategist and planner legs make theirs: `run.py`'s
launcher settings (config.json `agents`, the role's model and effort), the subscription login and never an
API key (ANTHROPIC_API_KEY is removed from the child's environment; HOI4_LIVE_JUDGE_CONFIG_DIR, when set,
becomes the child's CLAUDE_CONFIG_DIR, the login the legs use). The answer must be one JSON object that
passes the judgement's validator; anything else (no binary, a timeout, a refusal, a malformed or invalid
answer) falls back to the offline default, and the result says which one was used and why.

    judge("J1_goals", payload, default, mode="model"|"offline", run_dir=..., timeout=...)
    research(question, mode=..., ...)    # web research by the researcher role; offline: no claims

Nothing here names a country: the payload carries the game's facts, the validator checks shape and that
every id the answer uses is one the payload offered.
"""

import json
import re
import os
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.dirname(HERE))

SCHEMAS = {
    "J1_goals": {
        "ask": "Choose the war goals of this campaign skeleton. Keep or drop the frame's wars, add goals after "
               "the frame, and decide each lever: a declaration of ours that brings in a great power whose entry "
               "is open, when a later step (e.g. a sea operation) waits for that power at war.",
        "out": {"keep": "[war focus id]", "drop": "[{focus, reason}]", "add": "[{target, after, reason}]",
                "levers": "[{target, after_war (a war focus id or sea step target), reason}] or []"}},
    "J2_axes": {
        "ask": "For each war pick the axis (index into its candidates) each army group drives on.",
        "out": {"axes": "[{war, axis (int), reason}]"}},
    "J3_contingencies": {
        "ask": "For each war give the contingencies: when (a predicate) and what to revise.",
        "out": {"contingencies": "[{war, when (a plan predicate: an atom string such as 'date >= 1938.5.12', "
                                 "'focus_completed:<id>', 'at_war_with:<TAG>', 'capitulated:<TAG>', or an object "
                                 "{\"all\": [...]}, {\"any\": [...]}, {\"not\": ...}), revise (quick|full), reason}]"}},
    "research": {
        "ask": "Answer the question from current sources (patch notes, wiki, forum, guides). Cite each claim.",
        "out": {"claims": "[{text, source_url, game_version, confidence (0-1)}]"}},
}


def _ids(payload, key):
    return {w.get(key) for w in payload.get("wars", []) if w.get(key)}


def validate(kind, ans, payload):
    """(ok, reason). Shapes and ids only; values are the model's judgement."""
    if not isinstance(ans, dict):
        return False, "not a JSON object"
    wars = _ids(payload, "focus") | {t for w in payload.get("wars", []) for t in w.get("targets", [])}
    powers = {g.get("country") for g in payload.get("open_entries", [])}
    if kind == "J1_goals":
        for k in ("keep", "drop", "add", "levers"):
            if not isinstance(ans.get(k, []), list):
                return False, f"{k} is not a list"
        bad = [f for f in ans.get("keep", []) if f not in wars]
        if bad:
            return False, f"keep names wars the payload does not offer: {bad[:3]}"
        for lv in ans.get("levers", []):
            if not isinstance(lv, dict) or lv.get("target") not in powers:
                return False, f"lever target not an open entry: {lv}"
            if lv.get("after_war") not in wars:
                return False, f"lever after_war not a war of the skeleton: {lv}"
        return True, ""
    if kind == "J2_axes":
        axes = ans.get("axes")
        if not isinstance(axes, list):
            return False, "axes is not a list"
        cands = {w.get("focus"): len(w.get("axis_candidates") or []) for w in payload.get("wars", [])}
        for a in axes:
            if a.get("war") not in cands or not isinstance(a.get("axis"), int) or not 0 <= a["axis"] < max(1, cands[a["war"]]):
                return False, f"axis out of range: {a}"
        return True, ""
    if kind == "J3_contingencies":
        cs = ans.get("contingencies")
        if not isinstance(cs, list) or any(not isinstance(c, dict) or c.get("revise") not in ("quick", "full") for c in cs):
            return False, "contingencies malformed"
        try:   # `when` must be a plan predicate the planner can evaluate
            from hoi4facts import validate as V
            table = V.predicate_table()
            for c in cs:
                _atoms, probs = V.parse_predicate(c.get("when"), table)
                if probs:
                    return False, f"when is no plan predicate: {c.get('when')!r} ({probs[0][1][:80]})"
        except ImportError:
            pass
        return True, ""
    if kind == "research":
        cs = ans.get("claims")
        if not isinstance(cs, list) or any(not isinstance(c, dict) or not c.get("text") or not c.get("source_url") for c in cs):
            return False, "claims malformed (each needs text and source_url)"
        return True, ""
    return False, f"unknown judgement {kind}"


def prompt(kind, payload):
    s = SCHEMAS[kind]
    return (f"{s['ask']}\n\nAnswer with ONE JSON object and nothing else, with these keys:\n"
            f"{json.dumps(s['out'], indent=1)}\n\nUse only ids that appear in the input. Input:\n"
            f"{json.dumps(payload, indent=1, default=_plain)[:60000]}\n")


def _extract(text):
    """The JSON object in a CLI answer (the CLI's own JSON envelope's `result`, or the raw text)."""
    try:
        env = json.loads(text)
        if isinstance(env, dict) and "result" in env:
            text = env["result"]
        elif isinstance(env, dict):
            return env
    except ValueError:
        pass
    i, j = text.find("{"), text.rfind("}")
    if i < 0 or j <= i:
        return None
    try:
        return json.loads(text[i:j + 1])
    except ValueError:
        pass
    try:   # a trailing comma before a closing bracket is the one slip repaired; validation still decides
        return json.loads(re.sub(r",\s*([}\]])", r"\1", text[i:j + 1]))
    except ValueError:
        return None


def call_model(kind, payload, role="strategist", run_dir=None, timeout=900):
    """(answer or None, note). Builds the role's CLI invocation through run.py's launcher settings."""
    from strategist import run as runner  # local: the offline path needs no config
    run_dir = run_dir or tempfile.mkdtemp(prefix="route-judge-")
    os.makedirs(run_dir, exist_ok=True)
    pf = os.path.join(run_dir, f"{kind}.prompt.txt")
    af = os.path.join(run_dir, f"{kind}.answer.txt")
    if os.environ.get("HOI4_LIVE_JUDGE_REPLAY") and os.path.exists(af):
        # re-validate a recorded answer without a new call (the prompt must be the same)
        same = os.path.exists(pf) and open(pf, encoding="utf-8").read() == prompt(kind, payload)
        return _extract(open(af, encoding="utf-8").read()), ("replayed" if same else "replayed (the prompt differs; "
                                                                                     "validated on today's payload)")
    with open(pf, "w", encoding="utf-8") as f:
        f.write(prompt(kind, payload))

    class A:  # the arguments run.plan reads
        pass
    a = A()
    a.role, a.run, a.prompt, a.provider, a.model, a.effort, a.config, a.revision = role, run_dir, pf, None, None, None, None, None
    try:
        _ad, _st, _ef, _bin, _ver, inv = runner.plan(a)
    except Exception as e:  # noqa: BLE001 - any capability failure means offline
        return None, f"no launcher: {e}"
    env = dict(os.environ)
    env.pop("ANTHROPIC_API_KEY", None)          # never an API key: the logged-in client only
    if os.environ.get("HOI4_LIVE_JUDGE_CONFIG_DIR"):   # the login the legs use (a second config folder)
        env["CLAUDE_CONFIG_DIR"] = os.environ["HOI4_LIVE_JUDGE_CONFIG_DIR"]
    for k, v in inv.env.items():
        if v is None:
            env.pop(k, None)
        elif k != "ANTHROPIC_API_KEY":
            env[k] = str(v)
    try:
        with open(pf, "rb") as fin:
            p = subprocess.run(inv.argv, stdin=fin, capture_output=True, cwd=inv.cwd, env=env, timeout=timeout)
    except (OSError, subprocess.TimeoutExpired) as e:
        return None, f"call failed: {type(e).__name__}"
    out = p.stdout.decode("utf-8", "replace")
    with open(os.path.join(run_dir, f"{kind}.answer.txt"), "w", encoding="utf-8") as f:
        f.write(out)
    if p.returncode != 0:
        return None, f"exit {p.returncode}"
    return _extract(out), "model"


_STOP = []


def _plain(o):
    """Sets as sorted lists: the prompt (and so the candidate order a judgement indexes) is the same every run."""
    return sorted(o, key=str) if isinstance(o, (set, frozenset)) else str(o)


def judge(kind, payload, default, mode="offline", run_dir=None, timeout=900, role="strategist"):
    """The validated model answer, or the default. Always returns {answer, source, note}."""
    if mode != "model":
        return {"answer": default, "source": "default", "note": "offline: the computed default"}
    only = [x for x in os.environ.get("HOI4_LIVE_JUDGE_ONLY", "").split(",") if x]
    if only and kind not in only:
        return {"answer": default, "source": "default", "note": "offline for this kind (HOI4_LIVE_JUDGE_ONLY)"}
    if _STOP:
        return {"answer": default, "source": "default", "note": f"model calls stopped: {_STOP[0]}"}
    ans, note = call_model(kind, payload, role, run_dir, timeout)
    try:
        raw = open(os.path.join(run_dir, f"{kind}.answer.txt"), encoding="utf-8").read() if run_dir else ""
    except OSError:
        raw = ""
    if re.search(r"(?i)weekly limit|usage limit|hit your .*limit", raw):
        _STOP.append("the client answers a usage limit")      # no further calls in this run
        return {"answer": default, "source": "default", "note": "model unavailable (usage limit)"}
    if ans is None:
        return {"answer": default, "source": "default", "note": f"model unavailable ({note})"}
    ok, why = validate(kind, ans, payload)
    if not ok:
        return {"answer": default, "source": "default", "note": f"model answer rejected: {why}"}
    return {"answer": ans, "source": "model", "note": note}


def research(question, context=None, mode="offline", run_dir=None, timeout=900):
    """Web research through the researcher role. Offline: no claims (the register stays the only knowledge).
    Returned claims are `unverified` until the claims intake checks them against the files."""
    if mode != "model":
        return {"claims": [], "source": "offline", "note": "no web research offline"}
    r = judge("research", {"question": question, "context": context or {}}, {"claims": []}, "model", run_dir,
              timeout, role="researcher")
    for c in r["answer"].get("claims", []):
        c["status"] = "unverified"
    return {"claims": r["answer"].get("claims", []), "source": r["source"], "note": r["note"]}
