"""The gates a reviewer's patch passes before it applies, and again at the moment it lands.

    shape      rows.shape_errors: rows of the declared lists and sections (rows.py), two reasoning lines, an
               observable expectation
    ids        rows.apply: a change keeps its id or key, an add brings a new one, a removed row exists
    validate   validate_plan.py --strict: no more errors than the plan in force (planner ToolGates, reused)
    lint       lint_plan.py, every rule (the FAIR rules among them: `fair.*`): no more errors than the plan in force
    preflight  score/preflight.py (outside the repo; a setting): no more ERROR lines than the plan in force
    landing    against the state when the patch lands: the plan did not move under the rows it touches, the
               operation has not ended, a war with one of its enemies still runs, every army its formations name
               exists, and the trigger it answers is still open

validate/lint/preflight need the planning tools and the game files; without them those steps are reported as
`skipped` (the result says `partial`), never silently passed.
"""

import json
import os
import re
import subprocess
import sys
import tempfile

from . import rows as rw


def tool_ratchet(counts, incumbent, candidate):
    """Refusal reasons when the candidate has more validate or lint errors than the incumbent."""
    a, b = counts(incumbent), counts(candidate)
    out = []
    if b.get("validate", 0) > a.get("validate", 0):
        out.append("validate: %d errors against %d in the plan in force" % (b["validate"], a.get("validate", 0)))
    for rule, n in sorted((b.get("lint") or {}).items()):
        m = (a.get("lint") or {}).get(rule, 0)
        if n > m:
            what = "FAIR rule" if rule.startswith("fair") else "lint rule"
            out.append("%s %s: %d errors against %d in the plan in force" % (what, rule, n, m))
    return out


class Preflight:
    """score/preflight.py PLAN --snapshot SNAP --out FILE; the count of ERROR findings."""

    def __init__(self, script, game_dir=None, timeout=300, runner=None):
        self.script, self.game, self.timeout = script, game_dir, timeout
        self.runner = runner or self._run

    def _run(self, argv):
        p = subprocess.run(argv, capture_output=True, text=True, timeout=self.timeout, errors="replace")
        return p.returncode, (p.stdout or "") + (p.stderr or "")

    def errors(self, plan, snapshot=None):
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "plan.json")
            with open(path, "w", encoding="utf-8") as f:
                json.dump(plan, f)
            out = os.path.join(d, "report.md")
            argv = [sys.executable, "-I", self.script, path, "--out", out]
            if snapshot:
                argv += ["--snapshot", snapshot]
            if self.game:
                argv += ["--game", self.game]
            _, text = self.runner(argv)
            if os.path.exists(out):
                with open(out, encoding="utf-8", errors="replace") as f:
                    text += f.read()
        return len(re.findall(r"\bERROR\b", text))


def static(incumbent, patch, tools=None, preflight=None, snapshot_path=None, require_tools=False):
    """(candidate or None, refusals, notes) for a patch against the plan in force. With `require_tools` (the live
    host) a patch is refused when the validator and lint cannot run: no revision applies unchecked."""
    refusals = rw.shape_errors(patch)
    notes = []
    if refusals:
        return None, refusals, notes
    try:
        candidate = rw.apply(incumbent, patch)
    except rw.RowError as e:
        return None, [str(e)], notes
    if tools is not None:
        refusals += tool_ratchet(tools.counts, incumbent, candidate)
    elif require_tools:
        refusals.append("validate/lint unavailable (no planning tools: scripts/validate_plan.py and "
                        "scripts/hoi4facts/lint_plan.py): no revision applies unchecked")
    else:
        notes.append("validate/lint skipped: no planning tools configured (partial)")
    if preflight is not None:
        a, b = preflight.errors(incumbent, snapshot_path), preflight.errors(candidate, snapshot_path)
        if b > a:
            refusals.append("preflight: %d ERROR findings against %d in the plan in force" % (b, a))
    else:
        notes.append("preflight skipped: not configured (partial)")
    return (None if refusals else candidate), refusals, notes


def landing(base_plan, current_plan, patch, snap, still_open=True):
    """Reasons the patch no longer fits at the moment it lands ([] when it fits)."""
    out = []
    keys = rw.touched(patch)
    was, now = rw.rows_of(base_plan, keys), rw.rows_of(current_plan, keys)
    if was != now:
        moved = [k for k, v in now.items() if was.get(k) != v]
        out.append("the plan changed under rows %s since the review began" % ", ".join("%s/%s" % k for k in moved))
    if not still_open:
        out.append("the situation it answers has cleared since the review began")
    op_id = patch.get("operation")
    if op_id and isinstance(snap, dict):
        ex = ((snap.get("executor") or {}).get("operations") or {}).get(op_id) or {}
        if ex.get("phase") == "ended" or ex.get("ended") is True:
            out.append("operation %s has ended" % op_id)
        op = next((o for o in current_plan.get("operations") or [] if isinstance(o, dict) and o.get("id") == op_id),
                  None)
        per = ((snap.get("wars") or {}).get("per_enemy") or {})
        tags = [t for t in (op or {}).get("enemies") or [] if isinstance(t, str)]
        if tags and per and not any((per.get(t) or {}).get("at_war") and not (per.get(t) or {}).get("capitulated")
                                    for t in tags):
            out.append("no war with %s runs any more" % "/".join(tags))
    if isinstance(snap, dict):
        have = {a.get("army") for a in (snap.get("land") or {}).get("armies") or []}
        have |= {g.get("group") for g in (snap.get("land") or {}).get("groups") or []}
        for r in patch.get("rows") or []:
            row = r.get("row") if r.get("op") == "add" else r.get("set")
            for f in _formations(row):
                name = f.get("army")
                if name and have and name not in have and not any(h and name.startswith(h) for h in have):
                    out.append("army %s named in %s/%s does not exist" % (name, r.get("list"), r.get("id")))
    return out


def _formations(row):
    if not isinstance(row, dict):
        return []
    f = row.get("formations")
    return [x for x in f if isinstance(x, dict)] if isinstance(f, list) else []
