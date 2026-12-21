"""The lookback ledger: what earlier runs of this country tried, what the game did, what worked by measured effect.

    python -m hoi4_live.planner.lookback --tag GER [--runs DIR ...] [--store LEARNED] [--at-war]
                                         [--enemies FRA,ENG] [--out RUN/lookback.md] [--limit 6000]

The idea is SAGA's lookback (vision review C2): the next plan reads, before it is written, a short ranked digest of
the earlier runs. It is built only from records that already exist, with no model and no new store:

  measured   RUN/issue_outcomes.jsonl rows of the executor's effect measure (plan_oblige start_measure: class,
             responder, step, before, after, effect improved | not_improved): what worked and what did not, per
             responder, counted over runs. A row of a class the executor has no gauge for (GAUGED below) is a
             constant (0 then 0), not a measure, and is left out
  monitor    RUN/issues.jsonl: the monitor's own measure of a class the executor does not gauge: an order naming
             the issue's subject passed (`acted`) and the issue closed `resolved` within ACT_EFFECT_DAYS = improved;
             `acted_no_effect` (still there ACT_EFFECT_DAYS after the order) or `failed` after it = not improved
  closes     the same file's closes of own-soil and war issues (retaken, still held, lost further, ...): what the
             game did after the responders acted
  findings   <run>.postmortem/FINDINGS.json (end cause, high findings, the war value per war) and FAULTS.json
             (fault classes C1..C13)
  lessons    the learned store's lessons are admitted only when the effect they claim was measured in these runs
             (decision D9: text alone does not count, see lessons()); the rest are counted as quarantined
  principles the owner's corrections, generalised (hoi4_live/planner/principles.py, <store>/principles.jsonl)
  gaps       the tool gaps a run measured (tool_failing and readback_no_change effect rows) and a pointer to
             RUN/blocked-levers.md (the gap register's levers no tool carries)

The runs are the folders under the given roots whose run_spec.json names the tag. The result is bounded (`limit`
characters, about a page: 6,000 characters is about 1,500 tokens), every line points to the runs it comes from,
and it is deterministic: the same records give the same bytes (sorted, no clock), with the digest of its content.
"""

import argparse
import glob
import hashlib
import json
import os
import re
from collections import Counter, defaultdict

from . import principles as principles_mod
from ..observe.issues import ACT_EFFECT_DAYS
from ..observe.lessons import situation_code, stored_code
from ..observe.runlogs import game_days

LIMIT = 6000
LINE = 240
PRINCIPLE_LINE = 330
EFFECTS = ("improved", "not_improved")
GAP_CLASSES = ("tool_failing", "readback_no_change", "refusal_retried_unchanged", "invalid_arguments")
# the classes the executor's measure reads a real number for (native/src/plan_oblige.rs `measure`: own soil,
# threatened states, the exchange, and GAUGES); a row of any other class measured a constant
GAUGED = ("own_state_enemy_held", "threatened_state_undefended", "losing_exchange", "front_without_divisions",
          "army_without_order", "province_overstacked", "attacking_exhausted", "air_wings_without_mission",
          "armies_idle_at_war", "special_project_idle", "naval_task_force_idle", "dockyards_unassigned",
          "manpower_idle", "special_project_kind_without_facility", "equipment_short", "resistance_above_target",
          "victory_points_flat", "checkpoint_missed", "army_outside_group_front")
# gauged from 10 Dec (issues_open.json numbers): their earlier rows read the constant 0 then 0
GAUGED_1210 = ("checkpoint_missed", "army_outside_group_front")
# a row's measure is real when its class is gauged, or when the monitor's closing word judged it
JUDGED_CLOSES = ("resolved", "failed")
# the closes of a war issue that say what the game did (issue_outcomes.jsonl `closed`)
GAME_CLOSES = ("retaken", "still held", "lost further", "failed", "resolved", "effect_seen", "effect_absent",
               "strike_in_battle", "strike_stalled", "recalled_again", "stalled_resent")


