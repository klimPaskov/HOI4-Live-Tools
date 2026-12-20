"""What the game offers NOW for each pick slot, read when the plan's keys no longer fit (a refused key, a change of
government, an idle slot), so the planner chooses from it instead of keeping keys the game refuses.

Stream 2 (1941.09.21): after the capitulation every focus, design and adviser key of the plan was refused and the
packet's focus menu listed 15 focuses with availability unknown (only the plan's own keys were ever asked), so the
planner had nothing to choose from for four game years.

    read(call, plan, snap, facts=None) -> {"focus": [keys available now], "focus_unknown": [...],
                                           "research": [techs], "production": [equipment ids producible],
                                           "politics": [offered ideas], "decisions": [enabled, no plan entry],
                                           "read_at": date, "why": {...}}

Only read tools that take no input and never pause: hoi4_focus_list (the own tree's keys), hoi4_focus_available
(32 keys a call, at most FOCUS_CALLS calls, candidates whose prerequisites the completed set meets first when the
game files are loaded), hoi4_designs (own designs, not obsolete: their hull/chassis/equipment type). Politics and
decisions come from what the executor already read (its politics report and the decisions alert in the feed). No
tag, key or mod name in here: every key comes from the reads.
"""

FOCUS_BATCH = 32
FOCUS_CALLS = 4
LIST_PAGES = 8


def _focus_candidates(call, plan, snap, facts):
    done = set(snap.get("focuses_done") or [])
    keys = []
    if facts is not None:
        from .horizon import planned_focuses
        tree = facts.focus_tree(planned_focuses(plan) + sorted(done))
        for key, row in sorted(tree.items()):
            if key in done:
                continue
            groups = [g for g in row.get("prereq") or [] if g]
            if all(set(g) & done for g in groups) and not (set(row.get("exclusive") or ()) & done):
                keys.append(key)
    if not keys:
        offset = 0
        for _ in range(LIST_PAGES):
            err, body = call("hoi4_focus_list", {"offset": offset, "limit": 200}) if offset else \
                call("hoi4_focus_list", {})
            if err or not isinstance(body, dict):
                break
            for row in body.get("focuses") or body.get("keys") or []:
                key = row.get("key") or row.get("focus") if isinstance(row, dict) else row
                if isinstance(key, str) and key not in done:
                    keys.append(key)
            nxt = body.get("next_offset")
            if not isinstance(nxt, int) or nxt <= offset:
                break
            offset = nxt
    return keys


def read_focus(call, plan, snap, facts=None):
    """(available, unknown, unavailable{key: why}) for the candidates of the own tree."""
    keys = _focus_candidates(call, plan, snap, facts)
    available, unknown, unavailable = [], [], {}
    answered = 0
    for n in range(0, min(len(keys), FOCUS_BATCH * FOCUS_CALLS), FOCUS_BATCH):
        err, body = call("hoi4_focus_available", {"focuses": keys[n:n + FOCUS_BATCH]})
        if err or not isinstance(body, dict):
            continue
        answered += 1
        for row in body.get("focuses") or []:
            key, state = row.get("focus"), row.get("state")
            if not key:
                continue
            if state == "available":
                available.append(key)
            elif state == "unavailable":
                unavailable[key] = "; ".join(map(str, row.get("why") or []))[:160]
            else:
                unknown.append(key)
    if keys and not answered:
        # no read answered: the game's offers are unknown, not empty (c10b-b9f3fcdf 1936.02.08: an empty read was
        # taken for "the game offers none of the plan's focuses" and the path was re-planned)
        return None, None, None
    return available, unknown, unavailable


def read_designs(call):
    """Equipment types the country has a usable design of (hoi4_designs: not obsolete)."""
    err, body = call("hoi4_designs", {})
    if err or not isinstance(body, dict):
        return None
    out = []
    for row in body.get("designs") or []:
        if not isinstance(row, dict) or row.get("obsolete"):
            continue
        key = row.get("hull_or_chassis") or row.get("equipment") or row.get("type")
        if isinstance(key, str) and key not in out:
            out.append(key)
    return out


def read(call, plan, snap, facts=None, domains=("focus", "production", "politics", "decisions", "research")):
    out = {"read_at": snap.get("date"), "why": {}}
    if "focus" in domains:
        av, unk, unav = read_focus(call, plan, snap, facts)
        if av is None:
            out["why"]["focus"] = "no focus availability read answered: the offers are unknown"
        else:
            out["focus"], out["focus_unknown"], out["focus_unavailable"] = av, unk, unav
    if "production" in domains:
        designs = read_designs(call)
        if designs is not None:
            out["production"] = designs
        else:
            out["why"]["production"] = "hoi4_designs not readable: the producible list is unknown"
    if "research" in domains:
        out["research"] = sorted(snap.get("available_techs") or {})
    if "politics" in domains:
        report = snap.get("politics_report") or {}
        offers = report.get("offers")
        ideas = []
        for row in offers or []:
            if isinstance(row, dict):
                for idea in row.get("ideas") or row.get("offered") or []:
                    key = idea.get("idea") if isinstance(idea, dict) else idea
                    enabled = idea.get("enabled", True) if isinstance(idea, dict) else True
                    if isinstance(key, str) and enabled and key not in ideas:
                        ideas.append(key)
            elif isinstance(row, str):
                ideas.append(row)
        out["politics"] = ideas
        if not ideas:
            out["why"]["politics"] = "the executor's politics report lists no offered idea yet"
    if "decisions" in domains:
        out["decisions"] = list(snap.get("decisions_unplanned") or [])
    return out


def family(equipment):
    """The equipment family of a versioned id: medium_tank_chassis_2 -> medium_tank_chassis."""
    head, _, tail = str(equipment).rpartition("_")
    return head if tail.isdigit() and head else str(equipment)
