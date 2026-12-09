"""Experiment manifests for the balancing workflow (DESIGN.md 7, M7): format, parser and validation. No runner.

A manifest predeclares the hypothesis, the arms, the runs per arm, the metrics, the stop rule and the mod under
test with its checksum, before any run. Rules enforced here:

- a manifest whose ``purpose`` is ``claim`` (the default) needs at least ``MIN_RUNS_FOR_CLAIM`` runs per arm;
  fewer runs can only be ``exploratory``;
- every metric is a registry id with a source (status active or estimated); OMNI metrics need
  ``"telemetry": "testing"`` (omniscient data is collected only in testing sessions and never reaches a player);
- the mod under test, every arm's mods and the defines patch carry SHA-256 checksums;
- holdout scenarios are disjoint from the tuning scenarios;
- ``evidence.clean_only`` is true and cannot be turned off: edited saves and test-mode runs never count as clean
  campaign evidence (``run_counts``).
"""

import json
import re

from . import gamehour, registry as registry_mod

MIN_RUNS_FOR_CLAIM = 5
PURPOSES = ("claim", "exploratory")
OPS = (">=", "<=", ">", "<", "==")
INTENTS = ("intended asymmetry", "bug", "narrative", "balance")
PLAYERS = ("executor", "haiku", "model", "none")
SHA = re.compile(r"^[0-9a-f]{64}$")
ID = re.compile(r"^exp-[0-9]{4}-[0-9]{2}-[0-9]{2}-[a-z0-9][a-z0-9-]{0,63}$")
MOD_REF = re.compile(r"^(?P<id>[^@\s]+)@(?P<sha>[0-9a-f]{64})$")
REQUIRED = ("id", "hypothesis", "primary_metric", "arms", "runs_per_arm", "mod_under_test", "game", "start",
            "rules", "player", "horizon", "stopping", "evidence")


class ManifestError(ValueError):
    def __init__(self, errors):
        super().__init__("; ".join(errors))
        self.errors = errors


def _date(v):
    try:
        return gamehour.hour(v)
    except ValueError:
        return None


def _mod(ref, where, errors):
    """A mod reference: "id@sha256" or {"id", "sha256", "version"?}."""
    if isinstance(ref, str):
        m = MOD_REF.match(ref)
        if not m:
            errors.append("%s: a mod is \"<id>@<sha256>\" or {id, sha256}" % where)
            return None
        return {"id": m.group("id"), "sha256": m.group("sha")}
    if isinstance(ref, dict) and isinstance(ref.get("id"), str) and ref["id"]:
        if not SHA.match(str(ref.get("sha256", ""))):
            errors.append("%s: mod %s needs its sha256 (64 lower-case hex)" % (where, ref["id"]))
            return None
        return dict(ref)
    errors.append("%s: a mod is \"<id>@<sha256>\" or {id, sha256}" % where)
    return None


def _metric(m, where, reg, telemetry, errors):
    if not isinstance(m, dict) or not isinstance(m.get("id"), str):
        errors.append("%s: a metric is {id, entity?, at? | from?/to?}" % where)
        return
    e = reg.get(m["id"])
    if e is None:
        errors.append("%s: %s is not in the metric registry" % (where, m["id"]))
        return
    if e["status"] not in ("active", "estimated"):
        errors.append("%s: %s has no source yet (%s): it cannot be measured" % (where, m["id"], e["status"]))
    if e["visibility"] == "OMNI" and telemetry != "testing":
        errors.append("%s: %s is OMNI: it needs \"telemetry\": \"testing\" (never a campaign/player session)"
                      % (where, m["id"]))
    for key in ("at", "from", "to"):
        if key in m and _date(m[key]) is None:
            errors.append("%s: %s is not a game date" % (where, key))


