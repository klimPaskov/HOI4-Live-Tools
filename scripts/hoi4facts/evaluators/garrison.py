"""14. Garrison need and occupation law: per occupied state, the resistance target under each law open to us, the
suppression it needs and what the law gives back, and the law that needs the least garrison.

Inputs, all read:
  common/occupation_laws   state_modifier of each law (resistance_target, required_garrison_factor, compliance_gain,
                           local_factories, local_resources, local_manpower), its visible/available gates, the default
  common/defines           NResistance.RESISTANCE_TARGET_BASE, RESISTANCE_TARGET_MODIFIER_STATE_VP (pairs),
                           _HAS_CLAIM, _OCCUPIED_CAPITULATED, _IS_AT_PEACE, _PER_STABILITY_LOSS, _PER_COMPLIANCE,
                           _POP_LOW / _POP_VERY_LOW with RESISTANCE_POP_LOW_CUTOFF / _VERY_LOW_CUTOFF,
                           RESISTANCE_TARGET_MIN_CAP_FOR_NON_COMPLIANCE, SUPPRESSION_NEEDED_BY_RESISTANCE_POINT,
                           SUPPRESSION_NEEDED_LOWER_CAP / _UPPER_CAP, RESISTANCE_TARGET_TO_REENABLE_RESISTANCE
  history/states           the state's victory points, manpower, claims (ours), factories and resources
  evaluator 2              the garrison template (suppression per IC) when given, to price the need in IC

Resistance target (%) = BASE + the state's VP step + claim + capitulated + at peace + our stability loss x factor +
low population + the law's resistance_target x 100 + compliance x factor; the non-compliance part is floored at
RESISTANCE_TARGET_MIN_CAP_FOR_NON_COMPLIANCE (a law cannot push it lower), the whole within 0..100. Resistance moves
to the target, so the garrison is sized on it: suppression = SUPPRESSION_NEEDED_BY_RESISTANCE_POINT x the target
clamped to the LOWER/UPPER caps x (1 + the law's required_garrison_factor). A target at or under
RESISTANCE_TARGET_TO_REENABLE_RESISTANCE once resistance has fallen to zero needs nothing [?: the timing of the fall].
Compliance starts at 0 on capture (NResistance.INITIAL_STATE_COMPLIANCE) and is held at its given value.
"""
from ..script import get1, parse_file
from .context import production_buildings


def _f(v, d=0.0):
    if isinstance(v, (list, tuple)):
        v = v[0] if v else None
    try:
        return float(v)
    except (TypeError, ValueError):
        return d


def _pairs(v):
    vals = v if isinstance(v, (list, tuple)) else []
    nums = [_f(x, None) for x in vals]
    nums = [x for x in nums if x is not None]
    return [(nums[i], nums[i + 1]) for i in range(0, len(nums) - 1, 2)]


def _gate(block, sit, tag=None, frm=None):
    """True / False / None (unknown) for a law's visible or available block: has_government, original_tag, tag,
    has_dlc, NOT, OR, AND, if/limit, FROM (the occupied country, when given); any other trigger is unknown."""
    if not isinstance(block, list) or not block:
        return True
    tag = tag or sit.tag
    party = sit.world.ruling_party(tag)
    dlcs = set(getattr(sit.world.ctx, "dlcs", ()) or ())
    vals = []
    for k, v in block:
        kl = (k or "").lower()
        if kl == "has_government":
            vals.append(v == party)
        elif kl in ("original_tag", "tag"):
            vals.append(v == tag)
        elif kl == "has_dlc":
            vals.append(v in dlcs if dlcs else None)
        elif kl == "not":
            r = _gate(v, sit, tag, frm)
            vals.append(None if r is None else not r)
        elif kl == "or":
            rs = [_gate([x], sit, tag, frm) for x in v] if isinstance(v, list) else [None]
            vals.append(True if True in rs else (None if None in rs else False))
        elif kl == "and":
            vals.append(_gate(v, sit, tag, frm))
        elif kl == "if":
            lim = _gate(get1(v, "limit", []), sit, tag, frm)
            body = [x for x in v if x[0] not in ("limit", "else", "else_if")]
            if lim is True:
                vals.append(_gate(body, sit, tag, frm))
            elif lim is False:
                els = get1(v, "else")
                vals.append(_gate(els, sit, tag, frm) if isinstance(els, list) else True)
            else:
                vals.append(None)
        elif kl == "from":
            vals.append(_gate(v, sit, frm, None) if frm and isinstance(v, list) else None)
        elif kl in ("custom_trigger_tooltip",):
            vals.append(None)
        else:
            vals.append(None)
    if False in vals:
        return False
    return None if None in vals else True


