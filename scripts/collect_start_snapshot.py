"""Write a lint start snapshot (scripts/hoi4facts/start_snapshot.py) from the read tools on a loaded save.

    python scripts/collect_start_snapshot.py --out snap.json --socket <run>/play.sock [--enemies FRA,ENG]
    python scripts/collect_start_snapshot.py --out snap.json --server "<native binary> --session <run>/session.json"
    python scripts/collect_start_snapshot.py --out snap.json --from-calls <run>/calls.jsonl [--before-utc T]

Live, one command: --socket asks the broker already serving the game (its play.sock; source "recorder", read-lane
tools only), or --server starts an MCP server over stdio (the native binary `hoi4-live-native --session
<run>/session.json`, default `python -m hoi4_live`; never a second server beside a running broker). Only pure
read tools are called (no lease, no input, no panel, never pauses: the reads below). --enemies names the plan's
enemies so hoi4_wars reports the divisions the map shows next to own land for those not yet at war too. No acting tool and no
test-mode tool is called; every read is of the player's own country. --from-calls builds the same snapshot from
the last successful answer of each read in a run's calls.jsonl (nothing is called).

A read that fails or is missing leaves its fields out; the snapshot's read.missing names them, and the lint keeps
those fields at the scenario start (facts.start_snapshot.from_history). The fields no tool reads today (bridge
work) are listed in start_snapshot.FIELDS with status "bridge".
"""

import argparse
import json
import os
import shlex
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

from hoi4facts import start_snapshot  # noqa: E402

# (tool, args) in call order. All are pure reads (docs/TOOL_REFERENCE.md class _read_).
READS = (
    ("hoi4_overview", {}),
    ("hoi4_economy", {}),
    ("hoi4_economy_detail", {}),
    ("hoi4_states", {"query": "{tag}"}),
    ("hoi4_production_lines", {"limit": 128}),
    ("hoi4_stockpile", {}),
    ("hoi4_template_get", {}),
    ("hoi4_army_state", {}),
    ("hoi4_armies", {"threat": False}),
    ("hoi4_air", {}),
    ("hoi4_air_regions", {}),
    ("hoi4_fleets", {}),
    ("hoi4_focus_completed", {"limit": 100}),
    ("hoi4_research", {"limit": 100}),
    ("hoi4_wars", {"enemies": "{enemies}"}),
    ("hoi4_diplomacy_state", {}),
    ("hoi4_diplomacy_countries", {"limit": 200}),
    ("hoi4_country_status", {}),
    ("hoi4_convoys", {}),
    ("hoi4_commanders", {}),
    ("hoi4_doctrines", {}),
    ("hoi4_resources", {}),
)
PAGED = {"hoi4_focus_completed": "completed", "hoi4_research": "researched"}
NEVER = ("hoi4_politics_options", "hoi4_air_wings", "hoi4_officer_corps")  # action tools: never called here


def _body(text):
    try:
        return json.loads(text)
    except (TypeError, ValueError):
        return None


# ------------------------------------------------------------------------------------------- reading
def _fill(value, tag, enemies):
    if value == "{enemies}":
        return list(enemies)
    return value.format(tag=tag) if isinstance(value, str) else value


def read_with(call, tag_hint=None, enemies=()):
    """{tool: body}, {tool: error} from READS through `call(tool, args) -> body` (raises on a tool error)."""
    out, errors = {}, {}
    tag = tag_hint
    for tool, args in READS:
        assert tool not in NEVER
        if tool == "hoi4_states" and not tag:
            tag = (out.get("hoi4_economy") or {}).get("player") or (out.get("hoi4_overview") or {}).get("player")
        a = {k: _fill(v, tag, enemies) for k, v in args.items()}
        a = {k: v for k, v in a.items() if v != []}
        try:
            body = call(tool, a)
            key = PAGED.get(tool)
            while key and isinstance(body, dict) and body.get("next_offset") is not None:
                more = call(tool, dict(a, offset=body["next_offset"]))
                if not isinstance(more, dict):
                    break
                body[key] = list(body.get(key) or []) + list(more.get(key) or [])
                body["next_offset"] = more.get("next_offset")
            out[tool] = body
        except Exception as exc:  # noqa: BLE001 - a failed read leaves its fields out
            errors[tool] = str(exc)[:300]
    return out, errors