def validate(doc, registry=None):
    """-> {"ok", "errors", "warnings", "manifest"} (manifest normalised: mod refs as objects, defaults filled)."""
    reg = registry if registry is not None else registry_mod.load()
    errors, warnings = [], []
    if not isinstance(doc, dict):
        return {"ok": False, "errors": ["a manifest is a JSON object"], "warnings": [], "manifest": None}
    doc = json.loads(json.dumps(doc))
    for k in REQUIRED:
        if k not in doc:
            errors.append("missing %s" % k)
    if errors:
        return {"ok": False, "errors": errors, "warnings": warnings, "manifest": None}
    if not isinstance(doc["id"], str) or not ID.match(doc["id"]):
        errors.append("id must look like exp-YYYY-MM-DD-<slug>")
    if not isinstance(doc["hypothesis"], str) or len(doc["hypothesis"].strip()) < 10:
        errors.append("hypothesis must be a sentence")
    purpose = doc.setdefault("purpose", "claim")
    if purpose not in PURPOSES:
        errors.append("purpose must be claim or exploratory")
    telemetry = doc.setdefault("telemetry", "player")
    if telemetry not in ("player", "testing"):
        errors.append("telemetry must be player or testing")

    _metric(doc["primary_metric"], "primary_metric", reg, telemetry, errors)
    for i, m in enumerate(doc.setdefault("secondary_metrics", [])):
        _metric(m, "secondary_metrics[%d]" % i, reg, telemetry, errors)

    n = doc["runs_per_arm"]
    if not isinstance(n, int) or isinstance(n, bool) or n < 1:
        errors.append("runs_per_arm must be a positive integer")
    elif purpose == "claim" and n < MIN_RUNS_FOR_CLAIM:
        errors.append("runs_per_arm %d < %d: too few runs for a claim (set purpose exploratory, which claims "
                      "nothing)" % (n, MIN_RUNS_FOR_CLAIM))

    arms = doc["arms"]
    if not isinstance(arms, list) or len(arms) < 2:
        errors.append("arms: at least two (a baseline and a variant)")
        arms = []
    names = set()
    for i, arm in enumerate(arms):
        where = "arms[%d]" % i
        if not isinstance(arm, dict) or not isinstance(arm.get("name"), str) or not arm["name"]:
            errors.append("%s: needs a name" % where)
            continue
        if arm["name"] in names:
            errors.append("%s: duplicate arm name %s" % (where, arm["name"]))
        names.add(arm["name"])
        arm["mods"] = [x for x in (_mod(r, "%s.mods[%d]" % (where, j), errors)
                                   for j, r in enumerate(arm.get("mods") or [])) if x]
        patch = arm.get("defines_patch")
        if patch is not None and not (isinstance(patch, dict) and patch.get("path")
                                      and SHA.match(str(patch.get("sha256", "")))):
            errors.append("%s: defines_patch is null or {path, sha256}" % where)
    if arms and len({json.dumps([a.get("mods"), a.get("defines_patch")], sort_keys=True) for a in arms
                     if isinstance(a, dict)}) < len(arms):
        errors.append("arms: two arms have the same mods and defines patch")

    mut = _mod(doc["mod_under_test"], "mod_under_test", errors)
    if mut is not None:
        doc["mod_under_test"] = mut

    game = doc["game"]
    if not isinstance(game, dict) or not game.get("version") or not SHA.match(str(game.get("exe_sha256", ""))):
        errors.append("game needs version and exe_sha256")
    start = doc["start"]
    start_h = None
    if not isinstance(start, dict) or not start.get("tag") or not SHA.match(str(start.get("save_sha256", ""))):
        errors.append("start needs tag and save_sha256 (the starting save's checksum)")
    else:
        start_h = _date(start.get("date"))
        if start_h is None:
            errors.append("start.date is not a game date")
    end_h = _date(doc["horizon"])
    if end_h is None:
        errors.append("horizon is not a game date")
    elif start_h is not None and end_h <= start_h:
        errors.append("horizon must be after start.date")
    rules = doc["rules"]
    if not isinstance(rules, dict) or not rules.get("difficulty"):
        errors.append("rules needs difficulty")
    player = doc["player"]
    if not isinstance(player, dict) or player.get("kind") not in PLAYERS:
        errors.append("player.kind must be one of %s" % ", ".join(PLAYERS))
    seed = doc.setdefault("seed", {"controllable": False, "note": "vanilla exposes no RNG seed"})
    if not isinstance(seed, dict) or not isinstance(seed.get("controllable"), bool):
        errors.append("seed.controllable must be true or false")

    stop = doc["stopping"]
    if not isinstance(stop, dict):
        errors.append("stopping must be an object")
    else:
        mx = stop.get("max_runs_per_arm")
        if not isinstance(mx, int) or isinstance(mx, bool) or (isinstance(n, int) and mx < n):
            errors.append("stopping.max_runs_per_arm must be an integer >= runs_per_arm")
        if not isinstance(stop.get("stop_when"), str) or not stop["stop_when"].strip():
            errors.append("stopping.stop_when must state the rule")
        hrs = stop.get("max_real_hours")
        if not isinstance(hrs, (int, float)) or isinstance(hrs, bool) or hrs <= 0:
            errors.append("stopping.max_real_hours must be positive")

    ev = doc["evidence"]
    if not isinstance(ev, dict) or ev.get("clean_only") is not True:
        errors.append("evidence.clean_only must be true: edited saves and test-mode runs never count as clean "
                      "campaign evidence")
    elif ev.get("allow_edited_saves") or ev.get("allow_test_mode"):
        errors.append("evidence: allow_edited_saves / allow_test_mode are not allowed: such runs never count")

    tuning = set(doc.setdefault("scenarios", []))
    holdout = set(doc.setdefault("holdout_scenarios", []))
    if tuning & holdout:
        errors.append("holdout_scenarios overlap the tuning scenarios: %s" % ", ".join(sorted(tuning & holdout)))
    if purpose == "claim" and not holdout:
        warnings.append("no holdout scenario: tuned results are checked on the scenarios they were tuned on")

    for i, o in enumerate(doc.setdefault("objectives", [])):
        where = "objectives[%d]" % i
        if not isinstance(o, dict) or o.get("op") not in OPS or isinstance(o.get("value"), bool) \
                or not isinstance(o.get("value"), (int, float)):
            errors.append("%s: {metric, op (%s), value (number), intent}" % (where, " ".join(OPS)))
            continue
        _metric({"id": o.get("metric")}, where, reg, telemetry, errors)
        if o.get("intent") not in INTENTS:
            errors.append("%s: intent must be one of %s" % (where, ", ".join(INTENTS)))
    aps = doc.get("analysis_plan_sha256")
    if aps is not None and not SHA.match(str(aps)):
        errors.append("analysis_plan_sha256 must be a sha256")
    return {"ok": not errors, "errors": errors, "warnings": warnings, "manifest": doc if not errors else None}


