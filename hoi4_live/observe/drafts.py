"""The post-mortem drafts its own fixes: for every fault class a run scan finds, files a developer or the test
battery can apply, of three kinds:

  (a) scenario   a replay cut of the run that reproduces the class: the cut tool's command (and, with --cut,
                 the cut itself). Mandatory for every class.
  (b) edit       a small typed change with its evidence rows: an invariant row, a chooser weight, or a
                 held-refusal dependency. The battery judges it: admitted only if its worst run beats the old
                 median and no other bed gets worse; its verdict is `<id>.verdict.json` beside the draft.
  (c) knowledge  a line in the claims register's format (drafts/knowledge.jsonl, for the register's intake).

The rule on retreats: a change that RETREATS from a stronger method because our execution of it is
weak (stop attempting pockets, attack less, stop invading) is never proposed as a preference. The test: does
the strong-player reference (the claims register) or a validated model say the stronger method wins when
executed well? If yes, the draft is filed as a FAULT OF THE METHOD with the capability it lacks (the capability
register's row when one matches), not as a weight change. If nothing says so, the retreat stays a proposal and
names the query that found nothing.

Output: OUT/drafts/INDEX.json, DRAFTS.md, <id>.json per class, cut.sh, knowledge.jsonl.
"""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys
from collections import OrderedDict

# the workspace's tools, named by the environment (absent: that part of the drafts is skipped and said so)
CUT_PY = os.environ.get("HOI4_CUT_TOOL", "")          # the replay cut tool: cut.py RUN --from --to NAME
CLAIMS = os.environ.get("HOI4_CLAIMS", "")            # the claims register (claims.jsonl)
CAPS_PY = os.environ.get("HOI4_CAPABILITIES", "")     # the capability register (capabilities.py)
# the fault register: markdown files whose table rows `| <n> | ... |` are fault classes and whose lines
# `row <n> ... DONE|closed|fixed` close them (os.pathsep-separated)
REGISTER = [p for p in os.environ.get("HOI4_FAULT_REGISTER", "").split(os.pathsep) if p]
JUDGE = "admitted only if its worst run beats the old median and no other bed gets worse"

# the stronger methods a retreat may move away from: what our records call them, and how the reference says them
METHODS = OrderedDict([
    ("encirclement", {"orders": r"encircl|pocket|pincer", "claims": r"encircl|pocket|pincer"}),
    ("offensive operation", {"orders": r"army_plan.*execute|execute.*army_plan|offensive|attack|operation",
                             "claims": r"\battack|offensive|breakthrough|spearhead"}),
    ("naval invasion", {"orders": r"naval_invasion|invasion", "claims": r"naval invasion|naval landing|marine"}),
    ("paradrop", {"orders": r"paradrop|paratroop|air_drop", "claims": r"paradrop|paratroop|airborne"}),
    ("air superiority", {"orders": r"air_mission|air_superiority", "claims": r"air superiority"}),
    ("naval strike", {"orders": r"naval_strike|strike_force|fleet_mission", "claims": r"naval strike|strike force"}),
])

# a refusal code -> the read that would change it (the held-refusal dependency)
HOLD_UNTIL = [
    (r"input_readback_failed|action_not_applied|gui_|invalid_arguments|invalid_type", "the route that applies the order is repaired (a fault, not a hold)"),
    (r"route_not_controlled|not_controlled|controls", "control of the states on the route changes"),
    (r"army_unknown|no_army|army_gone", "the army roster changes (the named army exists again)"),
    (r"owned_by|standin", "the owner of the formation releases it"),
    (r"no_free_.*slot|slot", "a slot frees (the pool read grows)"),
    (r"unavailable|invalid|unknown", "the target list the game offers contains the target"),
    (r"(^|_)pp(_|$)|political_power|cost|afford", "the pool reaches the order's price"),
]


def slug(s, n=48):
    return re.sub(r"[^a-z0-9]+", "-", str(s).lower()).strip("-")[:n] or "x"


def _fold(s):
    return re.sub(r"\d+", "N", str(s))


