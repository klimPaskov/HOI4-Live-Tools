"""A follow-on war is declared when it is ready, not on a copied date.

CAMP39 389ab5cb (audit AU9 fault 7): the Low Countries were gated on `date >= 1940.5.10` and on the focus
GER_around_maginot, although France had been at war since 1939.09.07 and Poland fell on 1939.11.05; the declaration
waited for the focus until 04.06 and then for the date alone, and op_france executed on `at_war_with:HOL`, a third
country, so it went free the day the Netherlands capitulated (fault 1).

The rows the plan source writes (assemble.py, and this module's CLI on a plan file):
  - a declaration's `when` carries no date floor: the runtime's declare_check fires a row WITHOUT a date as soon as
    its operation is prepared and the borders of the new war are held (plan_affairs.rs planned_day / declare_check);
    the copied date becomes the row's `latest` (the runtime declares on it even unready: forced_latest);
  - a focus gate stays only when the game needs it: a focus whose completion reward creates the war goal on the
    target is one source of that goal (the game requires the goal, not the focus), so the gate is the goal itself
    (`wargoal_against:T`); the focus is a value in the focus path, not a gate;
  - `expect` (a prior, never a gate) is the earliest day the readiness can hold: the previous enemy's planned end
    (the plan's goal `capitulated:X` by date) plus the preparation lead (planning cap over its daily gain, game
    defines);
  - an operation's execute condition is its own enemies' war: `any` of at_war_with over its enemies, its first
    enemy first, so it never waits for or loses a third country's war.
Nothing here names a country: targets, focuses and dates come from the plan and the game files.
"""
import argparse
import copy
import glob
import json
import os
import re
import sys

DATE_FLOOR = re.compile(r"^\s*date\s*>=?\s*(\d{3,4})\.(\d{1,2})\.(\d{1,2})\s*$")

_WARGOALS = {}


def _blocks(text, key):
    """(id, body) of every `key = { ... }` block at any depth whose body has `id = X`."""
    out = []
    for m in re.finditer(r"(?<![A-Za-z0-9_])%s\s*=\s*\{" % re.escape(key), text):
        depth, i = 1, m.end()
        while i < len(text) and depth:
            depth += {"{": 1, "}": -1}.get(text[i], 0)
            i += 1
        body = text[m.end():i - 1]
        fid = re.search(r"(?<![A-Za-z0-9_])id\s*=\s*([A-Za-z0-9_]+)", body)
        if fid:
            out.append((fid.group(1), body))
    return out


def wargoal_focuses(game_dir, mods=()):
    """{focus id: set of target tags} for every focus whose completion reward creates a war goal (create_wargoal
    target = TAG) in common/national_focus of the game and its mods (a mod's file of the same name replaces)."""
    key = (game_dir, tuple(mods))
    if key in _WARGOALS:
        return _WARGOALS[key]
    files = {}
    for root in [game_dir] + list(mods):
        for f in sorted(glob.glob(os.path.join(root or "", "common", "national_focus", "*.txt"))):
            files[os.path.basename(f)] = f
    out = {}
    for f in files.values():
        with open(f, encoding="utf-8", errors="replace") as fh:
            text = re.sub(r"#[^\n]*", "", fh.read())
        for fid, body in _blocks(text, "focus"):
            reward = body[body.find("completion_reward"):] if "completion_reward" in body else ""
            for cw in re.finditer(r"create_wargoal\s*=\s*\{([^{}]*(?:\{[^{}]*\}[^{}]*)*)\}", reward):
                t = re.search(r"target\s*=\s*([A-Z][A-Z0-9]{2})\b", cw.group(1))
                if t:
                    out.setdefault(fid, set()).add(t.group(1))
    _WARGOALS[key] = out
    return out


def game_define(game_dir, name):
    """A define's number from common/defines/*.lua (the last file that sets it wins), else None."""
    val = None
    for f in sorted(glob.glob(os.path.join(game_dir or "", "common", "defines", "*.lua"))):
        with open(f, encoding="utf-8", errors="replace") as fh:
            text = re.sub(r"--[^\n]*", "", fh.read())
        for m in re.finditer(r"(?<![A-Za-z0-9_])%s\s*=\s*(-?[0-9]*\.?[0-9]+)" % re.escape(name), text):
            val = float(m.group(1))
    return val


def preparation_days(plan, game_dir):
    """(days, why) the planning bonus takes to fill: plan units.planning_cap else define PLANNING_MAX, over
    PLANNING_GAIN a day (warfacts.preparation_lead with the defines read from the game folder)."""
    from .warfacts import preparation_lead
    snap = {"defines": {k: game_define(game_dir, k) for k in ("PLANNING_MAX", "PLANNING_GAIN")}}
    snap["defines"] = {k: v for k, v in snap["defines"].items() if v is not None}
    return preparation_lead(plan, snap)


def _day(text):
    from .state import day_of
    return day_of(text)


