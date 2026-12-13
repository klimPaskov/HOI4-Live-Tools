"""The route's model of the world at a date of the frame, and a trigger evaluator over it.

The route carries a small state forward through its calendar: who owns which state, who is at war with whom,
factions, guarantees, subjects and the focuses we have completed. Triggers in focus `available` blocks, event
`ai_chance` modifiers and decision gates are evaluated against it. Three-valued: True, False, or None when the
trigger reads something the frame does not model (flags, variables, opinions, runtime counters). A caller treats
None as "unknown" and says so; it never counts as True.
"""
import re

from hoi4facts.script import _pairs, get, get1

TAG_RE = re.compile(r"^[A-Z][A-Z0-9]{2}$")
ALIASES = {}   # common/country_tag_aliases: alias -> the original tag it stands for (filled by the campaign)


def _and(rs):
    rs = list(rs)
    if any(r is False for r in rs):
        return False
    return None if any(r is None for r in rs) else True


def _or(rs):
    rs = list(rs)
    if any(r is True for r in rs):
        return True
    return None if any(r is None for r in rs) else False


class FrameState:
    def __init__(self, me, day, owner, wars=None, factions=None, guarantees=None, subjects=None, focuses=None,
                 dlcs=(), majors=None, controller=None, historical=True):
        self.me = me
        self.day = day                      # game day number (derive.day)
        self.owner = owner                  # state -> tag
        self.controller = controller or owner
        self.wars = wars or set()           # frozenset pairs {a, b}
        self.factions = factions or {}      # tag -> faction leader tag (leader maps to itself)
        self.guarantees = guarantees or {}  # tag -> set of guaranteed tags
        self.subjects = subjects or {}      # overlord -> set of subjects
        self.focuses = focuses or set()     # our completed focuses
        self.dlcs = set(dlcs)
        self.majors = majors
        self.historical = historical
        self.global_flags = set()
        self.country_flags = {}
        self.government = {}                # tag -> ruling party, None = unknown

    # ---------------------------------------------------------------- relations
    def exists(self, t):
        return any(o == t for o in self.owner.values())

    def at_war(self, a, b):
        return frozenset((a, b)) in self.wars

    def has_war(self, a):
        return any(a in p for p in self.wars)

    def faction(self, t):
        return self.factions.get(t)

    def same_faction(self, a, b):
        fa, fb = self.faction(a), self.faction(b)
        return fa is not None and fa == fb

    def overlord(self, t):
        for o, subs in self.subjects.items():
            if t in subs:
                return o
        return None

    # ---------------------------------------------------------------- evaluation
    def eval(self, block, scope, root=None, frm=None, prev=None):
        if not isinstance(block, list):
            return None
        root = root or scope
        res, chain = [], None   # chain: None (no if open), or the limits' state so far: "taken" / "open" / "unknown"
        for k, v, op in _pairs(block):
            kl = (k or "").lower()
            if kl in ("if", "else_if", "else"):
                if kl == "if":
                    chain = "open"
                if chain in (None, "taken"):
                    continue
                body = v if isinstance(v, list) else []
                lim = True if kl == "else" else self.eval(get1(body, "limit") or [], scope, root, frm, prev)
                rest = [x for x in body if x[0] != "limit"]
                if lim is False:
                    continue
                r = self.eval(rest, scope, root, frm, prev) if rest else True
                if lim is True:
                    res.append(r)
                    chain = "taken"
                else:   # unknown limit: the branch may or may not apply
                    res.append(None if r is not True else True)
                    chain = "taken"
                continue
            chain = None if kl not in ("else_if", "else") else chain
            res.append(self.one(k, v, op, scope, root, frm, prev))
        return _and(res)

    def _ref(self, v, scope, root, frm, prev):
        if not isinstance(v, str):
            return None
        if v in ("ROOT",):
            return root
        if v == "FROM":
            return frm
        if v == "PREV":
            return prev
        if v == "THIS":
            return scope
        return ALIASES.get(v, v) if TAG_RE.match(v) else None

    def one(self, key, v, op, scope, root, frm, prev):
        k = key or ""
        kl = k.lower()
        ref = lambda x: self._ref(x, scope, root, frm, prev)  # noqa: E731
        if kl in ("factor", "add", "base", "weight"):
            return True
        if kl in ("and",):
            return self.eval(v, scope, root, frm, prev)
        if kl == "or":
            return _or(self.one(a, b, o, scope, root, frm, prev) for a, b, o in _pairs(v))
        if kl == "not":
            r = _or(self.one(a, b, o, scope, root, frm, prev) for a, b, o in _pairs(v))
            return None if r is None else (not r)
        if kl in ("custom_trigger_tooltip", "hidden_trigger"):
            return self.eval([x for x in v if x[0] != "tooltip"], scope, root, frm, prev) if isinstance(v, list) else None
        if k in ("ROOT", "FROM", "PREV", "THIS") or TAG_RE.match(k):
            t = ref(k)
            if t is None:
                return None
            return self.eval(v, t, root, frm, scope)
        if kl == "has_government" and isinstance(v, str):
            g = self.government.get(scope) if scope else None
            return None if g is None else (g == v)
        if kl in ("has_global_flag", "has_country_flag"):
            name = get1(v, "flag") if isinstance(v, list) else v
            if not isinstance(name, str):
                return None
            # a flag set by a chain we followed is true; any other flag is unknown (date events and on_actions
            # the frame does not run may set it)
            if kl == "has_global_flag":
                return True if name in self.global_flags else None
            return None if scope is None else (True if name in self.country_flags.get(scope, set()) else None)
        if kl == "is_historical_focus_on":
            return self.historical == (v == "yes")
        if kl == "is_ai":
            if scope is None:
                return None
            return (scope != self.me) == (v == "yes")
        if kl == "always":
            return v == "yes"
        if kl in ("tag", "original_tag"):
            t = ref(v)
            return None if t is None or scope is None else scope == t
        if kl == "has_dlc":
            return v in self.dlcs if self.dlcs else None
        if kl in ("country_exists", "exists"):
            t = ref(v) if kl == "country_exists" else scope
            if kl == "exists":
                return self.exists(scope) == (v == "yes") if scope else None
            return None if t is None else self.exists(t)
        if kl == "has_war":
            return None if scope is None else self.has_war(scope) == (v == "yes")
        if kl == "has_war_with":
            t = ref(v)
            return None if t is None or scope is None else self.at_war(scope, t)
        if kl in ("is_in_faction_with", "is_ally_with"):
            t = ref(v)
            if t is None or scope is None:
                return None
            r = self.same_faction(scope, t)
            if kl == "is_ally_with":
                r = r or self.overlord(scope) == t or self.overlord(t) == scope
            return r
        if kl == "is_in_faction":
            return None if scope is None else (self.faction(scope) is not None) == (v == "yes")
        if kl == "is_faction_leader":
            return None if scope is None else (self.factions.get(scope) == scope) == (v == "yes")
        if kl == "has_guaranteed":
            t = ref(v)
            return None if t is None or scope is None else t in self.guarantees.get(scope, set())
        if kl == "is_guaranteed_by":
            t = ref(v)
            return None if t is None or scope is None else scope in self.guarantees.get(t, set())
        if kl == "is_subject":
            return None if scope is None else (self.overlord(scope) is not None) == (v == "yes")
        if kl == "is_subject_of":
            t = ref(v)
            return None if t is None or scope is None else self.overlord(scope) == t
        if kl == "has_subject":
            t = ref(v)
            return None if t is None or scope is None else t in self.subjects.get(scope, set())
        if kl in ("owns_state", "controls_state"):
            try:
                s = int(v)
            except (TypeError, ValueError):
                return None
            m = self.owner if kl == "owns_state" else self.controller
            return None if scope is None else m.get(s) == scope
        if kl == "has_completed_focus":
            if scope != self.me:
                return None
            return v in self.focuses
        if kl == "is_major" and self.majors is not None:
            return None if scope is None else (scope in self.majors) == (v == "yes")
        if kl == "date" and isinstance(v, str):
            from hoi4facts import derive
            try:
                d = derive.day(v)
            except Exception:  # noqa: BLE001
                return None
            return {"<": self.day < d, ">": self.day > d, "<=": self.day <= d, ">=": self.day >= d}.get(op)
        if kl in ("any_country", "all_country", "any_other_country", "any_neighbor_country", "any_allied_country",
                  "any_enemy_country", "all_enemy_country", "any_subject_country"):
            return None
        return None

    def ai_weights(self, options, scope, root, frm):
        """Expected AI weight of each event option: base times the factors whose triggers hold. A factor whose
        trigger is unknown is left out and counted in `unknown`."""
        out = []
        for opt in options:
            ac = get1(opt, "ai_chance")
            if not isinstance(ac, list):
                out.append({"weight": 1.0, "unknown": 0})
                continue
            try:
                w = float(get1(ac, "base") if get1(ac, "base") is not None else (get1(ac, "factor") or 1))
            except (TypeError, ValueError):
                w = 1.0
            unknown = 0
            for m in get(ac, "modifier"):
                if not isinstance(m, list):
                    continue
                try:
                    f = float(get1(m, "factor") if get1(m, "factor") is not None else 1)
                except (TypeError, ValueError):
                    f = 1.0
                add = get1(m, "add")
                r = self.eval(m, scope, root, frm)
                if r is True:
                    if add is not None:
                        try:
                            w += float(add)
                        except (TypeError, ValueError):
                            pass
                    else:
                        w *= f
                elif r is None:
                    unknown += 1
            out.append({"weight": w, "unknown": unknown})
        return out
