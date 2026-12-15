"""Replay a run's recorded planner updates through today's planner, offline, no model and no game.

    python -m hoi4_live.planner.replay_updates RUN OUT_DIR [--tools] [--game DIR] [--only N,M]

For every update in RUN/planner (its packet.json, the recorded answer patch.json / patch.refused.json, the journal
row) it says what the planner does now with the same input:

  budget    the recorded triggers and wall times through budget.decide (value and urgency), with the run's own
            hour limits (the Claude era's 6 calls, then the stream's 30), each recorded call counted with its own
            seconds and tokens; an update the old ceiling skipped that would now be called is "called" (its answer
            is not recorded, so its content stays unknown)
  answers   a recorded patch is judged op by op (gates.run_each) on the plan in force at that update (RUN/plans
            snapshots, else plan.json); with --tools the planning tools run (validate_plan --strict and lint, the
            game files from --game); the ops applied and refused and why
  fallback  a DeepSeek answer recorded as not JSON (finish at the token bound, all of it reasoning) is now cut-checked
            and asked again once with thinking off and its own answer budget: "retried"; what that answer would be is
            not provable offline

OUT_DIR/updates.jsonl holds one row per update, OUT_DIR/summary.json the counts. Real run data stays in OUT_DIR; the
public tests use invented fixtures.
"""

import argparse
import datetime
import json
import os
import re
import sys

from . import budget as bd
from . import gates as gt
from . import horizon as hz
from . import patch as pt

KIND_OF = {"checkpoint": "checkpoint_due", "horizon_low": "horizon_low", "schedule": "schedule", "blocked": "blocked",
           "contingency": "contingency", "deviation": "deviation", "player_request": "player_request",
           "goal_at_risk": "goal_at_risk", "goal_unmet": "goal_at_risk", "war_changed": "war_changed",
           "phase": "war_changed", "operation_failing": "operation_failing"}
# the run's hour limits (stream 2: 6 calls / 600 s / 400k tokens, raised by hand to 30 / 2400 s / 1.5M at 22:10)
ERA_LIMITS = [(None, {"max_calls": 6, "max_seconds": 600, "max_tokens": 400000, "max_escalations": 2}),
              ("22:10", {"max_calls": 30, "max_seconds": 2400, "max_tokens": 1500000, "max_escalations": 4})]


def read_json(path):
    try:
        with open(path, encoding="utf-8") as f:
            return json.load(f)
    except (OSError, ValueError):
        return None


def triggers_of(ids):
    out = []
    for tid in ids or []:
        base = tid.split(":")[0]
        out.append({"id": tid, "kind": KIND_OF.get(base, base), "class": "detail"})
    return out


def wall_times(run):
    """{update: unix seconds} from the update folders' packet.json mtimes (written when the update starts)."""
    out = {}
    pdir = os.path.join(run, "planner")
    for name in os.listdir(pdir):
        m = re.fullmatch(r"update-(\d+)", name)
        if m:
            try:
                out[int(m.group(1))] = os.path.getmtime(os.path.join(pdir, name, "packet.json"))
            except OSError:
                pass
    return out


def model_record(row):
    recs = [p for p in row.get("proposals") or [] if p.get("proposer") in ("model", "agent")]
    return recs


def old_outcome(row):
    recs = model_record(row)
    if row.get("error"):
        return "error: " + row["error"][:80]
    if not recs:
        return "no model"
    last = recs[-1]
    res = str(last.get("result") or "")
    for key in ("skipped", "no patch", "no change", "applied", "gates", "refused", "conflict"):
        if res.startswith(key):
            return key
    return res[:40]


class PlanAt:
    """The plan in force at an update: the store's snapshots by version, plan.json after the last one."""

    def __init__(self, run):
        self.run = run
        self.versions = {}
        pdir = os.path.join(run, "plans")
        for name in os.listdir(pdir) if os.path.isdir(pdir) else []:
            m = re.fullmatch(r"plan\.v(\d+)\.json", name)
            if m:
                self.versions[int(m.group(1))] = os.path.join(pdir, name)
        self.cache = {}

    def get(self, version):
        path = self.versions.get(version) or os.path.join(self.run, "plan.json")
        if path not in self.cache:
            self.cache = {path: read_json(path)}
        return self.cache[path]


