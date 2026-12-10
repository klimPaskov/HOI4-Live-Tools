#!/usr/bin/env python3
"""computed.py: the evaluators' answers for a run, before the strategist plans and before the game is unpaused.

    computed.py --run RUN [--game DIR] [--mod PATH ...] [--userdir DIR]

Reads RUN/run_spec.json (tag, start_date, horizon, optional war_date, enemies, goals such as ideology:fascism or
no_war:FRA, grand_doctrine, fighter_ratio, war_days) and writes RUN/computed.json and RUN/computed.md: design,
templates, research, production, construction, force, doctrines and focus at the start date; subdoctrines, axis supply,
air need, the fuel ledger, the capitulation path and the garrison at the war date; experience income; sea
control against the enemy fleets grown to the war date; training size; every line tagged "computed" with the command that
reproduces it. computed.json["summary"] holds one flat value per decision (claims name them summary.<key>). A country with no playbook reference (an unresearched country) plans from these; where a reference or
RUN/guide-claims.json exists, each claim is printed beside the computed answer:
"the guide says X; computed says Y; difference Z".

RUN/guide-claims.json (optional, run-local, may come from private sources): [{"what": "construction.k", "says": 1.92,
"where": "the source"}]; `what` is a dotted path into computed.json. Stdlib only, Python 3.9+.
"""
import argparse
import json
import os
import sys
import traceback

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, os.path.join(ROOT, "scripts"))
REFERENCES = os.path.join(ROOT, "skills", "hoi4-campaign-playbook", "references")


def references_for(name, tag):
    """Playbook references named after the country (its English name or tag): country knowledge."""
    out = []
    keys = {k for k in (name or "").lower().replace(" ", "-").split("-") if len(k) > 3} | {tag.lower()}
    for f in sorted(os.listdir(REFERENCES)) if os.path.isdir(REFERENCES) else []:
        stem = f.rsplit(".", 1)[0].lower()
        if any(stem.startswith(k) or stem.split("-")[0] == k for k in keys):
            out.append(f)
    return out


def dig(obj, path):
    for part in path.split("."):
        if isinstance(obj, list):
            try:
                obj = obj[int(part)]
            except (ValueError, IndexError):
                return None
        elif isinstance(obj, dict):
            obj = obj.get(part)
        else:
            return None
    return obj


def compare(claims, data):
    rows = []
    for c in claims:
        got = dig(data, c.get("what", ""))
        says = c.get("says")
        diff = None
        if isinstance(got, (int, float)) and isinstance(says, (int, float)):
            diff = round(got - says, 4)
        elif got is None:
            diff = "not computed"
        else:
            diff = "same" if got == says else "differs"
        rows.append({"what": c.get("what"), "guide": says, "computed": got, "difference": diff,
                     "where": c.get("where")})
    return rows


