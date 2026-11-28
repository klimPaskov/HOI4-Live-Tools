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
                             "xp_cost": float(get1(body, "xp_cost") or 0), "xp_type": get1(body, "xp_type"),
                             "milestone_units": ms_units, "src": sit.world.rel(p)}
        return out
    return sit.game.cached("eval:grand:" + folder, load)


VALUED_DOCTRINE_KEYS = {"max_planning", "planning_decay_rate_factor"}


def doctrines(sit, enemies=None, folder="land", planning_days=(14, 30), held_reductions=None, live=None):
    """Each grand doctrine: R of our line (defending), attacker and armour templates with it, base and with every
    milestone. Attacks carry the planning bonus: PLANNING_MAX + the doctrine's max_planning, falling PLANNING_DECAY a
    day (x (1 + planning_decay_rate_factor)) once the attack starts; the mean over the first T days of an offensive
    multiplies soft and hard attack [?: which stats the planning bonus lifts is not read from the files]. The
    subdoctrine tracks are not compared: every land subdoctrine is open under every grand doctrine (their `available`
    names no grand doctrine) and all grand doctrines have the same tracks, so they add the same to each; only a
    track's milestone differs (counted under "all milestones"). Keys not valued are listed per doctrine.
    Each row carries its price (swap_price: xp_cost x (1 - the SUM of the reductions held)) and, when another grand
    doctrine is held, what the swap loses (swap_loss: all mastery and every subdoctrine, so the new tracks need new
    subdoctrines at their XP price). held_reductions: names of the tree's reductions planned as done; live: a
    hoi4_doctrines read (its cost reductions and mastery win)."""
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
    latest, _ = _live_doctrines(live)
    lf = _folder(latest, folder)
    if lf and lf.get("grand_doctrine"):
        gd = lf["grand_doctrine"]
        gid = gd.get("id") if isinstance(gd, dict) else gd
        if gid in grand_doctrines(sit, folder):
            held = [gid]
    others = [d for d in sit.doctrines() if d not in grand_doctrines(sit, folder)]
    loss = swap_loss(sit, folder, live) if held else None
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
        price = swap_price(sit, folder, held_reductions, live, g.get("xp_cost"))
        row["xp_cost"], row["price"] = g.get("xp_cost"), (0.0 if name in held else price["price"])
        if held and name not in held:
            row["swap"] = {"replaces": held[0], "loses": loss, "spends": [r["name"] for r in price["held"]]}
        rows.append(row)
    price = swap_price(sit, folder, held_reductions, live)
    return {"rows": rows, "enemy_template": ewhy, "reductions": price, "swap_loss": loss, "roles": {k: v[0][:1] + [len(v[0])] for k, v in roles.items()},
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
                thresholds = []
                for rk, rb in (rw if isinstance(rw, list) else []):
                    if rk and isinstance(rb, list):
                        m = get1(rb, "mastery")
                        try:
                            thresholds.append(float(m) if isinstance(m, str) else None)
                        except ValueError:
                            thresholds.append(None)
                row = {"name": name, "tracks": [t for t in trs if t], "xp_cost": float(get1(body, "xp_cost") or 0),
                       "reward_thresholds": thresholds,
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


# ------------------------------------------------------------------ adopting and swapping a doctrine
def doctrine_reductions(sit, folder="land"):
    """[{name, reduction, uses, focus}]: the add_doctrine_cost_reduction effects (category <folder>_doctrine) in the
    completion rewards of the country's focus tree, in tree order. Commented-out effects are not read."""
    from .. import focus as focusmod
    from ..script import get1
    from . import focus as focus_eval
    tree = focusmod.tree(sit.world, sit.tag)
    raw = focus_eval.blocks(sit)
    out = []

    def walk(block, fid):
        for k, v in block:
            if not isinstance(v, list):
                continue
            if k == "add_doctrine_cost_reduction":
                cat = get1(v, "category")
                if cat and cat != f"{folder}_doctrine":
                    continue
                try:
                    red = float(get1(v, "cost_reduction") or 0)
                    uses = int(float(get1(v, "uses") or 1))
                except ValueError:
                    continue
                out.append({"name": get1(v, "name") or fid, "reduction": red, "uses": uses, "focus": fid,
                            "category": cat})
            else:
                walk(v, fid)
    for fid in (tree.get("focuses") or {}):
        b = raw.get(fid)
        rw = get1(b, "completion_reward") if isinstance(b, list) else None
        if isinstance(rw, list):
            walk(rw, fid)
    return out


def _live_doctrines(read):
    """A hoi4_doctrines read, or [{date, read}] dated reads (oldest first): (latest read, [(day, read)])."""
    from ..world import day_number
    if not read:
        return None, []
    if isinstance(read, dict) and "folders" in read:
        return read, []
    rows = sorted(((day_number(r["date"]), r.get("read") or r) for r in read if isinstance(r, dict) and r.get("date")),
                  key=lambda x: x[0])
    return (rows[-1][1] if rows else None), rows


def _folder(read, folder):
    for f in (read or {}).get("folders") or []:
        if f.get("folder") == folder:
            return f
    return None


def swap_price(sit, folder="land", held=None, live=None, xp_cost=None):
    """The XP a grand doctrine costs now: xp_cost x max(0, 1 - the SUM of the <folder> cost reductions held). The
    game stacks every reduction held and the adoption spends one use of each (live 126/129: GER held 0.25 and 0.5,
    one swap paid 25 of 100 and used both). held: live hoi4_doctrines cost_reductions, else names of the focus
    tree's reductions (planned as done), else none (no country history grants one)."""
    table = doctrine_reductions(sit, folder)
    latest, _ = _live_doctrines(live)
    if latest and (latest.get("cost_reductions") or {}).get("entries") is not None:
        rows = [{"name": e.get("name"), "reduction": float(e.get("reduction") or 0), "uses": e.get("uses_left")}
                for e in latest["cost_reductions"]["entries"] if e.get("folder") in (None, folder)
                and (e.get("uses_left") is None or e.get("uses_left") > 0)]
        src = "live hoi4_doctrines cost_reductions"
    elif held:
        by = {r["name"]: r for r in table}
        by.update({r["focus"]: r for r in table})
        rows = [by[h] for h in held if h in by]
        src = "planned: " + ", ".join(r["focus"] for r in rows) if rows else "none of the names are in the tree"
    else:
        rows, src = [], "none held (no history grants a reduction; the tree's are listed)"
    total = sum(r["reduction"] for r in rows)
    out = {"held": rows, "sum": round(total, 4), "held_from": src, "tree": table}
    if xp_cost is not None:
        out["xp_cost"] = xp_cost
        out["price"] = round(xp_cost * max(0.0, 1 - total), 2)
    return out


def mastery_reach(sit, war_date, folder="land", live=None, tracks=None):
    """Mastery a track can hold by war_date. The files give: the monthly cap NDoctrines.MAX_MONTHLY_MASTERY_GAIN, the
    manpower knee BASE_MASTERY_GAIN_TARGET_MANPOWER (divided by the track's mastery multiplier), training at
    TRAINING_MASTERY_GAIN_FACTOR of combat, and the reward thresholds (DEFAULT_REWARD_MASTERY or the reward's own
    `mastery`, cumulative). They do NOT give the gain below the knee or the shape of the diminishing returns (engine
    side), so offline only the bound is computed: cap x months. With two dated hoi4_doctrines reads the rate per
    track is measured (mastery difference / days) and carried to war_date, never above the bound."""
    from ..world import day_number
    cap = _first(sit.define("MAX_MONTHLY_MASTERY_GAIN"), None)
    cap = float(cap) if cap is not None else None    # no define: no bound
    knee = float(_first(sit.define("BASE_MASTERY_GAIN_TARGET_MANPOWER"), 0.0))
    train = float(_first(sit.define("TRAINING_MASTERY_GAIN_FACTOR"), 0.0))
    start = sit.date if war_date is None else sit.world.date
    latest, dated = _live_doctrines(live)
    t0 = dated[-1][0] if dated else day_number(sit.date)
    days = max(0, day_number(war_date or sit.date) - t0)
    bound = round(cap * days * 12 / 365.0, 1) if cap is not None else None
    mult = _track_multipliers(sit, folder)
    rows = {}
    for tr in (tracks or list(mult)):
        r = {"track": tr, "bound": bound, "knee_manpower": round(knee / mult[tr]) if mult.get(tr) else None,
             "multiplier": mult.get(tr)}
        if len(dated) >= 2:
            (d0, a), (d1, b) = dated[0], dated[-1]
            m0, m1 = _track_mastery(a, folder, tr), _track_mastery(b, folder, tr)
            if m0 is not None and m1 is not None and d1 > d0:
                rate = (m1 - m0) / (d1 - d0)
                r["rate_day"] = round(rate, 3)
                r["now"] = round(m1, 1)
                r["reach"] = round(m1 + rate * days if bound is None else min(m1 + rate * days, m1 + bound), 1)
                r["from"] = "measured over two hoi4_doctrines reads"
        elif latest is not None and _track_mastery(latest, folder, tr) is not None:
            r["now"] = round(_track_mastery(latest, folder, tr), 1)
        rows[tr] = r
    return {"days": days, "from_date": start if not dated else None, "war_date": war_date, "cap_month": cap,
            "training_factor": train, "knee_manpower": knee, "tracks": rows,
            "determined": all("rate_day" in r for r in rows.values()),
            "statement": None if all("rate_day" in r for r in rows.values()) else (
                "not measured: " + ", ".join(k for k, r in rows.items() if "rate_day" not in r) + "; "
                "the files give only the bound (MAX_MONTHLY_MASTERY_GAIN a month); the gain under the manpower knee "
                "is engine side: read hoi4_doctrines track mastery on two dates (pass both with --mastery) to "
                "measure the rate; an empty track only banks MASTERY_BANK_CONVERSION_RATE of it, up to "
                "MASTERY_BANK_MAX"),
            "defines": [sit.define_src(k) for k in ("MAX_MONTHLY_MASTERY_GAIN", "BASE_MASTERY_GAIN_TARGET_MANPOWER",
                                                    "TRAINING_MASTERY_GAIN_FACTOR", "DEFAULT_REWARD_MASTERY")]}


def rewards_by(thresholds, default, mastery):
    """Rewards unlocked at `mastery`: thresholds are cumulative (reward k once the first k thresholds are held)."""
    n, acc = 0, 0.0
    for t in thresholds:
        acc += default if t is None else t
        if mastery + 1e-9 < acc:
            break
        n += 1
    return n


def _track_multipliers(sit, folder):
    def load():
        from ..script import get1, parse_file
        out = {}
        for p in sit.game.files("common/doctrines/tracks"):
            if not os.path.basename(p).startswith(folder):
                continue
            for n, b in parse_file(p):
                if n and isinstance(b, list):
                    m = get1(b, "mastery")
                    mu = get1(m, "multiplier") if isinstance(m, list) else None
                    out[n] = float(mu) if isinstance(mu, str) else 1.0
        return out
    return sit.game.cached("eval:track_mult:" + folder, load)


def _track_mastery(read, folder, track):
    f = _folder(read, folder)
    for t in (f or {}).get("tracks") or []:
        if t.get("track") == track or ((t.get("subdoctrine") or {}).get("id") == track):
            v = t.get("mastery")
            return float(v) if v is not None else None
    return None


def swap_loss(sit, folder="land", live=None):
    """What replacing the held grand doctrine loses: ALL mastery and banked mastery of every track and every
    subdoctrine (live 126: GER MW 1688.8 mastery over four tracks went to 0, no subdoctrine left), so each track of
    the new grand doctrine needs a new subdoctrine at its own XP price. Offline: the subdoctrines the history sets
    (mastery unknown: none is set by history, so 0 at the bookmark)."""
    latest, _ = _live_doctrines(live)
    f = _folder(latest, folder)
    if f:
        tracks = [{"track": t.get("track"), "subdoctrine": (t.get("subdoctrine") or {}).get("id"),
                   "mastery": t.get("mastery"), "banked": t.get("banked_mastery")} for t in f.get("tracks") or []]
        src = "live hoi4_doctrines"
    else:
        subs = {r["name"] for rows in subdoctrine_table(sit, folder).values() for r in rows}
        tracks = [{"track": None, "subdoctrine": d, "mastery": 0.0, "banked": 0.0} for d in sit.doctrines()
                  if d in subs]
        src = "history (no mastery at the bookmark)"
    return {"tracks": tracks, "subdoctrines": [t["subdoctrine"] for t in tracks if t["subdoctrine"]],
            "mastery": round(sum(float(t["mastery"] or 0) + float(t["banked"] or 0) for t in tracks), 1),
            "from": src}


def subdoctrines(sit, enemies=None, folder="land", planning_days=14, reach=1, grand=None, war_date=None, live=None):
    """One subdoctrine per track by value: R of our line (defending), attacker and armour templates (evaluator 2)
    with the subdoctrine's activation blocks and its first `reach` rewards, against none on that track; attacking
    roles carry the planning bonus (mean over the first planning_days of an offensive, the subdoctrine's
    max_planning added). value = the summed relative R gain over the roles. A reward needs
    NDoctrines.DEFAULT_REWARD_MASTERY mastery (or the reward's own, cumulative; combat, a tenth from training), so
    the choice counts the first `reach`; with two dated hoi4_doctrines reads (live) and a war_date the rewards each
    track reaches by then are measured instead (mastery_reach), else `mastery` states the bound and what read
    would decide it; all rewards are shown beside it. grand: the grand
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
    mr = mastery_reach(sit, war_date, folder, live, list(table)) if war_date or live else None
    out_tracks = []
    for track, rows in table.items():
        cands = []
        got = ((mr or {}).get("tracks") or {}).get(track, {}).get("reach")
        for row in rows:
            d = b.data.doctrines.get(row["name"]) or {"base": [], "rewards": {}}
            rw_blocks = list(d["rewards"].values())
            n_reach = rewards_by(row.get("reward_thresholds") or [None] * len(rw_blocks), mastery, got) \
                if got is not None else reach
            res = {}
            for label, n in (("base", 0), ("reach", n_reach), ("all", len(rw_blocks))):
                extra = list(d["base"]) + [x for blk in rw_blocks[:n] for x in blk]
                mods = dict(row["modifiers"])
                for m in row["reward_modifiers"][:n]:
                    for k, v in m.items():
                        mods[k] = mods.get(k, 0.0) + v
                rs = score(extra, mods)
                res[label] = {"R": rs, "value": round(sum(rs[k] / none[k] - 1 for k in rs if none.get(k)), 4)}
            unval = sorted({k for k in row["modifiers"] if k not in VALUED_DOCTRINE_KEYS}
                           | {k for m in row["reward_modifiers"] for k in m if k not in VALUED_DOCTRINE_KEYS})
            cands.append({"subdoctrine": row["name"], "xp_cost": row["xp_cost"], "gate": row["gate"], "reach": n_reach,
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
            "mastery": mr,
            "planning_days": planning_days, "reward_mastery": mastery,
            "roles": {k: v[0][:1] + [len(v[0])] for k, v in roles.items()},
            "defines": [sit.define_src(k) for k in ("PLANNING_MAX", "PLANNING_DECAY", "DEFAULT_REWARD_MASTERY")]}
