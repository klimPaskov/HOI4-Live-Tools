"""A plan's start state taken from a save's readings instead of the scenario start.

The linter's world (world.py) is built from the install's history files at the plan's start date: the 1936 or
1939 bookmark plus the dated history blocks. A plan written for a loaded save (say 1 May 1940) starts from a
different country: more factories, other lines, other armies, focuses and techs done, wars already running. A
start snapshot is one JSON file holding exactly what the linter's world needs of the player's own country at the
save's day; `lint_plan --start-snapshot <file>` (or `_validator.start_snapshot` in the plan, a path relative to
the plan file) builds the world from it. Without a snapshot nothing changes.

Format (format "hoi4-lint-start-snapshot", version 1). Every field but format, version, tag and date is optional;
a field left out keeps the scenario-start value and is listed in the lint's facts as `from_history`.

    {"format": "hoi4-lint-start-snapshot", "version": 1, "tag": "GER", "date": "1940.5.1",
     "read": {"build": "...", "taken_at": "1940.04.30.19", "by": "collector or hand", "sources": {field: tool}},
     "factories": {"military": 108, "civilian": 102, "naval": 21,
                   "by_state": {"4": {"arms_factory": 4, "industrial_complex": 6, "dockyard": 0}}},
     "production_lines": [{"equipment": "infantry_equipment_1", "factories": 26, "efficiency": 72.5,
                           "kind": "military"}],
     "stockpile": {"infantry_equipment_1": 77268},
     "templates": {"Infanterie-Division": {"regiments": {"infantry": 9}, "support": ["engineer"]}},
     "divisions": [{"id": "33:9", "template": "Infanterie-Division", "state": 51, "army": "Armee Nord"}],
     "armies": [{"name": "Armee Nord", "army_group": "Army Group 1", "commander": "...", "main_state": 51,
                 "divisions": ["33:9"]}],
     "army_groups": [{"name": "Army Group 1", "commander": "..."}],
     "air_wings": [{"name": "JG 77", "type": "small_plane_airframe_1", "aircraft": 100, "base_state": 42,
                    "region": 5}],
     "navy": {"fleets": [{"name": "...", "port_state": 6, "ships": {"ship_hull_light_1": 4}}]},
     "focus": {"completed": ["GER_..."], "current": "GER_anti_comintern_pact"},
     "research": {"completed": ["..."], "slots": ["improved_medium_tank_chassis", null], "slot_count": 5},
     "laws": {"economy": "war_economy", "trade": "limited_exports", "mobilization": "extensive_conscription"},
     "ideas": ["..."],             # every active idea (laws, advisors, spirits) when the read has them all
     "advisors": ["GER_..."],      # hired advisors and high-command seats (idea or character ids)
     "wars": [{"enemy": "FRA"}], "faction": {"name": "...", "members": ["GER", "ITA"]},
     "capitulated": ["POL"],
     "states": {"64": {"owner": "GER", "controller": "GER"}},
     "political_power": 423.5, "stability": 0.71, "war_support": 0.9, "manpower": 812000, "fuel": 30000,
     "convoys": {"total": 400, "free": 120},
     "enemies": {"FRA": {"divisions_seen": 59, "seen_at": "1940.05.01.18", "states": [28], "source": "hoi4_wars"}}}

Only the player's own country is read, plus what the player's map shows of other countries (`enemies`: the
divisions seen next to own land). In a plan from a save another country's strength is that view, never the
scenario's numbers (enemy_view; facts.enemy_strength names the source).

FIELDS maps each field to the read tool (docs/TOOL_REFERENCE.md) that supplies it today, or to "bridge" when no
tool reads it. scripts/collect_start_snapshot.py runs those reads in one read-only window and writes the file.
"""

import copy
import hashlib
import json
import os

FORMAT = "hoi4-lint-start-snapshot"
VERSION = 1

