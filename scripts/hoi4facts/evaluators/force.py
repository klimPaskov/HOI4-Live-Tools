"""6. Force needed against an enemy as our country sees it, and the land doctrine paths compared.

The enemy is what the files show (FAIR: history/units, the enemy's factories and techs at the start): its divisions
and its most fielded template (evaluator 2 builds it with the enemy's equipment), grown to the war date by its own
military factories at the start (the efficiency curve of evaluator 4 over the days, at the template's IC), said so.

Front: our provinces on the land border with the enemy (theatre.front_provinces); the enemy spreads its divisions over
them. Per province the attacker brings at most the battle width (common/terrain combat_width + the extra width of
the directions, theatre.width_target) of divisions.

  hold      a province holds when our defending width there outlasts the attackers' width:
            our width >= their width per province / R_def (R from evaluator 2's battle model per width), at least one
            division; divisions = provinces x ceil(that width / our line template width)
  attack    each axis fills its battle width with our best attacking template (armour when its R_att is higher):
            ceil(battle width / template width) divisions, and one more such wave for each time the defender's
            reserve per axis (their divisions not on the line, spread over the axes) refills the width
  axes      the enemy's states on the border (each a direction), unless given
Doctrines (common/doctrines/grand_doctrines, folder land): each grand doctrine's own country modifiers (planning_speed,
max_planning, army speed ...) and unit blocks, with its milestones, applied to our line and armour templates: the
change in R and in the planning modifiers, side by side.
"""
import math
import os

from .. import divstats, theatre
from . import design, production, template


def _first(v, d):
    if isinstance(v, list):
        return v[0] if v else d
    return d if v is None else v


