"""Day-one reconcile: the plan's names checked against the live game before the executor starts.

The plan is written from the game files and the strategist's dossier; the live game names some things its
own way (a template renamed by a focus, "12° Stormo" for "12 Stormo", a wing created at runtime). With
read tools only (no lease, no input) this checks, against the names the plan uses:
  * division templates  (army_layout[].templates, training template(s), templates[].base)
                        vs hoi4_division_templates
  * generals            (army_layout[].general, armies.generals, army_group[].marshal) vs hoi4_commanders
  * air wings           (air_plan[].wing: a live name, or "<variant> at <state id>", which expands to one
                        entry per matching wing) vs hoi4_air (the memory read; hoi4_air_wings opens a panel
                        and needs a lease)
  * production targets  (production[].remove / replace) vs hoi4_production_lines
  * first research block (research_path, earliest year) vs hoi4_technology_list {available: true}
A production target no live line makes but the game's own equipment files define (common/units/equipment,
read from the folder of the game the run attached to) is a later switch, not a dangling name: it is listed
under production_not_yet_available, never as unresolved (g126a stopped on day one over a dated
"replace ship_hull_submarine_2" row while ship_hull_submarine_2 stands in ship_hull_submarine.txt).
A name that differs from exactly one live name only in case, accents, punctuation or the degree sign is
patched; everything else is listed as unresolved. `run(folder, call)` writes the patched plan.json (the
original kept as plan.pre-reconcile.json) and reconcile.json. Used by the play supervisor before it switches
the executor on, and by scripts/strategist/reconcile.py.
"""
import json
import os
import re
import shutil
import unicodedata


def norm(name):
    """Case, accents, punctuation and the degree sign do not distinguish names."""
    s = unicodedata.normalize("NFKD", str(name)).replace("°", " ").replace("º", " ")
    s = "".join(c for c in s if not unicodedata.combining(c))
    return re.sub(r"[^a-z0-9]+", " ", s.casefold()).strip()


def live_names(call):
    """{kind: [names]} and info, from read tools only."""
    names, info = {}, {}
    t = call("hoi4_division_templates", {})
    names["template"] = [r.get("template") for r in t.get("templates") or [] if r.get("template")]
    c = call("hoi4_commanders", {})
    names["general"] = [r.get("name") for r in c.get("commanders") or [] if r.get("name")]
    # Wing names come from hoi4_air, the memory read: hoi4_air_wings opens the Air Forces Overview and takes
    # a lease, so the supervisor's lease-free reconcile failed on it (invalid_arguments) and checked nothing.
    # Wing names are made at runtime, so plans may also select wings as "<variant> at <state id>"
    # (the dossier knows the start OOB's variants and bases).
    air = call("hoi4_air", {})
    names["wing"] = [r.get("wing") for r in air.get("wings") or [] if r.get("wing")]
    base_state = {}
    for b in air.get("air_bases") or []:
        for name in b.get("wings") or []:
            base_state[name] = b.get("state_id")
    # (wing, variant, state, airframe type): a selector may name the variant or the airframe id
    names["wing_by_selector"] = [(r.get("wing"), r.get("variant"), base_state.get(r.get("wing")),
                                  r.get("aircraft_type"))
                                 for r in air.get("wings") or [] if r.get("wing")]
    lines = call("hoi4_production_lines", {})
    names["equipment"] = sorted({r.get("equipment_id") for r in lines.get("lines") or [] if r.get("equipment_id")})
    info["production_lines_at_start"] = [
        {"equipment": r.get("equipment_id"),
         "factories": (r.get("factory_counters") or {}).get("active_factories_raw_signed")}
        for r in lines.get("lines") or []]
    techs = call("hoi4_technology_list", {"available": True})
    names["tech_available"] = list(techs.get("technologies") or [])
    return names, info


