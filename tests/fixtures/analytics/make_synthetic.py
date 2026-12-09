"""Write the synthetic recorded-run fixture used by the analytics tests.

    python3 tests/fixtures/analytics/make_synthetic.py [OUT_DIR]

OUT_DIR defaults to tests/fixtures/analytics/synthetic_mini. Every value is invented: the files have the shapes of a
recorded run directory (state/ snapshots, calls.jsonl production-line bodies, clock.jsonl, the five event logs,
session.json, run_spec.json, closed.json) and only those fields the live_run_v1 importer reads, plus identity fields.
Wall-clock stamps start at 1,000,000,000 (2001), process ids and hashes are made up. The output is deterministic, and
test_analytics_import checks that the committed files equal a fresh run of this script.

Built in features the tests rely on:
- three snapshots (1939.05.10.18, 1939.12.07.15, 1940.11.17.10) that carry a value for every snapshot metric;
- 666 clock rows from 1939.05.20.09 to 1940.10.22.14 whose game hour never decreases (paused rows repeat it);
- seven production-line bodies giving five daily-IC points: two pairs of bodies join the same clock row (hour
  replacements) and the last body is 4.33 s from its nearest clock row; the fourth body runs under a rubber
  shortage (lower IC per effective factory) and the naval lines of the last body produce nothing;
- 200 rows of each event log.
"""

import hashlib
import json
import os
import random
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(HERE)))
sys.path.insert(0, ROOT)

from hoi4_live.analytics import gamehour  # noqa: E402

OUT = os.path.join(HERE, "synthetic_mini")
TAG = "GER"
UNIX0 = 1000000000.0
SNAPSHOTS = ("1939.05.10.18", "1939.12.07.15", "1940.11.17.10")
CLOCK_ROWS = 666
CLOCK_FIRST, CLOCK_LAST = "1939.05.20.09", "1940.10.22.14"
CLOCK_STEP_S = 10.25
# (clock row index, seconds after that row) for each production-line body, in file order
BODIES = ((0, 0.1), (0, 0.35), (70, 0.2), (190, 0.3), (190, 0.6), (240, 0.25), (CLOCK_ROWS - 1, 4.33))
SHORTAGE_BODY = 5
CAMPAIGN = "5f0c1a2b3c4d5e6f708192a3b4c5d6e7:0a1b2c3d-4e5f-4a6b-8c7d-9e0f1a2b3c4d"
BUILD_ID = "0F1E2D3C-4B5A-4697-8877-665544332211"
GAME_PID, SUPERVISOR_PID = 4242, 4241
EVENT_ROWS = 200

MIL_LINES = ("infantry_equipment_1", "support_equipment_1", "artillery_equipment_1", "motorized_equipment_1",
             "fighter_equipment_1", "tac_bomber_equipment_1", "light_tank_equipment_1", "anti_air_equipment_1",
             "anti_tank_equipment_1", "train_equipment_1")
NAV_LINES = ("convoy_1", "ship_hull_light_1", "ship_hull_submarine_1")
RESOURCES = ("aluminium", "chromium", "coal", "oil", "rubber", "steel", "tungsten")
ENEMIES = ("POL", "FRA", "ENG", "CAN", "SAF")


def _r(x, n=3):
    return round(float(x), n)


