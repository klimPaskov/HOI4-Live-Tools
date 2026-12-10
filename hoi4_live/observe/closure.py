"""Why an issue ended, and which orders were about it (issue pipeline integrity, class C4).

An issue's condition can stop being seen for a good reason (the state is defended, the slot is
used, the army has its order) or a bad one (the state was lost, the army destroyed, the battle
lost). Closing every disappearance as `resolved` turned defeats into fixes: live1206b I0215 (a
threatened own state) was "resolved" in the hour the state fell, the last unrelated air order was
credited and a `*_worked` lesson was stored at confidence 1.0.

One rule over all issue classes. Each class declares the KIND of its subject (issue_rules
SUBJECT_KIND); each kind has one reader that looks at the snapshot in which the condition ended
and names the CAUSE. The cause gives the outcome:

  resolved        a good cause (GOOD_CAUSES); only those in FIX_CAUSES may teach "worked"
  failed          the subject was lost (LOSS_CAUSES): a failure lesson, never a worked one
  ended_unknown   the snapshot cannot tell, or the class declares no subject kind

An order is credited to an issue ("acted") only when its target is the issue's subject: same
state, army, group, province or country. A pool issue (a capacity of our own: a slot, factories,
experience) has no target to name; there the owning lane's order kind is the match, as before.

General for any country and mod: nothing here names a tag, a state or a date.
"""
from __future__ import annotations

RESOLVED, FAILED, ENDED_UNKNOWN = "resolved", "failed", "ended_unknown"
CLOSED = (RESOLVED, FAILED, ENDED_UNKNOWN)

# causes whose close is `resolved`; those in FIX_CAUSES are the condition answered (a lesson may
# say "worked" when a matching order came before); the others are good for us but nobody's fix
FIX_CAUSES = ("defended", "retaken", "answered", "used", "passed", "reorganised", "supplied", "spread", "halted")
GOOD_CAUSES = FIX_CAUSES + ("threat_gone", "won", "met_late")
# causes whose close is `failed`: the subject was lost
LOSS_CAUSES = ("lost", "army_gone", "group_gone", "battle_lost", "sunk", "shot_down", "ran_out", "need_lost",
               "destroyed", "starved_out")


# the order kinds that can bring a cause about: a state is retaken or defended only by land forces
# (an air rebase naming the state is credit, not the fix: bed c9r-b0b I0043)
CAUSE_ORDERS = {"retaken": ("army",), "defended": ("army",)}


def fix_matches(issue):
    """Did an order able to bring the issue's cause about pass? (a worked lesson needs one)."""
    need = CAUSE_ORDERS.get(issue.get("cause"))
    if need is None:
        return True
    return any(str(k).startswith(need) for k in issue.get("fix_kinds") or [])


def outcome_of(cause):
    if cause in GOOD_CAUSES:
        return RESOLVED
    if cause in LOSS_CAUSES:
        return FAILED
    return ENDED_UNKNOWN


def is_closed(issue):
    return (issue or {}).get("state") in CLOSED


# --- targets of an order -------------------------------------------------------------------------

# the fields of an executor action (game-actions.jsonl `action`) that name a target of each kind
TARGET_FIELDS = {
    "state": ("state_id", "states", "from_state", "from_states", "to_state", "via_state"),
    "army": ("army", "source", "target", "armies", "into"),
    "group": ("army", "group", "armies"),
    "province": ("province_id", "province", "provinces"),
    "enemy": ("country", "tag", "target_country"),
    "fleet": ("fleet", "task_force", "task_forces", "subject", "to_fleet", "fleets"),
    "wing": ("wing", "wings", "air_wing", "air_wings"),
    "equipment": ("equipment", "archetype", "equipment_type"),
    "stack": ("province_id", "province", "provinces", "from_province"),
    "supply": ("army", "armies", "source"),
    "checkpoint": ("checkpoint", "checkpoint_id"),
}


def _flat(v):
    if v is None:
        return
    if isinstance(v, (list, tuple, set)):
        for x in v:
            yield from _flat(x)
    elif isinstance(v, dict):
        return
    else:
        yield str(v)


def targets(action, kind):
    """The values of `action` that name a subject of `kind` (as strings)."""
    out = set()
    if not isinstance(action, dict):
        return out
    for f in TARGET_FIELDS.get(kind, ()):
        out.update(_flat(action.get(f)))
    return out


