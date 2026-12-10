"""What the force can do on each offensive land war day (run by lint_quality.check): division counts and factories
are not the bar; the damage a division deals, the experience it fights with and the air over it are.

  force.firepower      the main line and armour templates on the war day have less soft attack or breakthrough
                       than the game's own AI's templates for our country on that date (baselines `templates`,
                       computed on the same technologies and equipment: the composition floor) or than the enemy's
                       main start template (its own start technologies and equipment); stats by divstats.py from
                       the game files.
  force.piercing       rifles against tanks, both ways, on the war day (NMilitary.PIERCING_THRESHOLDS and
                       PIERCING_THRESHOLD_DAMAGE_VALUES, armour and piercing weighted by ARMOR_VS_AVERAGE and
                       PEN_VS_AVERAGE, all from the loaded defines): our armour template's piercing below full damage
                       against the largest armour of the enemy's fielded start templates is an error (the spearhead
                       meets the tanks), our main line template's a warning; our armour template's armour pierced at
                       full damage by the enemy's MAIN start template is an error (the tanks lose their armour against
                       most of the enemy). The finding names the cheapest file fix to try (hoi4_sim op=division
                       versus) and facts.force.piercing carries the numbers.
  force.regular        the divisions of an operation's attack cannot be Regular on the war day: no army exercise
                       entry runs from EXERCISE_DAYS before the operation's prepare_from (the operation's prepare
                       stops exercises; a war without one: 30 days before the war day). A plan from a save with
                       fewer days than the lead: a warning when it does not exercise from its first day
                       (short_window: the divisions' level is not read, the lead cannot be had).
  force.idle_xp        army experience the plan's own spend list leaves idle on the war day above XP_IDLE (the pool
                       from calc.xp: start, the focus path's rewards, exercise days; spends in xp_budget.army order
                       once their date has come and the pool covers them).
  force.idle_pp        political power above PP_WAR_IDLE on the war day by the plan's own PP budget (facts.pp_budget).
  force.staff_domain   a high-command seat (military_staff 3-5) holds a navy or air officer on the first land war
                       day, or the army chief seat a non-army officer (traits from common/characters).
  force.cas_generation the close air support line on the war day builds an older airframe than the newest the
                       start technologies and the research path give by then.
  force.air_range      an air_plan wing staged for an operation's war is based in a state that touches neither the
                       operation's front, a formation's own states nor the enemy (the live bed: inland bases did not
                       reach the regions over the Polish border).
"""
import os

from . import derive
from . import divstats as ds
from . import force as fm

EXERCISE_DAYS = 80     # days of exercise from Trained to Regular [bed read, 1.24% of the level a day]
PREPARE_STOP_DAYS = 30  # a war without an operation: exercises stop this long before the war day [H]
XP_IDLE = 100.0        # army experience lying idle on a war day (the price of a doctrine) [H]
PP_WAR_IDLE = 250.0    # political power lying idle on a war day (two advisors) [H]
HIGH_COMMAND = (3, 4, 5)
RULES = ("force.firepower", "force.piercing", "force.regular", "force.idle_xp", "force.idle_pp", "force.staff_domain",
         "force.cas_generation", "force.air_range")


def _fmt(d):
    return derive.fmt(derive.date_of(d)) if d is not None else "undated"


def data_of(lint):
    d = getattr(lint, "_divdata", None)
    if d is None:
        d = lint._divdata = ds.Data(lint.game)
    return d


def techs_on(lint, tag, day):
    """Start technologies of the tag; for our own tag also the research path's blocks of the years before the war
    year (a block's year is when the plan starts it; the year before is a safe done date)."""
    w = lint.world
    out = set(w.country(tag)["techs"]) if w is not None else set()
    if tag == lint.tag:
        y = derive.date_of(day)[0]
        for b in lint.plan.get("research_path") or []:
            if isinstance(b, dict) and isinstance(b.get("year"), int) and b["year"] < y:
                out.update(t for t in b.get("techs") or [] if isinstance(t, str))
            elif isinstance(b, str):
                out.add(b)
    return out


def doctrines_of(lint, tag):
    w = lint.world
    if w is None:
        return []
    return [d.get("v") for d in w.country(tag)["doctrines"] if isinstance(d.get("v"), str)]


