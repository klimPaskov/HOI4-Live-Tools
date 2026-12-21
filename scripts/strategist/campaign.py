"""Route stages D2-D5 as one simulation: the frame's focus order is run day by day against a carried world state
(owners, wars, factions, guarantees, subjects, treaty claims), and every completed focus's effects are followed
through the game's own chains (if-chains evaluated on the state, events answered by the receiver's AI-weighted
option, missions to their timeout, scripted scopes) to what they do: war goals, declarations, transfers, annexations,
claims by third parties, faction entries.

General rules (each a prior; the judgement J1 may change any of them):
  E1  an event is answered by the option its receiver's AI weighs highest (ai_chance base times the factors whose
      triggers hold on the carried state; unknown triggers are left out and counted).
  E2  an if-chain follows the first branch whose limit is true or unknown on the carried state.
  E3  a mission (activate_mission) runs to its timeout and then its timeout effect, delayed by its days.
  W1  a war starts on the day its war goal or declaration lands; it waits for a treaty focus that is already in the
      slot when the treaty's partner borders the target (the treaty is signed first).
  W2  joiners: the target's faction, its guarantors (alive, not on our side), its overlord, the AI's protectors of it,
      and when any of these join, the countries whose AI prepares war on us.
  W3  conquest: the target's land is ours on the war day, except states a third party holds treaty claims on while
      not at war with us: those go to the claimant (the partition).
  W4  a treaty's claims on countries outside our wars pass to the claimant a year after the treaty (an assumption
      with a watch on the states' owner).
  W5  an enemy already at war is attacked by the first later war whose theatre reaches its capital over land.
  W6  a war goal on a likely ally (alliance intent both ways in common/ai_strategy) behind an alliance-gated branch
      is dropped in the frame.
"""
import json
import re

from hoi4facts import derive, focus as FO
from hoi4facts.script import parse_file, _pairs, get, get1

from strategist import framestate as FSM
from strategist.framestate import FrameState

TAG_RE = re.compile(r"^[A-Z][A-Z0-9]{2}$")
SCOPES = ("ROOT", "FROM", "PREV", "THIS")
ITER_PREFIX = ("every_", "random_", "all_")
SKIP_KEYS = ("custom_effect_tooltip", "limit", "tooltip", "ai_chance", "trigger", "name", "log")
ALLIANCE_WORDS = re.compile(r"is_in_faction|is_ally|is_subject|has_war_together|is_puppet")


def _num(x, d=0.0):
    try:
        return float(x)
    except (TypeError, ValueError):
        return d


def _render(block):
    out = []
    for k, v in (block if isinstance(block, list) else []):
        out.append(f"{k} = {{ {_render(v)} }}" if isinstance(v, list) else (f"{k} = {v}" if k else str(v)))
    return " ".join(out)


def _limit_tags(block):
    lim = get1(block, "limit")
    if not isinstance(lim, list):
        return []
    return sorted(set(re.findall(r"\btag\s*=\s*([A-Z][A-Z0-9]{2})\b", _render(lim))))


_VARS = {}


def resolve_var(world, ref):
    """A variable used as a number (e.g. a mission timeout): the first `set_variable` that gives it a number in
    history, common or events (start values). None when unknown."""
    name = str(ref).split(".")[-1].split("@")[0]
    if not _VARS:
        pat = re.compile(r"set_variable\s*=\s*\{\s*(?:var\s*=\s*)?([A-Za-z0-9_.@]+)\s*(?:=|value\s*=)\s*(-?[0-9.]+)")
        for d in ("history/countries", "common/scripted_effects", "common/on_actions"):
            for p in world.game.files(d):
                try:
                    txt = open(p, encoding="utf-8-sig", errors="replace").read()
                except OSError:
                    continue
                for k, v in pat.findall(txt):
                    _VARS.setdefault(k.split(".")[-1], float(v))
        _VARS.setdefault("__loaded__", 1)
    return _VARS.get(name)