def matches(issue, action, lane_kind_match):
    """Is `action` about `issue`? `lane_kind_match`: the action's kind belongs to the issue's lane.

    - pool subjects, and aggregate findings of a unit kind that name no unit: the lane's order kind
      is the match (the order spends that capacity);
    - declared subjects (state, army, group, province, enemy, fleet, wing, equipment, stack, supply):
      the order names the subject or one of the finding's named members;
    - undeclared classes: an order that names the issue's subject in any target field, else none.
    """
    from . import issue_rules as R
    if not lane_kind_match:
        return False
    kind = R.subject_kind(issue.get("code") or "")
    if kind == "pool":
        return True
    names = set(members(issue))
    if not names:
        # an aggregate finding of a unit kind names nothing: like a pool, the lane's order kind
        return kind in AGGREGATE_KINDS
    if kind in TARGET_FIELDS:
        return bool(names & targets(action, kind))
    return any(names & targets(action, k) for k in TARGET_FIELDS)


# our own orders that make a unit's name disappear without a loss (whoever sent them: the
# executor, a player tool or a hand order the roster shows)
REORG_KINDS = ("army_merge", "army_rename", "army_group_create", "division_disband", "fleet_merge",
               "fleet_rename", "fleet_split", "air_wing_merge", "air_merge")


def is_reorg(kind):
    return str(kind or "").startswith(REORG_KINDS)


# the fields of such an order that name a unit that may vanish by it (a merge's source, a rename's
# old name, the army a disband empties, the task forces merged into a fleet); never the target
VANISH_FIELDS = ("source", "sources", "army", "group", "task_forces", "task_force", "wing", "wings", "from")


def reorg_names(action):
    """The unit names an order of ours reorganises (the names that may vanish because of it)."""
    out = set()
    if isinstance(action, dict):
        for f in VANISH_FIELDS:
            out.update(_flat(action.get(f)))
    return out


# --- readers: why did the condition end? -------------------------------------------------------


def members(issue):
    """The named units, states or items an issue is about: the names its finding listed
    (numbers.members: an aggregate finding such as "3 task forces on hold", or the wings flying over
    a region), else its subject."""
    from . import issue_rules as R
    m = (issue.get("numbers") or {}).get("members")
    if isinstance(m, (list, tuple)) and m:
        return [str(x) for x in m]
    s = issue.get("subject")
    if s in (None, "") or str(s) == R.alert_name(str(issue.get("code") or "")):
        return []   # a game alert's subject is its own name, not a unit
    return [str(s)]


def _before(prev):
    """The newest earlier snapshot: the last one in which the condition was still seen."""
    prev = list(prev or [])
    return prev[-1] if prev else None


def _wars(snap):
    w = (snap or {}).get("wars")
    if not isinstance(w, dict):
        return None
    if not any(k in w for k in ("threatened", "own_states_lost", "states_controlled")):
        return None
    return w


def _state_sets(w):
    lost = {str(s.get("state") if isinstance(s, dict) else s) for s in w.get("own_states_lost") or []}
    ctrl = w.get("states_controlled")
    ctrl = {str(s) for s in ctrl} if isinstance(ctrl, list) and ctrl else None
    return lost, ctrl


def wars_occupancy(snap):
    """(occupied, ours) from a snapshot's wars read: the own states the enemy holds and the states we control,
    as state-id strings; either is None when the read does not carry it (a light read has no control list)."""
    w = _wars(snap)
    if w is None or "own_states_lost" not in w:
        return None, None
    lost, ctrl = _state_sets(w)
    return lost, (ctrl - lost if ctrl is not None else None)


def wars_answer_occupancy(body):
    """(occupied, None) from a hoi4_wars answer: its occupied_own_states, only when the list is not cut."""
    if not isinstance(body, dict) or body.get("occupied_own_states_truncated") or \
            not isinstance(body.get("occupied_own_states"), list):
        return None, None
    return {str(s.get("state_id", s.get("state")) if isinstance(s, dict) else s)
            for s in body["occupied_own_states"]}, None


def _enemy_held(w):
    """States an enemy controls as the wars read shows them: our own states held by the enemy
    (own_states_lost) and the far side of every hostile border."""
    held = set()
    for b in w.get("borders") or []:
        if isinstance(b, dict) and b.get("hostile"):
            held.update(str(s) for s in b.get("their_states") or [])
    return held