def equipment_on(lint, data, tag, techs, day):
    """{archetype: variant key or design stats}: our lines in force on the day (the newest of an archetype), else
    the newest variant the technologies enable; designs from the plan's designs[] modules, else the tag's newest
    start variant of that chassis."""
    out = {}
    lines = lint.active_lines(day) if tag == lint.tag else {}
    for eq in lines:
        arch = data.archetype(eq)
        cur = out.get(arch)
        if cur is None or (isinstance(cur, str) and data.equipment.get(eq, {}).get("year", 0)
                           > data.equipment.get(cur, {}).get("year", 0)):
            out[arch] = eq
    designs = {d.get("id"): d for d in lint.list_of("designs") if isinstance(d, dict)}
    for x in lint.list_of("production"):
        d = designs.get(x.get("design"))
        if d and isinstance(d.get("modules"), dict) and x.get("equipment") in lines:
            out[data.archetype(x["equipment"])] = data.design_stats(x["equipment"], d["modules"], d.get("upgrades"))
    w = lint.world
    variants = [v for v in (w.country(tag)["variants"] if w is not None else []) if not v.get("obsolete")]
    for arch, key in list(out.items()):
        # a chassis or airframe line without a plan design builds the country's start variant of that type
        if isinstance(key, str):
            same = [v for v in variants if v.get("type") == key and v.get("modules")]
            if same:
                v = same[-1]
                out[arch] = data.design_stats(v["type"], v.get("modules"), v.get("upgrades"))
    for arch in {data.archetype(k) for k, e in data.equipment.items() if not e.get("is_archetype")}:
        if arch in out:
            continue
        own = [v for v in variants if v.get("type") and data.archetype(v["type"]) == arch]
        if own:
            v = max(own, key=lambda v: data.equipment.get(v["type"], {}).get("year", 0))
            out[arch] = data.design_stats(v["type"], v.get("modules"), v.get("upgrades"))
            continue
        k = data.newest(arch, techs)
        if k:
            out[arch] = k
    return out


def stats(data, units, equipment, mods):
    bats = [u for u in units if u in data.units and not data.units[u]["support"]]
    sup = [u for u in units if u in data.units and data.units[u]["support"]]
    return ds.division(data, bats, sup, equipment, mods)


def enemy_main(lint, tag):
    """(name, units) of the template most of the enemy's start divisions use."""
    w = lint.world
    if w is None:
        return None, []
    oob = w.oob(tag)
    count = {}
    for d in oob.get("divisions") or []:
        count[d.get("template")] = count.get(d.get("template"), 0) + 1
    if not count:
        return None, []
    name = max(count, key=count.get)
    t = oob["templates"].get(name) or {}
    units = []
    for k, n in (t.get("regiments") or {}).items():
        units += [k] * int(n)
    return name, units + list(t.get("support") or [])


def enemy_fielded(lint, tag):
    """[(name, units, divisions)] of every template the enemy's start divisions use."""
    w = lint.world
    if w is None:
        return []
    oob = w.oob(tag)
    count = {}
    for d in oob.get("divisions") or []:
        count[d.get("template")] = count.get(d.get("template"), 0) + 1
    out = []
    for name, n in sorted(count.items(), key=lambda x: (-x[1], str(x[0]))):
        t = oob["templates"].get(name) or {}
        units = []
        for k, c in (t.get("regiments") or {}).items():
            units += [k] * int(c)
        if units:
            out.append((name, units + list(t.get("support") or []), n))
    return out