def references(plan):
    """[(kind, path, getter, setter)] for every live-checked name in the plan."""
    refs = []

    def add(kind, container, key, path):
        value = container.get(key)
        if isinstance(value, str) and value:
            refs.append((kind, path, value, lambda new, c=container, k=key: c.__setitem__(k, new)))
        elif isinstance(value, list):
            for i, v in enumerate(value):
                if isinstance(v, str) and v:
                    refs.append((kind, "%s[%d]" % (path, i), v, lambda new, c=value, i=i: c.__setitem__(i, new)))

    for i, e in enumerate(plan.get("army_layout") or []):
        if isinstance(e, dict):
            add("template", e, "templates", "army_layout[%d].templates" % i)
            add("general", e, "general", "army_layout[%d].general" % i)
    training = plan.get("training")
    for i, e in enumerate(training if isinstance(training, list) else [training] if training else []):
        if isinstance(e, dict):
            add("template", e, "template", "training[%d].template" % i)
    for i, e in enumerate(plan.get("templates") or []):
        if isinstance(e, dict):
            add("template", e, "base", "templates[%d].base" % i)
    for i, e in enumerate(plan.get("army_group") or []):
        if isinstance(e, dict):
            add("general", e, "marshal", "army_group[%d].marshal" % i)
    armies = plan.get("armies") or {}
    if isinstance(armies, dict):
        gens = armies.get("generals")
        if isinstance(gens, list):
            add("general", armies, "generals", "armies.generals")
        elif isinstance(gens, dict):
            for k in list(gens):
                add("general", gens, k, "armies.generals.%s" % k)
    for i, e in enumerate(plan.get("air_plan") or []):
        if isinstance(e, dict):
            add("wing", e, "wing", "air_plan[%d].wing" % i)
    for i, e in enumerate(plan.get("production") or []):
        if isinstance(e, dict):
            for key in ("remove", "replace"):
                if isinstance(e.get(key), str):
                    add("equipment", e, key, "production[%d].%s" % (i, key))
    # a template the plan itself creates (templates[].name) does not exist on day one: the executor
    # makes it on its date, so a layout or training line naming it is not a dangling reference
    planned = {e.get("name") for e in plan.get("templates") or [] if isinstance(e, dict)}
    return [r for r in refs if not (r[0] == "template" and r[2] in planned)]


def first_block(plan):
    blocks = [b for b in plan.get("research_path") or [] if isinstance(b, dict) and b.get("techs")]
    if not blocks:
        return []
    year = min(int(b.get("year", 9999)) for b in blocks)
    return [t for b in blocks if int(b.get("year", 9999)) == year for t in b["techs"]]


SELECTOR = re.compile(r"^\s*(.+?)\s+at\s+(\d+)\s*$")


def expand_wing_selectors(plan, names, patched, unresolved):
    """Replace air_plan entries whose wing is "<variant or airframe> at <state>" by one entry per live wing."""
    entries = plan.get("air_plan")
    if not isinstance(entries, list):
        return
    out = []
    for i, e in enumerate(entries):
        m = SELECTOR.match(e.get("wing", "")) if isinstance(e, dict) and isinstance(e.get("wing"), str) else None
        if not m or e["wing"] in (names.get("wing") or []):
            out.append(e)
            continue
        variant, state = norm(m.group(1)), int(m.group(2))
        sel = [tuple(r) + (None,) * (4 - len(r)) for r in names.get("wing_by_selector") or []]
        hits = [w for w, v, st, t in sel
                if st == state and ((v and norm(v) == variant) or (t and norm(t) == variant))]
        if not hits:
            unresolved.append({"kind": "wing", "path": "air_plan[%d].wing" % i, "name": e["wing"],
                               "candidates": ["%s at %s" % (v, st) for _, v, st, _ in sel][:8]})
            out.append(e)
            continue
        for w in hits:
            out.append(dict(e, wing=w, selector=e["wing"]))
        patched.append({"kind": "wing", "path": "air_plan[%d].wing" % i, "from": e["wing"], "to": hits})
    plan["air_plan"] = out