# field -> (tool, what of its answer, status). status: "read" (a pure read tool supplies it), "action" (a tool that
# opens a panel and closes it again, changing nothing), "partial" (part of the field), "bridge" (no tool reads it).
FIELDS = {
    "date": ("hoi4_overview", "date.text", "read"),
    "factories": ("hoi4_states", "query <TAG>: states[].factories (military, civilian, naval) per state; "
                  "hoi4_economy factory_trigger_count for the totals", "read"),
    "production_lines": ("hoi4_production_lines", "lines[]: equipment_id, factory_counters.active_factories_raw_"
                         "signed, output.efficiency, line_kind", "read"),
    "stockpile": ("hoi4_stockpile", "equipment[].variants[]: type and amount", "read"),
    "templates": ("hoi4_template_get", "per template the regiment columns and support companies", "read"),
    "divisions": ("hoi4_army_state", "divisions[]: id, army, province, template (needs the in-process module); "
                  "without it hoi4_armies gives ids and states but no template", "read"),
    "armies": ("hoi4_armies", "armies[]: army, army_group, commander, main_state, divisions", "read"),
    "army_groups": ("hoi4_armies", "armies[].army_group, with the marshal from hoi4_commanders (rank, assigned_to)",
                    "read"),
    "air_wings": ("hoi4_air", "wings: aircraft type, aircraft count, air base state, region "
                  "(hoi4_air_regions groups the same by region)", "read"),
    "navy": ("hoi4_fleets", "fleets and task forces: port state, ship count by type", "read"),
    "focus.completed": ("hoi4_focus_completed", "completed focus ids (preview: verified on Linux; on macOS "
                        "live-check before a run relies on it)", "partial"),
    "focus.current": ("hoi4_overview", "focus.key", "read"),
    "research.completed": ("hoi4_research", "completed technology ids", "read"),
    "research.slots": ("hoi4_overview", "research[]: slot and researching", "read"),
    "laws": ("hoi4_economy_detail", "economy, trade and conscription law ids", "read"),
    "ideas": ("hoi4_economy_detail", "active_ideas: every active idea id (laws, national spirits, advisor tokens)",
              "read"),
    "advisors": ("hoi4_economy_detail", "active_ideas with idea_slots: the ideas whose slot row has advisor true "
                 "(advisors and high-command seats, slot and character named); hoi4_politics_options shows the windows",
                 "read"),
    "wars": ("hoi4_wars", "wars.enemies (hoi4_diplomacy_state wars as well)", "read"),
    "faction": ("hoi4_diplomacy_state", "faction name and members", "read"),
    "capitulated": ("hoi4_diplomacy_countries", "countries[].capitulated: the game's own flag per country",
                    "read"),
    "experience": ("hoi4_doctrines", "experience.{army, navy, air}.value: the experience pools", "read"),
    "doctrines": ("hoi4_doctrines", "folders[].grand_doctrine.id and tracks[].subdoctrine.id: every doctrine held",
                  "read"),
    "resources": ("hoi4_resources", "resources.<name>.{balance, produced, needed_by_production} per day", "read"),
    "air_bases_by_region": ("hoi4_air", "air_bases[] summed by region: capacity, aircraft stationed, free room",
                            "read"),
    "states": ("hoi4_states", "query <TAG>: owner and controller of every own state", "read"),
    "political_power": ("hoi4_economy", "political_power.exact_rational", "read"),
    "stability": ("hoi4_country_status", "stability (UI-rounded, validated:false)", "partial"),
    "war_support": ("hoi4_country_status", "war_support (UI-rounded, validated:false)", "partial"),
    "manpower": ("hoi4_country_status", "manpower (free, UI-rounded)", "partial"),
    "fuel": ("hoi4_economy_detail", "fuel stock", "read"),
    "convoys": ("hoi4_convoys", "total, in_use, free", "read"),
    "enemies": ("hoi4_wars", "enemy_held_adjacent_states[].enemy_divisions by controller: the divisions of another "
                "country the player's map shows (ENEMY_READS); its whole army and its planes and ships: no pure "
                "read (ENEMY_MISSING)", "partial"),
}

FACT_SRC = "start_snapshot"


def load(path):
    """The snapshot dict of a file; ValueError on a file that is not a snapshot."""
    with open(path, encoding="utf-8") as fh:
        snap = json.load(fh)
    bad = problems(snap)
    if bad:
        raise ValueError(f"{path}: not a usable start snapshot: " + "; ".join(bad))
    return snap