def _piercing(ctx, w, day, where, data, eq, mods, army, kinds):
    """force.piercing for one war day; returns the fact row (or None)."""
    lint, tl = ctx.lint, ctx.tl
    weights = ds.weights_of(lint.game)
    thr = derive.define_table(lint.game, "PIERCING_THRESHOLDS")
    val = derive.define_table(lint.game, "PIERCING_THRESHOLD_DAMAGE_VALUES")
    foes = [t for t in w.get("enemy_tags") or w.get("targets") or [] if isinstance(t, str)]
    if not foes:
        return None
    if not (weights and thr and val):
        lint.add("info", "force.piercing", where, "unknown_define: ARMOR_VS_AVERAGE, PEN_VS_AVERAGE or the "
                 "PIERCING_THRESHOLDS tables are missing from the loaded defines; no piercing check")
        return None
    full = val[0]
    foe = foes[0]
    et = techs_on(lint, foe, day)
    eeq = equipment_on(lint, data, foe, et, day)
    emods = ds.factors(data, et, doctrines_of(lint, foe))
    theirs = []
    for name, units, n in enemy_fielded(lint, foe):
        st = ds.division(data, [u for u in units if u in data.units and not data.units[u]["support"]],
                         [u for u in units if u in data.units and data.units[u]["support"]], eeq, emods, weights)
        if st:
            theirs.append((name, n, st))
    if not theirs:
        return None
    arm_name, arm_n, arm = max(theirs, key=lambda x: (x[2]["armor"], x[1]))
    main_name, main_n, main = theirs[0]
    row = {"war": w["id"], "date": _fmt(day), "enemy": foe,
           "enemy_armour": {"template": arm_name, "divisions": arm_n, "armor": arm["armor"]},
           "enemy_main": {"template": main_name, "divisions": main_n, "piercing": main["piercing"]}}
    for kind in ("line", "armour"):
        names = [t for t in army if kinds[t] == kind]
        if not names:
            continue
        ours_name = max(names, key=lambda t: army[t])
        units = tl.template_units(ours_name)
        ours = ds.division(data, [u for u in units if u in data.units and not data.units[u]["support"]],
                           [u for u in units if u in data.units and data.units[u]["support"]], eq, mods, weights)
        if not ours:
            continue
        ot = ds.pierce_tier(ours["piercing"], arm["armor"], thr, val)
        tt = ds.pierce_tier(main["piercing"], ours["armor"], thr, val)
        row[kind] = {"template": ours_name, "piercing": ours["piercing"], "armor": ours["armor"],
                     "our_tier": ot, "their_main_tier": tt}
        if ot < full:
            lint.add("error" if kind == "armour" else "warning", "force.piercing", where,
                     f"{w['id']} ({_fmt(day)}): our {kind} template {ours_name} pierces {ours['piercing']:g} against "
                     f"the armour {arm['armor']:g} of {foe}'s {arm_name} ({arm_n} start divisions): {ot:g} of our damage. "
                     f"Add an anti-tank company or battalion, the newer gun or a heavier tank gun; the cheapest the "
                     f"files offer: hoi4_sim {{op: division, template: ..., versus: {{country: {foe}, template: "
                     f"{arm_name}}}}}")
        if kind == "armour" and ours["armor"] > 0 and tt >= full:
            lint.add("error", "force.piercing", where,
                     f"{w['id']} ({_fmt(day)}): {foe}'s main template {main_name} ({main_n} start divisions) pierces "
                     f"{main['piercing']:g} against the armour {ours['armor']:g} of our {ours_name}: the tanks lose "
                     f"their armour against most of the enemy. Heavier hulls or armour upgrades (a design), or medium "
                     f"tanks on the line")
    return row


