"""Command line of the campaign reviewer.

    python -m hoi4_live.reviewer replay --run RUN --events E.jsonl [--readings R.jsonl] --answer A.json --out DIR
        [--latency-days D] [--calls-per-year N]
        A recorded leg through the reviewer with the FAKE reviewer (no model). Prints the journal.
    python -m hoi4_live.reviewer packet --run RUN --event ROW.json [--snapshot S.json] --out FOLDER [--max-chars N]
        Build one review's folder (packet.json, prompt.md) from a feed row and the run's plan; prints its size.
    python -m hoi4_live.reviewer serve --run RUN [--feed RUN/decisions.jsonl] [--fake-answer A.json] [--model M]
        The live host beside a leg: reads the feed log and the newest RUN/state/*.json, reviews in the background,
        applies gated patches to RUN/plan.json as new versions (RUN/plans/ keeps each), RUN/reviewer/ journals.
        validate_plan --strict and lint_plan must run (scripts/, the game folder): without them a patch is refused.
        The executor reads the new version at its next tick and writes plan_revised / revision_outcome to the feed.
    python -m hoi4_live.reviewer review --folder FOLDER [--model M] [--effort E] [--timeout S]
        ONE real review of a prepared folder on the subscription: runs scripts/strategist/run.py --role reviewer
        with ANTHROPIC_API_KEY and ANTHROPIC_BASE_URL removed. For the live engineer or the coordinator by hand;
        tests and CI never run it. Then gates the answer against the folder's plan (shape, ids) and prints it.
"""

import argparse
import json
import os
import sys

from . import gates as gt
from . import model as md
from . import packet as pk
from . import replay as rp
from . import triggers as tg

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))


def main(argv=None):
    ap = argparse.ArgumentParser(prog="python -m hoi4_live.reviewer")
    sub = ap.add_subparsers(dest="cmd", required=True)
    r = sub.add_parser("replay")
    r.add_argument("--run", required=True)
    r.add_argument("--events", required=True)
    r.add_argument("--readings")
    r.add_argument("--answer", required=True)
    r.add_argument("--out", required=True)
    r.add_argument("--latency-days", type=float, default=rp.DEFAULT_LATENCY_DAYS)
    r.add_argument("--calls-per-year", type=int)
    p = sub.add_parser("packet")
    p.add_argument("--run", required=True)
    p.add_argument("--event", required=True)
    p.add_argument("--snapshot")
    p.add_argument("--out", required=True)
    p.add_argument("--max-chars", type=int, default=pk.MAX_CHARS)
    sv = sub.add_parser("serve")
    sv.add_argument("--run", required=True)
    sv.add_argument("--feed", help="the leg's feed log (default RUN/decisions.jsonl, as the leg monitor writes it)")
    sv.add_argument("--fake-answer", help="a patch file the FAKE reviewer answers with (no model)")
    sv.add_argument("--model")
    sv.add_argument("--effort")
    sv.add_argument("--timeout", type=int, default=md.TIMEOUT)
    sv.add_argument("--poll", type=float, default=2.0)
    sv.add_argument("--once", action="store_true")
    sv.add_argument("--game", help="the game folder for validate/lint (default HOI4_DIR or the Steam folders)")
    sv.add_argument("--calls-per-year", type=int, help="override the plan's (or the computed) budget")
    sv.add_argument("--no-tools", action="store_true", help="tests only: no validator, so every patch is refused")
    v = sub.add_parser("review")
    v.add_argument("--folder", required=True)
    v.add_argument("--model")
    v.add_argument("--effort")
    v.add_argument("--provider")
    v.add_argument("--timeout", type=int, default=md.TIMEOUT)
    a = ap.parse_args(argv)

    if a.cmd == "replay":
        with open(a.answer, encoding="utf-8") as f:
            answer = json.load(f)
        rv, fr = rp.replay(a.run, rp.load_jsonl(a.events), rp.load_jsonl(a.readings), answer, a.out,
                           a.latency_days, a.calls_per_year)
        for e in rv.journal():
            keep = {k: e[k] for k in ("game_date", "event", "trigger", "version", "rolled_back", "why",
                                      "packet_chars", "packet_tokens_estimate", "game_days") if e.get(k) is not None}
            print(json.dumps(keep, ensure_ascii=False))
        return 0
    if a.cmd == "packet":
        with open(os.path.join(a.run, "plan.json"), encoding="utf-8") as f:
            plan = json.load(f)
        with open(a.event, encoding="utf-8") as f:
            row = json.load(f)
        trig, why = tg.classify(row, plan)
        if not trig:
            print("not a trigger: %s" % why, file=sys.stderr)
            return 2
        snap_path = a.snapshot
        if not snap_path:
            snaps = rp.snapshots(a.run)
            hour = row.get("game_hour") or tg.detail_of(row).get("game_hour") or 0
            before = [s for s in snaps if s[0] <= hour] or snaps
            snap_path = before[-1][2] if before else None
        snap = None
        if snap_path:
            with open(snap_path, encoding="utf-8") as f:
                snap = json.load(f)
        version = (plan.get("_meta") or {}).get("version") or 1
        packet = pk.build(trig, plan, snap, (), (), a.max_chars, version)
        md.prepare(a.out, packet)
        md.write_json(os.path.join(a.out, "plan.json"), plan)
        print(json.dumps({"folder": a.out, "snapshot": snap_path, "size": packet["size"]}))
        return 0
    if a.cmd == "serve":
        return serve(a)
    if a.cmd == "review":
        with open(os.path.join(a.folder, "packet.json"), encoding="utf-8") as f:
            packet = json.load(f)
        mr = md.ModelReviewer(os.path.join(ROOT, "scripts"), a.provider, a.model, a.effort, a.timeout)
        res = mr.review(a.folder, packet)
        out = {"exit": res["exit"], "seconds": res["seconds"], "model": res["model"]}
        plan_path = os.path.join(a.folder, "plan.json")
        if isinstance(res["patch"], dict) and not res["patch"].get("no_change") and os.path.exists(plan_path):
            with open(plan_path, encoding="utf-8") as f:
                plan = json.load(f)
            _, refusals, notes = gt.static(plan, res["patch"])
            out.update(refusals=refusals, notes=notes)
        out["patch"] = res["patch"]
        print(json.dumps(out, indent=1, ensure_ascii=False))
        return 0 if res["exit"] == 0 else 1
    return 2