def run(spec, game_dir, mods=(), dlcs=None):
    from hoi4facts.evaluators import construction, design, focus, force, production, research, template
    from hoi4facts.evaluators.context import Situation
    from hoi4facts.game import Game

    tag, date = spec["tag"], spec.get("start_date", "1936.1.1")
    sit = Situation.load(Game(game_dir, list(mods)), tag, date, dlcs=dlcs)
    enemies, how = sit.enemies(spec.get("enemies") or None)
    war = spec.get("war_date") or spec.get("horizon")
    goals = list(spec.get("goals") or [])
    out = {"tag": tag, "date": date, "enemies": enemies, "enemies_how": how, "war_date": war, "goals": goals,
           "errors": {}}

    def step(name, fn):
        try:
            out[name] = fn()
        except Exception as e:  # noqa: BLE001 - one evaluator failing never blocks the others
            out["errors"][name] = f"{type(e).__name__}: {e}"
            out["errors"][name + "_trace"] = traceback.format_exc()[-600:]

    step("construction", lambda: construction.evaluate(sit, war))
    step("research", lambda: research.evaluate(sit, picks=3, enemies=enemies))
    step("template", lambda: {r: template.best(sit, r, enemies=enemies, top=1) for r in ("line", "attacker", "armour")})
    step("design", lambda: design.best(sit, "tank_main", enemies=enemies, top=1))
    step("force", lambda: force.needed(sit, enemies[0], war) if enemies else None)
    step("doctrine", lambda: force.doctrines(sit, enemies))
    step("production", lambda: production.evaluate(sit, war, add={"line": (out.get("force") or {}).get("missing", 0)},
                                                   enemies=enemies) if war else None)
    step("focus", lambda: focus.evaluate(sit, goals=goals, count=10))
    # the war-date evaluators judge the situation on the war date (history to the start date, techs on time)
    wsit = Situation.load(Game(game_dir, list(mods)), tag, war, dlcs=dlcs, bookmark=date) if war else sit
    grand = spec.get("grand_doctrine")
    step("template_war", lambda: {r: template.best(wsit, r, enemies=enemies, top=1) for r in ("line", "armour")}
         if war else None)
    step("subdoctrine", lambda: _ev("force").subdoctrines(wsit, enemies, grand=grand))
    step("supply", lambda: _ev("logistics").axis_supply(wsit, enemies[0]) if enemies else None)
    step("air", lambda: _ev("air").need(wsit, enemies, axes=(out.get("force") or {}).get("axes") or 1,
                                        fighter_ratio=spec.get("fighter_ratio"), war_date=war,
                                        front=out.get("force") if (out.get("force") or {}).get("battle_width") else None))
    step("fuel", lambda: _fuel(wsit, enemies, out, war, spec.get("war_days") or 30, spec.get("fuel_build_date")))
    step("fuel_peace", lambda: _ev("logistics").peace_fuel(sit, war, exercise="all", floor=(out.get("fuel") or {}).get(
        "training_budget", {}).get("floor")) if war else None)
    step("training", lambda: _ev("production").training(sit, "line", count=(out.get("force") or {}).get("missing"),
                                                         need_date=war, enemies=enemies) if war else None)
    step("experience", lambda: _ev("experience").evaluate(sit))
    step("capitulation", lambda: _ev("capitulation").path(wsit, enemies[0]) if enemies else None)
    step("garrison", lambda: _ev("garrison").evaluate(wsit, enemy=enemies[0]) if enemies else None)
    step("naval", lambda: _ev("naval").sea_control(sit, enemies, war_date=war) if enemies else None)
    out["summary"] = summary(out)
    out["references"] = references_for(sit.world.name(tag) if hasattr(sit.world, "name") else "", tag)
    return out


def _ev(name):
    import importlib
    return importlib.import_module("hoi4facts.evaluators." + name)


def _fuel(sit, enemies, out, war, war_days, build_date=None):
    """The fuel ledger for the force's attack divisions (evaluator 2's attack role) plus the fielded divisions and
    the air need's planes."""
    import types
    from hoi4facts import evaluate as ev
    f = out.get("force") or {}
    arm = ((out.get("template") or {}).get("armour") or {}).get("templates") or [{}]
    role = "armour" if f.get("attack_template") and f.get("attack_template") == arm[0].get("battalions") else "attacker"
    divs = ev._divisions(types.SimpleNamespace(enemy=enemies, division=[f"{role}:{f.get('attack') or 0}"]), sit)
    a = out.get("air") or {}
    planes = []
    train_fuel = None
    for role, mission, n in (("fighter", "AIR_SUPERIORITY", a.get("fighters")), ("cas", "CAS", a.get("cas"))):
        dz = _ev("design").best(sit, role, enemies=enemies)
        f = float(((dz.get("designs") or [{}])[0].get("stats") or {}).get("fuel_consumption", 0.0))
        if role == "fighter":
            train_fuel = f
        if n:
            planes.append({"name": f"{role} (air need, evaluator 1's design)", "count": n, "fuel": f,
                           "mission": mission})
    r = _ev("logistics").fuel(sit, divs, war_date=war, war_days=war_days, planes=planes,
                              enemy=enemies[0] if enemies else None,
                              training={"planes": 0, "fuel": train_fuel} if train_fuel else None, build_date=build_date)
    return r