def read_live(server, tag_hint=None, enemies=()):
    """Reads through an MCP server started here over stdio: `server` is its command, e.g. the native binary
    `hoi4-live-native --session <run>/session.json` (default `python -m hoi4_live`). Do not start a second server
    on a game a broker already serves: use --socket then."""
    from mcp_client import McpClient
    cmd = shlex.split(server) if server else None
    with McpClient(command=cmd) as c:
        c.initialize()

        def call(tool, args):
            r = c.call(tool, args)
            text = "".join(x.get("text", "") for x in r.get("content") or [] if isinstance(x, dict))
            if r.get("isError"):
                raise RuntimeError(text[:300])
            return _body(text)

        return read_with(call, tag_hint, enemies)


def socket_call(path, timeout=120.0):
    """call(tool, args) through a running broker's Unix socket (one JSON line each way: {tool, args, source} ->
    {isError, body}). The source is "recorder": the broker answers read-lane tools only, refuses any leased tool
    and does not log the calls as the player's."""
    import socket as _socket
    import time as _time

    def call(tool, args):
        s = _socket.socket(_socket.AF_UNIX, _socket.SOCK_STREAM)
        s.settimeout(timeout)
        try:
            s.connect(path)
            now = _time.time()
            s.sendall((json.dumps({"tool": tool, "args": args, "source": "recorder", "t_cli": now,
                                   "t_send": now}) + "\n").encode())
            line = s.makefile(encoding="utf-8").readline()
        finally:
            s.close()
        r = json.loads(line)
        body = r.get("body")
        if isinstance(body, str):
            body = _body(body) if body.strip()[:1] in ("{", "[") else body
        if r.get("isError"):
            raise RuntimeError(json.dumps(body)[:300])
        return body

    return call


def read_calls(path, before_utc=None, tag=None):
    """{tool: body}: the last successful answer of each read in a calls.jsonl (and its utc)."""
    out, when = {}, {}
    with open(path, encoding="utf-8") as fh:
        for line in fh:
            try:
                r = json.loads(line)
            except ValueError:
                continue
            tool = r.get("tool")
            if tool not in dict(READS) or r.get("isError"):
                continue
            if before_utc is not None and (r.get("utc") or 0) > before_utc:
                continue
            args = r.get("args") or {}
            if tool == "hoi4_states" and not (isinstance(args.get("query"), str) and len(args["query"]) == 3):
                continue
            if tool == "hoi4_template_get" and args.get("template"):
                continue  # one template only: not the full list
            body = r.get("body")
            body = _body(body) if isinstance(body, str) else body
            if isinstance(body, dict):
                out[tool], when[tool] = body, r.get("utc")
    return out, when


# ------------------------------------------------------------------------------------------- building
def _date(ov):
    d = (ov or {}).get("date") or {}
    if isinstance(d, dict) and all(isinstance(d.get(k), int) for k in ("year", "month", "day")):
        return f"{d['year']}.{d['month']}.{d['day']}"
    return None


