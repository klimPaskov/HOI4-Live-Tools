"""Plan as prior, never a precondition: the lint's skeleton mode.

A skeleton plan (strategist/assemble.py without a reference) carries only what the route derives. Every other
section is ABSENT on purpose: the runtime's owners decide there. In this mode an error that concerns an absent
prior section is reported as info "owner decides: <owner>" when the executor acts in that domain with no rows,
and stays an error, marked "runtime cannot act without it", where the executor goes idle without rows. Errors
on sections the plan does carry stay as they are. The list of sections that stay errors is the generality debt:
what the reference plan still supplies that the runtime cannot do alone.

Turn it on with `lint_plan.py --skeleton` or `_validator.priors = "owner_decides"` in the plan.

RUNTIME is the executor's behaviour with the key missing, read from native/src (13 Dec, c10/strategist at
64e60750); each row names the function and file. Update it when an owner lands for an idle domain.
"""
import re

ACTS, PARTIAL, IDLE = "acts", "partial", "idle"

# section -> (verdict, who decides / what is missing, evidence in native/src)
RUNTIME = {
    "focus_path": (ACTS, "focus owner (best focus the tree lets start)", "plan_lane_focus.rs focus_owner_fill"),
    "focus_when": (ACTS, "focus owner", "plan_lane_focus.rs focus_owner_fill"),
    "research_path": (ACTS, "research owner (owners::tech_value catalogue fallback)", "plan_lane_research.rs 407-500"),
    "research_priority": (ACTS, "research owner", "plan_lane_research.rs 407-500"),
    "doctrines": (ACTS, "doctrine owner (owners::Doctrines)", "plan_lane_extras.rs doctrine_fill"),
    "construction": (ACTS, "construction owner (owners::construction_default)", "plan_lane_construction.rs 600-610"),
    "construction_plan": (ACTS, "construction owner (owners::construction_default)", "plan_lane_construction.rs 600-610"),
    "production": (PARTIAL, "balance rule feeds free factories to existing lines and may open a line by base type; "
                            "no line is added or removed by need", "plan_manage.rs balance_once, feed_choice"),
    "stockpile_targets": (ACTS, "balance rule defaults", "plan_manage.rs balance_once"),
    "politics": (ACTS, "politics_auto (pick_value)", "plan_manage.rs politics_by_value"),
    "politics_auto": (ACTS, "politics_auto on by default", "plan_manage.rs 9715"),
    "decisions": (ACTS, "decisions by value on the game's decisions_available alert", "plan_lane_decisions.rs take_by_value"),
    "decision_rules": (ACTS, "decisions by value", "plan_lane_decisions.rs take_by_value"),
    "commanders": (ACTS, "command power on the generals leading most divisions", "plan_seams.rs 700-729"),
    "xp_budget": (ACTS, "doctrines spend experience freely (no exercises)", "plan_xp.rs 173"),
    "horizons": (ACTS, "nothing reads horizons at run time (a planning frame)", "lint only"),
    "intelligence": (PARTIAL, "operatives and decryption on the game's alerts; no agency, upgrades or networks",
                     "plan_affairs.rs 5266-5284"),
    "air_plan": (PARTIAL, "wings attach to armies at war; no missions or air situation without rows",
                 "plan_military.rs air_attach_rule; plan_lane_air_war.rs 413"),
    "air": (PARTIAL, "wings attach to armies at war", "plan_military.rs air_attach_rule"),
    "operations": (PARTIAL, "the unit lane proposes a front operation from the war only with executor.core = true",
                   "exec_units/lane.rs 380-397; plan_run.rs 17746"),
    "training": (IDLE, "nothing is trained", "plan_manage.rs training_step 1762-1773"),
    "templates": (IDLE, "no template is made or edited", "plan_manage.rs templates_step 2600"),
    "designs": (IDLE, "no design is made", "plan_affairs.rs designs_step 458"),
    "force_design": (IDLE, "paces training only, and training is idle", "plan_manage.rs 2163"),
    "army_layout": (IDLE, "no army is laid out", "plan_lane_layout.rs 20, 447"),
    "formations": (IDLE, "notes only unless formations.act", "plan_divisions.rs 376"),
    "navy": (IDLE, "no fleet, mission, admiral or repair", "plan_military.rs 4361"),
    "trade": (IDLE, "no purchase or import", "plan_affairs.rs 4007; plan_manage.rs 5664"),
    "diplomacy": (IDLE, "no justification or declaration", "plan_affairs.rs diplomacy_items 1945"),
    "invasions": (IDLE, "no naval invasion without rows", "plan rows only"),
    "_coverage": (ACTS, "a planning checklist: nothing reads it at run time", "lint only"),
    "goal": (ACTS, "a planning goal: the stop guard reads checkpoints and capitulations", "lint only"),
    "manage": (ACTS, "every manage rule at its defaults", "plan_manage.rs"),
}