def check(ctx, wars, ops, ai_templates):
    lint, tl = ctx.lint, ctx.tl
    if lint.world is None or not lint.tag:
        return
    try:
        data = data_of(lint)
    except Exception as exc:  # noqa: BLE001 - advisory: no files, no stats
        lint.add("info", "force.firepower", "templates", f"no division stats: {type(exc).__name__}: {exc}")
        return
    facts, pierce = [], []
    land = [w for w in wars if ops.land_targets(w)]
    for w in land:
        day = w["start"]
        where = f"force_design ({w['id']})"
        army = ctx.army(day)
        kinds = {t: ctx.profile(t)["kind"] for t in army}
        techs = techs_on(lint, lint.tag, day)
        docs = doctrines_of(lint, lint.tag)
        mods = ds.factors(data, techs, docs)
        eq = equipment_on(lint, data, lint.tag, techs, day)
        ai = ai_templates(lint.tag, day) or {}
        row = {"war": w["id"], "date": _fmt(day)}
        foes = [t for t in w.get("enemy_tags") or w.get("targets") or [] if isinstance(t, str)]
        foe = foes[0] if foes else None
        enemy = None
        if foe:
            ename, eunits = enemy_main(lint, foe)
            if eunits:
                et = techs_on(lint, foe, day)
                enemy = dict(stats(data, eunits, equipment_on(lint, data, foe, et, day),
                                   ds.factors(data, et, doctrines_of(lint, foe))), template=ename, tag=foe)
        problems = []
        for kind in ("line", "armour"):
            names = [t for t in army if kinds[t] == kind]
            if not names:
                continue
            main = max(names, key=lambda t: army[t])
            ours = stats(data, tl.template_units(main), eq, mods)
            if not ours:
                continue
            r = dict(ours, template=main, divisions=round(army[main]))
            floor = stats(data, ai[kind], eq, mods) if ai.get(kind) else None
            if floor:
                r["ai"] = floor
            if kind == "line" and enemy:
                r["enemy"] = enemy
            row[kind] = r
            for other, label in ((floor, f"the game's own AI's {kind} template for {lint.tag} on {ai.get('date')} "
                                         "(same technologies and equipment)"),
                                 (enemy if kind == "line" else None,
                                  f"{foe}'s main start template {enemy['template'] if enemy else ''}")):
                if not other:
                    continue
                short = [f"{s.replace('_', ' ')} {ours[s]:g} against {other[s]:g}" for s in ("soft_attack", "breakthrough")
                         if ours[s] <= other[s]]
                if short:
                    problems.append(f"{kind} template {main}: " + ", ".join(short) + f" ({label})")
        if problems:
            lint.add("error", "force.firepower", where,
                     f"{w['id']} ({_fmt(day)}): the attack must out-gun the floor, not equal it: " + "; ".join(problems)
                     + ". Add line artillery (a second battalion), the newer gun or rifle on its line, medium tanks "
                       "with the bigger gun; calc: python3 scripts/hoi4facts/divstats.py")
        facts.append(row)
        pr = _piercing(ctx, w, day, where, data, eq, mods, army, kinds)
        if pr:
            pierce.append(pr)
        _regular(ctx, w, ops, where)
        _air(ctx, w, ops, data, techs, day, where)
    if facts:
        lint.facts.setdefault("force", {})["firepower"] = facts
    if pierce:
        lint.facts.setdefault("force", {})["piercing"] = pierce
    # force.dominance (against the game's own AI) is gone: the AI is no yardstick (the owner's rule)
    if land:
        first = min(w["start"] for w in land)
        _staff(ctx, first)
        for w in land:
            _idle(ctx, w)


def _ops_of(lint, war_id):
    """The operations that fight a war (several when the war is fought by several army groups)."""
    return [o for o in lint.list_of("operations") if o.get("war") == war_id]


def _op_of(lint, war_id):
    """The war's operations as one: the earliest prepare_from, the fronts, enemies and air regions of all."""
    ops = _ops_of(lint, war_id)
    if not ops:
        return None
    if len(ops) == 1:
        return ops[0]
    regions, enemies, parts = [], [], []
    for o in ops:
        regions += [r for r in (o.get("air") or {}).get("regions") or [] if r not in regions]
        enemies += [t for t in o.get("enemies") or [] if t not in enemies]
        parts += [{"front": o.get("front")}] + list(o.get("formations") or [])
    first = ops[0]
    return {"id": "+".join(str(o.get("id")) for o in ops), "war": war_id, "enemies": enemies,
            "prepare_from": first.get("prepare_from"), "air": {"regions": regions}, "formations": parts,
            "_all": ops}


def short_window(lint, tl, stop):
    """Days a plan from a save has before `stop` when they are fewer than EXERCISE_DAYS, else None. A plan from the
    scenario start chooses its own lead, so the full lead is asked; a plan from a save (start snapshot) days before
    the war cannot have it, and its divisions may have fought already: their experience level is not in the
    snapshot (no tool reads divisions[].experience), so the rule cannot say they start Trained."""
    if not getattr(lint, "snapshot", None) or stop is None:
        return None
    window = stop - tl.start
    return max(0, window) if window < EXERCISE_DAYS else None


def exercise_finding(lint, tl, rule, where, starts, stop, text):
    """Report a missing exercise lead: an error when the plan could have had it; from a save with fewer days than
    the lead, a warning when the plan does not exercise from its first day (the days it has), nothing when it does
    or has no day left."""
    win = short_window(lint, tl, stop)
    if win is None:
        lint.add("error", rule, where, text)
        return
    if win == 0 or (starts and min(starts) <= tl.start):
        return
    lint.add("warning", rule, where,
             f"{text}. The plan starts from a save {win} days before ({_fmt(stop)}): no exercise can reach "
             f"Regular ({EXERCISE_DAYS} days) and the divisions' level is not read (divisions[].experience is not "
             f"in the start snapshot), so this is a warning, not an error: exercise the attackers from the first "
             f"day where supply allows (xp_budget.army purpose exercise, when at the start), or say why not")