def serve(a):
    """The live host: the leg's feed log and latest RUN/state snapshot in, reviews in a background thread out.
    Never pauses the game; a leg without it runs exactly as before."""
    import time
    from ..play import exceptions as ex
    from . import core
    if a.fake_answer:
        with open(a.fake_answer, encoding="utf-8") as f:
            canned = json.load(f)
        who = md.FakeReviewer(lambda pkt, ref: dict(canned, base_version=pkt.get("plan_version")))
    else:
        who = md.ModelReviewer(os.path.join(ROOT, "scripts"), None, a.model, a.effort, a.timeout)
    tools = None
    if not a.no_tools:
        from ..planner import facts as fx
        from ..planner import gates as pg
        tdir = fx.tools_dir()
        tools = pg.ToolGates(tdir, fx.game_dir(a.game)) if tdir else None
    # validate + lint are required live: without the tools every patch is refused and logged, never applied
    rv = core.Reviewer(a.run, who, background=True, tools=tools, require_tools=True,
                       budget=tg.YearBudget(a.calls_per_year))
    print(json.dumps({"serving": a.run, "validator": bool(tools), "game": getattr(tools, "game", None),
                      "calls_per_year": a.calls_per_year or "plan or computed"}), file=sys.stderr)
    feed = a.feed or os.path.join(a.run, "decisions.jsonl")
    offset, hour = 0, 0
    while True:
        rows, offset = ex.feed_rows(feed, offset)
        for r in rows:
            hour = max(hour, int(r.get("game_hour") or 0))
            rv.feed(r, hour)
        snaps = rp.snapshots(a.run)
        snap = path = None
        if snaps:
            h, snap, path = snaps[-1]
            hour = max(hour, h or 0)
        if hour:
            rv.step(hour, snap, path)
        if a.once:
            return 0
        time.sleep(a.poll)


if __name__ == "__main__":
    sys.exit(main())