def _json(path):
    try:
        with open(path, encoding="utf-8") as fh:
            return json.load(fh)
    except (OSError, ValueError):
        return None


def _rows(path):
    try:
        with open(path, encoding="utf-8") as fh:
            for line in fh:
                try:
                    r = json.loads(line)
                except ValueError:
                    continue
                if isinstance(r, dict):
                    yield r
    except OSError:
        return


def _cut(text, n=LINE):
    text = " ".join(str(text).split())
    return text if len(text) <= n else text[:n - 3] + "..."


def runs_for(roots, tag, exclude=()):
    """[(name, path)] of the run folders under the roots whose run_spec.json (else request.json) names `tag`."""
    out = {}
    skip = {os.path.abspath(p) for p in exclude}
    for root in roots:
        # run_spec.json (the campaign launcher), else request.json (the queue runner's legs)
        for spec in glob.glob(os.path.join(root, "*", "run_spec.json")) + \
                glob.glob(os.path.join(root, "*", "request.json")):
            run = os.path.dirname(spec)
            if os.path.abspath(run) in skip or os.path.basename(run) in out or (
                    spec.endswith("request.json") and os.path.exists(os.path.join(run, "run_spec.json"))):
                continue
            s = _json(spec) or {}
            if str(s.get("tag") or "").upper() == tag.upper():
                out[os.path.basename(run)] = run
    return sorted(out.items())


def _subject_row(subjects, cls, subject, effect, when):
    """Count one judged response under (class, subject): [improved, n, newest (when, effect)]."""
    if subjects is None or not subject:
        return
    row = subjects.setdefault((cls, str(subject)), [0, 0, None])
    row[0] += effect == "improved"
    row[1] += 1
    if row[2] is None or when >= row[2][0]:
        row[2] = (when, effect)


def measured(runs, subjects=None):
    """{(class, responder): {"n", "improved", "not_improved", "runs": {name: [improved, n]}}} and
    {class: Counter(closed)} over the runs' effect rows. `subjects`, when given, gathers the same rows by
    (class, subject)."""
    eff = {}
    closes = defaultdict(Counter)
    close_runs = defaultdict(set)
    last_hour = {}
    for name, run in runs:
        for r in _rows(os.path.join(run, "issue_outcomes.jsonl")):
            h = r.get("hour")
            if isinstance(h, int):
                last_hour[name] = max(last_hour.get(name, 0), h)
            cls = r.get("class")
            if not cls:
                continue
            real = (cls.startswith(GAUGED) and not (cls.startswith(GAUGED_1210) and r.get("before") == 0
                                                     and r.get("after") == 0)) or r.get("closed") in JUDGED_CLOSES
            if r.get("effect") in EFFECTS and "before" in r and real:
                key = (cls, str(r.get("responder")))
                e = eff.setdefault(key, {"n": 0, "improved": 0, "not_improved": 0, "runs": {}})
                e["n"] += 1
                e[r["effect"]] += 1
                pr = e["runs"].setdefault(name, [0, 0])
                pr[0] += r["effect"] == "improved"
                pr[1] += 1
                _subject_row(subjects, cls, r.get("subject"), r["effect"], (name, h or 0))
            elif r.get("closed") in GAME_CLOSES:
                closes[cls][r["closed"]] += 1
                close_runs[cls].add(name)
    return eff, closes, close_runs, last_hour


def subject_of(key):
    """The subject of a monitor key (`starving_hubs_low:Army 1` -> `Army 1`), echo prefixes dropped."""
    k = str(key or "")
    while k.startswith(("issue:", "duty:")):
        k = k.split(":", 1)[1]
    return k.split(":", 1)[1] if ":" in k else ""


def class_of(key):
    """The issue class of a monitor key: `checkpoint_missed:cp_1`, an echo `issue:<key>`, a duty `duty:<key>`."""
    k = str(key or "")
    while k.startswith(("issue:", "duty:")):
        k = k.split(":", 1)[1]
    return situation_code({"code": k})