def build(reads, tag=None):
    """The snapshot dict from {tool: body}. read.sources names the tool of each field, read.missing the fields
    left out."""
    ov = reads.get("hoi4_overview") or {}
    eco = reads.get("hoi4_economy") or {}
    tag = tag or ov.get("player") or eco.get("player")
    snap = {"format": start_snapshot.FORMAT, "version": start_snapshot.VERSION, "tag": tag, "date": _date(ov)}
    src = {}

    def took(field, tool):
        src[field] = tool

    if ov.get("date"):
        took("date", "hoi4_overview")

    # factories
    st = reads.get("hoi4_states") or {}
    fac = {}
    counts = eco.get("factory_trigger_count") or {}
    for k in ("military", "civilian", "naval"):
        if isinstance(counts.get(k), int):
            fac[k] = counts[k]
    by_state, states = {}, {}
    for s in st.get("states") or []:
        sid = s.get("state_id")
        if sid is None:
            continue
        f = s.get("factories") or {}
        row = {k: v for k, v in (s.get("buildings") or {}).items() if isinstance(v, (int, float))}
        row.update({"arms_factory": f.get("military", 0), "industrial_complex": f.get("civilian", 0),
                    "dockyard": f.get("naval", 0)})
        by_state[str(sid)] = row
        states[str(sid)] = {"owner": s.get("owner"), "controller": s.get("controller")}
    if by_state:
        fac["by_state"] = by_state
    if fac:
        snap["factories"] = fac
        took("factories", "hoi4_economy + hoi4_states")
    if states:
        snap["states"] = states
        took("states", "hoi4_states")

    # production lines
    pl = reads.get("hoi4_production_lines") or {}
    lines = []
    for ln in pl.get("lines") or []:
        eq = ln.get("equipment_id")
        if not eq:
            continue
        fc = ln.get("factory_counters") or {}
        out = ln.get("output") or {}
        lines.append({"equipment": eq, "kind": ln.get("line_kind"),
                      "factories": fc.get("active_factories_raw_signed", fc.get("requested_factories_raw_signed")),
                      "requested": fc.get("requested_factories_raw_signed"),
                      "efficiency": out.get("efficiency"), "progress": out.get("progress"),
                      "amount": out.get("units_left")})
    if pl.get("lines") is not None:
        snap["production_lines"] = lines
        took("production_lines", "hoi4_production_lines")

    # stockpile
    sp = reads.get("hoi4_stockpile") or {}
    if sp.get("equipment") is not None:
        stock = {}
        for e in sp.get("equipment") or []:
            vs = e.get("variants") or []
            if vs:
                for v in vs:
                    if v.get("type"):
                        stock[v["type"]] = stock.get(v["type"], 0) + (v.get("amount") or 0)
            elif e.get("archetype"):
                stock[e["archetype"]] = stock.get(e["archetype"], 0) + (e.get("stockpile") or 0)
        snap["stockpile"] = stock
        took("stockpile", "hoi4_stockpile")

    # templates
    tg = reads.get("hoi4_template_get") or {}
    if tg.get("templates"):
        snap["templates"] = {t["template"]: {"regiments": t.get("columns") or t.get("composition") or {},
                                             "support": t.get("support") or [],
                                             "regimental_support": t.get("regimental_support") or []}
                             for t in tg["templates"] if t.get("template")}
        took("templates", "hoi4_template_get")

    # armies, groups, divisions
    ar = reads.get("hoi4_armies") or {}
    ast = reads.get("hoi4_army_state") or {}
    groups = {g.get("id"): g for g in ast.get("groups") or []}
    if ar.get("armies"):
        snap["armies"] = [{"name": a.get("army"), "army_group": a.get("army_group"), "commander": a.get("commander"),
                           "main_state": a.get("main_state"), "divisions": list(a.get("divisions") or [])}
                          for a in ar["armies"]]
        names = sorted({a.get("army_group") for a in ar["armies"] if a.get("army_group")})
        marshals = {g.get("name"): g.get("commander") for g in groups.values()}
        for c in (reads.get("hoi4_commanders") or {}).get("commanders") or []:
            at = c.get("assigned_to") or {}
            if isinstance(at, dict) and at.get("kind") == "army_group" and at.get("name"):
                marshals[at["name"]] = c.get("name")
        snap["army_groups"] = [{"name": n, "commander": marshals.get(n)} for n in names]
        took("armies", "hoi4_armies")
        took("army_groups", "hoi4_armies" + (" + hoi4_army_state" if groups else ""))
    divs = []
    pstate = {}
    if ast.get("divisions"):
        army_of = {d: a["name"] for a in snap.get("armies") or [] for d in a["divisions"]}
        for d in ast["divisions"]:
            g = groups.get(d.get("army")) or {}
            divs.append({"id": d.get("id"), "template": d.get("template"), "province": d.get("province"),
                         "state": None, "army": army_of.get(d.get("id")) or g.get("name")})
            pstate[d.get("id")] = d.get("province")
        took("divisions", "hoi4_army_state")
    elif ar.get("armies"):
        for a in ar["armies"]:
            per = []
            for sid, n in (a.get("states") or {}).items():
                per += [int(sid)] * int(n)
            for i, did in enumerate(a.get("divisions") or []):
                divs.append({"id": did, "template": None, "province": None,
                             "state": per[i] if i < len(per) else a.get("main_state"), "army": a.get("army")})
        took("divisions", "hoi4_armies (no template: hoi4_army_state was not read)")
    if divs:
        snap["divisions"] = divs

    # air
    air = reads.get("hoi4_air") or {}
    if air.get("wings") is not None:
        snap["air_wings"] = [{"name": w.get("wing"), "type": w.get("aircraft_type"), "variant": w.get("variant"),
                              "aircraft": w.get("aircraft"), "base_state": (w.get("air_base") or {}).get("state_id"),
                              "region": (w.get("region") or {}).get("id") if isinstance(w.get("region"), dict)
                              else w.get("region")}
                             for w in air["wings"]]
        took("air_wings", "hoi4_air")
    elif (reads.get("hoi4_air_regions") or {}).get("regions") is not None:
        wings = []
        for r in reads["hoi4_air_regions"]["regions"]:
            for w in r.get("wings") or []:
                wings.append({"name": w.get("wing"), "type": w.get("aircraft_type"), "aircraft": w.get("aircraft"),
                              "base_state": w.get("air_base_state"), "region": r.get("region_id")})
        snap["air_wings"] = wings
        took("air_wings", "hoi4_air_regions")

    # air base room per strategic region (capacity, aircraft stationed, free) and each wing's reinforcement rule
    if air.get("air_bases") is not None:
        room = {}
        for b in air["air_bases"]:
            rid = (b.get("region") or {}).get("id") if isinstance(b.get("region"), dict) else None
            if rid is None:
                continue
            r = room.setdefault(str(rid), {"capacity": 0, "aircraft": 0, "free": 0, "bases": 0})
            r["capacity"] += b.get("capacity") or 0
            r["aircraft"] += b.get("aircraft_stationed") or 0
            r["free"] += b.get("free") or 0
            r["bases"] += 1
        snap["air_bases_by_region"] = room
        took("air_bases_by_region", "hoi4_air")
        rules = {w.get("wing"): (w.get("reinforcement") or {}).get("rule") for w in air.get("wings") or []
                 if isinstance(w.get("reinforcement"), dict)}
        if rules and isinstance(snap.get("air_wings"), list):
            for w in snap["air_wings"]:
                w["reinforcement_rule"] = rules.get(w.get("name"))

    # experience pools and doctrines held
    dt = reads.get("hoi4_doctrines") or {}
    xp = dt.get("experience") if isinstance(dt.get("experience"), dict) else None
    if xp:
        snap["experience"] = {k: (xp.get(k) or {}).get("value") for k in ("army", "navy", "air")}
        took("experience", "hoi4_doctrines")
    if isinstance(dt.get("folders"), list):
        held = []
        for f in dt["folders"]:
            g = f.get("grand_doctrine")
            if isinstance(g, dict) and g.get("id"):
                held.append(g["id"])
            for tr in f.get("tracks") or []:
                s = tr.get("subdoctrine") if isinstance(tr, dict) else None
                if isinstance(s, dict) and s.get("id"):
                    held.append(s["id"])
        snap["doctrines"] = held
        took("doctrines", "hoi4_doctrines")

    # strategic resources per day (balance = available for production - needed by the lines)
    rr = (reads.get("hoi4_resources") or {}).get("resources")
    if isinstance(rr, dict):
        snap["resources"] = {k: {"balance": v.get("balance"), "produced": v.get("produced"),
                                 "needed": v.get("needed_by_production")} for k, v in rr.items() if isinstance(v, dict)}
        took("resources", "hoi4_resources")

    # navy
    fl = reads.get("hoi4_fleets") or {}
    if fl.get("fleets") is not None:
        fleets = []
        for f in fl["fleets"]:
            ships = {}
            for tf in f.get("task_forces") or []:
                for k, n in (tf.get("ships_by_type") or {}).items():
                    ships[k] = ships.get(k, 0) + n
            hp = f.get("home_port") or {}
            fleets.append({"name": f.get("fleet"), "port_state": hp.get("state_id"), "port_province": hp.get("province"),
                           "ships": ships})
        snap["navy"] = {"fleets": fleets}
        took("navy", "hoi4_fleets")

    # focus and research
    fc = reads.get("hoi4_focus_completed") or {}
    focus = {}
    if fc.get("completed") is not None:
        focus["completed"] = list(fc["completed"])
        took("focus.completed", "hoi4_focus_completed")
    cur = (ov.get("focus") or {}).get("key") or fc.get("active_key")
    if cur:
        focus["current"] = cur
        took("focus.current", "hoi4_overview")
    if focus:
        snap["focus"] = focus
    rs = reads.get("hoi4_research") or {}
    research = {}
    if rs.get("researched") is not None:
        research["completed"] = sorted({t.get("id") for t in rs["researched"] if isinstance(t, dict) and t.get("id")})
        took("research.completed", "hoi4_research")
    slots = ov.get("research") or rs.get("slots")
    if slots:
        research["slots"] = [s.get("researching") for s in sorted(slots, key=lambda s: s.get("slot", 0))]
        research["slot_count"] = len(slots)
        took("research.slots", "hoi4_overview")
    if research:
        snap["research"] = research

    # laws
    ed = reads.get("hoi4_economy_detail") or {}
    laws = {k: (v or {}).get("id") for k, v in (ed.get("laws") or {}).items() if isinstance(v, dict) and v.get("id")}
    if laws:
        snap["laws"] = {{"conscription": "mobilization"}.get(k, k): v for k, v in laws.items()}
        took("laws", "hoi4_economy_detail")
    if isinstance(ed.get("active_ideas"), list):
        snap["ideas"] = [i for i in ed["active_ideas"] if isinstance(i, str)]
        took("ideas", "hoi4_economy_detail")
        slots = ed.get("idea_slots")
        if isinstance(slots, dict):
            snap["advisors"] = [i for i in snap["ideas"] if isinstance(slots.get(i), dict) and slots[i].get("advisor")]
            took("advisors", "hoi4_economy_detail")
    dc = reads.get("hoi4_diplomacy_countries") or {}
    rows = [c for c in dc.get("countries") or [] if isinstance(c, dict)]
    if rows and all("capitulated" in c for c in rows) and not any(c["capitulated"] is None for c in rows):
        snap["capitulated"] = sorted(c["tag"] for c in rows if c.get("capitulated") is True and c.get("tag"))
        took("capitulated", "hoi4_diplomacy_countries")

    # wars and faction
    wr = reads.get("hoi4_wars") or {}
    dip = reads.get("hoi4_diplomacy_state") or {}
    enemies = ((wr.get("wars") or {}).get("enemies")) if isinstance(wr.get("wars"), dict) else None
    if enemies is None and isinstance(dip.get("wars"), dict):
        enemies = dip["wars"].get("enemies")
        enemies = [e.get("tag") if isinstance(e, dict) else e for e in enemies or []]
    if enemies is not None:
        snap["wars"] = [{"enemy": e} for e in enemies if e]
        took("wars", "hoi4_wars" if isinstance(wr.get("wars"), dict) else "hoi4_diplomacy_state")
    seen = {}
    for row in wr.get("enemy_held_adjacent_states") or []:
        who = row.get("controller") or row.get("owner")
        n = row.get("enemy_divisions")
        if not who or who == tag or not isinstance(n, (int, float)):
            continue
        e = seen.setdefault(who, {"divisions_seen": 0, "states": [], "seen_at": None, "source": "hoi4_wars"})
        e["divisions_seen"] += int(n)
        e["states"].append(row.get("state_id"))
        e["seen_at"] = max(filter(None, [e["seen_at"], row.get("enemy_seen_at")]), default=None)
    # F73: the intelligence ledger's own estimate per enemy at war (hoi4_wars wars[].enemy_army_estimate)
    war_rows = (wr.get("wars") or {}).get("wars") if isinstance(wr.get("wars"), dict) else None
    for row in war_rows or []:
        est = row.get("enemy_army_estimate") if isinstance(row, dict) else None
        who = ((row.get("enemy") or {}).get("tag") if isinstance(row.get("enemy"), dict) else row.get("enemy"))
        if not who or not isinstance(est, dict):
            continue
        e = seen.setdefault(who, {"divisions_seen": 0, "states": [], "seen_at": None, "source": "hoi4_wars"})
        if est.get("has_intel") and isinstance(est.get("divisions_low"), int) and isinstance(est.get("divisions_high"), int):
            e["divisions_estimate"] = [est["divisions_low"], est["divisions_high"]]
        else:
            e["divisions_estimate"] = None
        if isinstance(row.get("own_intel"), dict):
            e["intel"] = {k: row["own_intel"].get(k) for k in ("civilian", "army", "navy", "air")}
    for row in war_rows or []:
        who = ((row.get("enemy") or {}).get("tag") if isinstance(row.get("enemy"), dict) else row.get("enemy"))
        sp = row.get("enemy_surrender_progress") if isinstance(row, dict) else None
        if who and isinstance(sp, (int, float)):
            e = seen.setdefault(who, {"divisions_seen": 0, "states": [], "seen_at": None, "source": "hoi4_wars"})
            e["surrender_progress"] = sp
            e["surrender_limit"] = row.get("enemy_surrender_progress_limit")
    if wr.get("enemy_held_adjacent_states") is not None or any("divisions_estimate" in v or "surrender_progress" in v
                                                                for v in seen.values()):
        snap["enemies"] = seen
        took("enemies", "hoi4_wars" + (" (truncated: max_states)" if wr.get("enemy_held_adjacent_states_truncated")
                                       else ""))
    fac_row = (dip.get("faction") or {}) if isinstance(dip.get("faction"), dict) else {}
    if "in_faction" in fac_row:
        f = fac_row.get("faction") or {}
        snap["faction"] = {"name": f.get("name") if fac_row.get("in_faction") else None,
                           "members": [m.get("tag") if isinstance(m, dict) else m for m in f.get("members") or []]
                           if fac_row.get("in_faction") else []}
        took("faction", "hoi4_diplomacy_state")

    # numbers
    pp = (eco.get("political_power") or {}).get("exact_rational") or {}
    if pp.get("denominator"):
        snap["political_power"] = round(pp["numerator"] / pp["denominator"], 3)
        took("political_power", "hoi4_economy")
    cs = (reads.get("hoi4_country_status") or {}).get("fields") or {}
    for key in ("stability", "war_support", "manpower"):
        v = (cs.get(key) or {}).get("value")
        if isinstance(v, (int, float)):
            snap[key] = v
            took(key, "hoi4_country_status")
    fuel = (ed.get("fuel") or {}).get("stock")
    if isinstance(fuel, (int, float)):
        snap["fuel"] = fuel
        took("fuel", "hoi4_economy_detail")
    cv = (reads.get("hoi4_convoys") or {}).get("convoys") or \
        (reads.get("hoi4_country_status") or {}).get("convoys") or {}
    if isinstance(cv.get("total"), (int, float)):
        snap["convoys"] = {"total": cv["total"], "free": cv.get("free")}
        took("convoys", "hoi4_convoys")

    all_fields = [f for f in start_snapshot.FIELDS if f != "date"]
    missing = sorted(f for f in all_fields if f not in src)
    snap["read"] = {"sources": src, "missing": missing,
                    "bridge": sorted(f for f, (_, _, status) in start_snapshot.FIELDS.items() if status == "bridge")}
    return snap


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--out", required=True)
    ap.add_argument("--server", default=None, help="the MCP server command (default: python -m hoi4_live)")
    ap.add_argument("--socket", default=None, help="a running broker's Unix socket (<run>/play.sock)")
    ap.add_argument("--enemies", default="", help="comma-separated tags of the plan's enemies (hoi4_wars enemies)")
    ap.add_argument("--tag", default=None)
    ap.add_argument("--from-calls", default=None, help="build from a run's calls.jsonl instead of live reads")
    ap.add_argument("--before-utc", type=float, default=None, help="with --from-calls: only answers up to this time")
    ap.add_argument("--date", default=None,
                    help="the save's day (y.m.d) when the reads are of an earlier day (records taken before the "
                         "save was written); read.date_read keeps the day the reads give")
    ap.add_argument("--capitulated", default=None,
                    help="comma-separated tags capitulated at the save's day, from a record no tool reads (bridge); "
                         "read.sources.capitulated says so")
    args = ap.parse_args(argv)
    if args.from_calls:
        reads, when = read_calls(args.from_calls, args.before_utc, args.tag)
        errors = {}
    else:
        enemies = [t.strip() for t in args.enemies.split(",") if t.strip()]
        if args.socket:
            reads, errors = read_with(socket_call(args.socket), args.tag, enemies)
        else:
            reads, errors = read_live(args.server, args.tag, enemies)
        when = {}
    snap = build(reads, args.tag)
    snap["read"]["errors"] = errors
    if args.date:
        snap["read"]["date_read"] = snap.get("date")
        snap["date"] = args.date
        snap["read"]["sources"]["date"] = "--date (the save's day; the reads are of read.date_read)"
    if args.capitulated:
        snap["capitulated"] = [t.strip() for t in args.capitulated.split(",") if t.strip()]
        snap["read"]["sources"]["capitulated"] = "--capitulated (a record, not a tool read: bridge)"
        snap["read"]["missing"] = [m for m in snap["read"]["missing"] if m != "capitulated"]
    if when:
        snap["read"]["utc"] = when
    snap["read"]["by"] = "collect_start_snapshot.py " + ("--from-calls" if args.from_calls else
                                                         "--socket" if args.socket else "--server")
    bad = start_snapshot.problems(snap)
    with open(args.out, "w", encoding="utf-8") as fh:
        json.dump(snap, fh, indent=1, sort_keys=True)
        fh.write("\n")
    print(json.dumps({"out": args.out, "tag": snap.get("tag"), "date": snap.get("date"),
                      "fields": sorted(snap["read"]["sources"]), "missing": snap["read"]["missing"],
                      "errors": errors, "problems": bad}))
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