def problems(snap):
    """What makes a dict unusable as a snapshot ([] when usable)."""
    if not isinstance(snap, dict):
        return ["not a JSON object"]
    out = []
    if snap.get("format") != FORMAT:
        out.append(f"format is {snap.get('format')!r}, not {FORMAT!r}")
    if snap.get("version") != VERSION:
        out.append(f"version is {snap.get('version')!r}, not {VERSION}")
    if not (isinstance(snap.get("tag"), str) and len(snap["tag"]) == 3):
        out.append("tag missing")
    d = snap.get("date")
    if not (isinstance(d, str) and len(d.split(".")) >= 3 and all(p.isdigit() for p in d.split(".")[:3])):
        out.append("date missing (y.m.d)")
    for key, kind in (("factories", dict), ("production_lines", list), ("stockpile", dict), ("templates", dict),
                      ("divisions", list), ("armies", list), ("army_groups", list), ("air_wings", list),
                      ("navy", dict), ("focus", dict), ("research", dict), ("laws", dict), ("ideas", list),
                      ("advisors", list), ("wars", list), ("faction", dict), ("capitulated", list),
                      ("states", dict), ("convoys", dict), ("enemies", dict), ("experience", dict),
                      ("doctrines", list), ("resources", dict), ("air_bases_by_region", dict)):
        if key in snap and snap[key] is not None and not isinstance(snap[key], kind):
            out.append(f"{key} must be a {kind.__name__}")
    return out


def digest(snap):
    return hashlib.sha256(json.dumps(snap, sort_keys=True, default=str).encode()).hexdigest()[:16]


def date_of(snap):
    y, m, d = (int(x) for x in snap["date"].split(".")[:3])
    return f"{y}.{m}.{d}"


def has(snap, key):
    if key == "divisions":
        return typed_divisions(snap)
    return isinstance(snap, dict) and snap.get(key) not in (None, [], {})


def typed_divisions(snap):
    """True when the snapshot's divisions carry their templates (hoi4_army_state). Divisions read without a
    template (hoi4_armies alone) cannot stand in for the start OOB: the lint keeps the scenario's."""
    divs = snap.get("divisions") if isinstance(snap, dict) else None
    return bool(divs) and all(isinstance(d, dict) and d.get("template") for d in divs)


def provided(snap):
    """The top-level fields the snapshot fills, and the ones the world keeps from the scenario start."""
    keys = [k for k in FIELDS if "." not in k] + ["focus", "research"]
    filled = sorted(k for k in set(keys) if has(snap, k))
    return filled, sorted(k for k in set(keys) - set(filled) if k != "date")


def merge_meta(meta, snap):
    """The plan's _validator with the snapshot's start: date, completed focuses and techs."""
    meta["start_date"] = date_of(snap)
    focus = snap.get("focus") or {}
    if isinstance(focus.get("completed"), list):
        meta["completed_focuses"] = [f for f in focus["completed"] if isinstance(f, str)]
    research = snap.get("research") or {}
    if isinstance(research.get("completed"), list):
        meta["completed_techs"] = [t for t in research["completed"] if isinstance(t, str)]
    meta["_snapshot"] = snap
    meta["_snapshot_digest"] = digest(snap)
    return meta


def _fact(v, field, **kw):
    out = {"v": v, "src": f"{FACT_SRC}:{field}", "mod": None}
    out.update(kw)
    return out


def _int_keys(d):
    out = {}
    for k, v in (d or {}).items():
        try:
            out[int(k)] = v
        except (TypeError, ValueError):
            continue
    return out


# ---------------------------------------------------------------------------------------------- the world
def apply(world, snap):
    """Seed `world`'s caches with the snapshot: country, oob, start production, states, wars, relations."""
    tag = snap["tag"]
    _country(world, tag, snap)
    _oob(world, tag, snap)
    world._cache["derive:startproduction:" + tag] = _production(snap) if has(snap, "production_lines") else \
        _history_production(world, tag)
    if has(snap, "factories") or has(snap, "states"):
        world._cache["states"] = _states(world, tag, snap)
    if "wars" in snap or "capitulated" in snap:
        _wars(world, tag, snap)
    if "faction" in snap:
        _relations(world, tag, snap)
    world.snapshot = snap
    return world


def _history_production(world, tag):
    from . import derive
    world._cache.pop("derive:startproduction:" + tag, None)
    return derive.start_production(world, tag)