def monitor_measured(runs, subjects=None):
    """The monitor's measure from RUN/issues.jsonl, in the shape of `measured`'s effects:
    {(class, "monitor:<lane>"): {"n", "improved", "not_improved", "runs"}}. Per issue, an `acted` starts a remedy
    in flight; `resolved` within ACT_EFFECT_DAYS of the last order is improved; `acted_no_effect`, or `failed` after
    an order, is not improved; a resolve later than the window, `ended_unknown` and `recurred` judge nothing."""
    eff = {}
    for name, run in runs:
        lane, acted = {}, {}
        for r in _rows(os.path.join(run, "issues.jsonl")):
            iid, ev = r.get("id"), r.get("event")
            if not iid or not ev:
                continue
            if r.get("lane"):
                lane[iid] = r["lane"]
            day = game_days(r.get("date"))
            effect = None
            if ev == "acted":
                acted[iid] = day
            elif ev == "acted_no_effect":
                effect = "not_improved"
                acted.pop(iid, None)
            elif ev == "resolved" and iid in acted:
                at = acted.pop(iid)
                if day is not None and at is not None and day - at <= ACT_EFFECT_DAYS:
                    effect = "improved"
            elif ev == "failed" and iid in acted:
                acted.pop(iid)
                effect = "not_improved"
            elif ev in ("ended_unknown", "recurred"):
                acted.pop(iid, None)
            if not effect:
                continue
            cls = class_of(r.get("key"))
            if not cls:
                continue
            e = eff.setdefault((cls, f"monitor:{lane.get(iid) or '?'}"),
                               {"n": 0, "improved": 0, "not_improved": 0, "runs": {}})
            e["n"] += 1
            e[effect] += 1
            pr = e["runs"].setdefault(name, [0, 0])
            pr[0] += effect == "improved"
            pr[1] += 1
            _subject_row(subjects, cls, subject_of(r.get("key")), effect, (name, day or 0))
    return eff


def by_class(eff, mon=None):
    """{class: (improved, n, source)}: the executor's real measure where it has one, else the monitor's."""
    out = {}
    for source, rows in (("monitor", mon or {}), ("executor", eff)):
        acc = defaultdict(lambda: [0, 0])
        for (c, _r), e in rows.items():
            acc[c][0] += e["improved"]
            acc[c][1] += e["n"]
        for c, (imp, n) in acc.items():
            if n:
                out[c] = (imp, n, source)
    return out


def postmortems(runs):
    """[(name, FINDINGS.json, FAULTS.json)] of the runs that have a post-mortem beside them (<run>.postmortem)."""
    out = []
    for name, run in runs:
        pm = run.rstrip(os.sep) + ".postmortem"
        f = _json(os.path.join(pm, "FINDINGS.json"))
        if isinstance(f, dict):
            out.append((name, f, _json(os.path.join(pm, "FAULTS.json")) or {}))
    return out


def lesson_subject(situation):
    """What a lesson is about inside its class: the subject of its code (`starving_hubs_low:Army 3` -> `Army 3`),
    else the tool it names (a refusal lesson); None for a lesson about a whole class."""
    code = stored_code(situation)
    if ":" in code:
        return code.split(":", 1)[1]
    tool = str((situation or {}).get("tool") or "")
    return tool if tool and tool != "*" else None


def _subject_measure(subjects, cls, subject):
    """(improved, n, newest effect) of one subject's rows; a tool matches the subjects that name it."""
    imp = n = 0
    newest = None
    for (c, s), (i, k, last) in subjects.items():
        if c != cls:
            continue
        if s == subject or (subject.startswith("hoi4_") and re.search(r"(^|[^a-z0-9_])" + re.escape(subject) +
                                                                       r"($|[^a-z0-9_])", s)):
            imp, n = imp + i, n + k
            if last and (newest is None or last[0] >= newest[0]):
                newest = last
    return imp, n, newest and newest[1]