def _fmt(day):
    from .state import date_text
    return date_text(day)


def _atoms(node):
    if isinstance(node, str):
        yield node
    elif isinstance(node, list):
        for x in node:
            yield from _atoms(x)
    elif isinstance(node, dict):
        for k in ("all", "any"):
            yield from _atoms(node.get(k))
        if "not" in node:
            yield from _atoms(node["not"])


def _rewrite(node, fn, negated=False):
    """The condition with each positive string atom passed through fn (None drops it, a list adds several);
    atoms under `not` are kept as they are."""
    if isinstance(node, str):
        return [node] if negated else fn(node)
    if isinstance(node, list):
        out = []
        for x in node:
            out += _rewrite(x, fn, negated)
        return out
    if isinstance(node, dict):
        out = dict(node)
        for k in ("all", "any"):
            if isinstance(node.get(k), list):
                out[k] = _rewrite(node[k], fn, negated)
        if "not" in node:
            got = _rewrite(node["not"], fn, True)
            out["not"] = got[0] if len(got) == 1 else got
        return [out]
    return [node]


def _ymd(m):
    return "%d.%02d.%02d" % (int(m.group(1)), int(m.group(2)), int(m.group(3)))


def previous_end(plan, enemies):
    """(day, source) the plan expects the last of `enemies` to fall: its goal or checkpoint whose done is
    capitulated:X, by date; (None, None) when the plan dates none."""
    best, src = None, None
    for key in ("goals", "checkpoints"):
        for g in plan.get(key) or []:
            if not isinstance(g, dict):
                continue
            done = json.dumps(g.get("done") or g.get("condition") or g.get("must") or "")
            for t in enemies:
                if '"capitulated:%s"' % t in done and _day(g.get("by")) is not None:
                    d = _day(g.get("by"))
                    if best is None or d > best:
                        best, src = d, "%s %s by %s" % (key[:-1], g.get("id"), g.get("by"))
    return best, src


def declaration(row, plan, wargoals, prep):
    """(new row, change) for one declare row; change is None when nothing moves."""
    target = row.get("target")
    when = row.get("when")
    if not isinstance(target, str) or when is None:
        return row, None
    floors, focus_gates = [], []

    def fn(atom):
        m = DATE_FLOOR.match(atom)
        if m:
            floors.append(_ymd(m))
            return []
        if atom.startswith("focus_completed:"):
            f = atom.split(":", 1)[1].strip()
            if target in wargoals.get(f, ()):
                focus_gates.append(f)
                return ["wargoal_against:%s" % target]
        return [atom]

    got = _rewrite(when, fn)
    if not floors and not focus_gates:
        return row, None
    new_when = got[0] if len(got) == 1 else {"all": got}
    # one wargoal atom per row (a focus gate may sit beside an existing wargoal atom)
    seen = []

    def dedupe(atom):
        if atom.startswith("wargoal_against:"):
            if atom in seen:
                return []
            seen.append(atom)
        return [atom]
    new_when = _rewrite(new_when, dedupe)[0]
    out = copy.deepcopy(row)
    out["when"] = new_when
    change = {"row": row.get("id"), "target": target, "date_floor_removed": floors, "focus_gate_to_wargoal": focus_gates}
    why = []
    if floors:
        latest = max(floors, key=lambda d: _day(d) or 0)
        out["latest"] = latest
        change["latest"] = {"was": row.get("latest"), "now": latest}
        why.append("the copied date %s is the row's latest only (declared then even unready); before it the row "
                   "goes when its operation is prepared and the new war's borders are held (declare_check)" % latest)
    if focus_gates:
        why.append("the focus %s is a source of the war goal (create_wargoal on %s in its completion reward), not "
                   "a game requirement: the gate is the war goal" % (", ".join(focus_gates), target))
    prev = sorted({a.split(":", 1)[1] for a in _atoms(new_when) if a.startswith("capitulated:")})
    end, src = previous_end(plan, prev) if prev else (None, None)
    days, pwhy = prep
    if end is not None and days is not None:
        earliest = end + int(days)
        latest_day = _day(out.get("latest"))
        if latest_day is not None:
            earliest = min(earliest, latest_day)
        out["expect"] = _fmt(earliest)
        change["expect"] = {"was": row.get("expect"), "now": out["expect"], "from": "%s + %d days preparation (%s)"
                            % (src, int(days), pwhy)}
        why.append("expect %s = %s + %d days preparation (%s); a prior, never a gate" % (out["expect"], src,
                                                                                         int(days), pwhy))
    out["why"] = "readiness (AU9 F7): %s | %s" % ("; ".join(why), row.get("why") or "")
    return out, change