def _regular(ctx, w, ops, where):
    lint, tl = ctx.lint, ctx.tl
    stop = None
    for op in _ops_of(lint, w["id"]):
        if op.get("prepare_from") is not None:
            d = fm.predicate_day(lint, tl, op.get("prepare_from"), ctx.wars)
            if d is not None and (stop is None or d < stop):
                stop = d
    if stop is None:
        stop = w["start"] - PREPARE_STOP_DAYS
    xb = lint.plan.get("xp_budget") if isinstance(lint.plan.get("xp_budget"), dict) else {}
    ex = [e for e in xb.get("army") or [] if isinstance(e, dict) and e.get("purpose") == "exercise"]
    starts = [fm.predicate_day(lint, tl, e.get("when"), ctx.wars) if e.get("when") is not None else tl.start
              for e in ex]
    starts = [d for d in starts if d is not None]
    if not starts or min(starts) > stop - EXERCISE_DAYS:
        exercise_finding(lint, tl, "force.regular", where, starts, stop,
                         f"{w['id']} ({_fmt(w['start'])}): no army exercise runs {EXERCISE_DAYS} days before "
                         f"{'the operation prepares' if _ops_of(lint, w['id']) else 'the war'} ({_fmt(stop)}): the "
                         "attackers fight Trained (+0%) where Regular is +25%")


def _air(ctx, w, ops, data, techs, day, where):
    lint = ctx.lint
    # the close air support generation
    lines = lint.active_lines(day)
    cas = [eq for eq in lines if data.archetype(eq) == "small_plane_cas_airframe" or
           (data.equipment.get(eq, {}).get("archetype") or "").startswith("small_plane_cas")]
    if cas:
        have = max(cas, key=lambda k: data.equipment.get(k, {}).get("year", 0))
        best = data.newest(data.archetype(have), techs)
        if best and data.equipment.get(best, {}).get("year", 0) > data.equipment.get(have, {}).get("year", 0):
            lint.add("error", "force.cas_generation", where,
                     f"{w['id']} ({_fmt(day)}): the close air support line builds {have} while {best} is researched "
                     "by then: switch the line (production `replace`) so the wings over the attack are of the "
                     "newer airframe")
    # bases in range of the operation
    op = _op_of(lint, w["id"])
    if op is None or lint.world is None:
        return
    near = set()
    for part in [op] + list(op.get("formations") or []):
        fr = part.get("front") if isinstance(part, dict) else None
        if isinstance(fr, dict):
            near.update(s for s in fr.get("own_states") or [] if isinstance(s, int))
    enemy = set(op.get("enemies") or [])
    owner = {}
    try:
        st = lint.world.states()
        owner = {sid: s.get("owner") for sid, s in st.items()}
        borders = lint.world.state_borders()
    except Exception:  # noqa: BLE001
        borders = {}
    def touches(sid):
        if sid in near:
            return True
        for n in borders.get(sid) or ():
            if n in near or owner.get(n) in enemy:
                return True
        return False
    if not borders:
        return
    far = []
    for r in lint.list_of("air_plan"):
        if r.get("mission") not in ("air_superiority", "cas"):
            continue
        reg = r.get("region")
        if reg not in (op.get("air") or {}).get("regions", []):
            continue
        b = r.get("base_state")
        if isinstance(b, int) and not touches(b):
            far.append(f"{r.get('id')} (base {b})")
    if far:
        lint.add("error", "force.air_range", f"air_plan ({w['id']})",
                 f"{w['id']}: {', '.join(far)} fly over the operation's regions from a state that touches neither its "
                 "front nor the enemy: base them on the border fields (the live bed: inland bases could not reach "
                 "the regions over the border)")