def file_equipment(game_dir):
    """Every equipment key the game's files define (the keys one level inside `equipments = { }` of
    common/units/equipment/*.txt); an empty set when the folder is unknown or unreadable."""
    keys = set()
    folder = os.path.join(game_dir or "", "common", "units", "equipment")
    try:
        files = sorted(n for n in os.listdir(folder) if n.endswith(".txt"))
    except OSError:
        return keys
    for n in files:
        try:
            with open(os.path.join(folder, n), encoding="utf-8-sig", errors="replace") as f:
                text = re.sub(r"#[^\n]*", "", f.read())
        except OSError:
            continue
        depth, in_block = 0, False
        for m in re.finditer(r"([A-Za-z0-9_.:@-]+)\s*=\s*\{|\{|\}", text):
            tok = m.group(0)
            if tok == "}":
                depth -= 1
                if depth == 0:
                    in_block = False
                continue
            if m.group(1) is not None:
                if depth == 0 and m.group(1) == "equipments":
                    in_block = True
                elif depth == 1 and in_block:
                    keys.add(m.group(1))
            depth += 1
    return keys


def game_dir_of(folder):
    """The game's folder for a run: HOI4_DIR, else the folder of the executable in the run's session.json."""
    d = os.environ.get("HOI4_DIR")
    if d and os.path.isdir(os.path.join(d, "common")):
        return d
    try:
        with open(os.path.join(folder, "session.json"), encoding="utf-8") as f:
            exe = ((json.load(f) or {}).get("game") or {}).get("exe") or ""
    except (OSError, ValueError, AttributeError):
        return None
    marker = os.sep + "hoi4.app" + os.sep
    root = exe.split(marker)[0] if marker in exe else os.path.dirname(exe)
    return root if root and os.path.isdir(os.path.join(root, "common")) else None


def reconcile(plan, names):
    """(patched, unresolved, research) and patches `plan` in place."""
    patched, unresolved = [], []
    later = names.get("equipment_in_files") or set()
    research = {}
    expand_wing_selectors(plan, names, patched, unresolved)
    for kind, path, value, setter in references(plan):
        live = names.get(kind) or []
        if not live:
            continue  # the read listed none of this kind: nothing to judge the name against
        if value in live or (kind == "wing" and SELECTOR.match(value)):
            continue  # selectors were resolved (or listed) by expand_wing_selectors
        matches = [n for n in live if norm(n) == norm(value)]
        if kind == "equipment" and not matches and value in later:
            research.setdefault("production_not_yet_available", []).append(
                {"path": path, "equipment": value,
                 "why": "no line makes it on day one; the game's equipment files define it (a later switch)"})
            continue
        if len(matches) == 1:
            setter(matches[0])
            patched.append({"kind": kind, "path": path, "from": value, "to": matches[0]})
        else:
            unresolved.append({"kind": kind, "path": path, "name": value,
                               "candidates": matches or sorted(live, key=lambda n: _distance(n, value))[:5]})
    available = set(names.get("tech_available") or [])
    block = first_block(plan)
    # an empty list is a read that listed nothing, not a game where nothing is researchable
    research.update({"first_block": block, "available_now": [t for t in block if t in available],
                     "not_yet_available": [t for t in block if t not in available] if available else []})
    return patched, unresolved, research


def _distance(a, b):
    a, b = norm(a), norm(b)
    return 0 if a == b else len(set(a.split()) ^ set(b.split())) + abs(len(a) - len(b)) / 100.0



# ------------------------------------------------------------------ cut to a later start
DATE = re.compile(r"(\d{4})\.(\d{1,2})\.(\d{1,2})")


def _date(text):
    """(y, m, d) of the first date in a text ("1940.5.1", "date >= 1939.9.1"), else None."""
    m = DATE.search(str(text or ""))
    return tuple(int(x) for x in m.groups()) if m else None


def live_snapshot(call):
    """The few snapshot fields the cut needs, from pure reads: date, completed focuses and technologies, laws."""
    def paged(tool, key):
        body = call(tool, {"limit": 100}) or {}
        rows = list(body.get(key) or [])
        while body.get("next_offset") is not None:
            body = call(tool, {"limit": 100, "offset": body["next_offset"]}) or {}
            rows += list(body.get(key) or [])
        return rows
    ov = call("hoi4_overview", {}) or {}
    d = ov.get("date") or {}
    snap = {"date": "%d.%d.%d" % (d["year"], d["month"], d["day"]) if isinstance(d, dict) and d.get("year") else None,
            "focus": {"completed": paged("hoi4_focus_completed", "completed")},
            "research": {"completed": [t.get("id") if isinstance(t, dict) else t for t in paged("hoi4_research",
                                                                                             "researched")]}}
    laws = (call("hoi4_economy_detail", {}) or {}).get("laws") or {}
    snap["laws"] = {k: (v or {}).get("id") for k, v in laws.items() if isinstance(v, dict) and v.get("id")}
    return snap