def summary(d):
    """Flat answers for guide claims (`what` = summary.<key>): one value per decision."""
    s = {}

    def put(k, fn):
        try:
            v = fn()
        except Exception:  # noqa: BLE001 - an evaluator that failed or gave no answer: left out
            return
        if v is not None:
            s[k] = v
    put("construction_k", lambda: d["construction"]["k"])
    put("construction_decision", lambda: d["construction"]["decision"])
    put("research_first", lambda: [sl[0]["tech"] for sl in d["research"]["picks"] if sl])
    for role in ("line", "attacker", "armour"):
        put(f"template_{role}", lambda role=role: d["template"][role]["templates"][0]["battalions"])
        put(f"template_{role}_width", lambda role=role: d["template"][role]["templates"][0]["width"])
        put(f"template_{role}_support", lambda role=role: d["template"][role]["templates"][0]["support"])
    for role in ("line", "armour"):
        put(f"template_{role}_war", lambda role=role: d["template_war"][role]["templates"][0]["battalions"])
        put(f"template_{role}_war_width", lambda role=role: d["template_war"][role]["templates"][0]["width"])
        put(f"template_{role}_war_support", lambda role=role: d["template_war"][role]["templates"][0]["support"])
    put("design_tank_main", lambda: d["design"]["designs"][0]["base"])
    put("force_total", lambda: d["force"]["total"])
    put("force_hold", lambda: d["force"]["hold"])
    put("force_attack", lambda: d["force"]["attack"])
    put("doctrine_line_best", lambda: max(d["doctrine"]["rows"],
                                          key=lambda x: (x.get("line") or {}).get("all milestones", 0))["doctrine"])
    put("doctrine_attack_best", lambda: max(
        d["doctrine"]["rows"], key=lambda x: max(v["R"] for by in (x.get("attack") or {}).values()
                                                 for t in by.values() for v in t.values()))["doctrine"])
    put("subdoctrines", lambda: {t["track"]: t["chosen"] for t in d["subdoctrine"]["tracks"]})
    put("production_lines", lambda: {x["variant"]: x["factories"] for x in d["production"]["lines"] if x.get("factories")})
    put("trains_factories", lambda: d["production"]["logistics"]["trains"])
    put("focus_first", lambda: [o["focus"] for o in d["focus"]["order"]])
    put("army_xp_source", lambda: d["focus"]["xp_price_idea"])
    put("pp_price", lambda: d["focus"]["pp_price"])
    put("air_fighters", lambda: d["air"]["fighters"])
    put("air_cas", lambda: d["air"]["cas"])
    put("air_fighters_day_one", lambda: d["air"]["terms"]["fighters_day_one"])
    put("air_fighter_quality", lambda: d["air"]["terms"]["quality_ratio"])
    put("air_fighter_factories", lambda: d["air"]["build"]["fighters"]["factories"])
    put("air_cas_factories", lambda: d["air"]["build"]["cas"]["factories"])
    put("supply_per_province", lambda: d["supply"]["per_province_mean"])
    put("fuel_days_carried", lambda: d["fuel"]["days_carried"])
    put("fuel_target", lambda: d["fuel"]["target"])
    put("fuel_refineries", lambda: d["fuel"]["refineries_for_shortfall"]["count"])
    put("fuel_silos", lambda: d["fuel"]["silos"]["count"])
    put("air_training_planes", lambda: d["fuel"]["training_budget"]["planes_until_war"])
    put("fuel_peace_exercise_per_day", lambda: round(24 * sum(x["hour"] for x in d["fuel_peace"]["rows"]
                                                              if x["name"].startswith("exercise")), 1))
    put("fuel_peace_income_per_day", lambda: round(24 * d["fuel_peace"]["income"]["hour"], 1))
    put("fuel_peace_zero_date", lambda: d["fuel_peace"]["zero_date"])
    put("training_at_once", lambda: d["training"]["in_training"])
    for br in ("army", "navy", "air"):
        put(f"xp_{br}_income", lambda br=br: d["experience"][br]["income"])
        put(f"xp_{br}_best_income", lambda br=br: d["experience"][br]["best_income"])
    put("capitulation_needed", lambda: d["capitulation"]["needed"])
    put("capitulation_stop_after", lambda: d["capitulation"]["capitulates_after"])
    put("capitulation_not_needed", lambda: d["capitulation"]["not_needed"])
    put("occupation_law", lambda: d["garrison"]["least_garrison_law"])
    put("sea_control_short_by", lambda: d["naval"]["short_by"])
    return s