def snapshot(rng, i, date, utc):
    """One trimmed snapshot; i is 0, 1 or 2 (early, middle, late)."""
    grow = (1.0, 1.25, 1.1)[i]
    mil = (61, 74, 88)[i]
    lines = []
    for k, eq in enumerate(MIL_LINES + NAV_LINES):
        fac = rng.randint(1, 12)
        eff = _r(rng.uniform(40, 95), 2)
        lines.append({"equipment": eq, "factories": fac, "requested": fac + rng.randint(0, 2), "efficiency": eff,
                      "efficiency_cap": max(eff, 90.0), "units_per_day": _r(fac * eff / 100.0 * rng.uniform(0.5, 3))})
    shortages = []
    if i == 1:
        shortages = [{"equipment": eq, "factories": 4, "short": ["rubber"]} for eq in MIL_LINES[3:6]]
    armies = [{"army": "Army %d" % (n + 1), "divisions": rng.randint(4, 24), "supply_mean": _r(rng.uniform(50, 99), 1),
               "supply_lowest": _r(rng.uniform(30, 60), 1), "organisation_mean": _r(rng.uniform(20, 60))}
              for n in range(6)]
    divisions = [{"id": "%08X:%08X" % (n + 16, 1), "strength": _r(rng.uniform(0.6, 1.0)),
                  "organisation": _r(rng.uniform(20, 60), 2), "supply": _r(rng.uniform(40, 99), 1),
                  "equipment_fill": _r(rng.uniform(0.7, 1.0))} for n in range(3)]
    wings = [{"wing": "Wing %d" % (n + 1), "aircraft": rng.choice((50, 100, 150, 200))} for n in range(8)]
    states = [{"state": 100 + n, "resistance": _r(rng.uniform(0, 30), 1), "compliance": _r(rng.uniform(0.1, 0.9), 4)}
              for n in range(2 + 4 * i)]
    stock = [{"archetype": a, "stockpile": float(rng.randint(0, 4000)), "net_per_day": _r(rng.uniform(-5, 20)),
              "produced_per_day": _r(rng.uniform(0, 20)), "fielded_short": float(rng.randint(0, 50))}
             for a in ("infantry_equipment", "support_equipment", "artillery_equipment", "anti_air_equipment",
                       "fighter_equipment", "convoy")]
    resources = {}
    for res in RESOURCES:
        produced, needed = float(rng.randint(0, 400)), float(rng.randint(0, 150))
        imported, exported = _r(rng.uniform(0, 40), 1), _r(rng.uniform(0, 40), 1)
        resources[res] = {"produced": produced, "needed": needed, "imported": imported, "exported": exported,
                          "balance": _r(produced + imported - exported - needed, 1)}
    enemies = list(ENEMIES[:1 + 2 * i])
    return {
        "schema": 1, "utc": utc, "date": date, "player": TAG, "clean_run": True, "test_marks": 0,
        "air": {"aircraft_total": int(sum(w["aircraft"] for w in wings) * grow), "wings": wings},
        "battles": {"count": rng.randint(0, 9)},
        "construction": {"factories_working": rng.randint(10, 40), "queued": rng.randint(5, 30)},
        "doctrines": {"experience": {"air": _r(rng.uniform(0, 80), 2), "army": _r(rng.uniform(0, 80), 2),
                                     "navy": _r(rng.uniform(0, 30), 2)}},
        "economy": {"civilian_idle": rng.randint(0, 3), "civilian_on_construction": rng.randint(10, 40),
                    "consumer_goods": rng.randint(10, 30),
                    "factories": {"civilian": 50 + 7 * i, "military": mil, "naval": 9 + i},
                    "fuel": {"capacity": 400000.0 + 50000 * i, "stock": _r(rng.uniform(100000, 300000), 2)},
                    "resources": resources, "trade_civilian_estimate": _r(rng.uniform(2, 15), 1)},
        "land": {"armies": armies, "division_count": 90 + 25 * i, "divisions": divisions},
        "navy": {"convoys": {"in_use": rng.randint(10, 60), "total": 150 + 10 * i}, "ships": 60 + 5 * i},
        "occupation": {"states": states},
        "politics": {"command_power": _r(rng.uniform(50, 200), 1), "manpower": float(rng.randint(5, 20) * 100000),
                     "political_power": (212.47, 58.31, 140.06)[i], "stability": _r(rng.uniform(0.5, 0.9), 2),
                     "war_support": _r(rng.uniform(0.5, 0.9), 2), "world_tension": (0.31, 0.62, 0.88)[i]},
        "production": {"line_total": len(lines), "lines": lines, "military_assigned": mil,
                       "naval_assigned": 9 + i, "resource_shortages": shortages, "stockpile": stock},
        "read_ms": {name: _r(rng.uniform(1, 90), 1) for name in ("snapshot_tool", "economy", "production_lines",
                                                                   "armies", "wars", "session")},
        "research": {"idle_slots": rng.randint(0, 1)},
        "stacking": {"supply_lowest": _r(rng.uniform(30, 60), 1), "supply_mean": _r(rng.uniform(60, 95), 1)},
        "templates": [{"name": "Template %d" % (n + 1)} for n in range(4 + i)],
        "wars": {"enemies": enemies,
                 "own_states_lost": [{"state": 200 + n, "name": "State %d" % (200 + n), "controller": enemies[0]}
                                     for n in range(i)],
                 "per_enemy": {e: {"casualties_own": rng.randint(0, 9000) * (i + 1),
                                   "casualties_enemy": rng.randint(0, 40000) * (i + 1)} for e in enemies},
                 "states_controlled": list(range(1, 30 + 10 * i))},
    }