def _country(world, tag, snap):
    c = copy.deepcopy(world._country(tag))
    laws = {v for v in (snap.get("laws") or {}).values() if isinstance(v, str)}
    if isinstance(snap.get("ideas"), list):
        c["ideas"] = [_fact(i, "ideas") for i in snap["ideas"] if isinstance(i, str)]
    elif laws or has(snap, "advisors"):
        law_ids = {iid for iid, row in world.ideas().items() if row.get("law")}
        cats = {world.ideas()[i]["category"] for i in laws if i in world.ideas()}
        kept = [f for f in c["ideas"] if not (f.get("v") in law_ids and world.ideas()[f["v"]]["category"] in cats)]
        names = {f.get("v") for f in kept}
        kept += [_fact(i, "laws") for i in sorted(laws) if i not in names]
        names |= laws
        kept += [_fact(i, "advisors") for i in snap.get("advisors") or [] if isinstance(i, str) and i not in names]
        c["ideas"] = kept
    focus = snap.get("focus") or {}
    if isinstance(focus.get("completed"), list):
        c["completed_focuses"] = [_fact(f, "focus.completed") for f in focus["completed"] if isinstance(f, str)]
    research = snap.get("research") or {}
    if isinstance(research.get("completed"), list):
        c["techs"] = sorted({t for t in research["completed"] if isinstance(t, str)})
    if isinstance(research.get("slot_count"), int):
        c["research_slots"] = _fact(research["slot_count"], "research.slot_count")
    elif isinstance(research.get("slots"), list) and research["slots"]:
        c["research_slots"] = _fact(len(research["slots"]), "research.slots")
    for key in ("political_power", "stability", "war_support"):
        if isinstance(snap.get(key), (int, float)):
            c[key] = _fact(snap[key], key)
    conv = snap.get("convoys") or {}
    if isinstance(conv.get("total"), (int, float)):
        c["convoys"] = _fact(conv["total"], "convoys.total")
    if "stockpile" in snap and isinstance(snap["stockpile"], dict):
        c["stockpile"] = [_fact(k, "stockpile", amount=v) for k, v in sorted(snap["stockpile"].items())
                          if isinstance(v, (int, float))]
    if "wars" in snap:
        c["wars"] = [_fact(w.get("enemy"), "wars", type=w.get("type"), attacker=tag)
                     for w in snap.get("wars") or [] if isinstance(w, dict) and w.get("enemy")]
    recruited = {f.get("v") for f in c["characters"]}
    for name in snap.get("advisors") or []:
        if isinstance(name, str) and name not in recruited:
            c["characters"].append(_fact(name, "advisors"))
    world._cache["country:" + tag] = c


def _oob(world, tag, snap):
    if not any(has(snap, k) for k in ("templates", "divisions", "air_wings", "navy", "production_lines")):
        return
    base = copy.deepcopy(world._oob(tag))
    out = {"files": [{"name": "start_snapshot", "kind": "start_snapshot", "src": f"{FACT_SRC}"}],
           "templates": base["templates"], "divisions": base["divisions"], "air": base["air"],
           "fleets": base["fleets"], "production": base["production"]}
    both = has(snap, "templates") and has(snap, "divisions")
    if both:
        out["templates"] = {}
        for name, t in snap["templates"].items():
            t = t if isinstance(t, dict) else {}
            regs = t.get("regiments") or {}
            if isinstance(regs, list):  # columns [[unit, ...], ...] as hoi4_template_get gives them
                flat = {}
                for col in regs:
                    for u in col if isinstance(col, list) else [col]:
                        if u:
                            flat[u] = flat.get(u, 0) + 1
                regs = flat
            out["templates"][name] = {"name": name, "regiments": dict(regs),
                                      "support": list(t.get("support") or []),
                                      "regimental_support": [x for x in t.get("regimental_support") or [] if x],
                                      "division_cap": None, "src": f"{FACT_SRC}:templates"}
    if both:
        pstate = world.province_state() or {}
        out["divisions"] = [{"template": d.get("template"), "location": d.get("province"),
                             "state": d.get("state") if d.get("state") is not None else pstate.get(d.get("province")),
                             "id": d.get("id"), "army": d.get("army"),
                             "src": f"{FACT_SRC}:divisions", "start_equipment_factor": d.get("fill", 1.0),
                             "force_equipment": {}}
                            for d in snap["divisions"] if isinstance(d, dict)]
    if has(snap, "air_wings"):
        out["air"] = [{"state": a.get("base_state"), "type": a.get("type"), "amount": a.get("aircraft"),
                       "version": a.get("variant"), "name": a.get("name"), "region": a.get("region"),
                       "src": f"{FACT_SRC}:air_wings"}
                      for a in snap["air_wings"] if isinstance(a, dict)]
    if "navy" in snap and isinstance(snap["navy"], dict):
        out["fleets"] = [{"name": f.get("name"), "base": f.get("port_province"), "state": f.get("port_state"),
                          "ships": _hulls(world, f.get("ships") or {}), "roles": dict(f.get("ships") or {}),
                          "versions": [], "units": [],
                          "src": f"{FACT_SRC}:navy"}
                         for f in snap["navy"].get("fleets") or [] if isinstance(f, dict)]
    if has(snap, "production_lines"):
        out["production"] = _production(snap)
    world._cache["oob:" + tag] = out


