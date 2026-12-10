"""Read-only extraction of the T8 slice from live1206b (writes only the fixture)."""
import glob, json, os, sys
RUN, OUT = sys.argv[1], sys.argv[2]
CODES = ("threatened_state_undefended", "own_state_enemy_held")
snaps = []
for p in sorted(glob.glob(os.path.join(RUN, "state", "*.json"))):
    s = json.load(open(p, encoding="utf-8"))
    w = s.get("wars") or {}
    snaps.append({
        "date": s.get("date"), "utc": s.get("utc"), "trigger": s.get("trigger"),
        "wars": {"at_war": w.get("at_war"), "states_controlled": w.get("states_controlled"),
                 "own_states_lost": [{"state": x.get("state"), "controller": x.get("controller")}
                                     for x in w.get("own_states_lost") or []],
                 "threatened": [{"state": t.get("state"), "defended": t.get("defended")}
                                for t in w.get("threatened") or []],
                 "borders": [{"tag": b.get("tag"), "hostile": b.get("hostile"), "their_states": b.get("their_states")}
                             for b in w.get("borders") or [] if b.get("hostile")],
                 "capitulated": w.get("capitulated"), "won": w.get("won")},
    })
KEEP = ("kind", "state_id", "states", "from_state", "from_states", "to_state", "via_state", "army", "source",
        "target", "armies", "into", "group", "province_id", "country")
acts = []
for line in open(os.path.join(RUN, "game-actions.jsonl"), encoding="utf-8"):
    r = json.loads(line)
    if r.get("status") == "Dispatching":
        continue
    a = r.get("action") or {}
    if not str(a.get("kind") or "").startswith(("army", "air")):
        continue  # the war lane's kinds: the only lane of the threatened-state class
    acts.append({"id": r.get("id"), "status": r.get("status"), "unix_ms": r.get("unix_ms"),
                 "action": {k: a[k] for k in KEEP if k in a}})
recorded = []
for line in open(os.path.join(RUN, "issues.jsonl"), encoding="utf-8"):
    r = json.loads(line)
    if str(r.get("key", "")).startswith("threatened_state_undefended:") and r["event"] in ("open", "resolved", "lesson", "recurred"):
        recorded.append({k: r.get(k) for k in ("date", "event", "id", "key", "why", "lesson", "outcome")})
json.dump({"source": ("live1206b, extracted read-only: state/*.json -> date, utc, trigger and the wars block (at_war, "
 "states_controlled, own_states_lost, threatened state/defended, hostile borders tag/their_states, capitulated, won); the test "
 "rebuilds the two state findings with findings.wars() (identical to the recorded ones in all 103 snapshots); "
 "game-actions.jsonl -> the final army*/air* rows with their target fields; issues.jsonl -> the "
 "threatened_state_undefended open/resolved/recurred/lesson rows as recorded"),
           "snapshots": snaps, "actions": acts, "recorded_issues": recorded}, open(OUT, "w", encoding="utf-8"),
          ensure_ascii=False, separators=(",", ":"))
print(len(snaps), len(acts), len(recorded), os.path.getsize(OUT))