def read_state(issue, snap, prev):
    """A state we held: lost to the enemy (failed: in own_states_lost, or on the far side of a
    hostile border), defended or retaken (fixes), no longer on a hostile border while ours (good,
    nobody's fix), or out of our hands with no enemy seen holding it (peace, a puppet: unknown)."""
    w = _wars(snap)
    if w is None:
        return "unreadable"
    subject = str(issue.get("subject"))
    lost, ctrl = _state_sets(w)
    enemy = lost | _enemy_held(w)
    code = issue.get("code") or ""
    if code.startswith("own_state_enemy_held"):
        if ctrl is not None and subject in ctrl:
            return "retaken"
        if subject in enemy:
            return "unreadable"  # still held by the enemy and yet not found: a torn read
        return "left_our_hands" if ctrl is not None else "unreadable"
    if subject in enemy:
        return "lost"
    if ctrl is not None and subject not in ctrl:
        return "left_our_hands"
    for t in w.get("threatened") or []:
        if str(t.get("state")) == subject:
            return "defended" if t.get("defended") is not False else "unreadable"
    if ctrl is None and not lost and not w.get("threatened"):
        return "unreadable"
    return "threat_gone"


def _battle_rows(snap):
    b = (snap or {}).get("battles")
    if not isinstance(b, dict) or b.get("readable") is False or not isinstance(b.get("list"), list):
        return None
    return b["list"]


def read_battle(issue, snap, prev):
    """A battle (subject: its province). Still fought: the condition was answered. Ended: lost when
    we defended and the province's state is no longer ours, won when we attacked and now hold the
    state; any other end the snapshot cannot judge."""
    rows = _battle_rows(snap)
    if rows is None:
        return "unreadable"
    subject = str(issue.get("subject"))
    if any(str(r.get("province")) == subject for r in rows):
        return "answered"
    before = None
    for p in reversed(list(prev or [])):
        pr = _battle_rows(p) or []
        before = next((r for r in pr if str(r.get("province")) == subject), None)
        if before is not None:
            break
    w = _wars(snap)
    if before is None or w is None or before.get("state") is None:
        return "battle_ended"
    lost, ctrl = _state_sets(w)
    st = str(before.get("state"))
    if before.get("we") == "defender" and st in (lost | _enemy_held(w)):
        return "battle_lost"
    if before.get("we") == "attacker" and ctrl is not None and st in ctrl:
        return "won"
    return "battle_ended"


def read_enemy(issue, snap, prev):
    """A country we fight (losing exchange, flat victory points): beaten, still fought (the trend
    turned), or no longer at war for a reason the snapshot does not say."""
    w = (snap or {}).get("wars")
    if not isinstance(w, dict):
        return "unreadable"
    tag = str(issue.get("subject"))
    if tag in {str(x) for x in (w.get("capitulated") or []) + (w.get("won") or [])}:
        return "won"
    e = (w.get("per_enemy") or {}).get(tag) or {}
    if e.get("at_war"):
        return "answered"
    return "war_over"


# --- units: armies, army groups, fleets (task forces), air wings ---------------------------------
# One rule for every unit kind. The unit is still in the roster: its condition was answered. It is
# gone: our own order (recorded, any sender) or the roster (its divisions, armies, ships or planes
# still there under another name) says reorganised; otherwise it was lost.


def _rows(snap, *path):
    v = snap or {}
    for p in path:
        v = v.get(p) if isinstance(v, dict) else None
    return v if isinstance(v, list) else None


def _roster_army(snap):
    rows = _rows(snap, "land", "armies")
    return None if rows is None else {str(r.get("army")): r for r in rows if isinstance(r, dict)}


def _roster_group(snap):
    rows = _rows(snap, "land", "groups")
    return None if rows is None else {str(r.get("group")): r for r in rows if isinstance(r, dict)}


def _roster_fleet(snap):
    rows = _rows(snap, "navy", "fleets")
    if rows is None:
        return None
    out = {}
    for f in rows:
        if not isinstance(f, dict):
            continue
        tfs = [t for t in f.get("task_forces") or [] if isinstance(t, dict)]
        if f.get("fleet") is not None:
            out[str(f["fleet"]).strip()] = {"strength": sum(t.get("ships") or 0 for t in tfs)}
        for t in tfs:
            out[str(t.get("name")).strip()] = {"strength": t.get("ships") or 0}
    return out


def _roster_wing(snap):
    rows = _rows(snap, "air", "wings")
    if rows is None:
        return None
    return {str(w.get("wing")).strip(): {"strength": w.get("aircraft") or 0} for w in rows if isinstance(w, dict)}