def plan_start(plan, folder=None):
    spec = {}
    if folder:
        try:
            with open(os.path.join(folder, "run_spec.json"), encoding="utf-8") as f:
                spec = json.load(f)
        except (OSError, ValueError):
            spec = {}
    for text in (plan.get("start_date"), (plan.get("_meta") or {}).get("start_date"), spec.get("start_date"),
                 min((h.get("from") for h in plan.get("horizons") or [] if isinstance(h, dict) and _date(h.get("from"))),
                     key=_date, default=None)):
        if _date(text):
            return _date(text)
    return None


def _holds(cond, snap):
    """True / False for the conditions a snapshot can answer (focus_completed, tech_researched), else None."""
    kind, _, arg = str(cond).partition(":")
    if kind == "focus_completed":
        return arg in set((snap.get("focus") or {}).get("completed") or [])
    if kind == "tech_researched":
        return arg in set((snap.get("research") or {}).get("completed") or [])
    return None


def cut_to(plan, snap, game_dir=None, snapshot_ref=None):
    """Cut `plan` in place to the snapshot's date: every entry dated before it is resolved against the snapshot:
    done (the snapshot shows it happened: removed), obsolete (its date passed and it did not or cannot happen:
    removed) or carried (still to do: kept). Returns {"from", "resolved": [{path, status, why}], "counts"}."""
    at = _date(snap.get("date"))
    if not at:
        return {"error": "the snapshot has no date"}
    focus = set((snap.get("focus") or {}).get("completed") or [])
    techs = set((snap.get("research") or {}).get("completed") or [])
    laws = set((snap.get("laws") or {}).values())
    out = []

    def note(path, status, why):
        out.append({"path": path, "status": status, "why": why})

    if isinstance(plan.get("focus_path"), list):
        keep = []
        for f in plan["focus_path"]:
            if isinstance(f, str) and f in focus:
                note("focus_path[%s]" % f, "done", "completed by %s" % snap["date"])
            else:
                keep.append(f)
        plan["focus_path"] = keep
    if isinstance(plan.get("research_path"), list):
        keep = []
        for i, row in enumerate(plan["research_path"]):
            if not isinstance(row, dict) or not isinstance(row.get("techs"), list):
                keep.append(row)
                continue
            left = [t for t in row["techs"] if t not in techs]
            if not left:
                note("research_path[%d]" % i, "done", "all researched by %s" % snap["date"])
                continue
            if len(left) < len(row["techs"]):
                note("research_path[%d]" % i, "carried", "researched already: %s" % sorted(set(row["techs"]) - set(left)))
                row["techs"] = left
            keep.append(row)
        plan["research_path"] = keep
    if isinstance(plan.get("checkpoints"), list):
        keep = []
        for cp in plan["checkpoints"]:
            by = _date(cp.get("by")) if isinstance(cp, dict) else None
            if not by or by >= at:
                keep.append(cp)
                continue
            held = [_holds(c, snap) for c in cp.get("must") or []]
            if held and all(h is True for h in held):
                note("checkpoints[%s]" % cp.get("id"), "done", "its conditions hold in the snapshot")
            else:
                note("checkpoints[%s]" % cp.get("id"), "obsolete",
                     "due %s, before the start %s; the snapshot does not show it met" % (cp.get("by"), snap["date"]))
        plan["checkpoints"] = keep
    for key in ("horizons", "phases"):
        if not isinstance(plan.get(key), list):
            continue
        keep = []
        for h in plan[key]:
            end = _date(h.get("until") or h.get("exit")) if isinstance(h, dict) else None
            if end and end <= at:
                note("%s[%s]" % (key, h.get("id")), "obsolete", "ended %s, before the start %s" % (
                    h.get("until") or h.get("exit"), snap["date"]))
                continue
            beg = _date(h.get("from") or h.get("enter")) if isinstance(h, dict) else None
            if beg and beg < at:
                note("%s[%s]" % (key, h.get("id")), "carried", "running at the start %s" % snap["date"])
            keep.append(h)
        plan[key] = keep
    held = laws | set(snap.get("ideas") or []) | {a.get("idea") if isinstance(a, dict) else a
                                                   for a in snap.get("advisors") or []}
    if isinstance(plan.get("politics"), list) and held:
        keep = []
        for p in plan["politics"]:
            if isinstance(p, dict) and p.get("idea") in held:
                note("politics[%s]" % p.get("id"), "done", "%s %s held at the start" % (
                    "law" if p.get("idea") in laws else "pick", p.get("idea")))
            else:
                keep.append(p)
        plan["politics"] = keep
    _cut_sections(plan, snap, at, note, game_dir)
    if snapshot_ref:
        plan.setdefault("_validator", {})["start_snapshot"] = snapshot_ref
    counts = {}
    for r in out:
        counts[r["status"]] = counts.get(r["status"], 0) + 1
    plan["_cut"] = {"from": snap["date"], "counts": counts}
    return {"from": snap["date"], "resolved": out, "counts": counts}