HEAVY_ROLES = {"battleship": "ship_hull_heavy", "battle_cruiser": "ship_hull_heavy", "battlecruiser": "ship_hull_heavy",
               "super_heavy_battleship": "ship_hull_super_heavy"}


def _hulls(world, ships):
    """{hull: n} of a fleet read by role (hoi4_fleets: destroyer, submarine, ...): each role's hull is the equipment
    its common/units ship unit needs (destroyer -> ship_hull_light); a key that is already a hull stays."""
    from . import derive
    units = derive.unit_types(world.game)
    out = {}
    for role, n in ships.items():
        if not isinstance(n, (int, float)):
            continue
        need = list(((units.get(role) or {}).get("need") or {}).keys())
        hull = need[0] if need else HEAVY_ROLES.get(role, role)
        out[hull] = out.get(hull, 0) + int(n)
    return out


def _production(snap):
    out = []
    for r in snap.get("production_lines") or []:
        if not isinstance(r, dict) or not r.get("equipment"):
            continue
        out.append({"type": r["equipment"], "version": r.get("variant"), "factories": r.get("factories"),
                    "progress": r.get("progress"), "amount": r.get("amount"),
                    "efficiency": r.get("efficiency"), "kind": r.get("kind"),
                    "src": f"{FACT_SRC}:production_lines"})
    return out


FACTORY_KEYS = {"military": "arms_factory", "civilian": "industrial_complex", "naval": "dockyard"}


def _states(world, tag, snap):
    base = copy.deepcopy(world._states())
    btypes = world.building_types()
    rows = _int_keys(snap.get("states"))
    fac = snap.get("factories") or {}
    by_state = _int_keys(fac.get("by_state"))
    if rows:
        listed = set(rows)
        for sid, r in base.items():
            if sid not in listed and (r["owner"] == tag or r["controller"] == tag):
                # a state the scenario gave the tag that the save's own-state read does not list: not ours now
                r["owner"] = None if r["owner"] == tag else r["owner"]
                r["controller"] = None if r["controller"] == tag else r["controller"]
        for sid, s in rows.items():
            if sid in base and isinstance(s, dict):
                base[sid]["owner"] = s.get("owner", base[sid]["owner"])
                base[sid]["controller"] = s.get("controller", s.get("owner", base[sid]["controller"]))
    for sid, b in by_state.items():
        if sid not in base or not isinstance(b, dict):
            continue
        for k, v in b.items():
            key = FACTORY_KEYS.get(k, k)
            if isinstance(v, (int, float)):
                base[sid]["buildings"][key] = v
    if not by_state:  # totals only: the difference goes to the capital, so the sums are the save's
        own = [sid for sid, r in base.items() if r["owner"] == tag]
        cap = (world.country(tag).get("capital") or {}).get("v")
        cap = cap if cap in base else (own[0] if own else None)
        for k, key in FACTORY_KEYS.items():
            if cap is not None and isinstance(fac.get(k), (int, float)):
                have = sum(base[s]["buildings"].get(key, 0) for s in own)
                base[cap]["buildings"][key] = base[cap]["buildings"].get(key, 0) + fac[k] - have
    for r in base.values():
        used = sum(n for b, n in r["buildings"].items() if btypes.get(b, {}).get("shares_slots"))
        r["used_slots"] = used
        r["free_slots"] = (r["slots"] - used) if r["slots"] is not None else None
    return base