def _date_parts(d):
    p = [int(x) for x in re.findall(r"\d+", str(d or ""))]
    if len(p) == 1 and p[0] > 1000:     # a year alone (a by-year count): its first day
        return [p[0], 1, 1]
    return p if len(p) >= 3 else None


def _shift(d, days):
    """Y.M.D[.H] shifted by whole days (no leap years, as the game)."""
    p = _date_parts(d)
    if not p:
        return None
    md = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
    y, m, dd = p[0], p[1], p[2]
    doy = sum(md[:m - 1]) + dd - 1 + days
    while doy < 0:
        y -= 1
        doy += 365
    while doy >= 365:
        y += 1
        doy -= 365
    m = 0
    while doy >= md[m]:
        doy -= md[m]
        m += 1
    return f"{y}.{m + 1}.{doy + 1}"


def method_of(text):
    for name, m in METHODS.items():
        if re.search(m["orders"], str(text), re.I):
            return name
    return None


def reference_for(method, claims_path=None, limit=5):
    """Claims of the strong-player reference that say the method wins when executed well (not contradicted or
    obsolete). Returns (ids, query)."""
    claims_path = claims_path or CLAIMS
    rx = METHODS[method]["claims"]
    q = f"claims.jsonl claim/detail ~ /{rx}/i, status not contradicted/obsolete, kind rule|preference|timing"
    ids = []
    try:
        with open(claims_path, encoding="utf-8") as f:
            for line in f:
                try:
                    c = json.loads(line)
                except ValueError:
                    continue
                if str(c.get("status") or "").startswith(("contradicted", "obsolete")):
                    continue
                kinds = set(c.get("kinds") or [c.get("kind")])
                if not kinds & {"rule", "preference", "timing"}:
                    continue
                if re.search(rx, f"{c.get('claim')} {c.get('detail')}", re.I):
                    ids.append(c.get("id"))
                    if len(ids) >= limit:
                        break
    except OSError:
        q += " (register not found)"
    return ids, q


# ------------------------------------------------------------------------- fault classes from the scan

def classes(o, refusal_rows=()):
    """The run's fault classes, one per (class, folded subject), with record range and evidence."""
    out = OrderedDict()

    def add(cls, what, count, first, last, unix=None, evidence=None, **extra):
        key = f"{cls}|{_fold(what)[:100]}"
        c = out.get(key)
        if c is None:
            c = out[key] = {"key": key, "class": cls, "what": str(what)[:160], "count": 0, "first_date": first,
                            "last_date": last, "unix": unix, "evidence": []}
            c.update(extra)
        c["count"] += count or 0
        if first and (not c["first_date"] or str(first) < str(c["first_date"])):
            c["first_date"] = first
        if last and (not c["last_date"] or str(last) > str(c["last_date"])):
            c["last_date"] = last
        c["evidence"] += (evidence or [])[:5 - len(c["evidence"])] if len(c["evidence"]) < 5 else []
        return c

    by_code = {}
    for r in refusal_rows:
        by_code.setdefault(r.get("code"), []).append(r)
    for f in o.get("faults") or []:
        cls, what = f["class"], f["what"]
        if cls == "pauses":
            what = re.sub(r" \(open at the end\)", "", what)
        ev = [{"unix": f.get("unix"), "dates": [f.get("first_date"), f.get("last_date")], "count": f.get("count")}]
        if cls == "refused orders":
            code = what.split(":", 1)[-1]
            ev += [{"unix": r["unix"], "date": r["date"], "subject": r["subject"][:120], "code": r["code"],
                    "unchanged": (r.get("since_last") or {}).get("unchanged")} for r in by_code.get(code, [])[:4]]
        if f.get("first_issue"):
            ev.append({"first_issue_not_improved": f["first_issue"], "date": f.get("first_date")})
        add(cls, what, f.get("count"), f.get("first_date"), f.get("last_date"), f.get("unix"), ev)
    for r in (o.get("resent_unchanged") or {}).get("top") or []:
        rows = [x for x in refusal_rows if x.get("code") == r["code"] and x.get("subject") == r["order"]]
        add("re-sent unchanged", f"{r['order']} {r['code']}", r["n"],
            rows[0]["date"] if rows else None, rows[-1]["date"] if rows else None,
            [rows[0]["unix"], rows[-1]["unix"]] if rows else None,
            [{"unix": x["unix"], "date": x["date"], "since_last": x.get("since_last")} for x in rows[:3]],
            order=r["order"], code=r["code"])
    return list(out.values())