# rule family -> the sections it judges (when `where` names no section)
RULE_SECTIONS = {
    "production": ("production",), "politics": ("politics", "politics_auto"), "decision": ("decision_rules", "decisions"),
    "focus": ("focus_path",), "research": ("research_path",), "templates": ("templates",), "army": ("army_layout",),
    "force": ("force_design", "templates", "training"), "war": ("operations", "army_layout"), "plan": ("horizons",),
    "air": ("air_plan",), "navy": ("navy",), "trade": ("trade",), "construction": ("construction",),
    "intelligence": ("intelligence",), "doctrine": ("doctrines",), "training": ("training",),
}
# rule (or rule prefix) -> the sections it really judges, before `where` and the family
RULE_OVERRIDE = (
    ("diplomacy.borders_unheld", ("army_layout",)), ("war.guarantor", ("army_layout",)),
    ("war.hold_sector", ("army_layout",)), ("war.operation", ("operations", "army_layout")),
    ("war.attack_force", ("army_layout", "training")), ("war.objective_not_at_war", ("operations",)),
    ("force.air_bases", ("construction",)), ("force.air_doctrine", ("doctrines",)), ("force.air_fuel", ("templates",)),
    ("force.air", ("air_plan",)), ("force.navy", ("navy",)), ("force.sea", ("navy",)), ("force.idle_pp", ("politics_auto",)),
    ("force.exercise", ("xp_budget",)), ("force.budget", ("production",)), ("force.staff", ("templates",)),
    ("force.required", ("force_design",)), ("force", ("templates", "training")),
    ("navy", ("navy",)), ("coverage.checklist", ("_coverage",)), ("win.goal", ("goal",)),
    ("manage.thresholds", ("manage",)),
)
# rules on a PRESENT prior row whose owner acts anyway: the row's gate is the owner's to meet or skip
OWNER_TAKES_ROW = {"focus.condition_unchecked", "focus.available", "focus.idle", "focus.order", "focus.unconfirmed"}
WHERE = re.compile(r"^([a-z_]+)")
OWNED_BY = re.compile(r"set ([a-z_.,\[\]= ]+?)(?:, or write|$)")


def enabled(plan, flag=False):
    v = plan.get("_validator") if isinstance(plan.get("_validator"), dict) else {}
    return flag or v.get("priors") == "owner_decides"


def sections_of(f):
    rule = f.get("rule") or ""
    if rule == "manage.owner":
        # "<pool> has no owner: set a or b or c, or write manage.unowned_why.<pool> ...": the keys that own it
        m = OWNED_BY.search(f.get("message") or "")
        keys = re.findall(r"[a-z_]+", m.group(1)) if m else []
        return tuple(k for k in keys if k in RUNTIME) or ()
    if rule == "focus.condition" and re.search(r"plan's training|army strength|army manpower", f.get("message") or ""):
        return ("training",)        # a gate on army size: what trains the army decides it
    for pre, secs in RULE_OVERRIDE:
        if rule == pre or rule.startswith(pre + ".") or rule.startswith(pre + "_") or rule.startswith(pre):
            return secs
    m = WHERE.match(f.get("where") or "")
    if m and m.group(1) in RUNTIME:
        return (m.group(1),)
    fam = (f.get("rule") or "").split(".")[0]
    return RULE_SECTIONS.get(fam, ())


def reclassify(out, plan):
    """Errors on absent prior sections: info (owner decides) where the runtime acts, error (runtime cannot act)
    where it does not. Adds out["skeleton"] = {owner_decides, needs_rows, debt}."""
    decides, needs = {}, {}
    for f in out["findings"]:
        if f["severity"] != "error":
            continue
        if f.get("rule") in OWNER_TAKES_ROW and RUNTIME.get(sections_of(f)[0] if sections_of(f) else "", (None,))[0] == ACTS:
            s = sections_of(f)[0]
            f["severity"] = "info"
            f["message"] = f"owner decides ({s}: {RUNTIME[s][1]}; a listed row is a prior it skips when closed): " + f["message"]
            decides.setdefault(s, []).append(f["rule"])
            continue
        secs = sections_of(f)
        if f.get("rule") == "manage.owner" and not secs:
            f["message"] = "no owner inventoried for this pool (lint_skeleton.RUNTIME has no key for it): " + f["message"]
            needs.setdefault("(uninventoried pools)", []).append((f.get("where") or "").split(".")[-1])
            continue
        absent = [s for s in secs if s not in plan or plan.get(s) in (None, [], {})]
        if not secs or not absent:
            continue
        if len(absent) < len(secs):
            continue        # a key that owns it is in the plan
        idle = [s for s in absent if RUNTIME[s][0] == IDLE]
        if f.get("rule") == "manage.owner" and len(idle) < len(absent):
            idle = []       # any owning key the runtime acts on without rows owns the pool
        if idle:
            s = idle[0]
            f["message"] = f"runtime cannot act without it ({s}: {RUNTIME[s][1]}; {RUNTIME[s][2]}): " + f["message"]
            needs.setdefault(s, []).append(f["rule"])
            continue
        s = absent[0]
        f["severity"] = "info"
        f["message"] = f"owner decides ({s}: {RUNTIME[s][1]}): " + f["message"]
        decides.setdefault(s, []).append(f["rule"])
    out["errors"] = sum(1 for f in out["findings"] if f["severity"] == "error")
    out["warnings"] = sum(1 for f in out["findings"] if f["severity"] == "warning")
    out["infos"] = sum(1 for f in out["findings"] if f["severity"] == "info")
    absent_idle = sorted(s for s, (v, _, _) in RUNTIME.items() if v == IDLE and (s not in plan or plan.get(s) in (None, [], {})))
    absent_partial = sorted(s for s, (v, _, _) in RUNTIME.items() if v == PARTIAL and (s not in plan or plan.get(s) in (None, [], {})))
    out["skeleton"] = {"owner_decides": {k: sorted(set(v)) for k, v in sorted(decides.items())},
                       "needs_rows": {k: sorted(set(v)) for k, v in sorted(needs.items())},
                       "debt": {"idle_without_rows": {s: RUNTIME[s][1] for s in absent_idle},
                                "partial_without_rows": {s: RUNTIME[s][1] for s in absent_partial}}}
    return out