def _wars(world, tag, snap):
    world._cache.pop("wars", None)
    rows = [w for w in world.wars() if tag not in (w.get("attacker"), w.get("target"))]
    gone = set(capitulated(snap))
    rows += [{"attacker": tag, "target": w["enemy"], "type": w.get("type"), "src": f"{FACT_SRC}:wars", "mod": None}
             for w in snap.get("wars") or [] if isinstance(w, dict) and isinstance(w.get("enemy"), str)
             and w["enemy"] not in gone]
    world._cache["wars"] = rows


def _relations(world, tag, snap):
    world._cache.pop("relations", None)
    rel = world.relations()
    rel["factions"] = [set(f) - {tag} for f in rel["factions"]]
    rel["factions"] = [f for f in rel["factions"] if len(f) > 1]
    members = {m for m in (snap.get("faction") or {}).get("members") or [] if isinstance(m, str)}
    if members - {tag}:
        rel["factions"].append(members | {tag})
    world._cache["relations"] = rel


# ---------------------------------------------------------------------------------------------- the lint
def owners(game, ctx, start, snap):
    """{state: owner} at the start: the scenario's, with the snapshot's own states over it."""
    out = dict(game.state_owners(ctx, start))
    rows = _int_keys(snap.get("states"))
    if not rows:
        return out
    tag = snap["tag"]
    for sid, o in list(out.items()):
        if o == tag and sid not in rows:
            out[sid] = None
    for sid, s in rows.items():
        if isinstance(s, dict) and s.get("owner"):
            out[sid] = s["owner"]
    return out


def control_provinces(game, ctx, start, snap):
    """Provinces the tag controls at the start: every province of the snapshot's states it controls, or None
    when the snapshot has no states (the caller keeps the scenario's)."""
    rows = _int_keys(snap.get("states"))
    if not rows:
        return None
    tag = snap["tag"]
    st = game.states()
    out = set()
    for sid, s in rows.items():
        if isinstance(s, dict) and s.get("controller", s.get("owner")) == tag:
            out.update(st.get(sid, {}).get("provinces", []))
    return out


def oob_rows(snap):
    """{"templates": set(names), "divisions": [{"template", "location", "state"}]} as Game.oob gives a start OOB,
    or None when the snapshot has neither templates nor divisions."""
    if not (has(snap, "templates") and has(snap, "divisions")):
        return None
    divs = [{"template": d.get("template"), "location": d.get("province"), "state": d.get("state")}
            for d in snap.get("divisions") or [] if isinstance(d, dict)]
    names = set((snap.get("templates") or {}).keys()) | {d["template"] for d in divs if d["template"]}
    return {"templates": names, "divisions": divs, "file": FACT_SRC}


def summary(snap):
    """facts.start_snapshot: what the lint took from the snapshot and what stayed the scenario's."""
    filled, missing = provided(snap)
    fac = snap.get("factories") or {}
    return {"tag": snap["tag"], "date": date_of(snap), "digest": digest(snap), "provided": filled,
            "from_history": missing,
            "factories": {k: fac.get(k) for k in ("military", "civilian", "naval") if k in fac},
            "limits": ["another country's strength is what the player sees (enemies: divisions next to own "
                       "land); its planes and ships are not read (facts.enemy_strength)"]
            + ([] if typed_divisions(snap) and has(snap, "templates") else
               ["the start divisions and templates are the scenario's: the snapshot has no templates or no "
                "division templates (hoi4_template_get and hoi4_army_state were not read)"])}


def resolve_path(plan_path, value):
    """A plan's _validator.start_snapshot, relative to the plan file."""
    if not isinstance(value, str) or not value:
        return None
    return value if os.path.isabs(value) else os.path.join(os.path.dirname(os.path.abspath(plan_path)), value)


# ---------------------------------------------------------------------------------------------- the game
START_KEYS = ("statefacts:", "derive:statebuildings:", "derive:histfx:", "lint:", "validate:world:", "start:")


