"""Replay a recorded leg through the reviewer with a FAKE reviewer: trigger, packet, gate, version, rollback.

    python -m hoi4_live.reviewer replay --run RUN --events EVENTS.jsonl [--readings READINGS.jsonl]
        --answer ANSWER.json --out OUT_DIR [--latency-days 20] [--calls-per-year N]

RUN is read only: its plan.json is copied into OUT_DIR (the replay's own run folder) and its state/*.json are the
snapshots. EVENTS holds feed rows ({kind, game_hour, detail}); READINGS optional judge readings
({operation, verdict, evidence, game_hour}). ANSWER is the fake reviewer's patch (its base_version is filled in),
or {"answers": [patch, ...]} answered in order (the last one repeats): e.g. a refused patch, then its fix. The game "keeps running" between the start of a review and its landing
(`latency_days` of game time, default the strong model's measured 2-minute call at war speed 2).
"""

import glob
import json
import os
import shutil

from . import core
from . import model as md
from . import triggers as tg

# A two-minute call at war speed 2 (about 6 s a game day, ARCHITECTURE-AUDIT 1.2) is about 20 game days.
DEFAULT_LATENCY_DAYS = 20


def load_jsonl(path):
    if not path:
        return []
    with open(path, encoding="utf-8") as f:
        return [json.loads(x) for x in f if x.strip()]


def snapshots(run):
    out = []
    for p in sorted(glob.glob(os.path.join(run, "state", "*.json"))):
        with open(p, encoding="utf-8") as f:
            s = json.load(f)
        h = tg._date_hour(s.get("date") or os.path.basename(p)[:-5])
        out.append((h, s, p))
    return sorted(out, key=lambda x: x[0])


def replay(run, events, readings, answer, out_dir, latency_days=DEFAULT_LATENCY_DAYS, calls=None, tools=None,
           preflight=None):
    os.makedirs(out_dir, exist_ok=True)
    shutil.copyfile(os.path.join(run, "plan.json"), os.path.join(out_dir, "plan.json"))
    for name in ("journal.jsonl", "lessons.jsonl"):
        p = os.path.join(out_dir, "reviewer", name)
        if os.path.exists(p):
            os.remove(p)

    answers = answer.get("answers") if isinstance(answer, dict) and isinstance(answer.get("answers"), list) \
        else [answer]
    given = [0]

    def fake(packet, refusal):
        p = json.loads(json.dumps(answers[min(given[0], len(answers) - 1)]))
        given[0] += 1
        p["base_version"] = packet.get("plan_version")
        return p

    fr = md.FakeReviewer(fake)
    rv = core.Reviewer(out_dir, fr, tools=tools, preflight=preflight, budget=tg.YearBudget(calls),
                       latency_days=latency_days)
    snaps = snapshots(run)
    timeline = sorted({h for h, _, _ in snaps} | {e["game_hour"] for e in events} |
                      {r["game_hour"] for r in readings})
    ei = ri = 0
    events = sorted(events, key=lambda e: e["game_hour"])
    readings = sorted(readings, key=lambda r: r["game_hour"])
    snap = path = None
    for t in timeline:
        while snaps and snaps[0][0] <= t:
            _, snap, path = snaps.pop(0)
        while ri < len(readings) and readings[ri]["game_hour"] <= t:
            r = readings[ri]
            rv.reading(r["operation"], r["verdict"], r["evidence"], r["game_hour"])
            ri += 1
        while ei < len(events) and events[ei]["game_hour"] <= t:
            rv.feed(events[ei], events[ei]["game_hour"])
            ei += 1
        rv.step(t, snap, path)
    return rv, fr