# ------------------------------------------------------------------------------- the three drafts

def cut_spec(run, c, cid):
    first = c.get("first_date")
    if not _date_parts(first):
        return None
    last = c.get("last_date") or first
    fr = _shift(first, -2)
    week, end = _shift(first, 5), _shift(last, 1) or _shift(first, 1)
    to = week if _date_parts(end)[:3] > _date_parts(week)[:3] else end
    name = f"{os.path.basename(os.path.abspath(run))}-{cid}"
    return {"name": name, "from": fr, "to": to,
            "cmd": ["python3", CUT_PY or "cut.py", os.path.abspath(run), "--from", fr, "--to", to, name],
            "note": "the first occurrence and the week after it" if to != end else "the whole range"}


def edit_for(c, caps):
    """The typed edit for a class, or None. Retreats go through the retreat test."""
    cls, what = c["class"], c["what"]
    ev = c["evidence"]
    if cls in ("refused orders", "re-sent unchanged"):
        code = c.get("code") or what.split(":", 1)[-1]
        tool = what.split(":", 1)[0] if cls == "refused orders" else None
        hold = next((h for rx, h in HOLD_UNTIL if re.search(rx, code or "", re.I)), None)
        if hold and "a fault, not a hold" in hold:
            return {"kind": "fault", "what": f"{tool or c.get('order')}: the order is refused by our own route ({code})",
                    "capability": caps.get(f"tool:{tool}") if tool else None, "evidence": ev}
        return {"kind": "held_refusal_dependency", "order": tool or c.get("order"), "code": code,
                "hold_until": hold or "a read the refusal names changes (an alert, a war, the step's own read)",
                "rule": "after this refusal the order is not sent again until the dependency's read changes",
                "evidence": ev}
    if cls == "duplicate dispatches":
        return {"kind": "invariant", "name": "no_redispatch_unchanged", "order_kind": what.split(" ")[0][:60],
                "rule": "an order key dispatched again needs a changed read since its last dispatch",
                "evidence": ev}
    if cls == "orders undone":
        e = {"kind": "invariant", "name": "no_undo_inside_week", "pair": what,
             "rule": "an order is not reversed inside 7 game days unless the cause it answered changed",
             "evidence": ev}
        m = method_of(what)
        return retreat(e, m, caps, f"orders of {m} undone ({what})") if m else e
    if cls == "responder never helps":
        e = {"kind": "chooser_weight", "responder": what, "change": "weight 0 for the classes it never improved; "
             "the class's next responder in its chain takes it", "evidence": ev}
        m = method_of(what)
        return retreat(e, m, caps, f"responder {what} never improved its issues") if m else e
    if cls == "idle alerts":
        return {"kind": "invariant", "name": "idle_terminal_action", "fact": what,
                "rule": "an idle fact past its deadline with no order since its onset is a fault (unanswered)",
                "evidence": ev}
    if cls == "pauses":
        return {"kind": "invariant", "name": "no_pause", "maker": what,
                "rule": "no route of ours pauses the game; a pause by the game is answered at once", "evidence": ev}
    if cls == "own states lost":
        return {"kind": "invariant", "name": "sector_hold_need",
                "rule": "no order removes divisions from a sector below its hold need; a declaration waits for "
                        "every hostile border sector at need", "evidence": ev}
    return None


def retreat(edit, method, caps, why):
    """The retreat rule: a retreat from a stronger method is filed as that method's fault when the reference
    says the method wins executed well."""
    ids, q = reference_for(method)
    edit["retreat_from"] = method
    if ids:
        cap = next((v for k, v in caps.items() if re.search(METHODS[method]["orders"], k, re.I)), None)
        return {"kind": "method_fault", "method": method, "what": why,
                "lacks": "execution of the method (the capability whose failure the evidence shows)",
                "capability": cap, "reference": ids, "retreat_not_proposed": edit,
                "rule": "a retreat from a stronger method is never a preference; the method's execution is fixed",
                "evidence": edit.get("evidence")}
    edit["reference_checked"] = q + ": nothing says the method wins executed well"
    return edit