class SnapshotGame:
    """A Game whose start (state owners, controllers and buildings at the snapshot's date) is the snapshot's.

    Everything else is the wrapped Game's: its parsed files, map and caches are shared; a cache entry that depends
    on the start (its key holds the start date or one of START_KEYS) is kept here, so a lint with a snapshot never
    leaks its start into a lint without one on the same Game."""

    def __init__(self, game, snap):
        self._base = game
        self._snap = snap
        self._date = date_of(snap)
        self._cache = {}
        self.snapshot = snap

    def __getattr__(self, name):
        return getattr(self._base, name)

    def _own(self, name):
        return self._date in name or name.startswith(START_KEYS)

    def cached(self, name, fn):
        if not self._own(name):
            return self._base.cached(name, fn)
        if name not in self._cache:
            v = fn()
            if name.startswith("derive:statebuildings:") and name.endswith(":" + self._date):
                v = self._buildings(v)
            self._cache[name] = v
        return self._cache[name]

    def state_facts(self, ctx, start_date=None):
        base = self._base.state_facts(ctx, start_date) if start_date is not None else self._base.state_facts(ctx)
        if start_date != self._date:
            return base
        dl = sorted(ctx.dlcs) if ctx else None
        key = f"snapshot:statefacts:{ctx.tag if ctx else ''}:{dl}"
        if key not in self._cache:
            out = {sid: dict(r) for sid, r in base.items()}
            rows = _int_keys(self._snap.get("states"))
            tag = self._snap["tag"]
            if rows:
                for sid, r in out.items():
                    if sid not in rows:
                        if r.get("owner") == tag:
                            r["owner"] = None
                        if r.get("controller") == tag:
                            r["controller"] = None
                for sid, s in rows.items():
                    if sid in out and isinstance(s, dict):
                        out[sid]["owner"] = s.get("owner", out[sid]["owner"])
                        out[sid]["controller"] = s.get("controller", s.get("owner", out[sid]["controller"]))
            self._cache[key] = out
        return self._cache[key]

    def state_owners(self, ctx, start_date=None):
        return {sid: r["owner"] for sid, r in self.state_facts(ctx, start_date).items()}

    def _buildings(self, rows):
        by_state = _int_keys((self._snap.get("factories") or {}).get("by_state"))
        if not by_state:
            return rows
        out = {sid: dict(r) for sid, r in rows.items()}
        for sid, b in by_state.items():
            if isinstance(b, dict):
                row = out.setdefault(sid, {})
                for k, v in b.items():
                    if isinstance(v, (int, float)):
                        row[FACTORY_KEYS.get(k, k)] = int(v)
        return out


def capitulated(snap):
    """Countries capitulated at the snapshot's day. The lint counts them out of the start wars (they field no
    front) and as capitulated from the start day."""
    return [t for t in (snap or {}).get("capitulated") or [] if isinstance(t, str)] if isinstance(snap, dict) else []


def capitulation_days(snap, start_day, out):
    """out ({tag: day}) with the snapshot's capitulated countries at the day before the start."""
    for t in capitulated(snap):
        out[t] = min(out.get(t, start_day - 1), start_day - 1)
    return out


def factory_total(snap, kind, owned_sum):
    """The tag's factories of `kind` (military, civilian, naval) at the start: the snapshot's count (the game's
    own figure, which counts the usable share of factories in controlled states it does not own), else the sum
    over its owned states."""
    v = ((snap or {}).get("factories") or {}).get(kind) if isinstance(snap, dict) else None
    return int(v) if isinstance(v, (int, float)) and not isinstance(v, bool) else owned_sum


# ---------------------------------------------------------------------------------------------- enemy strength
# What the player sees of another country's forces, and the read that gives it (docs/TOOL_REFERENCE.md):
ENEMY_READS = {
    "divisions_seen": ("hoi4_wars", "enemy_held_adjacent_states[].enemy_divisions summed by the state's controller "
                       "(pass the plan's enemies as `enemies` for countries not yet at war): the divisions the map "
                       "shows in states next to own land (fog rule visibility.rs enemy_division_seen: low, never "
                       "high)"),
    "divisions_in_battle": ("hoi4_battles", "the other side's divisions in the player's own battles (a subset of "
                            "the divisions seen)"),
    "divisions_estimate": ("hoi4_wars", "wars[].enemy_army_estimate: the intelligence ledger's own 'Total Number of "
                           "Divisions' range [low, high] at the player's army intel (the game's function and noise; "
                           "null = NO_INTEL)"),
    "planes_seen": ("hoi4_air_region_probe", "active enemy aircraft by type in one air region's window (an action "
                    "tool: it clicks the map, needs the input lease; not in the read-only collector)"),
}
ENEMY_MISSING = ("planes and ships of another country: no pure read counts them yet (hoi4_wars own_intel gives the "
                 "player's intel levels; the air superiority row gives the enemy air power per region)")