def lessons(store, eff, tag, run_names=(), mon=None, subjects=None):
    """(admitted, quarantined count, superseded ids). D9: a lesson is admitted only when the effect it claims was
    measured in these runs. A lesson about one subject (an army, a state, a line, a tool: lesson_subject) is judged
    on that subject's own rows (`subjects`, gathered by measured/monitor_measured); a lesson about a whole class on
    the class: the executor's rows where it gauges the class, else the monitor's. A lesson saying a remedy failed
    needs rows without improvement, any other (worked, a rule) improved rows. A detector restatement (source
    detector-repeat) is not admitted; a lesson scoped to another country or to a run outside these is not read.
    A "worked" and a "failed" lesson admitted for the same subject cannot both stand: the newer (its last update)
    wins, the older is superseded (mark_superseded writes that to the store)."""
    by_cls = by_class(eff, mon)
    subj = {}
    for source in ("monitor", "executor", "analytics"):
        for k, v in ((subjects or {}).get(source) or {}).items():
            if source != "monitor" or k[0] not in {c for (c, _s) in (subjects or {}).get("executor") or {}}:
                subj[k] = v
    runs = set(run_names)
    adm, quarantined = [], 0
    for f in sorted(glob.glob(os.path.join(store or "", "lessons", "*.json"))):
        le = _json(f)
        if not isinstance(le, dict):
            continue
        scope = str(le.get("scope") or "any")
        if scope.startswith("country:") and scope.split(":", 1)[1] != tag:
            continue
        if scope.startswith("run:") and scope.split(":", 1)[1] not in runs:
            continue
        cls = situation_code(le.get("situation"))
        subject = lesson_subject(le.get("situation")) if subjects is not None else None
        imp, n, source = by_cls.get(cls, (0, 0, None))
        if subject:
            imp, n, _newest = _subject_measure(subj, cls, subject)
            source = by_cls.get(cls, (0, 0, None))[2] or ("analytics" if cls in (BEHIND_CLASS, OPERATION_CLASS) else None)
        claim = str(le.get("outcome") or "")
        ok = (n > 0 and le.get("status") not in ("retired", "quarantined", "superseded")
              and le.get("source") != "detector-repeat"
              and (imp < n if claim in ("failed", "no_effect", "not_improved") else imp > 0))
        if ok:
            adm.append(dict(le, measured=(imp, n), measured_by=source, measured_class=cls, measured_subject=subject))
        else:
            quarantined += 1
    # one subject, opposite claims: the newer lesson stands
    superseded = []
    groups = defaultdict(list)
    for le in adm:
        if le["measured_subject"] and le.get("outcome") in ("worked", "failed"):
            groups[(le["measured_class"], le["measured_subject"])].append(le)
    for rows in groups.values():
        if len({le["outcome"] for le in rows}) < 2:
            continue
        rows.sort(key=lambda le: (int(le.get("updated_unix") or 0), le.get("id") or ""))
        keep = rows[-1]
        superseded += [le["id"] for le in rows if le["outcome"] != keep["outcome"]]
    adm = [le for le in adm if le["id"] not in superseded]
    # planning lessons (measured on the runs' own series) first: they answer the strategist's own choices
    adm.sort(key=lambda le: (le["measured_by"] != "analytics", -le["measured"][1], -float(le.get("confidence") or 0),
                             le.get("id") or ""))
    return adm, quarantined, sorted(superseded)


def mark_superseded(store, ids, by_reason="a newer lesson about the same subject claims the opposite"):
    """Write status superseded on the lessons `ids` of the store (their counts and evidence are kept)."""
    for lid in ids:
        path = os.path.join(store, "lessons", f"{lid}.json")
        le = _json(path)
        if not isinstance(le, dict) or le.get("status") == "superseded":
            continue
        le["status"], le["status_reason"] = "superseded", by_reason
        tmp = path + ".tmp"
        with open(tmp, "w", encoding="utf-8") as fh:
            fh.write(json.dumps(le, ensure_ascii=False, indent=2) + "\n")
        os.replace(tmp, path)