def parse(text, registry=None):
    """JSON text -> the validated, normalised manifest; ManifestError lists every problem."""
    try:
        doc = json.loads(text)
    except ValueError as exc:
        raise ManifestError(["not JSON: %s" % exc])
    out = validate(doc, registry)
    if not out["ok"]:
        raise ManifestError(out["errors"])
    return out["manifest"]


def validate_file(path, registry=None):
    with open(path, "r", encoding="utf-8") as f:
        text = f.read()
    try:
        doc = json.loads(text)
    except ValueError as exc:
        return {"ok": False, "errors": ["not JSON: %s" % exc], "warnings": [], "manifest": None}
    out = validate(doc, registry)
    out.pop("manifest", None)
    return out


def run_counts(run):
    """Whether one run record may count as clean campaign evidence -> (bool, reason).

    run: {"clean": bool, "test_marks": int, "save_edited": bool, "mode": "campaign"|"test"|...,
    "status": "complete"|"incomplete"} (a store session row or a runner's record)."""
    if run.get("save_edited"):
        return False, "edited save"
    if run.get("mode") in ("test", "testing") or run.get("test_mode"):
        return False, "test-mode run"
    if run.get("test_marks"):
        return False, "test tools used (%s marks)" % run["test_marks"]
    if run.get("clean") is not True and run.get("clean") != 1:
        return False, "not a clean run"
    if run.get("status") not in (None, "complete"):
        return False, "incomplete run"
    return True, "clean"