def enemy_view(lint, tag, scenario):
    """An enemy's aggregate in a plan that starts from a save: the divisions the player sees (snapshot
    enemies[tag].divisions_seen), with the front width and tank battalions per division of the country's own
    history order of battle (the install's files, which every player has); planes and ships only when a read gives
    them, else 0 and listed as unread. Without a read nothing is counted and force.enemy_unread says so. The
    scenario's division count is never used here."""
    snap = lint.snapshot
    row = ((snap.get("enemies") or {}).get(tag) or {}) if isinstance(snap.get("enemies"), dict) else {}
    seen = row.get("divisions_seen")
    out = {"tag": tag, "divisions": 0, "width": 0.0, "tank_battalions": 0, "planes": {}, "surface": 0,
           "surface_ic": 0, "submarines": 0}
    unread = []
    est = row.get("divisions_estimate")
    if isinstance(est, list) and len(est) == 2 and all(isinstance(x, int) for x in est):
        n = max(int(seen) if isinstance(seen, (int, float)) and not isinstance(seen, bool) else 0,
                round((est[0] + est[1]) / 2))
        per = scenario["divisions"] or 0
        out["divisions"] = n
        out["width"] = round(scenario["width"] / per * n, 1) if per else 0.0
        out["tank_battalions"] = round(scenario["tank_battalions"] / per * n) if per else 0
        source = (f"the intelligence ledger's estimate {est[0]} - {est[1]} divisions (hoi4_wars; the middle used, "
                  f"never below the {seen or 0} seen)")
    elif isinstance(seen, (int, float)) and not isinstance(seen, bool):
        n = int(seen)
        per = scenario["divisions"] or 0
        out["divisions"] = n
        out["width"] = round(scenario["width"] / per * n, 1) if per else 0.0
        out["tank_battalions"] = round(scenario["tank_battalions"] / per * n) if per else 0
        source = (f"seen by the player: {n} divisions ({row.get('source') or 'hoi4_wars'}"
                  f"{', ' + str(row.get('seen_at')) if row.get('seen_at') else ''}; low, never high)")
    else:
        unread.append("divisions")
        source = "not read: no player read of its divisions in the start snapshot"
    planes = row.get("planes_seen")
    if isinstance(planes, dict):
        out["planes"] = {k: int(v) for k, v in planes.items() if isinstance(v, (int, float))}
    else:
        unread.append("planes")
    for k in ("surface", "submarines"):
        if isinstance(row.get(k), (int, float)):
            out[k] = int(row[k])
        else:
            unread.append(k)
    out["source"] = source
    lint.facts.setdefault("enemy_strength", {})[tag] = {
        "source": source, "divisions": out["divisions"], "unread": unread,
        "composition": "width and tank battalions per division from the install's history order of battle"
        if "divisions" not in unread else None,
        "missing_read": ENEMY_MISSING}
    return out


def enemy_unread(lint):
    """One warning for the enemies whose divisions, planes or ships the force rules counted as none because the
    snapshot holds no player read of them (a missing read, not a plan fault)."""
    rows = (lint.facts.get("enemy_strength") or {})
    no_div = sorted(t for t, r in rows.items() if "divisions" in (r.get("unread") or ()))
    no_air = sorted(t for t, r in rows.items() if "planes" in (r.get("unread") or ()))
    if not (no_div or no_air):
        return
    parts = []
    if no_div:
        parts.append(f"divisions of {', '.join(no_div)} (the map shows none of them next to own land, or the "
                     "snapshot was collected without --enemies)")
    if no_air:
        parts.append(f"planes and ships of {', '.join(no_air)} (no pure read: {ENEMY_MISSING})")
    lint.add("warning", "force.enemy_unread", "_validator.start_snapshot",
             "the plan starts from a save, so another country's strength is only what the player sees; the force "
             "rules counted none for: " + "; ".join(parts) + ". The rules on those numbers (breakthrough, decisive, "
             "air, sea) are silent there, not passed")