def state_owners(game_dir):
    """{state id: owner tag} from the game's history/states files (the bookmark's owners); {} without the game."""
    out = {}
    folder = os.path.join(game_dir or "", "history", "states")
    try:
        names = os.listdir(folder)
    except OSError:
        return out
    for n in names:
        m = re.match(r"(\d+)", n)
        if not m:
            continue
        try:
            with open(os.path.join(folder, n), encoding="utf-8-sig", errors="replace") as f:
                text = re.sub(r"#[^\n]*", "", f.read())
        except OSError:
            continue
        o = re.search(r"\bowner\s*=\s*([A-Z][A-Z0-9]{2})", text)
        if o:
            out[int(m.group(1))] = o.group(1)
    return out


def _cut_sections(plan, snap, at, note, game_dir=None):
    """The rest of the cut (what the 1940 leg did by hand: leg_start, leg_fit, leg_weser --obsolete), from the
    snapshot: focus_when of done focuses; operations, invasions and force_design.wars whose enemies all
    capitulated; declarations on a capitulated country (obsolete) or one already at war (done); vp_targets in a
    capitulated country's states (the snapshot's owner, else the game's history owner); decision rules whose
    window closed before the start; army_layout rows of armies standing in the save (and their tasks); a
    template base the save lacks, replaced by its own template of the same name and battalions; _validator start."""
    focus = set((snap.get("focus") or {}).get("completed") or [])
    cap = set(snap.get("capitulated") or [])
    enemies = set(snap.get("enemies") or []) | {w.get("enemy") for w in snap.get("wars") or [] if isinstance(w, dict)}

    if isinstance(plan.get("focus_when"), dict):
        for k in sorted(k for k in plan["focus_when"] if k in focus):
            plan["focus_when"].pop(k)
            note("focus_when[%s]" % k, "done", "the focus is completed: its timing rule has nothing left to time")

    def all_cap(tags):
        tags = [t for t in tags or [] if t]
        return bool(tags) and set(tags) <= cap

    def sweep(rows, label, gone):
        keep = []
        for r in rows:
            why = gone(r) if isinstance(r, dict) else None
            if why:
                note("%s[%s]" % (label, r.get("id")), why[0], why[1])
            else:
                keep.append(r)
        return keep

    if isinstance(plan.get("operations"), list):
        plan["operations"] = sweep(plan["operations"], "operations", lambda o: all_cap(o.get("enemies")) and (
            "obsolete", "every enemy (%s) capitulated before the start" % ", ".join(o["enemies"])))
    if isinstance(plan.get("invasions"), list):
        def inv(i):
            tags = re.findall(r"at_war_with:([A-Z][A-Z0-9]{2})", json.dumps(i.get("execute_when") or ""))
            return all_cap(tags) and ("obsolete", "its war (%s) ended in capitulation before the start" % ", ".join(tags))
        plan["invasions"] = sweep(plan["invasions"], "invasions", inv)
    fd = plan.get("force_design")
    if isinstance(fd, dict) and isinstance(fd.get("wars"), list):
        fd["wars"] = sweep(fd["wars"], "force_design.wars", lambda w: all_cap(w.get("enemies")) and not (
            set(w["enemies"]) & enemies) and (
            "obsolete", "every enemy (%s) capitulated and left the war before the start" % ", ".join(w["enemies"])))
    goal = plan.get("goal")
    if isinstance(goal, dict) and isinstance(goal.get("capitulation"), dict) and goal["capitulation"].get("enemy") in cap:
        note("goal.capitulation", "done", "%s capitulated before the start: its VP aim is reached" %
             goal["capitulation"]["enemy"])
        goal.pop("capitulation")
    if isinstance(plan.get("diplomacy"), list):
        def dip(d):
            if d.get("action") not in ("declare", "declare_war"):
                return None
            t = d.get("target")
            if t in cap:
                return "obsolete", "%s capitulated before the start" % t
            if t in enemies:
                return "done", "at war with %s at the start" % t
            return None
        plan["diplomacy"] = sweep(plan["diplomacy"], "diplomacy", dip)
    if isinstance(plan.get("vp_targets"), list) and cap:
        owners = {}
        for sid, st in (snap.get("states") or {}).items():
            if isinstance(st, dict) and st.get("owner"):
                owners[int(sid)] = st["owner"]
        history = None

        def vp(v):
            nonlocal history
            sid = v.get("state")
            owner = owners.get(sid) if isinstance(sid, int) else None
            if owner is None and isinstance(sid, int):
                if history is None:
                    history = state_owners(game_dir)
                owner = history.get(sid)
            return owner in cap and ("obsolete", "state %s is %s's, capitulated before the start" % (sid, owner))
        plan["vp_targets"] = sweep(plan["vp_targets"], "vp_targets", vp)
    if isinstance(plan.get("decision_rules"), list):
        def closed(d):
            text = json.dumps(d.get("when") or "")
            ends = [_date(m) for m in re.findall(r'\{"not": "date >= ([0-9.]+)"\}|date < ([0-9.]+)', text) for m in m if m]
            ends = [e for e in ends if e]
            return ends and min(ends) <= at and ("obsolete", "its window closed on %s, before the start" %
                                                 ".".join(str(x) for x in min(ends)))
        plan["decision_rules"] = sweep(plan["decision_rules"], "decision_rules", closed)
    standing = {a.get("name"): a for a in snap.get("armies") or [] if isinstance(a, dict) and a.get("name")}
    if isinstance(plan.get("army_layout"), list) and standing:
        here = {e.get("name_hint") for e in plan["army_layout"] if isinstance(e, dict) and e.get("name_hint") in standing}
        plan["army_layout"] = sweep(plan["army_layout"], "army_layout", lambda e: (
            ("done", "%s stands in the save (commander %s): the formation exists by name" % (
                e["name_hint"], standing[e["name_hint"]].get("commander"))) if e.get("name_hint") in here else
            ("done", "a task of %s, which stands in the save" % e["task_of"]) if e.get("task_of") in here else None))
        for e in plan["army_layout"]:
            if isinstance(e, dict) and e.get("id") is None:
                pass
    tmpl = snap.get("templates") if isinstance(snap.get("templates"), dict) else {}
    for t in plan.get("templates") or []:
        if not isinstance(t, dict) or not t.get("base") or t["base"] in tmpl or not tmpl:
            continue
        same = tmpl.get(t.get("name"))
        if same and same.get("regiments") == t.get("regiments") and same.get("support") == t.get("support"):
            note("templates[%s]" % t.get("id"), "carried", "base %s is not in the save; its own %s has the same "
                 "battalions" % (t["base"], t["name"]))
            t["base"] = t["name"]
    v = plan.setdefault("_validator", {}) if isinstance(plan.get("_validator", {}), dict) else {}
    v["start_date"] = snap["date"]
    year = [c for c in plan.get("checkpoints") or [] if isinstance(c, dict) and _date(c.get("by"))
            and _date(c["by"])[0] == at[0]]
    if year:
        last = max(year, key=lambda c: _date(c["by"]))
        v["stop_date"] = "%d.%d.%d" % _date(last["by"])
        v["stop_date_why"] = ("the leg's last checkpoint in %d (%s); the rolling planner extends the plan past it"
                              % (at[0], last.get("id")))