def laws(sit, enemy=None):
    """[{id, default, open, modifiers}] of the occupation laws, open = their visible and available gates for us."""
    out = []
    for p in sit.game.files("common/occupation_laws"):
        for k, v in parse_file(p):
            if not k or not isinstance(v, list) or get1(v, "state_modifier") is None:
                continue
            sm = get1(v, "state_modifier") or []
            mods = {a: _f(b) for a, b in sm if a and not isinstance(b, list) and _f(b, None) is not None}
            vis, av = _gate(get1(v, "visible"), sit, frm=enemy), _gate(get1(v, "available"), sit, frm=enemy)
            open_ = False if False in (vis, av) else (None if None in (vis, av) else True)
            out.append({"id": k, "default": get1(v, "default_law") == "yes", "open": open_, "modifiers": mods,
                        "missing_garrison": get1(v, "missing_garrison_law") == "yes"})
    return out


def target(sit, st, law, capitulated=False, at_peace=False, compliance=0.0, stability=None):
    """(resistance target %, [(term, value)]) of one state under one law."""
    d = lambda k, dv=0.0: _f(sit.define("NResistance." + k), dv)  # noqa: E731
    terms = [("RESISTANCE_TARGET_BASE", d("RESISTANCE_TARGET_BASE", 35.0))]
    vp = sum(_f(x) for x in (st.get("vps") or {}).values())
    step = 0.0
    for thr, val in _pairs(sit.define("NResistance.RESISTANCE_TARGET_MODIFIER_STATE_VP")):
        if vp >= thr:
            step = val
    if step:
        terms.append((f"state VP {vp:g}", step))
    if sit.tag in (st.get("claims") or []):
        terms.append(("claim", d("RESISTANCE_TARGET_MODIFIER_HAS_CLAIM")))
    if capitulated:
        terms.append(("owner capitulated", d("RESISTANCE_TARGET_MODIFIER_OCCUPIED_CAPITULATED")))
    if at_peace:
        terms.append(("at peace", d("RESISTANCE_TARGET_MODIFIER_IS_AT_PEACE")))
    if stability is not None:
        loss = max(0.0, 100.0 - (stability * 100 if stability <= 1 else stability))
        if loss:
            terms.append((f"our stability loss {loss:g}%", loss * d("RESISTANCE_TARGET_MODIFIER_PER_STABILITY_LOSS")))
    mp = _f(st.get("manpower"), 1e9)
    if mp < d("RESISTANCE_POP_VERY_LOW_CUTOFF", 0):
        terms.append(("population very low", d("RESISTANCE_TARGET_MODIFIER_POP_VERY_LOW")))
    elif mp < d("RESISTANCE_POP_LOW_CUTOFF", 0):
        terms.append(("population low", d("RESISTANCE_TARGET_MODIFIER_POP_LOW")))
    rt = law["modifiers"].get("resistance_target", 0.0) * 100
    if rt:
        terms.append((f"law {law['id']}", rt))
    non_comp = sum(v for _, v in terms)
    floor = d("RESISTANCE_TARGET_MIN_CAP_FOR_NON_COMPLIANCE", 0.0)
    if non_comp < floor:
        terms.append((f"floor RESISTANCE_TARGET_MIN_CAP_FOR_NON_COMPLIANCE {floor:g}", floor - non_comp))
        non_comp = floor
    comp = compliance * 100 * d("RESISTANCE_TARGET_MODIFIER_PER_COMPLIANCE") if compliance else 0.0
    if comp:
        terms.append((f"compliance {compliance:g}", comp))
    return max(0.0, min(100.0, non_comp + comp)), terms


def need(sit, tgt, law):
    d = lambda k, dv=0.0: _f(sit.define("NResistance." + k), dv)  # noqa: E731
    per = d("SUPPRESSION_NEEDED_BY_RESISTANCE_POINT", 0.75)
    lo, hi = d("SUPPRESSION_NEEDED_LOWER_CAP", 10.0), d("SUPPRESSION_NEEDED_UPPER_CAP", 50.0)
    f = 1.0 + law["modifiers"].get("required_garrison_factor", 0.0)
    return max(0.0, per * min(hi, max(lo, tgt)) * f)