def lines(data, args_text):
    cmd = "python scripts/hoi4facts/evaluate.py"
    base = f"--country {data['tag']} --date {data['date']}" + (f" {args_text}" if args_text else "")
    en = " ".join(f"--enemy {t}" for t in data["enemies"])
    out = [f"# Computed decisions for {data['tag']} at {data['date']}",
           "",
           f"Every line is computed from the game files by the evaluators (tag: computed); rerun with the command "
           f"shown. Enemies: {data['enemies']} ({data['enemies_how']}); war date {data['war_date']}; goals "
           f"{data['goals'] or '-'}.",
           ""]
    if data.get("references"):
        out.append(f"Country knowledge exists ({', '.join(data['references'])}): follow it where it is sourced, and "
                   f"where it differs from a computed line below, say which you take and why.")
    else:
        out.append("No playbook reference for this country: these computed answers are the plan's defaults.")
    out.append("")
    c = data.get("construction")
    if c:
        out.append(f"- [C] computed construction: k = {c['k']} military factories per civilian factory (one shared "
                   f"bonus: {c['k_single_bonus']}); {c.get('decision', 'no war date')} ({cmd} construction {base} "
                   f"--war-date {data['war_date']})")
    r = data.get("research")
    if r:
        firsts = [sl[0]["tech"] for sl in r["picks"] if sl]
        out.append(f"- [C] computed research: first picks per slot {firsts}; then "
                   f"{[p['tech'] for sl in r['picks'] for p in sl[1:]]} ({cmd} research {base} {en})")
    for role, t in (data.get("template") or {}).items():
        if t and t.get("templates"):
            x = t["templates"][0]
            out.append(f"- [C] computed template {role}: width {x['width']:g}, {x['battalions']}, regimental "
                       f"{x['regimental']}, support {x['support']}, {x['ic']:g} IC ({cmd} template {role} {base} {en})")
    d = data.get("design")
    if d and d.get("designs"):
        x = d["designs"][0]
        out.append(f"- [C] computed design tank_main: {x['base']} {sorted(x['modules'].values())} upgrades "
                   f"{x['upgrades']} ({cmd} design tank_main {base} {en})")
    f = data.get("force")
    if f and not f.get("error"):
        out.append(f"- [C] computed force against {f['enemy']['tag']}: hold {f['hold']}, attack {f['attack']}, total "
                   f"{f['total']}, missing {f['missing']} ({cmd} force {base} {en} --war-date {data['war_date']})")
    dc = data.get("doctrine")
    if dc:
        best = max(dc["rows"], key=lambda x: (x.get("line") or {}).get("all milestones", 0), default=None)
        if best:
            out.append(f"- [C] computed doctrine: {best['doctrine']} lifts the line most ({best.get('line')}); held "
                       f"{dc['held']} ({cmd} doctrine {base} {en})")
    p = data.get("production")
    if p:
        ls = [(x["variant"], x["factories"]) for x in p["lines"] if x.get("factories")]
        out.append(f"- [C] computed production to {p['need_date']}: lines {ls}; trains {p['logistics']['trains']} "
                   f"({cmd} production {base} {en} --need-date {data['war_date']})")
    fo = data.get("focus")
    if fo:
        out.append(f"- [C] computed focus order: {[o['focus'] for o in fo['order']]} ({cmd} focus {base} "
                   + " ".join(f"--goal {g}" for g in data["goals"]) + ")")
    w = f"--country {data['tag']} --date {data['war_date']} --bookmark {data['date']}"
    for role, t in (data.get("template_war") or {}).items():
        if t and t.get("templates"):
            x = t["templates"][0]
            out.append(f"- [C] computed template {role} on {data['war_date']}: width {x['width']:g}, {x['battalions']}, "
                       f"support {x['support']} ({cmd} template {role} {w} {en})")
    sd = data.get("subdoctrine")
    if sd:
        out.append(f"- [C] computed subdoctrines (grand {sd['grand']}): "
                   + ", ".join(f"{t['track']} {t['chosen']}" for t in sd["tracks"])
                   + f" ({cmd} subdoctrine {w} {en})")
    sp = data.get("supply")
    if sp and not sp.get("error"):
        out.append(f"- [C] computed supply against {data['enemies'][0]}: {sp['per_province_mean']} a border province "
                   f"(mean over {len(sp['axes'])} axes) ({cmd} supply {w} {en})")
    a = data.get("air")
    if a:
        b, te = a.get("build") or {}, a.get("terms") or {}
        out.append(f"- [C] computed air need: {a['fighters']} fighters (quality {te.get('quality_ratio')}, "
                   f"{te.get('fighters_day_one')} to out-number them from the first day), {a['cas']} close air "
                   f"support ({a.get('cas_per_axis')} an axis); build by {data['war_date']}: "
                   + ", ".join(f"{k} {v['to_build']} on {v['factories']} factories" for k, v in b.items())
                   + f" ({cmd} air {w} {en} --war-date {data['war_date']}"
                   + (f" --axes {te['axes']}" if te.get("axes") else "") + ")")
    fu = data.get("fuel")
    if fu:
        rf, sl, tb = fu.get("refineries_for_shortfall") or {}, fu.get("silos") or {}, fu.get("training_budget") or {}
        out.append(f"- [C] computed fuel: capacity {fu['capacity']:,}, stock at war {fu['stock_at_war']:,}, "
                   f"{fu['per_war_day']:,} a war day, carries {fu['days_carried']} days; build {rf.get('count', 0)} "
                   f"{rf.get('building', 'refineries')} + {sl.get('count', 0)} {sl.get('building', 'silos')} by "
                   f"{rf.get('built_by', '-')} (by build date: "
                   + "; ".join(f"{x['built_by']} {x['refineries']}+{x['silos']}" for x in fu.get("by_build_date") or [])
                   + f"); training {tb.get('planes_until_war')} planes through the peace at floor {tb.get('floor')} "
                   f"({tb.get('planes_steady')} once the stock is at the floor, {tb.get('planes_per_extra_refinery')} per "
                   f"extra refinery) ({cmd} fuel {w} {en} --war-date {data['war_date']} --war-days {fu.get('war_days')})")
    fp = data.get("fuel_peace")
    if fp:
        ex = [x for x in fp["rows"] if x["name"].startswith("exercise") and x["hour"]]
        out.append(f"- [C] computed peace fuel: income {fp['income']['hour'] * 24:,.1f} a day; every army exercising "
                   f"burns {sum(x['hour'] for x in ex) * 24:,.1f} a day ("
                   + ", ".join(x["name"].replace("exercise: ", "") for x in ex) + "; infantry burns nothing)"
                   + (f": zero on {fp['zero_date']}, so exercise only the armies without these divisions"
                      if fp.get("zero_date") else "")
                   + f" ({cmd} fuel-peace {base} --until {data['war_date']} --exercise all)")
    tr = data.get("training")
    if tr:
        out.append(f"- [C] computed training: {tr['in_training']} line divisions in training at once ({tr['binding']}) "
                   f"({cmd} training line {base} {en} --need-date {data['war_date']})")
    xp = data.get("experience")
    if xp:
        out.append("- [C] computed experience income a day (held + training -> with the best buy per slot): "
                   + ", ".join(f"{br} {xp[br]['income']:g} -> {xp[br]['best_income']:g}" for br in ("army", "navy", "air")
                               if br in xp) + f" ({cmd} experience {base} --branch army)")
    cp = data.get("capitulation")
    if cp and not cp.get("error"):
        stop = cp["bounds"][cp["stop_bound"]]["names"] if cp.get("stop_bound") is not None else None
        out.append(f"- [C] computed capitulation of {cp['enemy']}: needed worth {cp['needed']:g} of "
                   f"{cp['total_worth']:g} (limit {cp['limit']:g}); bounds end at supply hubs; the army may stop after "
                   f"{stop}; {len(cp['not_needed'])} states not needed ({cmd} capitulation {w} {en})")
    ga = data.get("garrison")
    if ga and ga.get("least_garrison_law"):
        t = ga["totals"][ga["least_garrison_law"]]
        out.append(f"- [C] computed occupation law over {ga['enemy']}: {ga['least_garrison_law']} needs the least "
                   f"suppression ({t['suppression']:g} in all; default {ga.get('default_law')}) ({cmd} garrison {w} {en})")
    nv = data.get("naval")
    if nv:
        out.append(f"- [C] computed sea control: our dominance {nv['ours']:g} against {nv['theirs']:g} (grown to "
                   f"{data['war_date']}); a region needs {nv['ratio_needed']:g} x theirs; short by {nv['short_by']:g} "
                   f"({cmd} naval {base} {en} --war-date {data['war_date']})")
    fo = data.get("focus") or {}
    if fo.get("xp_price_idea"):
        out.append(f"- [C] computed army experience source: {fo['xp_price_idea']} ({fo['xp_price']} factory-years a "
                   f"year per point); PP price {fo.get('pp_price')}")
    if data.get("claims"):
        out += ["", "## The guide against the computed answer", ""]
        for row in data["claims"]:
            out.append(f"- the guide says {row['guide']}; computed says {row['computed']}; difference "
                       f"{row['difference']} ({row['what']}; {row['where']})")
    for k, v in data["errors"].items():
        if not k.endswith("_trace"):
            out.append(f"- evaluator {k} failed: {v} (plan this area from the playbook and the facts)")
    return out


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--run", required=True)
    ap.add_argument("--game", default=None)
    ap.add_argument("--mod", action="append", default=[])
    ap.add_argument("--userdir", default=None)
    ap.add_argument("--dlc", default=None)
    a, _ = ap.parse_known_args(argv)
    spec = json.load(open(os.path.join(a.run, "run_spec.json"), encoding="utf-8"))
    from hoi4facts import mapgraph
    from hoi4facts.content import mod_from_arg
    game_dir = a.game or os.environ.get("HOI4_DIR") or mapgraph.DEFAULT_GAME_DIR
    mods = [m for m in (mod_from_arg(x, a.userdir) for x in a.mod) if m]
    dlcs = [x for x in a.dlc.split(";") if x] if a.dlc else None
    data = run(spec, game_dir, mods, dlcs)
    claims_path = os.path.join(a.run, "guide-claims.json")
    if os.path.exists(claims_path):
        data["claims"] = compare(json.load(open(claims_path, encoding="utf-8")), data)
    with open(os.path.join(a.run, "computed.json"), "w", encoding="utf-8") as fh:
        json.dump(data, fh, indent=1, default=lambda o: sorted(o) if isinstance(o, set) else str(o))
    # the battle model checks the template choice (RUN/sim/template_<role>.json; strategize refuses to plan without it)
    sys.path.insert(0, HERE)
    import sim_consult
    try:
        sim_lines = sim_consult.lines(sim_consult.consult(a.run, game_dir))
    except Exception as e:  # noqa: BLE001 - the strategize gate names the failure
        sim_lines = ["- [S] battle model NOT consulted: %s: %s" % (type(e).__name__, e)]
    with open(os.path.join(a.run, "computed.md"), "w", encoding="utf-8") as fh:
        fh.write("\n".join(lines(data, "") + sim_lines) + "\n")
    print(os.path.join(a.run, "computed.md"))
    return 0


if __name__ == "__main__":
    sys.exit(main())