def _load_snapshot(snapshot, folder):
    if isinstance(snapshot, dict):
        return snapshot
    path = snapshot or os.path.join(folder, "snapshot.json")
    try:
        with open(path, encoding="utf-8") as f:
            return json.load(f)
    except (OSError, ValueError):
        return None


def stored_reads(folder):
    """A `call(tool, args) -> body` answering from a stored snapshot's reads (folder/<tool>.json, as
    collect_start_snapshot or a seat's read run wrote them; hoi4_technology_list {available: true} is
    <tool>_available.json). A read the folder does not hold raises, as a failed live read does."""
    def call(tool, args):
        name = tool + ("_available" if tool == "hoi4_technology_list" and (args or {}).get("available") else "")
        path = os.path.join(folder, name + ".json")
        try:
            with open(path, encoding="utf-8") as f:
                d = json.load(f)
        except (OSError, ValueError) as e:
            raise RuntimeError("%s: not in the stored reads %s (%s)" % (tool, folder, e))
        if isinstance(d, dict) and "body" in d and ("isError" in d or len(d) <= 3):
            if d.get("isError"):
                raise RuntimeError("%s: the stored read is an error" % tool)
            return d["body"]
        return d
    return call


def run(folder, call, dry_run=False, snapshot=None, cut=None, names=None):
    """Reconcile RUN/plan.json against the live game through `call(tool, args) -> body` (raises on a failed
    read). Writes reconcile.json; patches plan.json unless dry_run. Returns the report.

    The cut to a later start: with `snapshot` (a path or dict; else RUN/snapshot.json when present) or, with
    cut=True and no stored snapshot, from live reads, entries dated before the snapshot's date are resolved
    (cut_to()). By default it applies only when the plan starts before the snapshot's date, has not been cut yet
    and no executor ran on it (no RUN/plan_state.json): a restart in a running campaign is never cut."""
    plan_path = os.path.join(folder, "plan.json")
    with open(plan_path, encoding="utf-8") as f:
        plan = json.load(f)
    want_cut = cut
    cut_rep = None
    fresh = not os.path.exists(os.path.join(folder, "plan_state.json")) and "_cut" not in plan
    if want_cut is not False and (want_cut or fresh):
        snap = _load_snapshot(snapshot, folder)
        if snap is None and want_cut:
            snap = live_snapshot(call)
        start = plan_start(plan, folder)
        if snap and _date(snap.get("date")) and (want_cut or (start and start < _date(snap.get("date")))):
            ref = None
            if isinstance(snapshot, str) or (snapshot is None and os.path.exists(os.path.join(folder, "snapshot.json"))):
                ref = os.path.relpath(os.path.abspath(snapshot or os.path.join(folder, "snapshot.json")), folder)
            cut_rep = cut_to(plan, snap, game_dir_of(folder), ref)
    if names is None:
        names, info = live_names(call)
    else:
        info = {}
    names["equipment_in_files"] = file_equipment(game_dir_of(folder))
    patched, unresolved, research = reconcile(plan, names)
    if (patched or (cut_rep and cut_rep.get("resolved"))) and not dry_run:
        backup = os.path.join(folder, "plan.pre-reconcile.json")
        if not os.path.exists(backup):
            shutil.copy2(plan_path, backup)
        tmp = plan_path + ".tmp"
        with open(tmp, "w", encoding="utf-8") as f:
            json.dump(plan, f, indent=1, ensure_ascii=False)
            f.write("\n")
        os.replace(tmp, plan_path)
    report = {"ok": not unresolved, "patched": patched, "unresolved": unresolved, "research": research,
              "info": info, "dry_run": dry_run, "cut": cut_rep}
    with open(os.path.join(folder, "reconcile.json"), "w", encoding="utf-8") as f:
        json.dump(report, f, indent=1, ensure_ascii=False)
    return report