ROSTERS = {"army": _roster_army, "group": _roster_group, "fleet": _roster_fleet, "wing": _roster_wing}
UNIT_LOSS = {"army": "army_gone", "group": "group_gone", "fleet": "sunk", "wing": "shot_down"}


def _division_ids(snap, armies=None):
    rows = _rows(snap, "land", "divisions")
    if rows is None:
        return None
    return {str(d.get("id")) for d in rows if isinstance(d, dict) and d.get("id") is not None
            and (armies is None or str(d.get("army")) in armies)}


def _total(roster):
    """The strength a roster holds: ships, aircraft, or an army's divisions."""
    return sum((r or {}).get("strength") or (r or {}).get("divisions") or 0 for r in roster.values())


def roster_kept(kind, gone, snap, before):
    """Does the roster show the gone units' contents still ours under other names (a merge, a rename,
    a regrouping, whoever ordered it)? True / False, or None when it cannot tell."""
    if before is None:
        return None
    gone = set(gone)
    if kind == "army":
        ids = _division_ids(before, gone)
        now = _division_ids(snap)
        if ids and now is not None:
            return len(ids & now) * 2 >= len(ids)
        return None
    if kind == "group":
        was = _roster_group(before) or {}
        armies = {str(a) for g in gone for a in (was.get(g) or {}).get("armies") or []}
        now = _roster_army(snap)
        if armies and now is not None:
            return len(armies & set(now)) * 2 >= len(armies)
        return None
    if kind in ("fleet", "wing"):
        was, now = ROSTERS[kind](before), ROSTERS[kind](snap)
        if not was or now is None:
            return None
        if kind == "fleet":   # task forces only: a fleet's total repeats its task forces
            was_tf = {n: r for n, r in was.items() if n not in _fleet_names(before)}
            now_tf = {n: r for n, r in now.items() if n not in _fleet_names(snap)}
        else:
            was_tf, now_tf = was, now
        lost_strength = sum((was.get(g) or {}).get("strength") or 0 for g in gone)
        if not lost_strength:
            return None
        return _total(was_tf) - _total(now_tf) < lost_strength / 2.0
    return None


def _fleet_names(snap):
    return {str(f.get("fleet")).strip() for f in _rows(snap, "navy", "fleets") or [] if isinstance(f, dict)}


def _divisions_in_battle(snap, divs):
    """Were any of these divisions (id -> province) in a battle province?"""
    rows = (snap or {}).get("battles")
    if not isinstance(rows, dict) or not isinstance(rows.get("list"), list):
        return None
    provs = {str(b.get("province")) for b in rows["list"] if isinstance(b, dict)}
    return any(str(p) in provs for p in divs.values())


def read_unit(kind):
    def reader(issue, snap, prev):
        roster = ROSTERS[kind](snap)
        if roster is None:
            return "unreadable"
        names = members(issue)
        if not names:
            return _read_unit_pool(kind, roster, snap, _before(prev))
        names = [n.strip() for n in names]
        if any(n in roster for n in names):
            return "answered"
        if issue.get("reorganised"):
            return "reorganised"   # our own recorded order merged, renamed or disbanded it
        before = _before(prev)
        kept = roster_kept(kind, names, snap, before)
        if kept:
            return "reorganised"   # its contents are still ours under another name
        if kind == "army" and kept is False:
            # its divisions are gone: lost in battle, or disbanded by a hand order nobody recorded
            divs = {str(d.get("id")): d.get("province") for d in _rows(before, "land", "divisions") or []
                    if isinstance(d, dict) and str(d.get("army")) in set(names)}
            if _divisions_in_battle(before, divs) is False and not _state_lost_under(snap, before, names):
                return "vanished"
        return UNIT_LOSS[kind]
    reader.__name__ = "read_" + kind
    return reader


def _state_lost_under(snap, before, names):
    w = _wars(snap)
    if w is None:
        return False
    lost = _state_sets(w)[0] | _enemy_held(w)
    states = {str(d.get("state")) for d in _rows(before, "land", "divisions") or []
              if isinstance(d, dict) and str(d.get("army")) in set(names)}
    return bool(states & lost)


def _read_unit_pool(kind, roster, snap, before):
    """An aggregate unit finding with no names ("3 task forces on hold"): the condition ended with as
    many units of the kind as before: they were used; with fewer the snapshot cannot tell used from
    lost."""
    was = ROSTERS[kind](before) if before is not None else None
    if was is None:
        return "unreadable"
    if len(roster) >= len(was):
        return "used"
    tops = _fleet_names(before) | _fleet_names(snap) if kind == "fleet" else set()
    s_was = _total({n: r for n, r in was.items() if n not in tops})
    s_now = _total({n: r for n, r in roster.items() if n not in tops})
    if s_was and s_now >= s_was:
        return "reorganised"   # fewer units holding as much as before: merged, nothing lost
    return "fewer_units"


