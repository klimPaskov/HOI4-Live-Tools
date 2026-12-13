"""Does an issue still have a subject? Re-evaluation when the war state, the government or the country changes.

Stream 2 (c9q-S1936): Germany capitulated in 1941.09 and was at peace with 0 divisions for four game years, but
the monitor's open list at the end still carried 384 rows: battles "being lost" at provinces where nobody fought,
states "undefended" against France 1565 days after the peace, overstacked provinces with no division in them,
checkpoints of the old government's plan. Most came back every snapshot as the executor's own omission rows
(`duty:<class>:<subject>`), which the server kept listing after their subject was gone.

One rule over all classes, general for any country and mod:

  war_ended      a class that exists only at war (WAR_ONLY) while the snapshot reads no war
  subject_gone   the roster read (armies, groups, battles, enemies) is present and does not
                 carry the issue's subject; an overstacked province with no division of ours at all
  regime_changed the country's identity (its name: a new government, a capitulation, a puppet) or its war
                 state changed: the plan's dated checkpoints of the old regime are moot
  country_gone   the snapshot reads no state controlled and no division: every issue is moot

An issue closed for one of these causes is not raised again while the regime that closed it lasts (the
`moot` keys); the rows that keep arriving anyway are counted, so the server's stale rows show as one
technical issue (`stale_rows`) instead of hundreds.
"""
from __future__ import annotations

from . import closure
from . import issue_rules as R

MOOT_CAUSES = ("war_ended", "subject_gone", "regime_changed", "country_gone")

# classes that exist only while the country is at war
WAR_ONLY = frozenset((
    "battle_being_lost", "losing_exchange", "attacking_exhausted", "threatened_state_undefended",
    "front_without_divisions", "own_state_enemy_held", "victory_points_flat", "war_losing",
    "battle_reserve_waiting", "battle_across_river", "battle_low_organisation", "armies_idle_at_war",
    "war_orders_silent", "order_not_executing", "offensive_at_own_state", "offensive_off_line",
    "planning_near_zero", "fleet_training_at_war", "air_away_from_front", "operation_failing",
    "default_overcommitted", "cut", "supply_collapsing", "arrow_not_executing", "army_encirclement_risk",
    "planning_low_at_declaration", "army_outside_group_front", "province_overstacked_at_war",
))
# classes that belong to the plan of a regime (dated checkpoints): moot once the regime changes
REGIME_BOUND = frozenset(("checkpoint_missed",))


def split(code, subject=None):
    """(class name, subject) of an issue code: `duty:<class>:<subject>` (the executor's row), `game_alert:
    <name>[:<subject>]`, or `<class>` with the issue's own subject."""
    code = str(code or "")
    parts = code.split(":")
    if parts[0] in ("duty", "game_alert", "issue") and len(parts) > 1:
        name = parts[1]
        sub = ":".join(parts[2:]) or None
        if parts[0] == "game_alert" and sub == name:
            sub = None
        return name, subject if subject is not None else sub
    return parts[0], subject if subject is not None else (":".join(parts[1:]) or None)


def regime(snap):
    """The signature of the country's regime in a full snapshot: (country name, at war), or None unreadable."""
    country = snap.get("country") or snap.get("player")
    wars = snap.get("wars")
    if not country or not isinstance(wars, dict) or "at_war" not in wars:
        return None
    return (str(country), bool(wars.get("at_war")))


def country_gone(snap):
    land = snap.get("land") or {}
    w = snap.get("wars") or {}
    ctrl = w.get("states_controlled")
    return isinstance(ctrl, list) and not ctrl and land.get("division_count") == 0


def _names(rows, field):
    return {str(r.get(field)).strip() for r in rows if isinstance(r, dict) and r.get(field) is not None}


def subject_gone(name, subject, snap):
    """True when a read present in the snapshot shows the issue's subject no longer exists; False when it
    exists or the read is absent (an absent read is never taken as a loss)."""
    kind = R.subject_kind(name) or R.SUBJECT_KIND.get(name)
    land = snap.get("land") or {}
    divs = land.get("division_count")
    if kind == "stack" or name.startswith("province_overstacked"):
        return divs == 0
    if subject is None:
        return False
    sub = str(subject).strip()
    if kind in ("army", "group"):
        rows = land.get("armies" if kind == "army" else "groups")
        if not isinstance(rows, list) or divs is None:
            return False
        return sub not in _names(rows, "army" if kind == "army" else "group")
    if kind == "province":
        rows = closure._battle_rows(snap)
        if rows is None:
            return False
        provs = {str(b.get("province")) for b in rows if isinstance(b, dict)}
        return sub not in provs
    if kind == "enemy":
        w = snap.get("wars") or {}
        en = w.get("enemies")
        if not isinstance(en, list):
            return False
        tags = {str(e.get("tag") if isinstance(e, dict) else e) for e in en}
        return not any(t in tags for t in sub.split("/"))
    # fleets and wings: an issue's subject is often a state or the alert's own name, the units are its
    # members; the closure readers judge them when the row stops coming
    return False


def moot(code, subject, snap, at_war, reg_changed=False):
    """The cause an issue no longer has a subject in `snap` (one of MOOT_CAUSES), or None."""
    if country_gone(snap):
        return "country_gone"
    name, sub = split(code, subject)
    w = snap.get("wars")
    if name in WAR_ONLY and not at_war and isinstance(w, dict) and "at_war" in w:
        return "war_ended"
    if reg_changed and name in REGIME_BOUND:
        return "regime_changed"
    try:
        if subject_gone(name, sub, snap):
            return "subject_gone"
    except Exception:  # a malformed read is never a close
        return None
    return None