def replay(run, out_dir, tools=None, only=None, log=None):
    os.makedirs(out_dir, exist_ok=True)
    journal = [json.loads(l) for l in open(os.path.join(run, "planner", "journal.jsonl"), encoding="utf-8")]
    rows = {r["update"]: r for r in journal if r.get("update")}
    errors = [r for r in journal if not r.get("update")]
    times = wall_times(run)
    plans = PlanAt(run)
    clock = [0.0]
    budget = bd.Budget(clock=lambda: clock[0], **ERA_LIMITS[0][1])
    version = 1
    pending = []
    out_rows = []
    sizes = []
    for n in sorted(times):
        row = rows.get(n) or {"update": n, "error": "no journal row (the update died: %s)" % (
            errors.pop(0).get("error", "")[:60] if errors else "?")}
        t = times[n]
        clock[0] = t
        hhmm = datetime.datetime.fromtimestamp(t).strftime("%H:%M")
        day = datetime.datetime.fromtimestamp(t).day
        if day >= 11 and hhmm >= ERA_LIMITS[1][0] or day > 11:
            budget.limits.update(ERA_LIMITS[1][1])
        pkt_trig = (read_json(os.path.join(run, "planner", "update-%d" % n, "packet.json")) or {}).get("triggers")
        trig = [dict(t, **{"class": t.get("class") or "detail"}) for t in pkt_trig] if pkt_trig else \
            triggers_of(row.get("triggers"))
        recs = model_record(row)
        old = old_outcome(row)
        escalated = bool(row.get("escalated"))
        allowed, why, info = budget.decide(trig, escalated)
        new = {"update": n, "t": round(t, 1), "date": row.get("date"), "old": old, "budget": why, "value": info.get("value"),
               "urgent": info.get("urgent")}
        called = [r for r in recs if r.get("seconds") is not None]
        if pending and (allowed or old != "skipped"):
            new["carried"] = pending
            pending = []
        if old == "skipped" or (called and not allowed):
            if allowed:
                new["new"] = "called (answer not recorded)"
                med = sorted(sizes)[len(sizes) // 2] if sizes else (60.0, 30000)
                budget.record(med[0], med[1], escalated)
            else:
                new["new"] = "skipped: " + why + ("" if old == "skipped" else " [was called: %s]" % old)
                pending.append(n)
        else:
            for r in called:
                budget.record(r.get("seconds"), r.get("tokens") or 0, escalated)
                sizes.append((float(r.get("seconds") or 0), int(r.get("tokens") or 0)))
            if old == "no patch":
                notes = " ".join(str(r.get("note") or "") for r in recs)
                new["new"] = "retried with thinking off (outcome not provable offline)" if "not JSON" in notes \
                    else "no patch (%s)" % notes[:80]
            elif old in ("gates", "refused", "conflict", "applied", "no change"):
                patch = read_json(os.path.join(run, "planner", "update-%d" % n, "patch.refused.json")) \
                    or read_json(os.path.join(run, "planner", "update-%d" % n, "patch.json"))
                if not isinstance(patch, dict) or not patch.get("ops"):
                    new["new"] = "no change" if old in ("no change", "applied") else old
                else:
                    plan = plans.get(version)
                    pkt = read_json(os.path.join(run, "planner", "update-%d" % n, "packet.json")) or {}
                    st = pkt.get("state") or {}
                    lst = (lambda v: v if isinstance(v, list) else [])
                    snap = {"day": row.get("day"), "date": row.get("date"), "focuses_done": lst(st.get("focuses_done")),
                            "research_done": lst(st.get("research_done_recent")), "shortages": st.get("shortages") or {},
                            "lines": st.get("lines") or {}}
                    done = set(snap["focuses_done"]) | set(snap["research_done"])
                    cand, results, report = gt.run_each(plan, patch, snap, [], {}, hz.Costs(), None, tools,
                                                        done=done)
                    ok = sum(1 for r in results if r["ok"])
                    new["ops"] = len(results)
                    new["ops_applied"] = ok
                    new["refused"] = [{"i": r["i"], "key": r["key"], "why": str(r["why"])[:300]}
                                      for r in results if not r["ok"]]
                    new["new"] = ("applied %d of %d ops" % (ok, len(results)) if ok else "refused: every op") + \
                        ("; repair round for %d" % (len(results) - ok) if ok < len(results) else "")
                    new["tool_runs"] = [s.get("runs") for s in report["steps"] if s["gate"] == "validate+lint"]
            else:
                new["new"] = old
        if row.get("version"):
            version = row["version"]
        out_rows.append(new)
        if log:
            log("%s %s -> %s" % (n, old, new.get("new")))
    with open(os.path.join(out_dir, "updates.jsonl"), "w", encoding="utf-8") as f:
        for r in out_rows:
            f.write(json.dumps(r, ensure_ascii=False) + "\n")
    summary = summarize(out_rows)
    with open(os.path.join(out_dir, "summary.json"), "w", encoding="utf-8") as f:
        json.dump(summary, f, indent=1)
    return summary


def summarize(rows):
    def cls(r):
        new = str(r.get("new") or "")
        if new.startswith("applied"):
            return "applied (repair round asked)" if "repair" in new else "applied whole"
        if new.startswith("called"):
            return "called now (was skipped)"
        if new.startswith("retried"):
            return "retried (was not JSON)"
        if new.startswith("skipped"):
            return "skipped (value below the hour's share; default applied, triggers carried)"
        if new.startswith("refused"):
            return "refused: every op (repair round asked)"
        return new.split(" (")[0].split(":")[0] or "?"
    table = {}
    for r in rows:
        k = (r["old"], cls(r))
        table[" -> ".join(k)] = table.get(" -> ".join(k), 0) + 1
    carried = {}
    for r in rows:
        for n in r.get("carried") or []:
            carried[n] = r["update"]
    skipped = [r for r in rows if str(r.get("new") or "").startswith("skipped")]
    t_of = {r["update"]: r.get("t") or 0 for r in rows}
    waits = [(t_of[carried[r["update"]]] - t_of[r["update"]]) / 60.0 for r in skipped if r["update"] in carried]
    ops = sum(r.get("ops") or 0 for r in rows)
    applied = sum(r.get("ops_applied") or 0 for r in rows)
    return {"skipped_carried": len(waits), "skipped_never_carried": len(skipped) - len(waits),
            "carried_wait_min_median": round(sorted(waits)[len(waits) // 2], 1) if waits else 0,
            "carried_wait_min_max": round(max(waits or [0]), 1), "updates": len(rows), "transitions": dict(sorted(table.items(), key=lambda kv: -kv[1])),
            "ops_judged": ops, "ops_applied": applied, "ops_refused": ops - applied}


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("run")
    ap.add_argument("out")
    ap.add_argument("--tools", action="store_true", help="run validate_plan and lint (slow: about 20 s a plan)")
    ap.add_argument("--game", help="the game's content folder for the tools")
    ap.add_argument("--wake", action="store_true", help="only the decision wake and the delta packet sizes")
    args = ap.parse_args(argv)
    if args.wake:
        print(json.dumps(replay_wake(args.run, args.out), indent=1))
        return 0
    tools = None
    if args.tools:
        from . import facts as pf
        tools = gt.ToolGates(pf.tools_dir(), args.game or pf.game_dir(run=args.run), timeout=300)
    summary = replay(args.run, args.out, tools, log=lambda s: print(s, file=sys.stderr, flush=True))
    print(json.dumps(summary, indent=1))
    return 0



def replay_wake(run, out_dir=None):
    """The decision wake (wake.py) and the delta packet (packet.compact) over a recorded run: which updates would call
    the strong model, which of them the calendar alone fired, whether every recorded update whose model answer had
    ops is still called, and the packet sizes before and after. No model, no game."""
    from . import packet as pk
    from . import wake as wk
    pdir = os.path.join(run, "planner")
    journal = [json.loads(l) for l in open(os.path.join(pdir, "journal.jsonl"), encoding="utf-8")]
    rows = [r for r in journal if r.get("update")]
    mem = wk.fresh_memory()
    last_sent = None
    out, sizes_old, sizes_new = [], [], []
    for r in sorted(rows, key=lambda x: x["update"]):
        n = r["update"]
        packet = read_json(os.path.join(pdir, "update-%d" % n, "packet.json")) or {}
        trig = packet.get("triggers") or triggers_of(r.get("triggers"))
        recs = [p for p in r.get("proposals") or [] if p.get("proposer") in ("model", "agent")]
        was_called = any(p.get("seconds") is not None and not str(p.get("result", "")).startswith("skipped")
                         for p in recs)
        had_ops = any((p.get("ops") or 0) > 0 for p in recs)
        applied = any(str(p.get("result", "")).startswith("applied") for p in recs)
        call, why, events = wk.decide(trig, r.get("day"), mem, packet)
        row = {"update": n, "date": r.get("date"), "time_only": wk.time_only(trig), "was_called": was_called,
               "had_ops": had_ops, "call": call, "why": why}
        if call:
            wk.called(mem, r.get("day"), events, closed=applied or None)
            if packet:
                sizes_old.append(len(json.dumps(packet)))
                sizes_new.append(len(json.dumps(pk.compact(packet, last_sent))))
                last_sent = packet
        out.append(row)

    def med(xs):
        return sorted(xs)[len(xs) // 2] if xs else 0
    kept = [x["update"] for x in out if x["time_only"] and x["had_ops"]]
    summary = {
        "updates": len(out),
        "model_calls_before": sum(1 for x in out if x["was_called"]),
        "model_calls_after": sum(1 for x in out if x["call"]),
        "time_only_calls_before": sum(1 for x in out if x["time_only"] and x["was_called"]),
        "time_only_updates_before": sum(1 for x in out if x["time_only"]),
        "time_only_calls_after": sum(1 for x in out if x["time_only"] and x["call"]),
        "time_only_with_ops": kept,
        "time_only_with_ops_still_called": [u for u in kept if any(x["update"] == u and x["call"] for x in out)],
        "with_ops_before": sum(1 for x in out if x["had_ops"]),
        "with_ops_still_called": sum(1 for x in out if x["had_ops"] and x["call"]),
        "packet_bytes_median_before": med(sizes_old), "packet_bytes_median_after": med(sizes_new),
        "packet_bytes_max_after": max(sizes_new or [0]),
    }
    if out_dir:
        os.makedirs(out_dir, exist_ok=True)
        with open(os.path.join(out_dir, "wake.jsonl"), "w", encoding="utf-8") as f:
            for x in out:
                f.write(json.dumps(x, ensure_ascii=False) + "\n")
        with open(os.path.join(out_dir, "wake_summary.json"), "w", encoding="utf-8") as f:
            json.dump(summary, f, indent=1)
    return summary


if __name__ == "__main__":
    sys.exit(main())