def evaluate(sit, enemy=None, states=None, capitulated=False, at_peace=False, compliance=0.0, stability=None,
             ic_per_suppression=None, all_laws=False):
    """{"states": [{state, name, laws: [{law, target, suppression, ic, output}], best}], "totals": {law: ...}}."""
    stab_how = "given"
    if stability is None:       # a live read, else the start stability (history, party popularity, ideas, leader)
        live = (sit.state.get("politics") or {}).get("stability", sit.state.get("stability"))
        if isinstance(live, (int, float)):
            stability, stab_how = float(live), "live read"
        else:
            from ..calc import start_stability
            try:
                stability, stab_how = start_stability(sit.world, sit.tag), "calc.start_stability"
            except Exception:  # noqa: BLE001 - no stability term then, said so
                stability, stab_how = None, "unknown (no stability term)"
    world = sit.world.states()
    sids = list(states or []) or [s for s, r in world.items() if r.get("owner") == enemy]
    ls = [x for x in laws(sit, enemy) if all_laws or x["open"] is not False]
    rows, totals = [], {}
    unsupp_ids = {x["id"] for x in ls if x["modifiers"].get("required_garrison_factor", 0.0) <= -1}
    kinds = production_buildings(sit.game)   # factory classes by what they produce, not by name
    for sid in sids:
        st = world.get(sid)
        if not st:
            continue
        b = st.get("buildings") or {}
        fac = sum(_f(n) for k, n in b.items() if kinds.get(k) in ("general", "military"))
        res = sum(_f(v) for v in (st.get("resources") or {}).values())
        per = []
        for law in ls:
            t, terms = target(sit, st, law, capitulated, at_peace, compliance, stability)
            s = need(sit, t, law)
            m = law["modifiers"]
            row = {"law": law["id"], "open": law["open"], "target": round(t, 1), "suppression": round(s, 2),
                   "terms": [(a, round(v, 2)) for a, v in terms],
                   "local_factories": m.get("local_factories", 0.0), "local_resources": m.get("local_resources", 0.0),
                   "local_manpower": m.get("local_manpower", 0.0),
                   "factories_back": round(fac * m.get("local_factories", 0.0), 2),
                   "resources_back": round(res * m.get("local_resources", 0.0), 2)}
            if ic_per_suppression:
                row["garrison_ic"] = round(s * ic_per_suppression, 1)
            per.append(row)
            tot = totals.setdefault(law["id"], {"suppression": 0.0, "factories_back": 0.0, "resources_back": 0.0,
                                                "open": law["open"]})
            tot["suppression"] = round(tot["suppression"] + s, 2)
            tot["factories_back"] = round(tot["factories_back"] + row["factories_back"], 2)
            tot["resources_back"] = round(tot["resources_back"] + row["resources_back"], 2)
        per.sort(key=lambda r: (r["law"] in unsupp_ids or r["open"] is not True, r["suppression"],
                                -(r["factories_back"] + r["resources_back"])))
        rows.append({"state": sid, "name": st.get("name"), "vp": sum(_f(x) for x in (st.get("vps") or {}).values()),
                     "factories": fac, "resources": res, "laws": per, "least_garrison": per[0]["law"] if per else None})
    # a law that removes the garrison requirement (required_garrison_factor <= -1) leaves resistance at its target
    # unsuppressed (sabotage, attacks): it is listed, not picked; a law whose gate is unknown is not picked either
    unsupp = {x["id"] for x in ls if x["modifiers"].get("required_garrison_factor", 0.0) <= -1}
    pickable = [(k, v) for k, v in totals.items() if k not in unsupp and v["open"] is True]
    best = min(pickable, key=lambda kv: (kv[1]["suppression"], -kv[1]["factories_back"]), default=(None, None))
    default = next((x["id"] for x in ls if x["default"]), None)
    return {"enemy": enemy, "capitulated": capitulated, "at_peace": at_peace, "compliance": compliance,
            "stability": stability, "stability_from": stab_how,
            "states": rows, "totals": totals, "least_garrison_law": best[0], "default_law": default,
            "ic_per_suppression": ic_per_suppression,
            "unknown_gates": sorted(x["id"] for x in ls if x["open"] is None), "unsuppressed_laws": sorted(unsupp)}


def text(r, tag="", date=""):
    out = [f"GARRISON for {tag} over {r['enemy'] or 'the given states'} at {date}: capitulated {r['capitulated']}, "
           f"at peace {r['at_peace']}, compliance {r['compliance']:g}, our stability {r.get('stability')} "
           f"({r.get('stability_from')})"]
    tot = sorted(r["totals"].items(), key=lambda kv: kv[1]["suppression"])
    for law, t in tot[:8]:
        out.append(f"  {law}: suppression {t['suppression']:g} in all; back {t['factories_back']:g} factories, "
                   f"{t['resources_back']:g} resources{' (gate unknown)' if t['open'] is None else ''}"
                   f"{' (resistance left unsuppressed)' if law in r['unsuppressed_laws'] else ''}")
    out.append(f"  least garrison: {r['least_garrison_law']}; default law {r['default_law']}")
    for s in sorted(r["states"], key=lambda s: -s["laws"][0]["suppression"] if s["laws"] else 0)[:6]:
        top = s["laws"][0] if s["laws"] else {}
        out.append(f"    {s['name']} (VP {s['vp']:g}): {top.get('law')} target {top.get('target')}% -> "
                   f"suppression {top.get('suppression')}")
    if r["unknown_gates"]:
        out.append(f"  laws with a gate this reader cannot judge: {', '.join(r['unknown_gates'])}")
    return out