def knowledge_line(run, c, cid, edit):
    return {"id": f"D-{slug(os.path.basename(os.path.abspath(run)), 24)}-{cid}",
            "claim": f"{c['class']}: {c['what']} ({c['count']} in run {os.path.basename(os.path.abspath(run))})",
            "detail": (edit or {}).get("rule") or (edit or {}).get("what") or "",
            "source": {"kind": "run", "file": os.path.basename(os.path.abspath(run)) + ".postmortem/SCAN.md",
                       "section": c["class"], "row": c["what"][:80], "dates": [c["first_date"], c["last_date"]],
                       "unix": c.get("unix")},
            "kind": "rule", "kinds": ["rule"], "scope": "general", "mode": "?", "status": "unverified",
            "test": f"replay cut {cid}", "domain": "run"}


def capability_rows(run, baseline=None, out_dir=None, timeout=300):
    """capabilities.py --not-used (the capability register): (markdown, {id: row}); ({} when the register is not there)."""
    if not CAPS_PY or not os.path.exists(CAPS_PY):
        return None, {}
    caps = {}
    try:
        with open(os.path.join(os.path.dirname(CAPS_PY), "capabilities.json"), encoding="utf-8") as f:
            for r in json.load(f).get("rows") or []:
                caps[r["id"]] = {"id": r["id"], "verdict": r.get("verdict"), "use": r.get("use")}
    except (OSError, ValueError, KeyError):
        pass
    cmd = [sys.executable, "-I", CAPS_PY, "--run", os.path.abspath(run), "--not-used"]
    if baseline:
        cmd += ["--baseline", baseline]
    try:
        p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
        md = p.stdout if p.returncode == 0 else None
    except (OSError, subprocess.TimeoutExpired):
        md = None
    if md and out_dir:
        with open(os.path.join(out_dir, "NOT-USED.md"), "w", encoding="utf-8") as f:
            f.write(md)
    return md, caps


DECISION_FILES = ("decisions.jsonl", os.path.join("full", "decision_record.jsonl"), "decision_record.jsonl")


def decision_path(run):
    """The decision-record file of a run or a bed, wherever it is written: a run keeps RUN/decisions.jsonl, a bed
    (and a run's full/ folder) RUN/full/decision_record.jsonl; a post-mortem started on a folder inside the run
    (rec/) looks in its parent too. The first existing file wins; None when there is none."""
    run = os.path.abspath(run)
    for base in (run, os.path.dirname(run)):
        for name in DECISION_FILES:
            p = os.path.join(base, name)
            if os.path.isfile(p):
                return p
    return None


def decision_records(run):
    """The executor's decision records (schema v 1) found by decision_path: the lines with
    "v": 1 and a "by" (the other kinds of that file are the runtime's events)."""
    recs = []
    path = decision_path(run)
    if not path:
        return recs
    try:
        f = open(path, encoding="utf-8", errors="replace")
    except OSError:
        return recs
    with f:
        for line in f:
            if '"v": 1' not in line and '"v":1' not in line:
                continue
            try:
                r = json.loads(line)
            except ValueError:
                continue
            if r.get("v") == 1 and r.get("by"):
                recs.append(r)
    return recs


def _d(x):
    """A record's field as a dict: the writers give a name string where others give an object."""
    return x if isinstance(x, dict) else ({"name": x, "id": x} if isinstance(x, str) else {})


def _ids(xs):
    return [_d(x).get("id") for x in xs] if isinstance(xs, list) else []