def enemy_army(sit, enemy, war_date=None):
    from ..world import day_number
    other = sit.other(enemy)
    oob = other.world.oob(enemy)
    n = len(oob.get("divisions") or [])
    out = {"tag": enemy, "divisions_start": n, "grown": 0, "how": "start OOB (history/units)"}
    if war_date:
        days = max(0, day_number(war_date) - day_number(sit.world.date))  # from the history's date
        mil = other.factories()["military"]
        b = template.Builder(other, None, [sit.tag], designs=False)
        prof = design.enemy_profile(sit, [enemy])
        st, _ = template.enemy_division(template.Builder(sit, prof, [enemy], designs=False))
        ic = 0.0
        rows = [d for d in prof.get("divisions") or [] if d.get("tag") == enemy and d.get("stats")]
        if rows:
            best = max(rows, key=lambda d: d.get("fielded", 0))
            tpl = (oob.get("templates") or {}).get(best["template"]) or {}
            bats, sup = divstats.template_units(tpl)
            ic, _, _ = b.cost(bats, sup)
        eff = production.Efficiency(other)
        made = mil * eff.ic_per_factory(days) if days else 0.0
        out["grown"] = int(made // ic) if ic else 0
        out["how"] = (f"start OOB + {mil:g} military factories x {days} days (efficiency curve) / {ic:g} IC per "
                      f"division = {out['grown']} more")
    out["divisions"] = n + out["grown"]
    return out


def needed(sit, enemy, war_date=None, axes=None, line=None, attackers=None):
    tags = [enemy]
    line = line or template.best(sit, "line", enemies=tags)
    att_r = attackers or [template.best(sit, "attacker", enemies=tags), template.best(sit, "armour", enemies=tags)]
    b = template.Builder(sit, None, tags, designs=False)
    est, ewhy = template.enemy_division(b)
    army = enemy_army(sit, enemy, war_date)
    try:
        front = sorted(theatre.front_provinces(sit.world, sit.tag, enemy))
        tw = theatre.terrain_width(sit.world, front) if front else None
    except Exception:  # noqa: BLE001 - no map: no front
        front, tw = [], None
    if not front or not line["templates"] or est is None:
        return {"enemy": army, "error": "no land front or no template", "front_provinces": len(front)}
    shares = (tw or {}).get("mix", {}).get("shares") or {}
    bw = theatre.width_target(sit.world, shares or {"plains": 1.0}, candidates=[10])["battle_widths"]
    # one direction: the battle width of each terrain, weighted by the front's terrain mix
    battle_w = round(sum(sh * float((bw.get(t) or {}).get("1", 0)) for t, sh in shares.items())) if shares else 0
    lt = line["templates"][0]
    r_def = lt["parts"].get("R") or 1.0
    per_prov_div = army["divisions"] / max(1, len(front))
    their_w = min(battle_w, per_prov_div * est.get("width", 1.0)) if battle_w else per_prov_div * est.get("width", 1.0)
    need_w = their_w / max(r_def, 1e-6)
    hold_each = max(1, math.ceil(need_w / max(lt["width"], 1.0)))
    hold = hold_each * len(front)
    if axes is None:
        theirs = set(sit.world.owned_states(enemy))
        prov_state = {p: s for s in theirs for p in (sit.world.states()[s].get("provinces") or [])}
        border = set()
        for a in sit.world.owned_states(sit.tag):
            for bst, pairs in sit.world.state_borders().get(a, {}).items():
                if bst in theirs:
                    border.add(bst)
        axes = max(1, len(border))
    best_att = max((r["templates"][0] for r in att_r if r["templates"]), key=lambda t: t["parts"].get("R", 0))
    wave = math.ceil((battle_w or best_att["width"]) / max(best_att["width"], 1.0))
    on_line = min(army["divisions"], len(front) * max(1, math.ceil(per_prov_div)))
    reserve = max(0, army["divisions"] - on_line)
    refills = math.ceil(reserve * est.get("width", 1.0) / max(1, axes) / max(battle_w or 1, 1))
    attack = axes * wave * (1 + refills)
    ours = len(sit.world.oob(sit.tag).get("divisions") or [])
    return {"enemy": army, "enemy_template": ewhy, "enemy_division_width": est.get("width"),
            "front_provinces": len(front), "terrain": shares,
            "battle_width": battle_w, "line_template": lt["battalions"], "line_width": lt["width"], "R_def": r_def,
            "their_width_per_province": round(their_w, 1), "hold_per_province": hold_each, "hold": hold,
            "axes": axes, "attack_template": best_att["battalions"], "attack_width": best_att["width"],
            "R_att": best_att["parts"].get("R"), "wave": wave, "refills": refills, "attack": attack,
            "total": hold + attack, "ours": ours, "missing": max(0, hold + attack - ours)}


def grand_doctrines(sit, folder="land"):
    def load():
        from ..script import get1, parse_file
        data = sit.cached("divdata", lambda: divstats.Data(sit.game))
        out = {}
        for p in sit.game.files("common/doctrines/grand_doctrines"):
            for name, body in parse_file(p):
                if not name or not isinstance(body, list) or get1(body, "folder") != folder:
                    continue
                mods, ms_mods, ms_units = {}, {}, []
                for k, v in body:
                    if isinstance(v, str) and k != "xp_cost":
                        try:
                            mods[k] = mods.get(k, 0.0) + float(v)
                        except ValueError:
                            pass
                for k, v in body:
                    if k == "milestones" and isinstance(v, list):
                        for _, m in v:
                            if not isinstance(m, list):
                                continue
                            for mk, mv in m:
                                try:
                                    ms_mods[mk] = ms_mods.get(mk, 0.0) + float(mv)
                                except (TypeError, ValueError):
                                    pass
                            ms_units += data._unit_blocks(m)
                out[name] = {"modifiers": mods, "units": data._unit_blocks(body), "milestone_modifiers": ms_mods,
                             "milestone_units": ms_units, "src": sit.world.rel(p)}
        return out
    return sit.game.cached("eval:grand:" + folder, load)


VALUED_DOCTRINE_KEYS = {"max_planning", "planning_decay_rate_factor"}


def doctrines(sit, enemies=None, folder="land", planning_days=(14, 30)):
    """Each grand doctrine: R of our line (defending), attacker and armour templates with it, base and with every
    milestone. Attacks carry the planning bonus: PLANNING_MAX + the doctrine's max_planning, falling PLANNING_DECAY a
    day (x (1 + planning_decay_rate_factor)) once the attack starts; the mean over the first T days of an offensive
    multiplies soft and hard attack [?: which stats the planning bonus lifts is not read from the files]. The
    subdoctrine tracks are not compared: every land subdoctrine is open under every grand doctrine (their `available`
    names no grand doctrine) and all grand doctrines have the same tracks, so they add the same to each; only a
    track's milestone differs (counted under "all milestones"). Keys not valued are listed per doctrine."""
    tags, _ = sit.enemies(enemies)
    b = template.Builder(sit, None, tags, designs=True)
    est, ewhy = template.enemy_division(b)
    roles = {}
    for role in ("line", "attacker", "armour"):
        try:
            r = template.best(sit, role, enemies=tags)
        except Exception:  # noqa: BLE001 - a role with no fieldable template: left out
            continue
        if r["templates"]:
            t = r["templates"][0]
            roles[role] = ([k for k, n in t["battalions"].items() for _ in range(n)], t["support"] + t["regimental"])
    held = [d for d in sit.doctrines() if d in grand_doctrines(sit, folder)]
    others = [d for d in sit.doctrines() if d not in held]
    base_mods = divstats.factors(b.data, sit.techs(), others)
    pmax = float(_first(sit.define("PLANNING_MAX"), 0.0))
    decay = float(_first(sit.define("PLANNING_DECAY"), 0.0))
    rows = []
    for name, g in sorted(grand_doctrines(sit, folder).items()):
        row = {"doctrine": name, "held": name in held, "planning": {k: v for k, v in
               g["modifiers"].items() if "planning" in k}, "planning_milestones": {k: v for k, v in
               g["milestone_modifiers"].items() if "planning" in k}, "other": {k: v for k, v in g["modifiers"].items()
               if "planning" not in k}, "src": g["src"], "attack": {}}
        for label, extra, mods in (("base", g["units"], g["modifiers"]),
                                   ("all milestones", g["units"] + g["milestone_units"],
                                    _sum(g["modifiers"], g["milestone_modifiers"]))):
            row.setdefault("unvalued", {})[label] = sorted(k for k in mods if k not in VALUED_DOCTRINE_KEYS
                                                           and k != "enable_tactic")
            for role, (bats, sup) in roles.items():
                div = divstats.division(b.data, bats, sup, b.equipment, base_mods + extra)
                if est is None or not div:
                    continue
                attacking = role != "line"
                r, _ = template.battle(b.rules, div, est, attacking, b.prof)
                row.setdefault(role, {})[label] = round(r, 3)
                if not attacking:
                    continue
                cap = pmax + mods.get("max_planning", 0.0)
                dec = decay * (1 + mods.get("planning_decay_rate_factor", 0.0))
                for T in planning_days:
                    p = max(0.0, cap - dec * T / 2.0)
                    d2 = dict(div, soft_attack=div["soft_attack"] * (1 + p), hard_attack=div["hard_attack"] * (1 + p))
                    rp, _ = template.battle(b.rules, d2, est, True, b.prof)
                    row["attack"].setdefault(role, {}).setdefault(label, {})[f"T{T}"] = {
                        "planning": round(p, 3), "R": round(rp, 3)}
        rows.append(row)
    return {"rows": rows, "enemy_template": ewhy, "roles": {k: v[0][:1] + [len(v[0])] for k, v in roles.items()},
            "held": held, "planning_days": list(planning_days),
            "planning_defines": [sit.define_src(k) for k in ("PLANNING_MAX", "PLANNING_DECAY")]}


def _sum(a, b):
    out = dict(a)
    for k, v in b.items():
        out[k] = out.get(k, 0.0) + v
    return out


def subdoctrine_table(sit, folder="land"):
    """{track: [subdoctrine rows]} of common/doctrines/subdoctrines/<folder>: track(s), xp cost, xor, the gate
    (`available`), country modifiers of the activation and of each reward (in order)."""
    def load():
        from ..script import get1, parse_file
        tracks = []
        for p in sit.game.files("common/doctrines/tracks"):
            if os.path.basename(p).startswith(folder):
                tracks += [n for n, b in parse_file(p) if n and isinstance(b, list)]
        rows = {}
        for p in sit.game.files(f"common/doctrines/subdoctrines/{folder}"):
            for name, body in parse_file(p):
                if not name or not isinstance(body, list):
                    continue
                tr = get1(body, "track")
                trs = [x for _, x in tr] if isinstance(tr, list) else [tr]
                av = get1(body, "available")
                gate = None
                if isinstance(av, list) and av and not any(a == "always" and b == "yes" for a, b in av):
                    gate = " ".join(f"{a}={b}" if isinstance(b, str) else str(a) for a, b in av)[:120]
                rw = get1(body, "rewards")
                xor = get1(body, "xor")

                def nums(block):
                    out = {}
                    for k, v in block:
                        if isinstance(v, str) and k not in ("xp_cost", "track", "xp_type"):
                            try:
                                out[k] = float(v)
                            except ValueError:
                                pass
                    return out
                row = {"name": name, "tracks": [t for t in trs if t], "xp_cost": float(get1(body, "xp_cost") or 0),
                       "gate": gate, "xor": [x for _, x in xor] if isinstance(xor, list) else [],
                       "modifiers": nums(body), "tactic": get1(body, "enable_tactic"),
                       "rewards": [rk for rk, rb in (rw if isinstance(rw, list) else []) if rk and isinstance(rb, list)],
                       "reward_modifiers": [nums(rb) for rk, rb in (rw if isinstance(rw, list) else [])
                                            if rk and isinstance(rb, list)],
                       "src": sit.world.rel(p)}
                for t in row["tracks"]:
                    rows.setdefault(t, []).append(row)
        return {t: rows.get(t, []) for t in tracks} if tracks else rows
    return sit.game.cached("eval:subdoctrines:" + folder, load)


def subdoctrines(sit, enemies=None, folder="land", planning_days=14, reach=1, grand=None):
    """One subdoctrine per track by value: R of our line (defending), attacker and armour templates (evaluator 2)
    with the subdoctrine's activation blocks and its first `reach` rewards, against none on that track; attacking
    roles carry the planning bonus (mean over the first planning_days of an offensive, the subdoctrine's
    max_planning added). value = the summed relative R gain over the roles. A reward needs
    NDoctrines.DEFAULT_REWARD_MASTERY mastery (combat, a tenth from training), so the choice counts the first
    `reach` [?: the mastery rate to the war date is not modelled]; all rewards are shown beside it. grand: the grand
    doctrine assumed (default the one held, e.g. the plan's choice before it is adopted). Keys that are
    not unit stats (tactics, country modifiers other than planning) are listed as not valued. xor pairs: the best
    pair across tracks is kept."""
    tags, _ = sit.enemies(enemies)
    b = template.Builder(sit, None, tags, designs=True)
    est, ewhy = template.enemy_division(b)
    roles = {}
    for role in ("line", "attacker", "armour"):
        try:
            r = template.best(sit, role, enemies=tags)
        except Exception:  # noqa: BLE001 - a role with no fieldable template: left out
            continue
        if r["templates"]:
            t = r["templates"][0]
            roles[role] = ([k for k, n in t["battalions"].items() for _ in range(n)], t["support"] + t["regimental"])
    table = subdoctrine_table(sit, folder)
    subs = {r["name"] for rows in table.values() for r in rows}
    held = [d for d in sit.doctrines() if d not in subs]
    if grand:
        held = [d for d in held if d not in grand_doctrines(sit, folder)] + [grand]
    base_mods = divstats.factors(b.data, sit.techs(), held)
    pmax = float(_first(sit.define("PLANNING_MAX"), 0.0))
    decay = float(_first(sit.define("PLANNING_DECAY"), 0.0))
    mastery = float(_first(sit.define("DEFAULT_REWARD_MASTERY"), 100.0))
    grand = [d for d in held if d in grand_doctrines(sit, folder)]
    g_mods = grand_doctrines(sit, folder)[grand[0]]["modifiers"] if grand else {}

    def score(extra, mods):
        out = {}
        for role, (bats, sup) in roles.items():
            div = divstats.division(b.data, bats, sup, b.equipment, base_mods + extra)
            if est is None or not div:
                continue
            attacking = role != "line"
            if attacking:
                cap = pmax + g_mods.get("max_planning", 0.0) + mods.get("max_planning", 0.0)
                dec = decay * (1 + g_mods.get("planning_decay_rate_factor", 0.0)
                               + mods.get("planning_decay_rate_factor", 0.0))
                p = max(0.0, cap - dec * planning_days / 2.0)
                div = dict(div, soft_attack=div["soft_attack"] * (1 + p), hard_attack=div["hard_attack"] * (1 + p))
            r, _ = template.battle(b.rules, div, est, attacking, b.prof)
            out[role] = round(r, 4)
        return out

    none = score([], {})
    out_tracks = []
    for track, rows in table.items():
        cands = []
        for row in rows:
            d = b.data.doctrines.get(row["name"]) or {"base": [], "rewards": {}}
            rw_blocks = list(d["rewards"].values())
            res = {}
            for label, n in (("base", 0), ("reach", reach), ("all", len(rw_blocks))):
                extra = list(d["base"]) + [x for blk in rw_blocks[:n] for x in blk]
                mods = dict(row["modifiers"])
                for m in row["reward_modifiers"][:n]:
                    for k, v in m.items():
                        mods[k] = mods.get(k, 0.0) + v
                rs = score(extra, mods)
                res[label] = {"R": rs, "value": round(sum(rs[k] / none[k] - 1 for k in rs if none.get(k)), 4)}
            unval = sorted({k for k in row["modifiers"] if k not in VALUED_DOCTRINE_KEYS}
                           | {k for m in row["reward_modifiers"] for k in m if k not in VALUED_DOCTRINE_KEYS})
            cands.append({"subdoctrine": row["name"], "xp_cost": row["xp_cost"], "gate": row["gate"],
                          "xor": row["xor"], "tactic": row["tactic"], "rewards": row["rewards"], "results": res,
                          "value": res["reach"]["value"], "not_valued": unval, "src": row["src"]})
        cands.sort(key=lambda c: (c["gate"] is None, c["value"]), reverse=True)
        open_ = [c for c in cands if c["gate"] is None]
        out_tracks.append({"track": track, "chosen": open_[0]["subdoctrine"] if open_ else None,
                           "candidates": cands})
    # xor across tracks: when two chosen subdoctrines exclude each other, keep the pair with the higher total
    def pick(t, avoid):
        return next((x for x in t["candidates"] if x["gate"] is None and avoid not in x["xor"]
                     and x["subdoctrine"] != avoid), None)

    def cand(t, name):
        return next((x for x in t["candidates"] if x["subdoctrine"] == name), None)
    for i, t in enumerate(out_tracks):
        for o in out_tracks[i + 1:]:
            ct, co = cand(t, t["chosen"]), cand(o, o["chosen"])
            if not ct or not co or (co["subdoctrine"] not in ct["xor"] and ct["subdoctrine"] not in co["xor"]):
                continue
            alt_o, alt_t = pick(o, ct["subdoctrine"]), pick(t, co["subdoctrine"])
            keep = ct["value"] + (alt_o["value"] if alt_o else 0.0)
            swap = (alt_t["value"] if alt_t else 0.0) + co["value"]
            if keep >= swap:
                o["chosen"] = alt_o["subdoctrine"] if alt_o else None
                o["xor_note"] = f"xor with {ct['subdoctrine']} ({keep:.4f} against {swap:.4f})"
            else:
                t["chosen"] = alt_t["subdoctrine"] if alt_t else None
                t["xor_note"] = f"xor with {co['subdoctrine']} ({swap:.4f} against {keep:.4f})"
    return {"tracks": out_tracks, "none": none, "enemy_template": ewhy, "grand": grand, "reach": reach,
            "planning_days": planning_days, "reward_mastery": mastery,
            "roles": {k: v[0][:1] + [len(v[0])] for k, v in roles.items()},
            "defines": [sit.define_src(k) for k in ("PLANNING_MAX", "PLANNING_DECAY", "DEFAULT_REWARD_MASTERY")]}