def _staff(ctx, first):
    lint, tl = ctx.lint, ctx.tl
    try:
        chars = advisor_traits(lint)
    except Exception:  # noqa: BLE001
        return
    seats = {}
    auto = lint.plan.get("politics_auto") if isinstance(lint.plan.get("politics_auto"), dict) else {}
    for e in lint.list_of("politics") + [x for x in auto.get("order") or [] if isinstance(x, dict)]:
        if e.get("category") != "military_staff":
            continue
        ideas = [e["idea"]] if isinstance(e.get("idea"), str) else [x for x in e.get("ideas") or [] if isinstance(x, str)]
        d = fm.predicate_day(lint, tl, e.get("when"), ctx.wars) if e.get("when") is not None else tl.start
        if d is None or d > first:
            continue
        for i in ideas:
            seats.setdefault(e.get("slot"), []).append(i)
    bad = []
    for slot, ideas in seats.items():
        for i in ideas:
            tr = chars.get(i)
            if not tr:
                continue
            branch = "navy" if any(t.startswith("navy_") for t in tr) else "air" if any(t.startswith("air_") for t in tr) \
                else "army" if any(t.startswith("army_") for t in tr) else None
            if (slot in HIGH_COMMAND or slot == 0) and branch in ("navy", "air"):
                bad.append(f"military_staff:{slot} {i} ({branch}: {', '.join(sorted(tr))})")
    if bad:
        lint.add("error", "force.staff_domain", "politics, politics_auto",
                 f"by the first land war ({_fmt(first)}): " + "; ".join(bad) + " sit(s) in an army seat: name an army "
                 "officer (army_* traits) for the army chief and the three high-command seats")


def advisor_traits(lint):
    """{idea_token: set(traits)} of the advisors in common/characters."""
    got = getattr(lint, "_adv_traits", None)
    if got is not None:
        return got
    out = {}
    for f in lint.game.files("common/characters"):
        for _, chars in ds.parse_file(f):
            if not isinstance(chars, list):
                continue
            for _, body in chars:
                if not isinstance(body, list):
                    continue
                for k, v in body:
                    if k == "advisor" and isinstance(v, list):
                        tok = ds.get1(v, "idea_token")
                        tr = ds.get1(v, "traits")
                        if tok:
                            out[tok] = set(ds.bare(tr)) if isinstance(tr, list) else set()
    lint._adv_traits = out
    return out


def _idle(ctx, w):
    lint, tl = ctx.lint, ctx.tl
    day = w["start"]
    pp = getattr(lint, "_pp_series", None)
    if pp and day in pp and pp[day] > PP_WAR_IDLE:
        lint.add("error", "force.idle_pp", "politics_auto",
                 f"{w['id']} ({_fmt(day)}): about {pp[day]:.0f} political power lies idle on the war day by the plan's "
                 f"own budget (more than {PP_WAR_IDLE:g}): name advisors, laws or decisions that take it before the war")
    pool = xp_pool(lint, tl, ctx.wars, day)
    if pool is not None:
        _unpaid_templates(lint, w, day, pool)
    if pool is not None and pool["idle"] > XP_IDLE:
        lint.add("error", "force.idle_xp", "xp_budget.army",
                 f"{w['id']} ({_fmt(day)}): about {pool['idle']:.0f} army experience lies idle on the war day "
                 f"(pool {pool['pool']:.0f}, next spend {pool['next']}): buy officer-corps spirits, template edits or "
                 "a doctrine before the war")


def _unpaid_templates(lint, w, day, pool):
    """templates.xp_cost (forecast part): a template spend of xp_budget.army, priced at least at what the game charges
    (lint_plan's price rule), that the army pool forecast (start, focus rewards on the timeline, exercise days; spends
    in budget order) has not paid by the war day: the division the war plans with does not exist on the day."""
    told = getattr(lint, "_xp_unpaid_told", None)
    if told is None:
        told = lint._xp_unpaid_told = set()
    xb = lint.plan.get("xp_budget") if isinstance(lint.plan.get("xp_budget"), dict) else {}
    for e in xb.get("army") or []:
        if not isinstance(e, dict) or not str(e.get("ref") or "").startswith("template:"):
            continue
        if not isinstance(e.get("cost"), (int, float)) or e["cost"] <= 0 or e.get("id") in pool["bought"]:
            continue
        gate = _date_gate(e.get("when"))
        if (gate is not None and gate > day) or e.get("id") in told:
            continue
        told.add(e.get("id"))
        lint.add("error", "templates.xp_cost", "xp_budget.army",
                 f"{e.get('id')} ({e['ref']}, {e['cost']:g} XP) is not paid by {w['id']} ({_fmt(day)}): the army pool "
                 f"forecast holds {pool['pool']:.0f} then with the spends before it in budget order (next unpaid: "
                 f"{pool['next']}). Edit an existing template instead of creating one, move the spend earlier in the "
                 "budget, or plan the war without that template")