def explain(c, recs, limit=3):
    """The decision records behind a class: the choices of the class's order (or rule) at or before its first
    occurrence, with what was rejected and the assumptions that did not hold."""
    order = c.get("code") and c.get("order") or c["what"].split(":", 1)[0]
    u0 = (c.get("unix") or [None])[0] if isinstance(c.get("unix"), list) else None
    hits = []
    for r in recs:
        ch = _d(r.get("chose"))
        rule = _d(r.get("rule")).get("name")
        if order not in (ch.get("order"), ch.get("id"), rule, r.get("by")) and order not in str(ch.get("order_id") or ""):
            continue
        if u0 and r.get("unix_ms") and r["unix_ms"] / 1000.0 > u0 + 1:
            continue
        hits.append(r)
    hits = hits[-limit:]
    return [{"date": r.get("date"), "by": r.get("by"), "kind": r.get("kind"), "chose": _d(r.get("chose")).get("id"),
             "why": r.get("why"), "rejected": _ids(r.get("rejected")),
             "assumptions_false": [_d(a).get("id") for a in r.get("assumptions") or [] if isinstance(a, dict) and a.get("holds") is False],
             "rule": r.get("rule")} for r in hits]


# ---------------------------------------------------------------- new, returned, still open, gone

def find_baseline(run, out_dir):
    """The previous post-mortem: the newest other `drafts/INDEX.json` beside this run or this output folder,
    older than this output; None when there is none."""
    own = os.path.realpath(out_dir)
    cands = []
    for root in {os.path.dirname(os.path.abspath(run)), os.path.dirname(os.path.abspath(out_dir))}:
        try:
            names = os.listdir(root)
        except OSError:
            continue
        for n in names:
            d = os.path.join(root, n)
            idx = os.path.join(d, "drafts", "INDEX.json")
            if os.path.realpath(d) != own and os.path.exists(idx):
                cands.append((os.path.getmtime(idx), idx))
    mine = os.path.join(out_dir, "drafts", "INDEX.json")
    t0 = os.path.getmtime(mine) if os.path.exists(mine) else float("inf")
    older = [c for c in cands if c[0] < t0] or cands
    return max(older)[1] if older else None


def _tokens(c):
    """The words that name a class in a person's fault table."""
    what = c["what"]
    if c["class"] in ("refused orders",):
        return [t.replace("hoi4_", "") for t in what.split(":")]
    if c["class"] == "re-sent unchanged":
        return [c.get("code") or what.split(" ")[-1]]
    if c["class"] in ("duplicate dispatches", "orders undone"):
        return [what.split(" ")[0]]
    if c["class"] == "pauses":
        return [what.replace("paused by ", "").split(":")[-1]]
    return [what.split(" ")[0]]


def read_register(paths=None):
    """{row id: (text, closed)} from the fault register's markdown."""
    rows, closed = {}, set()
    for p in paths if paths is not None else REGISTER:
        try:
            with open(p, encoding="utf-8") as f:
                for line in f:
                    m = re.match(r"\|\s*(\d+[a-z]?)\s*\|(.*)", line)
                    if m:
                        rows[m.group(1)] = rows.get(m.group(1), "") + m.group(2)
                    for rid in re.findall(r"\brow (\d+[a-z]?)\b[^\n]*\b(?:DONE|closed|fixed)\b", line, re.I):
                        closed.add(rid)
        except OSError:
            continue
    return {k: (v, k in closed) for k, v in rows.items()}


def compare(index, baseline_path=None, register=None):
    """Each class: new | returned (closed before, back now) | still_open; plus the baseline's classes gone now."""
    base, base_gone = {}, set()
    if baseline_path:
        try:
            with open(baseline_path, encoding="utf-8") as f:
                b = json.load(f)
            base = {r["key"]: r for r in b.get("drafts") or []}
            base_gone = set((b.get("comparison") or {}).get("gone_keys") or [])
        except (OSError, ValueError, KeyError):
            pass
    register = register if register is not None else read_register()
    now = set()
    for r in index:
        now.add(r["key"])
        toks = [t.lower() for t in _tokens(r) if t and len(t) > 3]
        reg = [rid for rid, (text, _) in register.items() if toks and all(t in text.lower() for t in toks)]
        closed_reg = [rid for rid in reg if register[rid][1]]
        if r["key"] in base_gone or (closed_reg and len(closed_reg) == len(reg)):
            r["status"] = "returned"
        elif r["key"] in base or reg:
            r["status"] = "still_open"
        else:
            r["status"] = "new"
        r["register_rows"] = reg
    gone = sorted(k for k in base if k not in now)
    count = lambda st: sum(1 for r in index if r["status"] == st)  # noqa: E731
    return {"baseline": baseline_path, "register_rows": len(register), "new": count("new"),
            "returned": count("returned"), "still_open": count("still_open"), "gone": len(gone),
            "gone_keys": gone, "returned_keys": [r["key"] for r in index if r["status"] == "returned"]}