def clock_rows(rng):
    h0, h1 = gamehour.hour(CLOCK_FIRST), gamehour.hour(CLOCK_LAST)
    rows, paused_left = [], 0
    for n in range(CLOCK_ROWS):
        if n in (0, CLOCK_ROWS - 1):
            h = h0 if n == 0 else h1
        elif paused_left:
            paused_left -= 1
            h = rows[-1][1]
        else:
            h = max(rows[-1][1] + 1, h0 + (h1 - h0) * n // (CLOCK_ROWS - 1) + rng.randint(-3, 3))
            if rng.random() < 0.03:
                paused_left = rng.randint(1, 3)
        rows.append((_r(UNIX0 + 300 + n * CLOCK_STEP_S), h, bool(paused_left)))
    # the game hour never decreases along the clock
    assert all(b[1] >= a[1] for a, b in zip(rows, rows[1:]))
    return [{"unix": u, "date": gamehour.text(h), "paused": p, "speed": None if p else 3} for u, h, p in rows]


def body(rng, n, clock):
    row, dt = BODIES[n]
    lines = []
    for eq in MIL_LINES:
        act = rng.randint(1, 14)
        eff = _r(rng.uniform(55, 95) if n != SHORTAGE_BODY else rng.uniform(25, 45))
        per = rng.uniform(6.6, 7.6) if n != SHORTAGE_BODY else rng.uniform(4.4, 5.4)
        lines.append({"line_kind": "military", "equipment_id": eq,
                      "output": {"ic_last_day": _r(act * eff / 100.0 * per), "efficiency": eff},
                      "factory_counters": {"active_factories_raw_signed": act}})
    for eq in NAV_LINES:
        act = rng.randint(1, 6)
        eff = _r(rng.uniform(40, 95))
        ic = 0.0 if n == len(BODIES) - 1 else _r(act * eff / 100.0 * rng.uniform(6.5, 7.5))
        lines.append({"line_kind": "naval", "equipment_id": eq, "output": {"ic_last_day": ic, "efficiency": eff},
                      "factory_counters": {"active_factories_raw_signed": act}})
    return {"tool": "hoi4_production_lines", "utc": _r(clock[row]["unix"] + dt, 6), "isError": False,
            "body": {"offset": 0, "next_offset": None, "known_line_count": len(lines), "lines": lines}}


def _date_at(h0, h1, n):
    return gamehour.text(h0 + (h1 - h0) * n // EVENT_ROWS)


def decisions(rng):
    h0, h1 = gamehour.hour("1939.05.09.03"), gamehour.hour("1939.06.25.01")
    kinds = ("army_moved", "alert_raised", "alert_cleared", "research_slot_idle", "wake_player")
    out = []
    for n in range(EVENT_ROWS):
        h = h0 + (h1 - h0) * n // EVENT_ROWS
        kind = "autopilot_action" if n == 0 or rng.random() < 0.55 else rng.choice(kinds)
        detail = {"action": "step %d" % n} if kind == "autopilot_action" else {"note": kind}
        out.append({"poll_unix": _r(UNIX0 + 300 + n * 25.0), "date": gamehour.text(h), "detail": detail,
                    "game_hour": h, "kind": kind, "seq": n + 1, "urgent": False})
    return out


def game_actions(rng):
    out = []
    for n in range(EVENT_ROWS):
        status = "Dispatching" if n % 2 == 0 else rng.choice(("Verified", "Verified", "Verified", "NotApplied"))
        rec = {"version": 1, "id": "plan-%d" % (n // 2), "action": {"kind": "synthetic_action", "n": n // 2},
               "status": status, "detail": None if status == "Dispatching" else {"n": n // 2},
               "unix_ms": int((UNIX0 + 200 + n * 30.0) * 1000)}
        if n == 0:
            rec["epoch"] = {"game": {"pid": GAME_PID, "start_ticks": "%.6f" % (UNIX0 + 100)},
                            "campaign": CAMPAIGN, "player": TAG}
        out.append(rec)
    return out


def issues(rng):
    h0, h1 = gamehour.hour("1939.05.09.03"), gamehour.hour("1939.05.28.08")
    events = ("open", "acted", "lane_answer", "resolved", "overdue", "escalated", "repeated")
    return [{"t": _r(UNIX0 + 400 + n * 10.0, 1), "date": _date_at(h0, h1, n), "event": rng.choice(events),
             "id": "I%04d" % (n // 3 + 1), "key": "synthetic_issue_%d" % (n % 7), "class": "economic",
             "severity": rng.choice(("low", "medium")), "text": "synthetic issue %d" % n, "lane": "economy",
             "numbers": {"n": n}} for n in range(EVENT_ROWS)]


def escalations(rng):
    h0, h1 = gamehour.hour("1939.05.18.07"), gamehour.hour("1939.10.15.03")
    out = []
    for n in range(EVENT_ROWS):
        rec = {"date": _date_at(h0, h1, n), "id": "I%04d" % (n + 1), "key": "synthetic_issue_%d" % (n % 7),
               "tier": 1 if rng.random() < 0.75 else 2, "why": "open past its deadline"}
        if n % 6 == 5:
            rec["bundled_into"] = "I%04d" % n
        else:
            chars = rng.randint(500, 2500)
            rec.update(packet_chars=chars, packet_tokens_est=chars // 4, lessons=["synthetic_lesson"],
                       delivered="player wake")
        out.append(rec)
    return out


def issue_outcomes(rng):
    h0, h1 = gamehour.hour("1939.05.09.03"), gamehour.hour("1939.07.06.10")
    return [{"hour": h0 + (h1 - h0) * n // EVENT_ROWS, "id": "I%04d" % (n + 1), "lane": "economy",
             "outcome": rng.choice(("cannot", "cannot", "waiting", "acted", "refused")),
             "reason": "synthetic outcome %d" % n} for n in range(EVENT_ROWS)]


def _dump(obj):
    return json.dumps(obj, separators=(",", ":"), ensure_ascii=False, sort_keys=True)


def files():
    """{relative path: text} of the whole fixture."""
    rng = random.Random(20261209)
    clock = clock_rows(rng)
    out = {"clock.jsonl": "".join(_dump(r) + "\n" for r in clock)}
    utcs = (UNIX0 + 200.0, clock[239]["unix"] + 0.4, clock[-1]["unix"] + 50.0)
    for i, date in enumerate(SNAPSHOTS):
        out["state/%s.json" % date] = _dump(snapshot(rng, i, date, _r(utcs[i], 1))) + "\n"
    out["calls.jsonl"] = "".join(_dump(body(rng, n, clock)) + "\n" for n in range(len(BODIES)))
    for name, fn in (("decisions.jsonl", decisions), ("game-actions.jsonl", game_actions),
                     ("issues.jsonl", issues), ("escalations.jsonl", escalations),
                     ("issue_outcomes.jsonl", issue_outcomes)):
        out[name] = "".join(_dump(r) + "\n" for r in fn(rng))
    out["session.json"] = _dump({
        "game": {"pid": GAME_PID, "start_ticks": "%.6f" % (UNIX0 + 100)},
        "supervisor": {"pid": SUPERVISOR_PID, "start_ticks": "%.6f" % (UNIX0 + 99)},
        "build_id": BUILD_ID, "sha256": hashlib.sha256(b"synthetic game executable").hexdigest()}) + "\n"
    out["run_spec.json"] = _dump({
        "tag": TAG, "start_date": "1936.1.1", "goal": "synthetic test run", "mode": "fair", "difficulty": "normal",
        "ai": "historical", "speed": 3, "horizon": "1946.1.1"}) + "\n"
    out["closed.json"] = _dump({"game_returncode": 0, "no_campaign": True}) + "\n"
    return out


def main(out_dir=OUT):
    os.makedirs(os.path.join(out_dir, "state"), exist_ok=True)
    for rel, text in sorted(files().items()):
        with open(os.path.join(out_dir, rel), "w", encoding="utf-8", newline="\n") as f:
            f.write(text)
    return out_dir


if __name__ == "__main__":
    print(main(*sys.argv[1:2]))