def xp_pool(lint, tl, wars, until):
    """{pool, idle, next, bought}: the army pool on `until` with the plan's xp_budget.army spends bought in order."""
    w = lint.world
    try:
        info = w.experience(lint.tag)
        gain = info["gain"].get("army") or {}
        train = float(gain["training_max_per_day"]["v"]) if "training_max_per_day" in gain else 0.0
        cap = float(info["max"]["army"]["v"]) if "army" in info["max"] else 1e9
        pool = float(info["start"]["army"]["v"])
    except Exception:  # noqa: BLE001
        return None
    focusmod = __import__((__package__ or "hoi4facts") + ".focus", fromlist=["xp_rewards"])
    ends = {}
    for r in (lint.facts.get("focus") or {}).get("timeline") or []:
        if isinstance(r, dict) and r.get("focus") and r.get("end"):
            ends[r["focus"]] = derive.day(r["end"])
    rewards = sorted((ends[r["focus"]], float(r["army"])) for r in focusmod.xp_rewards(w, lint.tag)
                     if r.get("focus") in ends and (r.get("army") or 0) > 0 and ends[r["focus"]] is not None)
    xb = lint.plan.get("xp_budget") if isinstance(lint.plan.get("xp_budget"), dict) else {}
    entries = [e for e in xb.get("army") or [] if isinstance(e, dict)]
    ex = [fm.predicate_day(lint, tl, e.get("when"), wars) if e.get("when") is not None else tl.start
          for e in entries if e.get("purpose") == "exercise"]
    ex = min([d for d in ex if d is not None], default=None)
    spends = []
    for e in entries:
        if e.get("purpose") == "exercise" or not isinstance(e.get("cost"), (int, float)) or e["cost"] <= 0:
            continue
        d = _date_gate(e.get("when"))
        spends.append([e.get("id"), float(e["cost"]), d if d is not None else tl.start])
    day, bought = tl.start, []
    # a plan continued from a save: a template the save already fields was paid; the save's army experience
    # (force_design.observed.army_xp) replaces the pool on its date
    fd = lint.plan.get("force_design") if isinstance(lint.plan.get("force_design"), dict) else {}
    ob = fd.get("observed") if isinstance(fd.get("observed"), dict) else {}
    ob_day = derive.day(ob["date"]) if isinstance(ob.get("date"), str) else None
    fielded = {t for t, n in (ob.get("divisions") or {}).items() if isinstance(n, int) and n > 0}
    if ob_day is not None and fielded:
        names = {}
        for t in lint.list_of("templates"):
            if isinstance(t, dict) and t.get("id"):
                names[t["id"]] = t.get("name") or t["id"]
        for s in list(spends):
            e = next((x for x in entries if x.get("id") == s[0]), {})
            ref = str(e.get("ref") or "")
            if ref.startswith("template:") and names.get(ref[9:], ref[9:]) in fielded:
                bought.append(s[0])
                spends.remove(s)
    ob_xp = ob.get("army_xp") if isinstance(ob.get("army_xp"), (int, float)) else None
    while day <= until:
        if ob_xp is not None and ob_day is not None and day == max(ob_day, tl.start):
            pool = min(cap, float(ob_xp))
        while rewards and rewards[0][0] <= day:
            pool = min(cap, pool + rewards.pop(0)[1])
        if ex is not None and ex <= day:
            pool = min(cap, pool + train)
        for s in list(spends):
            if s[2] <= day and pool >= s[1]:
                pool -= s[1]
                bought.append(s[0])
                spends.remove(s)
            elif s[2] <= day:
                break
        day += 1
    nxt = next((s for s in spends if s[2] <= until), None)
    idle = pool - (nxt[1] if nxt else 0.0)
    return {"pool": pool, "idle": max(0.0, idle), "next": f"{nxt[0]} ({nxt[1]:g})" if nxt else "none dated",
            "bought": bought}


def _date_gate(pred):
    """The day a `date >= Y.M.D` part of a predicate opens (other parts, e.g. xp gates, are the pool itself)."""
    if isinstance(pred, str):
        p = pred.replace(" ", "")
        if p.startswith("date>="):
            return derive.day(p[6:])
        return None
    if isinstance(pred, dict):
        days = [_date_gate(x) for x in pred.get("all") or []]
        days = [d for d in days if d is not None]
        return max(days) if days else None
    return None


__all__ = ["check", "RULES", "xp_pool"]