def draft(run, o, out_dir, refusal_rows=(), do_cut=False, caps=None, baseline=None, register=None):
    """Writes OUT/drafts/ and returns the summary. baseline: the previous post-mortem's drafts/INDEX.json
    (default: found beside the run); register: the fault register's files (default HOI4_FAULT_REGISTER)."""
    if baseline is None:
        baseline = find_baseline(run, out_dir)
    recs = decision_records(run)
    d = os.path.join(out_dir, "drafts")
    os.makedirs(d, exist_ok=True)
    caps = caps or {}
    index, know, cuts = [], [], []
    for i, c in enumerate(classes(o, refusal_rows)):
        cid = f"{i:03d}-{slug(c['class'], 16)}-{slug(c['what'], 28)}"
        cut = cut_spec(run, c, cid)
        edit = edit_for(c, caps)
        kl = knowledge_line(run, c, cid, edit)
        row = {"id": cid, "key": c["key"], "class": c["class"], "what": c["what"], "count": c["count"],
               "dates": [c["first_date"], c["last_date"]], "scenario": cut, "edit": edit, "knowledge": kl["id"],
               "explained_by": explain(c, recs) if recs else [],
               "judge": JUDGE if edit and edit["kind"] not in ("fault", "method_fault") else None}
        if cut and do_cut and CUT_PY:
            mf = os.path.join(os.path.dirname(CUT_PY), "cuts", cut["name"], "manifest.json") if cut else None
            if not os.path.exists(mf):
                try:
                    subprocess.run(cut["cmd"], capture_output=True, timeout=300)
                except (OSError, subprocess.TimeoutExpired):
                    pass
            cut["manifest"] = mf if os.path.exists(mf) else None
        with open(os.path.join(d, cid + ".json"), "w", encoding="utf-8") as f:
            json.dump(row, f, ensure_ascii=False, indent=1)
        index.append(row)
        know.append(kl)
        if cut:
            cuts.append(" ".join(f"'{x}'" if " " in x else x for x in cut["cmd"]))
    with open(os.path.join(d, "knowledge.jsonl"), "w", encoding="utf-8") as f:
        for k in know:
            f.write(json.dumps(k, ensure_ascii=False) + "\n")
    with open(os.path.join(d, "cut.sh"), "w", encoding="utf-8") as f:
        f.write("#!/bin/sh\n# one replay cut per fault class (cut tool)\n" + "\n".join(cuts) + "\n")
    cmp_ = compare(index, baseline or None, read_register(register) if register is not None else None)
    for r in index:
        with open(os.path.join(d, r["id"] + ".json"), "w", encoding="utf-8") as f:
            json.dump(r, f, ensure_ascii=False, indent=1)
    judged = sum(1 for r in index if os.path.exists(os.path.join(d, r["id"] + ".verdict.json")))
    s = {"classes": len(index), "scenario": sum(1 for r in index if r["scenario"]),
         "cut": sum(1 for r in index if (r["scenario"] or {}).get("manifest")),
         "edits": sum(1 for r in index if r["edit"] and r["edit"]["kind"] not in ("fault", "method_fault")),
         "method_faults": sum(1 for r in index if r["edit"] and r["edit"]["kind"] == "method_fault"),
         "route_faults": sum(1 for r in index if r["edit"] and r["edit"]["kind"] == "fault"),
         "knowledge": len(know), "judged": judged, "decision_records": len(recs),
         "explained": sum(1 for r in index if r["explained_by"]),
         "comparison": {k: v for k, v in cmp_.items() if k not in ("gone_keys",)}}
    with open(os.path.join(d, "INDEX.json"), "w", encoding="utf-8") as f:
        json.dump({"run": os.path.basename(os.path.abspath(run)), "summary": s, "comparison": cmp_,
                   "drafts": index}, f,
                  ensure_ascii=False, indent=1)
    with open(os.path.join(d, "DRAFTS.md"), "w", encoding="utf-8") as f:
        f.write(render(index, s))
    return s