def build(tag, roots, store=None, at_war=None, enemies=(), run=None, limit=LIMIT):
    """The ledger as a dict of ranked sections (lists of lines) plus its rendering within `limit` characters."""
    runs = runs_for(roots, tag, exclude=[run] if run else ())
    subjects = {"executor": {}, "monitor": {}}
    eff, closes, close_runs, last_hour = measured(runs, subjects["executor"])
    mon = monitor_measured(runs, subjects["monitor"])
    pms = postmortems(runs)
    order = sorted(runs, key=lambda x: (-last_hour.get(x[0], 0), x[0]))
    secs = {}

    rows = admitted = []
    if store:
        rows = principles_mod.load(principles_mod.path_of(store))
        admitted = principles_mod.admitted(rows)
        if at_war:
            war = ("land", "command", "logistics", "air", "navy")
            admitted = sorted(admitted, key=lambda p: (p["domain"] not in war, p["id"]))
    secs["principles"] = [f"- [{p['domain']}] {p['principle']} Why: {p['why']} ({p['id']})" for p in admitted]

    # the monitor's measure stands for the classes the executor does not gauge (never beside it: no double count)
    gauged = {c for (c, _r) in eff}
    shown = dict(eff)
    shown.update((k, e) for k, e in mon.items() if k[0] not in gauged)
    worked = sorted(((k, e) for k, e in shown.items() if e["improved"]),
                    key=lambda x: (-x[1]["improved"], -len(x[1]["runs"]), x[0]))
    secs["worked"] = [
        f"- {c} by {r}: improved {e['improved']} of {e['n']} measured ({100 * e['improved'] // e['n']}%) in "
        f"{sum(1 for v in e['runs'].values() if v[0])} of {len(e['runs'])} runs ({', '.join(sorted(e['runs'])[:4])})"
        for (c, r), e in worked]
    failed = sorted(((k, e) for k, e in shown.items() if not e["improved"] and e["n"] >= 3),
                    key=lambda x: (-len(x[1]["runs"]), -x[1]["n"], x[0]))
    secs["failed"] = [
        f"- {c} by {r}: no effect in {e['n']} measured responses over {len(e['runs'])} runs "
        f"({', '.join(sorted(e['runs'])[:4])})" for (c, r), e in failed if c not in GAP_CLASSES]

    game = []
    for cls in sorted(closes, key=lambda c: (-sum(closes[c].values()), c)):
        parts = ", ".join(f"{k} {n}" for k, n in sorted(closes[cls].items(), key=lambda x: (-x[1], x[0])))
        game.append(f"- {cls}: {parts} (over {len(close_runs[cls])} runs)")
    kinds = Counter()
    kind_runs = defaultdict(list)
    example = {}
    ends = Counter()
    wars = []
    for name, f, _faults in pms:
        ends[str((f.get("end") or {}).get("cause"))] += 1
        for x in f.get("findings") or []:
            if x.get("severity") == "high":
                kinds[x.get("kind")] += name not in kind_runs[x.get("kind")]   # runs, not findings
                kind_runs[x.get("kind")].append(name)
                example.setdefault(x.get("kind"), x.get("text"))
        for war, w in sorted((f.get("war_value") or {}).items()):
            if not enemies or war in enemies:
                wars.append(f"- war value {war} in {name}: {w['first'][1]} -> {w['last'][1]} (lowest {w['min'][1]} "
                            f"on {w['min'][0]}" + (f"; below 0 from {w['first_below_zero']}" if
                                                    w.get("first_below_zero") else "") + ")")
    for k, n in sorted(kinds.items(), key=lambda x: (-x[1], str(x[0]))):
        game.append(f"- post-mortem high finding {k} in {n} run(s) ({', '.join(sorted(set(kind_runs[k]))[:4])}), "
                    f"e.g. {_cut(example[k], 120)}")
    secs["game"] = game + wars
    if pms:
        secs["game"].append("- run ends: " + ", ".join(f"{k} {n}" for k, n in sorted(ends.items())))

    behinds = behind_records(runs, pms, store)
    secs["behind"], series_read = behind_lines([(n, {"behind": b}, {}) for n, b in behinds])
    subjects["analytics"] = analytics_measured(behinds, last_hour)
    subjects["analytics"].update(operations_measured(pms, last_hour))

    fault = Counter()
    for _n, _f, faults in pms:
        for k, v in (faults.get("counts") or {}).items():
            if isinstance(v, int):
                fault[k] += v
    secs["faults"] = ["- fault classes over the post-mortems: " +
                      ", ".join(f"{k} {v}" for k, v in sorted(fault.items(), key=lambda x: (-x[1], x[0])) if v)] \
        if fault else []

    adm, quarantined, superseded = lessons(store, eff, tag, [n for n, _p in runs], mon, subjects) if store \
        else ([], 0, [])
    secs["lessons"] = [f"- {le.get('id')} ({le.get('outcome')}; "
                       f"{le['measured_class'] + (':' + le['measured_subject'] if le['measured_subject'] else '')} "
                       f"improved in "
                       f"{le['measured'][0]} of {le['measured'][1]} measured by the {le['measured_by']}): "
                       f"{_cut(le.get('statement'), 140)}" for le in adm]
    gaps = sorted(((k, e) for k, e in eff.items() if k[0] in GAP_CLASSES), key=lambda x: (-x[1]["n"], x[0]))
    secs["gaps"] = [f"- {c} by {r}: {e['n']} measured, improved {e['improved']} (runs {', '.join(sorted(e['runs'])[:3])})"
                    for (c, r), e in gaps]
    pend = []
    secs["pending"] = pend
    meta = {"tag": tag, "runs": [n for n, _p in order], "postmortems": len(pms), "measured_rows":
            sum(e["n"] for e in eff.values()), "monitor_rows": sum(e["n"] for e in mon.values()),
            "lessons_admitted": len(adm), "lessons_superseded": superseded, "lessons_quarantined": quarantined,
            "principles": len(admitted), "at_war": at_war, "enemies": list(enemies),
            "analytics_series_read": series_read}
    text = render(meta, secs, limit, war_first=bool(at_war))
    return {"meta": meta, "sections": secs, "text": text,
            "digest": hashlib.sha256(text.encode("utf-8")).hexdigest()}