class Effects:
    """Follows an effect block on a carried state and returns effect records."""

    def __init__(self, world, me, fs, decisions):
        self.w = world
        self.me = me
        self.fs = fs
        self.decisions = decisions
        self.unknown = 0

    def run(self, block, scope, root=None, frm=None):
        out = []
        self._walk(block, scope, root or scope, frm, None, 0, (), 0, out, False)
        return out

    def _ref(self, k, scope, root, frm, prev):
        if k == "ROOT":
            return root
        if k == "FROM":
            return frm
        if k == "PREV":
            return prev
        if k == "THIS":
            return scope
        if k == "OWNER" and isinstance(scope, str) and scope.startswith("S:"):
            return self.fs.owner.get(int(scope[2:]))
        return FSM.ALIASES.get(k, k) if isinstance(k, str) and TAG_RE.match(k) else None

    def _walk(self, block, scope, root, frm, prev, delay, seen, depth, out, cond):
        if not isinstance(block, list) or depth > 6:
            return
        taken = False
        ref = lambda x: self._ref(x, scope, root, frm, prev)  # noqa: E731
        for k, v, op in _pairs(block):
            if k in SKIP_KEYS:
                continue
            if k == "effect_tooltip":
                # a tooltip shows what another route (a decision, a hidden event) does: only its puppets count
                for k2, v2 in (v if isinstance(v, list) else []):
                    if k2 == "puppet" and isinstance(v2, str) and self._ref(v2, scope, root, frm, prev):
                        out.append({"kind": "puppet", "actor": scope, "target": self._ref(v2, scope, root, frm, prev),
                                    "delay": delay, "via": list(seen), "from": "tooltip"})
                continue
            if k == "if" or k == "IF":
                taken = False
            kl = (k or "").lower()
            if kl in ("if", "else_if", "else"):
                if taken or not isinstance(v, list):
                    continue
                c2 = cond
                if kl != "else":
                    lim = get1(v, "limit") or []
                    r = self.fs.eval(lim, scope if TAG_RE.match(str(scope)) else root, root, frm, prev)
                    if r is False:
                        continue
                    if r is None:
                        self.unknown += 1
                    c2 = cond or bool(ALLIANCE_WORDS.search(_render(lim)))
                taken = True
                self._walk(v, scope, root, frm, prev, delay, seen, depth, out, c2)
                continue
            if kl in ("set_global_flag", "set_country_flag"):
                name = get1(v, "flag") if isinstance(v, list) else v
                if isinstance(name, str):
                    if kl == "set_global_flag":
                        self.fs.global_flags.add(name)
                    elif TAG_RE.match(str(scope)):
                        self.fs.country_flags.setdefault(scope, set()).add(name)
                continue
            if kl == "set_politics" and isinstance(v, list) and TAG_RE.match(str(scope)):
                rp = get1(v, "ruling_party")
                if isinstance(rp, str):
                    self.fs.government[scope] = rp
                continue
            if kl == "start_civil_war" and TAG_RE.match(str(scope)):
                self.fs.government[scope] = None   # a civil war may change the government: unknown from here
                continue
            if kl == "release" or kl == "release_puppet":
                t = ref(v) if isinstance(v, str) else None
                if t:
                    out.append({"kind": "release", "actor": scope, "target": t, "puppet": kl == "release_puppet",
                                "delay": delay})
                continue
            if kl == "hidden_effect":
                self._walk(v, scope, root, frm, prev, delay, seen, depth, out, cond)
                continue
            if isinstance(v, list) and (k in SCOPES or k == "OWNER" or (isinstance(k, str) and TAG_RE.match(k))):
                t = ref(k)
                if t:
                    self._walk(v, t, root, frm, scope, delay, seen, depth, out, cond)
                continue
            if isinstance(v, list) and isinstance(k, str) and k.isdigit():
                self._walk(v, f"S:{k}", root, frm, scope, delay, seen, depth, out, cond)
                continue
            if isinstance(v, list) and isinstance(k, str) and k.startswith(ITER_PREFIX) and "country" in k:
                for t in _limit_tags(v):
                    self._walk(v, t, root, frm, scope, delay, seen, depth, out, cond)
                continue
            if kl in ("country_event",):
                eid = v if isinstance(v, str) else get1(v, "id")
                days = _num(get1(v, "days"), 0) + _num(get1(v, "hours"), 0) / 24 if isinstance(v, list) else 0
                if not eid or eid in seen or not TAG_RE.match(str(scope)):
                    continue
                self._event(eid, scope, root if scope == root else scope, prev if prev and TAG_RE.match(str(prev)) else root,
                            delay + days, seen + (eid,), depth + 1, out, cond)
                continue
            if kl == "activate_mission":
                d = self.decisions.get(v)
                if d:
                    raw = get1(d, "days_mission_timeout")
                    t = _num(raw, None)
                    if t is None:
                        t = resolve_var(self.w, raw) or 0
                    self._walk(get1(d, "timeout_effect") or [], scope, scope, frm, prev, delay + t, seen + (v,),
                               depth + 1, out, cond)
                    out.append({"kind": "mission", "actor": scope, "id": v, "delay": delay, "days": t})
                continue
            if kl == "create_wargoal" and isinstance(v, list):
                out.append({"kind": "wargoal", "actor": scope, "target": ref(get1(v, "target")), "type": get1(v, "type"),
                            "expire": _num(get1(v, "expire"), 0), "delay": delay, "cond": cond, "via": list(seen)})
                continue
            if kl == "declare_war_on" and isinstance(v, list):
                out.append({"kind": "declare", "actor": scope, "target": ref(get1(v, "target")), "type": get1(v, "type"),
                            "delay": delay, "cond": cond, "via": list(seen)})
                continue
            if kl == "add_state_claim" and TAG_RE.match(str(scope)):
                out.append({"kind": "claim", "actor": scope, "states": [int(v)] if str(v).isdigit() else [], "delay": delay})
                continue
            if kl in ("add_claim_by", "add_core_of") and str(scope).startswith("S:"):
                t = ref(v) if isinstance(v, str) else None
                if t:
                    out.append({"kind": "claim", "actor": t, "states": [int(scope[2:])], "delay": delay})
                continue
            if kl == "create_dynamic_country" and isinstance(v, list):
                # a successor country made from the scope's land: the states its body names go to it
                txt = _render(v)
                out.append({"kind": "dynamic", "actor": scope, "original": get1(v, "original_tag"),
                            "states": sorted({int(x) for x in re.findall(r"\bstate\s*=\s*(\d+)", txt)}),
                            "continents": sorted(set(re.findall(r"is_on_continent\s*=\s*(\w+)", txt))),
                            "cores_of": sorted(set(re.findall(r"is_core_of\s*=\s*([A-Z][A-Z0-9]{2})\b", txt))),
                            "delay": delay, "via": list(seen)})
                continue
            if kl == "set_state_controller" and TAG_RE.match(str(scope)) and str(v).isdigit():
                out.append({"kind": "control", "actor": scope, "states": [int(v)], "delay": delay, "via": list(seen)})
                continue
            if kl == "transfer_state" and TAG_RE.match(str(scope)) and str(v).isdigit():
                out.append({"kind": "transfer", "actor": scope, "states": [int(v)], "delay": delay, "via": list(seen)})
                continue
            if kl == "transfer_state_to" and str(scope).startswith("S:"):
                t = ref(v) if isinstance(v, str) else None
                if t:
                    out.append({"kind": "transfer", "actor": t, "states": [int(scope[2:])], "delay": delay, "via": list(seen)})
                continue
            if kl == "annex_country":
                t = ref(get1(v, "target")) if isinstance(v, list) else ref(v)
                if t:
                    out.append({"kind": "annex", "actor": scope, "target": t, "delay": delay, "via": list(seen)})
                continue
            if kl == "puppet":
                t = ref(get1(v, "target")) if isinstance(v, list) else ref(v)
                if t:
                    out.append({"kind": "puppet", "actor": scope, "target": t, "delay": delay, "via": list(seen)})
                continue
            if kl == "add_to_faction":
                t = ref(v) if isinstance(v, str) else None
                if t:
                    out.append({"kind": "faction", "leader": scope, "member": t, "delay": delay})
                continue
            if kl == "give_guarantee":
                t = ref(v) if isinstance(v, str) else None
                if t:
                    out.append({"kind": "guarantee", "actor": scope, "target": t, "delay": delay})
                continue
            if kl == "diplomatic_relation" and isinstance(v, list) and get1(v, "relation") == "non_aggression_pact":
                t = ref(get1(v, "country"))
                if t:
                    out.append({"kind": "pact", "actor": scope, "target": t, "delay": delay})
                continue

    def _event(self, eid, receiver, root, sender, delay, seen, depth, out, cond):
        ev = derive._event_body(self.w.game, eid)
        if not ev:
            return
        opts = [ov for ok, ov in ev if ok == "option" and isinstance(ov, list)]
        tri = [(o, self.fs.eval(get1(o, "trigger") or [], receiver, receiver, sender) if get1(o, "trigger") else True)
               for o in opts]
        sure = [o for o, t in tri if t is True]
        opts = sure or [o for o, t in tri if t is None]   # E1: options whose trigger surely holds come first
        if not opts:
            return
        ws = self.fs.ai_weights(opts, receiver, receiver, sender)
        top = max(x["weight"] for x in ws)
        tied = [i for i in range(len(opts)) if ws[i]["weight"] == top]
        best = tied[0]
        if len(tied) > 1 and receiver != self.me:
            # E4: a tie in another country's answer is planned on the answer worse for us (it keeps the country
            # outside our camp and its land outside ours); the other answer is recorded as a contingency
            def gain(i):
                probe = []
                self._walk(opts[i], receiver, receiver, sender, None, delay, seen, depth + 3, probe, cond)
                return sum(1 for r in probe if (r["kind"] in ("transfer", "annex", "puppet") and r.get("actor") == self.me)
                           or (r["kind"] == "faction" and self.me in (r.get("leader"), r.get("member"))))
            best = min(tied, key=gain)
            out.append({"kind": "tie", "event": eid, "by": receiver, "planned": best, "other": [i for i in tied if i != best]})
        self.unknown += ws[best]["unknown"]
        out.append({"kind": "answer", "event": eid, "by": receiver, "option": best, "weights": [round(x["weight"], 2) for x in ws],
                    "unknown": ws[best]["unknown"], "delay": delay})
        # inside the event: ROOT is the receiver, FROM the sender
        self._walk(opts[best], receiver, receiver, sender, None, delay, seen, depth, out, cond)