def render(index, s):
    c = s.get("comparison") or {}
    L = [f"# Drafted fixes ({s['classes']} fault classes)", ""]
    ret = [r for r in index if r.get("status") == "returned"]
    if ret:
        L += [f"**RETURNED: {len(ret)} class(es) closed before are back:** "
              + "; ".join(f"{r['class']} - {r['what'][:60]} (register {','.join(r['register_rows']) or 'baseline'})"
                          for r in ret), ""]
    L += [f"classes: new {c.get('new')}, returned {c.get('returned')}, still open {c.get('still_open')}, "
          f"gone {c.get('gone')} (baseline {c.get('baseline')}; register rows {c.get('register_rows')})", "",
         f"scenario {s['scenario']} (cut {s['cut']}), typed edits {s['edits']} for the battery to judge, "
         f"method faults {s['method_faults']}, route faults {s['route_faults']}, knowledge {s['knowledge']}, "
         f"judged {s['judged']}", "", f"Judge: {JUDGE}.", ""]
    for r in index:
        e = r["edit"] or {}
        L.append(f"## {r['id']} [{r.get('status')}]: {r['class']} - {r['what'][:100]} ({r['count']}, {r['dates'][0]} - {r['dates'][1]})")
        sc = r["scenario"]
        L.append(f"- scenario: {sc['name']} {sc['from']} - {sc['to']}" if sc else "- scenario: no game date known")
        if e:
            body = {k: v for k, v in e.items() if k not in ("evidence", "retreat_not_proposed")}
            L.append(f"- {e['kind']}: {json.dumps(body, ensure_ascii=False)[:400]}")
        else:
            L.append("- edit: none drafted (scenario and knowledge only)")
        for x in r.get("explained_by") or []:
            L.append(f"- decided {x['date']} by {x['by']}: chose {x['chose']} ({x['why']}); rejected {x['rejected']}"
                     + (f"; assumptions that did not hold {x['assumptions_false']}" if x["assumptions_false"] else ""))
        L.append(f"- knowledge: {r['knowledge']}")
        L.append("")
    return "\n".join(L)


# ---------------------------------------------------------------- one summary beside a bed's score.out

def bed_summary(bed, rerun=True):
    """Runs the post-mortem on a finished bed (BED/rec, written to BED/postmortem) and writes
    BED/postmortem_summary.json and .md beside score.out; returns the numbers a board row carries:
    {"pm_records", "pm_classes", "pm_explained", "pm_top_unexplained"}. Never raises: a failure is
    returned as {"pm_error": ...} so a board row is written anyway."""
    bed = os.path.abspath(bed)
    out = os.path.join(bed, "postmortem")
    try:
        run = os.path.join(bed, "rec") if os.path.isdir(os.path.join(bed, "rec")) else bed
        if rerun or not os.path.isfile(os.path.join(out, "drafts", "INDEX.json")):
            from .runscan import scan_run
            scan_run(run, out, drafts=True, capabilities=False)
        with open(os.path.join(out, "drafts", "INDEX.json"), encoding="utf-8") as f:
            idx = json.load(f)
        s = idx["summary"]
        un = sorted((r for r in idx["drafts"] if not r.get("explained_by")), key=lambda r: -r["count"])[:5]
        top = [{"class": r["class"], "what": str(r["what"])[:90], "count": r["count"]} for r in un]
        res = {"pm_records": s["decision_records"], "pm_classes": s["classes"], "pm_explained": s["explained"],
               "pm_top_unexplained": top}
        with open(os.path.join(bed, "postmortem_summary.json"), "w", encoding="utf-8") as f:
            json.dump(res, f, ensure_ascii=False, indent=1)
        md = [f"# post-mortem: {s['decision_records']} decision records, {s['explained']} of {s['classes']} fault classes explained", ""]
        md += [f"- {t['count']} x {t['class']}: {t['what']}" for t in top]
        with open(os.path.join(bed, "postmortem_summary.md"), "w", encoding="utf-8") as f:
            f.write("\n".join(md) + "\n")
        return res
    except Exception as ex:  # recorded, never fatal
        return {"pm_error": f"{type(ex).__name__}: {ex}"[:100]}