BEHIND_DIR = "analytics-behind"
BEHIND_CLASS = "economy_behind"


def behind_records(runs, pms, store=None):
    """[(run name, behind)] of the runs measured against their checkpoints and the AI baseline: the post-mortem's
    "behind" (FINDINGS.json), else <store>/analytics-behind/<run>.json (the same report made later from a held
    run's snapshots by hoi4_live.analytics.checkpoints, for runs whose post-mortem predates it)."""
    have = {n: (f.get("behind") or {}) for n, f, _x in pms if "lines" in (f.get("behind") or {})}
    out = []
    for name, _run in runs:
        b = have.get(name) or (_json(os.path.join(store, BEHIND_DIR, name + ".json")) if store else None)
        if isinstance(b, dict) and "lines" in b:
            out.append((name, b))
    return out


def analytics_measured(behinds, last_hour=None):
    """{(economy_behind, "<metric>|plan" or "<metric>|ai_baseline"): [met runs, measured runs, newest]}: per run and
    measure, "improved" when every target of it that fell due in the run was met, else "not_improved". The
    measure a lesson about a planning choice (the construction switch date, the factory checkpoints) is
    admitted on (lessons(), measured_by analytics)."""
    out = {}
    for name, b in behinds:
        behind = {"%s|%s" % (r["metric"], "plan" if r["source"] == "plan" else "ai_baseline")
                  for r in b.get("behind") or []}
        for key in sorted(set(b.get("due") or {}) | behind):
            _subject_row(out, BEHIND_CLASS, key, "not_improved" if key in behind else "improved",
                         ((last_hour or {}).get(name, 0), name))
    return out


OPERATION_CLASS = "operation_idle"