read_army, read_group = read_unit("army"), read_unit("group")
read_fleet, read_wing = read_unit("fleet"), read_unit("wing")


# --- equipment of the divisions ------------------------------------------------------------------


def _stock_rows(snap):
    rows = _rows(snap, "production", "stockpile")
    return None if rows is None else {str(r.get("archetype")): r for r in rows if isinstance(r, dict)}


def _division_count(snap):
    land = (snap or {}).get("land")
    if not isinstance(land, dict):
        return None
    n = land.get("division_count")
    if isinstance(n, (int, float)):
        return n
    rows = land.get("divisions")
    return len(rows) if isinstance(rows, list) else None


def read_equipment(issue, snap, prev):
    """An equipment archetype the divisions lack or burn (subject: the archetype; none for the game's
    aggregate alert). Its stock covers the field again with the field as large as before: supplied.
    The stock ran dry: ran_out. The shortfall closed with an empty stock because the field shrank:
    the divisions that needed it were lost (need_lost)."""
    rows = _stock_rows(snap)
    if rows is None:
        return "unreadable"
    names = members(issue)
    picked = [rows[n] for n in names if n in rows] if names else list(rows.values())
    if not picked:
        return "unreadable"
    short = sum(r.get("fielded_short") or 0 for r in picked)
    stock = sum(r.get("stockpile") or 0 for r in picked)
    was, now = _division_count(_before(prev)), _division_count(snap)
    if not names:
        # the game's aggregate alert: the field's whole shortfall against the last sighting
        b = _stock_rows(_before(prev))
        if b is None:
            return "unreadable"
        short_was = sum(r.get("fielded_short") or 0 for r in b.values())
        if short >= short_was:
            return "unreadable"
        return "need_lost" if was is not None and now is not None and now < was else "supplied"
    if short > 0 and stock <= 0:
        return "ran_out"
    if stock <= 0 and was is not None and now is not None and now < was:
        return "need_lost"
    return "supplied"


# --- overstacked provinces -----------------------------------------------------------------------


def _division_rows(snap):
    rows = _rows(snap, "land", "divisions")
    return None if rows is None else [d for d in rows if isinstance(d, dict)]


def read_stack(issue, snap, prev):
    """A province with more divisions than it supplies (subject: the province). Its state fell: lost.
    The divisions that stood there are mostly still ours: spread (they moved, or the supply rose).
    Most of them are gone: destroyed."""
    st = (snap or {}).get("stacking")
    if not isinstance(st, dict) or not isinstance(st.get("provinces"), list):
        return "unreadable"
    subject = str(issue.get("subject"))
    before = _before(prev)
    row = next((p for p in (_rows(before, "stacking", "provinces") or []) if str(p.get("province")) == subject), None)
    w = _wars(snap)
    if row is not None and row.get("state") is not None and w is not None:
        if str(row["state"]) in (_state_sets(w)[0] | _enemy_held(w)):
            return "lost"
    was = [str(d.get("id")) for d in _division_rows(before) or [] if str(d.get("province")) == subject
           and d.get("id") is not None]
    now = _division_rows(snap)
    if was and now is not None:
        here = {str(d.get("id")) for d in now}
        return "spread" if len(set(was) & here) * 2 >= len(was) else "destroyed"
    n_was, n_now = _division_count(before), _division_count(snap)
    if n_was is not None and n_now is not None and row is not None:
        # no division ids: the field may shrink by at most the province's excess at a spread
        return "spread" if n_was - n_now < (row.get("divisions") or 0) / 2.0 else "destroyed"
    return "unreadable"


# --- supply --------------------------------------------------------------------------------------


def _supply_of(snap, army):
    if army:
        r = (_roster_army(snap) or {}).get(army)
        return None if r is None else r.get("supply_mean")
    st = (snap or {}).get("stacking")
    return st.get("supply_mean") if isinstance(st, dict) else None


def _attacking(snap, army):
    """Is the army (or any army) executing an attack? None when the snapshot cannot tell."""
    roster = _roster_army(snap)
    if roster is None:
        return None
    rows = [roster[army]] if army and army in roster else ([] if army else list(roster.values()))
    if army and not rows:
        return None
    return any(r.get("executing") or any((o or {}).get("offensives") for o in r.get("orders") or [])
               for r in rows)