def execute_on(op):
    """(new op, change) with its execute condition on its own enemies' war (any of them, its first enemy first),
    when it names a single at_war_with atom."""
    enemies = [e for e in op.get("enemies") or [] if isinstance(e, str)]
    ex = op.get("execute_on")
    m = re.match(r"^\s*at_war_with:([A-Z][A-Z0-9]{2})\s*$", ex) if isinstance(ex, str) else None
    if not m or not enemies or (len(enemies) == 1 and m.group(1) == enemies[0]):
        return op, None
    new = {"any": ["at_war_with:%s" % e for e in enemies]} if len(enemies) > 1 else "at_war_with:%s" % enemies[0]
    out = copy.deepcopy(op)
    out["execute_on"] = new
    return out, {"operation": op.get("id"), "execute_on": {"was": ex, "now": new}}


def focus_window(plan, focus, by):
    """The war-goal focus of a readiness-timed declaration may start as soon as the game allows it: the date floors at
    the top of its focus_when (a window reserved backwards from the copied date) go, and its focus_deadlines date
    is the declaration's expected day when that is earlier (the goal must exist when the armies are ready). Edits
    `plan` in place; returns the change or None."""
    ch = {}
    fw = plan.get("focus_when") if isinstance(plan.get("focus_when"), dict) else {}
    cond = fw.get(focus)
    if isinstance(cond, str) and DATE_FLOOR.match(cond):
        del fw[focus]
        ch["focus_when_removed"] = cond
    elif isinstance(cond, dict) and isinstance(cond.get("all"), list):
        floors = [a for a in cond["all"] if isinstance(a, str) and DATE_FLOOR.match(a)]
        if floors:
            rest = [a for a in cond["all"] if a not in floors]
            if rest:
                fw[focus] = dict(cond, all=rest)
            else:
                del fw[focus]
            ch["focus_when_floors_removed"] = floors
    fd = plan.get("focus_deadlines") if isinstance(plan.get("focus_deadlines"), dict) else None
    if fd is not None and by and focus in fd and (_day(by) or 0) < (_day(fd[focus]) or 0):
        ch["focus_deadline"] = {"was": fd[focus], "now": by}
        fd[focus] = by
    if not ch:
        return None
    return dict(ch, focus=focus)


def apply(plan, game_dir, mods=(), targets=None):
    """(new plan, changes): every declare row (or those on `targets`) and every operation (or those whose enemies
    meet `targets`) rewritten to readiness timing."""
    out = copy.deepcopy(plan)
    wargoals = wargoal_focuses(game_dir, mods) if game_dir else {}
    prep = preparation_days(plan, game_dir) if game_dir else (None, "no game folder")
    changes = []
    for i, row in enumerate(out.get("diplomacy") or []):
        if not isinstance(row, dict) or row.get("action") != "declare":
            continue
        if targets and row.get("target") not in targets:
            continue
        new, ch = declaration(row, out, wargoals, prep)
        if ch:
            out["diplomacy"][i] = new
            changes.append(ch)
            for f in ch["focus_gate_to_wargoal"]:
                fch = focus_window(out, f, new.get("expect"))
                if fch:
                    changes.append(fch)
    for i, op in enumerate(out.get("operations") or []):
        if not isinstance(op, dict) or (targets and not set(op.get("enemies") or []) & set(targets)):
            continue
        new, ch = execute_on(op)
        if ch:
            out["operations"][i] = new
            changes.append(ch)
    return out, changes


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("plan")
    ap.add_argument("--game", required=True)
    ap.add_argument("--mod", action="append", default=[])
    ap.add_argument("--targets", help="comma-separated tags (default: every declaration and operation)")
    ap.add_argument("--write", action="store_true", help="rewrite the plan file in place")
    a = ap.parse_args(argv)
    with open(a.plan, encoding="utf-8") as f:
        plan = json.load(f)
    targets = set(a.targets.split(",")) if a.targets else None
    new, changes = apply(plan, a.game, a.mod, targets)
    rows = {r.get("id"): r for r in plan.get("diplomacy", []) + plan.get("operations", []) if isinstance(r, dict)}
    rows_new = {r.get("id"): r for r in new.get("diplomacy", []) + new.get("operations", []) if isinstance(r, dict)}
    for ch in changes:
        rid = ch.get("row") or ch.get("operation")
        if rid not in rows:
            print(json.dumps({"change": ch}))
            continue
        keep = ("when", "expect", "latest", "execute_on")
        print(json.dumps({"change": ch, "before": {k: rows[rid].get(k) for k in keep if k in rows[rid]},
                          "after": {k: rows_new[rid].get(k) for k in keep if k in rows_new[rid]}}))
    if a.write and changes:
        log = new.setdefault("_readiness_log", [])
        log.append({"tool": "hoi4_live.planner.readiness", "targets": sorted(targets) if targets else "all",
                    "changes": changes})
        tmp = a.plan + ".tmp"
        with open(tmp, "w", encoding="utf-8") as f:
            json.dump(new, f, indent=1, ensure_ascii=False)
        os.replace(tmp, a.plan)
    return 0


if __name__ == "__main__":
    sys.exit(main())