def operations_measured(pms, last_hour=None):
    """{("operation_idle", op): [runs it executed, runs measured, newest]} from the post-mortems' "operations" rows
    (an operation at war judged failing, measured on the daily army reads): the measure an operation_idle lesson
    is admitted on."""
    out = {}
    for name, f, _x in pms:
        for o in f.get("operations") or [] if isinstance(f.get("operations"), list) else []:
            if isinstance(o, dict) and o.get("op"):
                _subject_row(out, OPERATION_CLASS, o["op"], "not_improved" if o.get("idle") else "improved",
                             ((last_hour or {}).get(name, 0), name))
    return out


def behind_lines(pms):
    """Where earlier runs were behind their plan's checkpoints and the AI baseline (the post-mortem's "behind",
    from each run's analytics store): one line per measure, the runs behind, the worst gap and from when.
    Returns (lines, series read by those post-mortems)."""
    groups = defaultdict(list)
    measured_runs = 0
    series = 0
    for name, f, _faults in pms:
        beh = f.get("behind") or {}
        if "lines" not in beh:
            continue
        measured_runs += 1
        series += int(beh.get("series_read") or 0)
        for r in beh.get("behind") or []:
            want = r.get("want") or 1
            frm = (beh.get("from") or {}).get(f"{r['metric']}|{r['source']}")
            groups[(r["metric"], "plan" if r["source"] == "plan" else "AI baseline")].append(
                (r["gap"] / want, name, r["date"], frm))
    out = []
    for (metric, src), rows in sorted(groups.items(), key=lambda x: (min(g for g, *_r in x[1]), x[0])):
        runs = sorted({n for _g, n, _d, _f in rows})
        g, n, d, _f = min(rows)
        froms = sorted({(fr, nm) for _g, nm, _d, fr in rows if fr})
        out.append(f"- {metric} below the {src} in {len(runs)} of {measured_runs} measured runs "
                   f"(worst {round(100 * g)}% in {n} by {d}"
                   + (f"; below the line from {froms[0][0]} in {froms[0][1]}" if froms else "") + ")")
    return out, series


TITLES = {
    "behind": "Where earlier runs were behind (own series against the plan's checkpoints and the AI baseline)",
    "principles": "Owner's principles (admitted: his corrections, generalised)",
    "worked": "What worked (measured effect: the responder's measure improved after it acted)",
    "failed": "What failed (measured: no effect in every response)",
    "game": "What the game did (closes after the responders acted; post-mortem findings; war value per war)",
    "faults": "Faults by class",
    "lessons": "Lessons admitted (their condition has measured effect rows; text-only lessons stay quarantined)",
    "gaps": "Tool gaps measured in these runs (see also RUN/blocked-levers.md)",
}
# rank of the sections; each gets a share of the page, the rest goes to the earlier ones
ORDER = ("principles", "worked", "failed", "behind", "lessons", "game", "gaps", "faults")
WAR_ORDER = ("game", "worked", "failed", "lessons", "behind", "principles", "gaps", "faults")
CAP = {"principles": 8, "worked": 6, "failed": 6, "behind": 5, "game": 8, "gaps": 4, "lessons": 4, "faults": 1}


