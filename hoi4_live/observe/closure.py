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
FIX_CAUSES = ("defended", "retaken", "answered", "used", "passed", "reorganised")
GOOD_CAUSES = FIX_CAUSES + ("threat_gone", "won")
# causes whose close is `failed`: the subject was lost
LOSS_CAUSES = ("lost", "army_gone", "group_gone", "battle_lost")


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

    - pool subjects: the lane's order kind is the match (the order spends that capacity);
    - declared subjects (state, army, group, province, enemy): the order names the subject;
    - undeclared classes: an order that names the issue's subject in any target field, else none.
    """
    from . import issue_rules as R
    if not lane_kind_match:
        return False
    kind = R.subject_kind(issue.get("code") or "")
    subject = issue.get("subject")
    if kind == "pool":
        return True
    if subject is None or subject == "":
        return False
    subject = str(subject)
    if kind in TARGET_FIELDS:
        return subject in targets(action, kind)
    return any(subject in targets(action, k) for k in TARGET_FIELDS)


# our own orders that make an army or group name disappear without a loss
REORG_KINDS = ("army_merge", "army_rename", "army_group_create", "division_disband")


# --- readers: why did the condition end? -------------------------------------------------------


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


def _names(rows, field):
    return {str(r.get(field)) for r in rows or [] if isinstance(r, dict) and r.get(field) is not None}


def read_army(issue, snap, prev):
    land = (snap or {}).get("land")
    if not isinstance(land, dict) or not isinstance(land.get("armies"), list):
        return "unreadable"
    if str(issue.get("subject")) in _names(land["armies"], "army"):
        return "answered"
    if issue.get("reorganised"):
        return "reorganised"   # our own verified order merged, renamed or disbanded it
    return "army_gone"


def read_group(issue, snap, prev):
    land = (snap or {}).get("land")
    if not isinstance(land, dict) or not isinstance(land.get("groups"), list):
        return "unreadable"
    if str(issue.get("subject")) in _names(land["groups"], "group"):
        return "answered"
    if issue.get("reorganised"):
        return "reorganised"
    return "group_gone"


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


def read_pool(issue, snap, prev):
    return "used"


READERS = {"state": read_state, "army": read_army, "group": read_group, "province": read_battle,
           "enemy": read_enemy, "pool": read_pool}


def judge(issue, snap, prev=()):
    """(outcome, cause) for an issue whose condition is no longer seen in `snap`."""
    from . import issue_rules as R
    kind = R.subject_kind(issue.get("code") or "")
    reader = READERS.get(kind)
    if reader is None:
        return ENDED_UNKNOWN, "undeclared"
    if kind != "pool" and not issue.get("subject"):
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