class Campaign:
    def __init__(self, world, me, start_day, mp, intent_fn, likely_allies):
        self.w = world
        self.me = me
        self.mp = mp
        self.intent = intent_fn
        self.likely_allies = set(likely_allies)
        self.owner = {s: r["owner"] for s, r in mp.states.items()}
        self.factions, self.guarantees, self.subjects = {}, {}, {}
        self.government = {}        # tag -> ruling party (history), None once an effect makes it uncertain
        for p_ in world.game.files("common/country_tag_aliases"):
            for k_, v_ in parse_file(p_):
                ot = get1(v_, "original_tag") if isinstance(v_, list) else None
                if k_ and isinstance(ot, str):
                    FSM.ALIASES.setdefault(k_, ot)
        for t in world.game.country_tags():
            try:
                c = world.country(t)
            except Exception:  # noqa: BLE001
                continue
            rp = ((c.get("politics") or {}).get("ruling_party") or {}).get("v")
            if rp:
                self.government[t] = rp
            fac = [f["v"] for f in c.get("faction") or []]
            if fac:
                for m in fac:
                    self.factions[m] = t
                self.factions[t] = t
            g = {x["v"] for x in c.get("guarantees") or []}
            if g:
                self.guarantees[t] = g
            s = {x["v"] for x in c.get("subjects") or []}
            if s:
                self.subjects[t] = s
        self.wars = set()
        self.at_war = {}            # enemy -> since (fmt)
        self.focuses = {f["v"] for f in world.country(me)["completed_focuses"]}
        self.treaty = {}            # claimant -> {states}, with the treaty day
        self.treaty_day = {}
        self.pacts = set()
        self.global_flags, self.country_flags = set(), {}
        try:
            self.global_flags |= {f if isinstance(f, str) else (f.get("v") if isinstance(f, dict) else str(f))
                                  for f in world.start_global_flags()}
        except Exception:  # noqa: BLE001
            pass
        self.records = []           # every war / demand / treaty / faction record in order
        self.notes = []
        self.assumptions = []
        self.decisions = self._decisions()
        self.day = start_day

    def _decisions(self):
        out = {}
        for path in self.w.game.files("common/decisions"):
            from hoi4facts.script import parse_file
            for _cat, blk in parse_file(path):
                if isinstance(blk, list):
                    for name, d in blk:
                        if isinstance(d, list) and name:
                            out[name] = d
        return out

    def fs(self, day=None):
        f = FrameState(self.me, day if day is not None else self.day, self.owner, self.wars, self.factions,
                       self.guarantees, self.subjects, self.focuses, dlcs=getattr(self.w, "dlcs", ()))
        f.global_flags, f.country_flags = self.global_flags, self.country_flags   # shared: effects set them
        f.government = self.government
        return f

    def exists(self, t):
        return any(o == t for o in self.owner.values())

    def allies(self):
        lead = self.factions.get(self.me)
        out = {t for t, l in self.factions.items() if lead and l == lead and t != self.me}
        out |= self.subjects.get(self.me, set())
        return out

    # ---------------------------------------------------------------- focus availability
    def available(self, fid, block):
        av = get1(block, "available") if block else None
        if not isinstance(av, list):
            return True
        r = self.fs().eval(av, self.me, self.me, None)
        return r is not False

    # ---------------------------------------------------------------- effects of a focus
    def effects(self, block, day):
        rew = get1(block, "completion_reward") or []
        sel = get1(block, "select_effect") or []
        ef = Effects(self.w, self.me, self.fs(day), self.decisions)
        recs = ef.run(sel, self.me) + ef.run(rew, self.me)
        return recs, ef.unknown

    def is_treaty_with_neighbour_of(self, recs, targets):
        """W1: the focus gives a third party claims on a target's states (a partition treaty)."""
        tset = set(targets)
        for r in recs:
            if r["kind"] == "claim" and r["actor"] not in (self.me,) and any(self.owner.get(s) in tset for s in r["states"]):
                return r["actor"]
        return None

    # ---------------------------------------------------------------- applying effects
    def apply(self, fid, name, recs, day, unknown):
        """Returns the wars this focus starts (pending: the caller dates them)."""
        wars = []
        land_to_me = {}
        for r in recs:
            k = r["kind"]
            if k == "claim" and r["actor"] != self.me:
                self.treaty.setdefault(r["actor"], set()).update(r["states"])
                self.treaty_day.setdefault(r["actor"], day)
            elif k == "transfer" and r["actor"] == self.me:
                for s in r["states"]:
                    land_to_me[s] = self.owner.get(s)
            elif k == "annex" and r["actor"] == self.me and r.get("target"):
                land_to_me.update({s: r["target"] for s, o in self.owner.items() if o == r["target"]})
            elif k == "puppet" and r["actor"] == self.me and r.get("target"):
                self.subjects.setdefault(self.me, set()).add(r["target"])
                if self.exists(r["target"]):
                    self.records.append({"kind": "puppet", "focus": fid, "target": r["target"], "expected": _fmt(day)})
            elif k == "transfer" and r["actor"] != self.me:
                for s in r["states"]:
                    if self.owner.get(s) != self.me:
                        self.owner[s] = r["actor"]
            elif k == "release":
                rel = r["target"]
                for s, rr in self.mp.states.items():
                    if rel in rr.get("cores", []) and self.owner.get(s) == r["actor"]:
                        self.owner[s] = rel
                if r.get("puppet"):
                    self.subjects.setdefault(r["actor"], set()).add(rel)
            elif k == "faction":
                lead = self.factions.get(r["leader"], r["leader"])
                self.factions[lead] = lead
                self.factions[r["member"]] = lead
                self.records.append({"kind": "faction", "focus": fid, "leader": lead, "member": r["member"],
                                     "expected": _fmt(day + r["delay"])})
            elif k == "guarantee":
                self.guarantees.setdefault(r["actor"], set()).add(r["target"])
            elif k == "pact":
                self.pacts.add(frozenset((r["actor"], r["target"])))
        # wars: our war goals, and declarations on us
        goals = {}
        for r in recs:
            if r["kind"] == "wargoal" and r["actor"] == self.me and r.get("target") and r["target"] != self.me:
                goals.setdefault(r["target"], r)
            if r["kind"] == "declare" and r.get("target") and self.me in (r["actor"], r["target"]):
                other = r["target"] if r["actor"] == self.me else r["actor"]
                if other and other != self.me:
                    goals.setdefault(other, dict(r, declared_by=r["actor"]))
        demand_states = {s for s, o in land_to_me.items()}
        for t, r in goals.items():
            if not self.exists(t):
                self.notes.append({"focus": fid, "note": f"war goal on {t}, which no longer exists in the frame"})
                continue
            if t in self.allies():
                self.notes.append({"focus": fid, "note": f"war goal on {t}, an ally in the frame: dropped"})
                continue
            if r.get("cond") and t in self.likely_allies:
                self.notes.append({"focus": fid, "note": f"W6: war goal on likely ally {t} behind an alliance-gated branch: dropped"})
                continue
            if t in self.at_war:
                self.notes.append({"focus": fid, "note": f"{t} is already at war with us: the focus is bypassed for it"})
                continue
            wars.append({"focus": fid, "focus_name": name, "target": t, "day": day + int(r.get("delay") or 0),
                         "type": r.get("type"), "expire": r.get("expire") or 0, "declared_by": r.get("declared_by", self.me),
                         "via": r.get("via", []), "unknown_triggers": unknown})
        if demand_states:
            tg = sorted({o for o in land_to_me.values() if o and o != self.me})
            for s in demand_states:
                self.owner[s] = self.me
            self.records.append({"kind": "demand", "focus": fid, "focus_name": name, "targets": tg,
                                 "states": sorted(demand_states), "expected": _fmt(day),
                                 "via": sorted({e for r in recs for e in r.get("via", [])}),
                                 "answers": [r for r in recs if r["kind"] == "answer"][:6], "unknown_triggers": unknown})
        return wars

    def joiners(self, t):
        out, why = set(), {}
        lead = self.factions.get(t)
        if lead:
            for m, l in self.factions.items():
                if l == lead and m != t:
                    out.add(m); why.setdefault(m, f"faction of {t}")
        for g, gs in self.guarantees.items():
            if t in gs:
                out.add(g); why.setdefault(g, f"guarantees {t}")
        for o, subs in self.subjects.items():
            if t in subs:
                out.add(o); why.setdefault(o, f"overlord of {t}")
        for x in self.intent(("protect",), target=t):
            out.add(x); why.setdefault(x, f"AI protects {t} (ai_strategy)")
        if out:
            for x in self.intent(("prepare_for_war", "declare_war", "conquer"), target=self.me):
                if x != t:
                    out.add(x); why.setdefault(x, "AI prepares war on us and its bloc joins (W2)")
        mine = self.allies() | {self.me}
        out = {x for x in out if self.exists(x) and x not in mine and frozenset((x, self.me)) not in self.pacts}
        return sorted(out), {k: why[k] for k in sorted(out)}

    def start_war(self, w):
        t = w["target"]
        join, why = self.joiners(t)
        enemies = [t] + [j for j in join if j not in self.at_war]
        for e in enemies:
            self.wars.add(frozenset((self.me, e)))
            self.at_war.setdefault(e, _fmt(w["day"]))
        w["joiners"], w["joiners_why"] = join, why
        return w

    def capitulation(self, t, winner, day):
        """What the game's own capitulation chain does (on_actions on_capitulation, ROOT = the capitulating country,
        FROM = the winner, its events answered by their AI weights): records of control, transfers, releases. An
        empty list when the files state no chain for this country."""
        blocks = getattr(self, "_capblocks", None)
        if blocks is not None:
            pass
        else:
          blocks = []
          for p in self.w.game.files("common/on_actions"):
            for k, v in parse_file(p):
                if k != "on_actions" or not isinstance(v, list):
                    continue
                for k2, v2 in v:
                    if k2 == "on_capitulation" and isinstance(v2, list):
                        blocks += [e for k3, e in v2 if k3 == "effect" and isinstance(e, list)]
          self._capblocks = blocks
        def chain(factions):
            fs = FrameState(self.me, day, self.owner, set(self.wars) | {frozenset((t, winner))}, factions,
                            self.guarantees, self.subjects, self.focuses, dlcs=getattr(self.w, "dlcs", ()))
            fs.global_flags, fs.country_flags = set(self.global_flags), {k: set(v) for k, v in self.country_flags.items()}
            fs.government = dict(self.government)
            fs.controller = {s_: (winner if o == t else o) for s_, o in self.owner.items()}   # the winner holds its land
            ef = Effects(self.w, self.me, fs, self.decisions)
            recs = []
            for b in blocks:
                recs += ef.run(b, t, t, winner)
            # only what the two parties do: an answer by a third country comes from a branch whose limit the frame
            # could not decide (taken as unknown), not from this capitulation
            keep = [r for r in recs if r["kind"] in ("control", "transfer", "release", "puppet", "annex", "answer", "tie",
                                                      "dynamic")
                    and (r["kind"] not in ("answer", "tie") or r.get("by") in (t, winner))]
            flags = sorted(fs.global_flags - self.global_flags)
            if flags:
                keep.append({"kind": "flags", "flags": flags})
            return keep
        strict = chain(self.factions)
        # the AI's own faction invitations are not in any file: co-belligerents of the capitulating country may have
        # joined its leader's faction by then. When that changes the chain, the chain is an assumption with a watch.
        side = {x for p_ in self.wars | {frozenset((t, winner))} if winner in p_ for x in p_ if x != winner}
        lead = next((self.factions[x] for x in sorted(side) if self.factions.get(x)), None)
        if not lead:
            return strict, None
        fac2 = dict(self.factions)
        for x in side:
            fac2.setdefault(x, lead)
        joined = chain(fac2)
        key = lambda rs: [(r["kind"], r.get("event"), r.get("option"), tuple(r.get("states") or r.get("flags") or ()))  # noqa: E731
                          for r in rs]
        if key(joined) == key(strict):
            return strict, None
        return joined, {"if_in_faction_of": lead, "members": sorted(x for x in side if not self.factions.get(x))}

    def conquer(self, targets, day):
        """W3: the partition; W4 is applied by `treaty_transfers`."""
        hostile = set(self.at_war)
        moved = {}
        for s, o in list(self.owner.items()):
            if o not in targets:
                continue
            claimant = next((c for c, ss in self.treaty.items() if s in ss and c not in hostile and c != self.me), None)
            self.owner[s] = claimant or self.me
            moved[s] = claimant or self.me
        for t in targets:
            self.at_war.pop(t, None)
            self.wars = {p for p in self.wars if t not in p}
            for d in (self.factions, self.subjects, self.guarantees):
                d.pop(t, None)
            for g in self.guarantees.values():
                g.discard(t)
        return moved

    def treaty_transfers(self, day):
        """W4: claims of a treaty on countries outside our wars pass a year after the treaty."""
        for c, ss in self.treaty.items():
            if c in self.at_war or day < self.treaty_day.get(c, day) + 365:
                continue
            moved = []
            for s in sorted(ss):
                o = self.owner.get(s)
                if o and o not in (c, self.me) and o not in self.at_war and o not in self.allies():
                    self.owner[s] = c
                    moved.append(s)
            if moved:
                self.assumptions.append({"id": f"treaty_{c.lower()}_takes_claims", "expected": _fmt(self.treaty_day[c] + 365),
                                         "states": moved, "watch": [f"state_owner:{s}={c}" for s in moved[:8]],
                                         "why": "W4: a treaty's claims on countries outside our wars pass to the claimant"})
            ss.difference_update(moved)


def _fmt(n):
    return derive.fmt(derive.date_of(int(n)))