def render(meta, secs, limit=LIMIT, war_first=False):
    head = [f"# Lookback: {meta['tag']} ({len(meta['runs'])} earlier runs, {meta['postmortems']} post-mortems, "
            f"{meta['measured_rows']} measured responses; lessons admitted {meta['lessons_admitted']}, "
            f"quarantined {meta['lessons_quarantined']})",
            "",
            "Read before planning. Each failed item: plan it differently or say why it does not apply here (plan.md "
            "section 11). Runs newest first: " + ", ".join(meta["runs"][:8]) + ("" if len(meta["runs"]) <= 8 else
                                                                                  f" and {len(meta['runs']) - 8} more"),
            ""]

    body = []
    for key in (WAR_ORDER if war_first else ORDER):
        lines = [_cut(x, PRINCIPLE_LINE if key == "principles" else LINE) for x in secs.get(key) or []]
        if not lines:
            continue
        shown = lines[:CAP[key]]
        more = len(lines) - len(shown)
        body.append((key, [f"## {TITLES[key]}"] + shown + ([f"- ... {more} more in lookback.json"] if more > 0 else [])
                     + [""]))
    text = "\n".join(head)
    for _key, block in body:
        chunk = "\n".join(block) + "\n"
        if len(text) + len(chunk) > limit:
            room = limit - len(text) - 40
            kept = []
            for line in block:
                if room - len(line) - 1 < 0:
                    break
                kept.append(line)
                room -= len(line) + 1
            if len(kept) > 1:
                text += "\n".join(kept) + "\n- ... cut at the page limit\n"
            break
        text += chunk
    return text


def roots_for(run_dir):
    """Where the earlier runs are: HOI4_LIVE_RUNS (folders, os.pathsep), else the folder holding this run."""
    env = os.environ.get("HOI4_LIVE_RUNS")
    if env:
        return [p for p in env.split(os.pathsep) if p]
    return [os.path.dirname(os.path.abspath(run_dir))]


def store_for(run_dir):
    """The learned store, by the lesson store's own rule (HOI4_LIVE_LEARNED, else learned/ beside the runs)."""
    env = os.environ.get("HOI4_LIVE_LEARNED")
    if env:
        return env
    parent = os.path.dirname(os.path.abspath(run_dir))
    if os.path.basename(parent) == "runs":
        return os.path.join(os.path.dirname(parent), "learned")
    return os.path.join(parent, "learned")


def write_for_run(run_dir, tag, at_war=None, enemies=(), limit=LIMIT, roots=None, store=None):
    """Build the ledger for the run being planned and write RUN/lookback.md and RUN/lookback.json. Returns the
    ledger (text, meta, digest); the run itself is never one of its earlier runs. `roots` and `store` override
    roots_for / store_for (a planning run that does not sit beside the runs passes the configured ones)."""
    store = store or store_for(run_dir)
    led = build(tag, roots or roots_for(run_dir), store, at_war, enemies, run=run_dir, limit=limit)
    if store:
        mark_superseded(store, led["meta"]["lessons_superseded"])
    with open(os.path.join(run_dir, "lookback.md"), "w", encoding="utf-8") as fh:
        fh.write(led["text"])
    with open(os.path.join(run_dir, "lookback.json"), "w", encoding="utf-8") as fh:
        json.dump({"meta": led["meta"], "digest": led["digest"], "sections": led["sections"]}, fh, indent=1,
                  sort_keys=True)
    return led


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--tag", required=True)
    ap.add_argument("--runs", action="append", default=[], help="a folder holding run folders (repeatable)")
    ap.add_argument("--store", default=None, help="the learned store (lessons/, principles.jsonl)")
    ap.add_argument("--run", default=None, help="the run being planned (left out of the earlier runs)")
    ap.add_argument("--at-war", action="store_true")
    ap.add_argument("--mark-superseded", action="store_true",
                    help="write status superseded on the lessons a newer one about the same subject contradicts")
    ap.add_argument("--enemies", default="")
    ap.add_argument("--limit", type=int, default=LIMIT)
    ap.add_argument("--out", default=None)
    a = ap.parse_args(argv)
    led = build(a.tag, a.runs, a.store, a.at_war, [t for t in a.enemies.split(",") if t], a.run, a.limit)
    if a.mark_superseded and a.store:
        mark_superseded(a.store, led["meta"]["lessons_superseded"])
    if a.out:
        with open(a.out, "w", encoding="utf-8") as fh:
            fh.write(led["text"])
        with open(os.path.splitext(a.out)[0] + ".json", "w", encoding="utf-8") as fh:
            json.dump({"meta": led["meta"], "digest": led["digest"], "sections": led["sections"]}, fh, indent=1,
                      sort_keys=True)
    else:
        print(led["text"])
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