def read_supply(issue, snap, prev):
    """Supply of an army (subject: its name) or of the whole field (no subject). The army is gone: as
    for any army. Some of its divisions are gone and the survivors are no better supplied than
    before: the read rose only because the starving divisions were lost (starved_out). Otherwise the
    supply recovered (supplied), or it did not and the attack that starved it stopped (halted); a flat
    supply with the attack still on is an unknown end (supply_flat)."""
    army = str(issue.get("subject")) if issue.get("subject") not in (None, "") else None
    if army:
        roster = _roster_army(snap)
        if roster is None:
            return "unreadable"
        if army not in roster:
            c = read_army(issue, snap, prev)
            return c if c != "answered" else "unreadable"
    before = _before(prev)
    divs = [d for d in _division_rows(before) or [] if d.get("id") is not None and d.get("supply") is not None
            and (army is None or str(d.get("army")) == army)]
    now = _division_rows(snap)
    if divs and now is not None:
        sup_now = {str(d.get("id")): d.get("supply") for d in now}
        gone = [d for d in divs if str(d["id"]) not in sup_now]
        kept = [d for d in divs if str(d["id"]) in sup_now and sup_now[str(d["id"])] is not None]
        if gone:
            # the survivors are no better supplied than before: the read rose only because the
            # starving divisions are gone
            was = sum(d["supply"] for d in kept) / len(kept) if kept else None
            is_ = sum(sup_now[str(d["id"])] for d in kept) / len(kept) if kept else None
            if was is None or is_ <= was:
                return "starved_out"
            return "supplied"
    s_was, s_now = _supply_of(before, army), _supply_of(snap, army)
    if s_was is None or s_now is None:
        return "unreadable"
    if s_now > s_was:
        return "supplied"
    if _attacking(before, army) and _attacking(snap, army) is False:
        return "halted"
    return "supply_flat"


def read_checkpoint(issue, snap, prev):
    """A dated plan checkpoint past and not met (subject: its id). It is no capacity to be used: it
    ends well only when the executor settles it met (late: good, nobody's fix); otherwise the plan
    dropped or changed it (unknown). Bed c9r-b0b I0105: a 1937 factory checkpoint closed `used` and
    taught "worked" at 0.999 after an unrelated railway order."""
    return "met_late" if issue.get("met") else "dropped"


def read_pool(issue, snap, prev):
    return "used"


READERS = {"state": read_state, "army": read_army, "group": read_group, "province": read_battle,
           "enemy": read_enemy, "pool": read_pool, "fleet": read_fleet, "wing": read_wing,
           "equipment": read_equipment, "stack": read_stack, "supply": read_supply,
           "checkpoint": read_checkpoint}
# kinds whose reader also judges a finding that names no subject (an aggregate count)
AGGREGATE_KINDS = ("pool", "army", "group", "fleet", "wing", "equipment", "supply")


def judge(issue, snap, prev=()):
    """(outcome, cause) for an issue whose condition is no longer seen in `snap`."""
    from . import issue_rules as R
    kind = R.subject_kind(issue.get("code") or "")
    reader = READERS.get(kind)
    if reader is None:
        return ENDED_UNKNOWN, "undeclared"
    if kind not in AGGREGATE_KINDS and not issue.get("subject"):
        return ENDED_UNKNOWN, "no_subject"
    try:
        cause = reader(issue, snap, prev)
    except Exception:  # a malformed snapshot part is an unknown end, never a stop
        cause = "unreadable"
    return outcome_of(cause), cause


# --- echoes ------------------------------------------------------------------------------------

ECHO_PREFIX = "issue:"
ECHO_CODES = ("lane_wait_outlived", "lane_silent")


def echo_parent(code, subject):
    """The key of the issue an echo row repeats, else None.

    The executor turns open issues no lane owns into wake rows `issue:<key>` (native
    plan_issues.rs wake_rows); they come back in the next snapshot's omissions, and a lane wait on
    such a row comes back as `lane_wait_outlived` / `lane_silent` with subject `issue:<key>`. Both
    are the parent issue seen again, not new faults."""
    code = str(code or "")
    if code.startswith(ECHO_PREFIX):
        return code[len(ECHO_PREFIX):] or None
    if code in ECHO_CODES and str(subject or "").startswith(ECHO_PREFIX):
        return str(subject)[len(ECHO_PREFIX):] or None
    return None
