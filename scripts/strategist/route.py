#!/usr/bin/env python3
"""route.py: the strategist's own research route to a campaign plan, for any country.

    route.py --tag GER [--date 1936.1.1] [--game DIR] [--mod PATH ...] [--frame historical|alternate|free]
             [--out DIR] [--judge none|claude] [--knowledge DIR] [--store DIR] [--web on|off]

Most of the route is deterministic derivation from the loaded game's files. Only the judgement steps (J*) are
model calls, and each answer is validated against a small schema before use; with --judge none (or offline) every
judgement takes its computed default and the plan says so.

  D1 frame       the historical prior: common/ai_strategy_plans/<TAG>_*historical*.txt `ai_national_focuses`
                 (the game's own historical order), else the alternate plan, else the focus tree by value
  D2 path        that order scheduled through the loaded tree (prerequisites inserted, exclusives skipped),
                 one focus at a time: the expected end date of each focus
  D3 war goals   every war goal a focus reward makes (directly or through its events, scopes resolved), with
                 whether the chain annexes by demand first (annex_country / transfer_state / puppet)
  D4 joiners     who fights beside each target: its faction, its guarantors, and every country whose
                 common/ai_strategy has `type = protect` on it
  D5 calendar    the wars in path order with the conquests carried forward (who owns what on each war day)
  D6 theatre     per war on its day: land border or overseas, the border provinces on each side, the enemy's
                 divisions (history OOB of that year), the surrender need as core province worth (0.1 per
                 province + VP) x 0.8, the axes (state routes to the enemy capital and its top VP states, rough
                 ground avoided), the target line, the holds on every other hostile border, the army groups
                 needed (attack divisions / 24 a general / 5 armies a field marshal)
  D7 rows        plan rows in the format today's lint reads (diplomacy declare, operations, invasions, goals)
                 with every gate a condition and its expected date beside it (`_route.expect`)
  D8 after       the open-ended goals once the calendar ends: every remaining neighbour or overseas power by
                 worth per enemy division (the owner: continue to world conquest; the frame is a prior)
  J1 goals       (model) keep, reorder or add wars against the frame (e.g. a war the frame lacks), with reasons
  J2 axes        (model) choose among the derived axis candidates per war
  J3 contingency (model) name the contingencies per war beyond the derived ones
Sources besides the files, each optional and degrading cleanly: the claims register (--knowledge), the
analytics store of past runs (--store), live web research (--web; only inside judgement calls).

Stdlib only, Python 3.9+. Nothing here is country specific.
"""
import argparse
import json
import math
import os
import re
import sys
from collections import defaultdict, deque

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, os.path.join(ROOT, "scripts"))

from hoi4facts.game import Game  # noqa: E402
from hoi4facts.world import World  # noqa: E402
from hoi4facts import focus as FO  # noqa: E402
from hoi4facts import derive  # noqa: E402
from hoi4facts.script import get, get1, parse_file  # noqa: E402

TAG_RE = re.compile(r"^[A-Z][A-Z0-9]{2}$")
SCOPE_REFS = ("ROOT", "PREV", "FROM", "THIS")
ITERATORS = ("every_country", "random_country", "every_neighbor_country", "random_neighbor_country",
             "every_other_country", "every_enemy_country", "random_enemy_country", "every_subject_country")
RESERVE_LEAD = 35   # days before a dated focus's hint its chain takes the slot (a running focus may still hold it)
START_WARGOAL = "war goal held at the start"
ANNEX_KEYS = ("annex_country", "transfer_state", "set_autonomy", "puppet", "release_puppet")
GENERAL_CAP = 24          # CORPS_COMMANDER_DIVISIONS_CAP read when present
MARSHAL_CAP = 5           # FIELD_MARSHAL_ARMIES_CAP read when present
HOLD_PER_PROVINCE = 2.0   # the lint's least for a held border province
ATTACK_RATIO = 1.0        # attack divisions per enemy division in theatre (FAIR prior; judgement J1 may change)
ROUGH = ("forest", "marsh", "mountain", "jungle")


def fmt_day(n):
    return derive.fmt(derive.date_of(n))


# ---------------------------------------------------------------- D1 frame
def frame_path(world, tag, frame="historical"):
    """The game's own focus order for the frame: [focus ids], source path. Empty when the country has none."""
    files = world.game.files("common/ai_strategy_plans")
    want = ("historical",) if frame == "historical" else ("alternate", "alternative")
    best = None
    for path in files:
        name = os.path.basename(path).lower()
        if not any(w in name for w in want):
            continue
        for k, v in parse_file(path):
            if not isinstance(v, list):
                continue
            allowed = get1(v, "allowed")
            tags = set()
            if isinstance(allowed, list):
                tags = {x for x in re.findall(r"original_tag\s*=\s*([A-Z0-9]{3})", _render(allowed))}
            if tag not in tags:
                continue
            nf = get1(v, "ai_national_focuses")
            if isinstance(nf, list):
                order = [x for _, x in nf if isinstance(x, str)] + [k2 for k2, _ in nf if k2 and False]
                loaded = FO.tree(world, tag)["focuses"]
                score = sum(1 for f in order if f in loaded)
                if order and score and (best is None or score > best[3]):
                    ff = get1(v, "focus_factors")
                    never = {k2 for k2, v2 in (ff if isinstance(ff, list) else []) if str(v2).strip() in ("0", "0.0")}
                    best = (order, world.rel(path) if hasattr(world, "rel") else path, path, score, never)
    if not best:
        return [], None, {}
    hints = frame_hints(best[2], best[0])
    hints["_never"] = sorted(best[4])
    return best[0], best[1], hints


MONTHS = {m: i + 1 for i, m in enumerate(("JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"))}


def frame_hints(path, order):
    """{focus: 'YYYY.M.1'} from the frame file's own comments ("#70 MAR 38", "in 42"): the month the game's
    designers give for the historical completion. A prior only; absent hints leave the focus unconstrained."""
    out, weak = {}, set()
    ids = set(order)
    try:
        lines = open(path, encoding="utf-8-sig", errors="replace").read().splitlines()
    except OSError:
        return out
    section = None
    for ln in lines:
        hm = re.match(r"\s*#\s*(19[3-5]\d)\b", ln)
        if hm:
            section = f"{hm.group(1)}.1.1"   # a "# 1937" header: the items below are the designers' 1937 items
            continue
        m = re.match(r"\s*([A-Za-z0-9_]+)\s*(?:#(.*))?$", ln)
        if not m or m.group(1) not in ids:
            continue
        if section and m.group(1) not in out:
            out[m.group(1)] = section
            weak.add(m.group(1))   # a section year only: a "not before", never a reason to jump the queue
        if not m.group(2):
            continue
        c = m.group(2).upper()
        mm = re.findall(r"\b(JAN|FEB|MAR|APR|MAY|JUN|JUL|AUG|SEP|OCT|NOV|DEC)\b[^0-9]{0,8}?(\d{2})\b", c)
        if mm:
            mon, yy = mm[0][0], mm[0][1]
            co = re.findall(r"COMPLETE[DS]? (?:ON|BY|IN) (JAN|FEB|MAR|APR|MAY|JUN|JUL|AUG|SEP|OCT|NOV|DEC)", c)
            if co:
                mon = co[0]
            # "SEP/OCT 38": take the later month of a range
            rng = re.findall(r"(JAN|FEB|MAR|APR|MAY|JUN|JUL|AUG|SEP|OCT|NOV|DEC)/(JAN|FEB|MAR|APR|MAY|JUN|JUL|AUG|SEP|OCT|NOV|DEC)", c)
            if rng:
                mon = rng[0][1]
            out[m.group(1)] = f"19{yy}.{MONTHS[mon]}.1"
            weak.discard(m.group(1))
            continue
        y = re.findall(r"\bIN (\d{2})\b", c)
        if y:
            out[m.group(1)] = f"19{y[0]}.1.1"
            weak.discard(m.group(1))
    out["_weak"] = sorted(weak)
    return out


def _render(block):
    out = []
    for k, v in block:
        if isinstance(v, list):
            out.append(f"{k} = {{ {_render(v)} }}")
        else:
            out.append(f"{k} = {v}" if k else str(v))
    return " ".join(out)


# ---------------------------------------------------------------- D3 war goals
def _focus_block(world, tag, fid):
    trees, shared = FO._focus_blocks(world)
    t = trees.get(FO.tree_id(world, tag)) or {"focuses": []}
    for b, _p, _ln in list(t["focuses"]):
        if get1(b, "id") == fid:
            return b
    sh = shared.get(fid)
    return sh[0] if sh else None


def _limit_tags(block):
    lim = get1(block, "limit")
    if not isinstance(lim, list):
        return []
    return sorted(set(re.findall(r"(?:original_tag|tag)\s*=\s*([A-Z][A-Z0-9]{2})", _render(lim))))


def war_goals(world, me, block, scopes=None, ctx=None, depth=0, seen=(), cond=False):
    """War goals `me` gets from an effect block, through the events it fires (to depth 3):
    [{targets: [tags] ('?' = not resolvable), type, expire_days, via}]. `scopes` is the scope stack (each a list of
    tags), `ctx` the event's ROOT and FROM (the receiving and the sending country)."""
    ctx = ctx or {"ROOT": me, "FROM": "?"}
    scopes = scopes or [[ctx["ROOT"]]]
    out = []
    if not isinstance(block, list) or depth > 3:
        return out
    goals = world.wargoals()

    def resolve(ref):
        if ref in ("ROOT", "FROM"):
            return [ctx[ref]]
        if ref == "PREV":
            return scopes[-2] if len(scopes) > 1 else ["?"]
        if ref == "THIS":
            return scopes[-1]
        if ref and TAG_RE.match(ref):
            return [ref]
        return ["?"]

    for k, v in block:
        if k is None or k in ("effect_tooltip", "custom_effect_tooltip", "limit", "ai_will_do", "trigger"):
            continue
        if k == "create_wargoal" and isinstance(v, list):
            if scopes[-1] != [me]:
                continue  # a war goal some other country gets
            typ = get1(v, "type")
            try:
                exp = float(get1(v, "expire"))
            except (TypeError, ValueError):
                exp = (goals.get(typ) or {}).get("expire") or 0
            out.append({"targets": resolve(get1(v, "target")), "type": typ, "expire_days": exp, "via": list(seen),
                        "if_not_allied": cond})
        elif k == "declare_war_on" and isinstance(v, list):
            if scopes[-1] == [me]:
                out.append({"targets": resolve(get1(v, "target")), "type": get1(v, "type") or "declare_war_on",
                            "expire_days": 0, "via": list(seen), "if_not_allied": cond, "declares": True})
        elif k in ("country_event", "news_event") and depth < 3:
            eid = v if isinstance(v, str) else get1(v, "id")
            if not eid or eid in seen:
                continue
            ev = derive._event_body(world.game, eid)
            rec = scopes[-1][0] if scopes[-1] else "?"
            snd = scopes[-2][0] if len(scopes) > 1 and scopes[-2] else ctx["ROOT"]
            ectx = {"ROOT": rec, "FROM": snd}
            for ok, ov in ev or []:
                if ok in ("option", "immediate") and isinstance(ov, list):
                    out += war_goals(world, me, ov, [[rec]], ectx, depth + 1, seen + (eid,), cond)
        elif isinstance(v, list):
            c2 = cond
            if k in ("if", "else_if"):
                lim = _render(get1(v, "limit") or [])
                c2 = cond or bool(re.search(r"is_in_faction|is_subject|is_ally|has_war_together", lim))
            if k in SCOPE_REFS or TAG_RE.match(k):
                out += war_goals(world, me, v, scopes + [resolve(k)], ctx, depth, seen, c2)
            elif k in ITERATORS or k.startswith("every_") or k.startswith("random_"):
                out += war_goals(world, me, v, scopes + [_limit_tags(v) or ["?"]], ctx, depth, seen, c2)
            else:
                out += war_goals(world, me, v, scopes, ctx, depth, seen, c2)
    return out


def demand_first(world, block, depth=0, seen=()):
    """Whether the reward's event chain can hand over land without a war (annex, transfer, puppet)."""
    if not isinstance(block, list) or depth > 3:
        return False
    for k, v in block:
        if k in ANNEX_KEYS:
            return True
        if k in ("country_event", "news_event") and depth < 3:
            eid = v if isinstance(v, str) else (get1(v, "id") if isinstance(v, list) else None)
            if eid and eid not in seen:
                ev = derive._event_body(world.game, eid)
                if demand_first(world, ev, depth + 1, seen + (eid,)):
                    return True
        elif isinstance(v, list) and demand_first(world, v, depth, seen):
            return True
    return False


def _ai_base(opt):
    ac = get1(opt, "ai_chance")
    if not isinstance(ac, list):
        return 1.0
    try:
        return float(get1(ac, "base") or get1(ac, "factor") or 1)
    except (TypeError, ValueError):
        return 1.0


def demand_outcome(world, me, block, targets=(), depth=0, seen=(), why=None):
    """'refused' when the target's own event answers the demand by the option its AI weighs highest (ai_chance
    base) and that option leads to our war goal; 'accepted' when the highest option does not; None when the
    reward fires no event in another country's scope (then the annex keys decide)."""
    from hoi4facts.script import trigger
    if not isinstance(block, list) or depth > 4:
        return None
    ctx = world.ctx_for(me)
    taken = False
    for k, v in block:
        if not isinstance(v, list) or k in ("effect_tooltip", "limit"):
            continue
        if k == "if":
            taken = False
        if k in ("if", "else_if", "else"):
            if taken:
                continue
            if k != "else" and trigger(get1(v, "limit") or [], ctx) is False:
                continue
            taken = True  # the first branch whose limit is true or unknown at the start is the one followed
        if TAG_RE.match(k or "") and k != me and any(k2 == "country_event" for k2, _ in v):
            if k not in targets:
                return "third_party"
            for k2, v2 in v:
                if k2 == "country_event":
                    eid = v2 if isinstance(v2, str) else get1(v2, "id")
                    ev = derive._event_body(world.game, eid) if eid else None
                    opts = [ov for ok, ov in ev or [] if ok == "option" and isinstance(ov, list)]
                    if not opts:
                        continue
                    best = max(opts, key=_ai_base)
                    gs = war_goals(world, me, best, [[k]], {"ROOT": k, "FROM": me}, 1, (eid,))
                    return "refused" if gs else "accepted"
        r = demand_outcome(world, me, v, targets, depth + 1, seen)
        if r:
            return r
    return None


def decision_wars(world, me):
    """War goals and declarations our own decisions and missions give (complete, timeout and remove effects, with
    the events they fire): [{decision, targets, type}]. Their timing is a judgement (J1): the files gate them on
    runtime state, so the route lists them undated."""
    out = []
    for path in world.game.files("common/decisions"):
        for _cat, blk in parse_file(path):
            if not isinstance(blk, list):
                continue
            for name, d in blk:
                if not isinstance(d, list) or not name:
                    continue
                al = _render(get1(d, "allowed") or []) + " " + _render(get1(d, "target_root_trigger") or [])
                if not re.search(r"(?:original_tag|tag)\s*=\s*" + me + r"\b", al):
                    continue
                gs = []
                for key in ("complete_effect", "timeout_effect", "remove_effect"):
                    gs += war_goals(world, me, get1(d, key) or [])
                tg = sorted({t for g in gs for t in g["targets"] if t not in ("?", me) and TAG_RE.match(t)})
                if tg:
                    out.append({"decision": name, "targets": tg, "types": sorted({g["type"] for g in gs if g["type"]}),
                                "mission": get1(d, "days_mission_timeout") is not None, "src": world.rel(path)})
    return out


# ---------------------------------------------------------------- D4 joiners
def strategies(world):
    """{(owner, type, target): max value} from common/ai_strategy (the game AI's diplomatic intent; a block's
    `allowed` names its owners). Positive values only count as intent; the blocks are conditional, so this is a prior."""
    def load():
        out = {}
        for path in world.game.files("common/ai_strategy"):
            for _name, blk in parse_file(path):
                if not isinstance(blk, list):
                    continue
                owners = re.findall(r"original_tag\s*=\s*([A-Z][A-Z0-9]{2})", _render(get1(blk, "allowed") or []))
                for st in get(blk, "ai_strategy"):
                    if not isinstance(st, list):
                        continue
                    t = (get1(st, "id") or "").strip('"')
                    ty = get1(st, "type")
                    try:
                        v = float(get1(st, "value") or 0)
                    except (TypeError, ValueError):
                        v = 0.0
                    for o in owners:
                        if TAG_RE.match(t) and o != t:
                            k = (o, ty, t)
                            out[k] = max(out.get(k, v), v)
        return out
    return world.cached("route:strategies", load)


def intent(world, kind, target=None, owner=None):
    """Countries (or targets) with a positive AI strategy of `kind`."""
    out = set()
    for (o, ty, t), v in strategies(world).items():
        if ty in kind and v > 0 and (target is None or t == target) and (owner is None or o == owner):
            out.add(o if target is not None else t)
    return out


def faction_of(world, tag):
    for t in world.game.country_tags():
        try:
            fac = [f["v"] for f in world.country(t)["faction"]]
        except Exception:  # noqa: BLE001
            continue
        if tag in fac:
            return set(fac)
    return set()


def joiners(world, targets, me):
    """Who fights beside the targets: their factions, their guarantors, the AI's protectors of them, and the
    countries whose AI prepares war on us when a protector joins (the bloc against us). A prior."""
    out, why = set(), {}
    for t in targets:
        for x in faction_of(world, t):
            out.add(x); why.setdefault(x, f"faction of {t}")
        for x in intent(world, ("protect",), target=t):
            out.add(x); why.setdefault(x, f"AI protects {t} (ai_strategy)")
        for g in world.game.country_tags():
            try:
                if any(x["v"] == t for x in world.country(g)["guarantees"]):
                    out.add(g); why.setdefault(g, f"guarantees {t} (history)")
            except Exception:  # noqa: BLE001
                pass
    for g in world.game.country_tags():
        try:
            subs = {x["v"] for x in world.country(g)["subjects"]}
        except Exception:  # noqa: BLE001
            continue
        for t in targets:
            if t in subs:
                out.add(g); why.setdefault(g, f"overlord of {t} (history)")
    if out - set(targets):
        for x in intent(world, ("prepare_for_war", "declare_war", "conquer"), target=me):
            if x not in targets:
                out.add(x); why.setdefault(x, "AI prepares war on us and its bloc joins")
    allies = intent(world, ("alliance",), owner=me) & intent(world, ("befriend",), target=me) if False else set()
    res = sorted(out - set(targets) - {me} - allies)
    return res, {k: why[k] for k in res}


def likely_allies(world, me):
    """Countries with a positive AI alliance intent toward us and ours toward them (both ways): not war targets
    in the frame unless the judgement says so."""
    mine = intent(world, ("alliance", "befriend"), owner=me)
    theirs = intent(world, ("alliance", "befriend"), target=me)
    return sorted(mine & theirs)


# ---------------------------------------------------------------- D6 theatre
class Map:
    def __init__(self, world):
        self.w = world
        self.states = world.states()
        self.sb = world.state_borders()
        self.graph = world.game.map_graph()

    def nb(self, sid):
        return set(self.sb.get(sid, {}))

    def worth(self, sid):
        r = self.states[sid]
        return sum(r["vps"].values()) + 0.1 * len(r["provinces"])

    def rough(self, sid):
        if not self.graph:
            return 0.0
        provs = self.states[sid]["provinces"]
        ter = [self.graph["provinces"].get(p, {}).get("terrain") for p in provs]
        return sum(1 for t in ter if t in ROUGH) / max(1, len(ter))

    def border_provinces(self, mine, theirs):
        a, b = set(), set()
        for s in mine:
            for n, pairs in self.sb.get(s, {}).items():
                if n in theirs:
                    for p, q in pairs:
                        a.add(p)
                        b.add(q)
        return a, b

    def bfs(self, starts, allowed):
        dist, q = {}, deque()
        for s in starts:
            for n in self.nb(s):
                if n in allowed and n not in dist:
                    dist[n] = 1
                    q.append(n)
        while q:
            s = q.popleft()
            for n in self.nb(s):
                if n in allowed and n not in dist:
                    dist[n] = dist[s] + 1
                    q.append(n)
        return dist

    def path(self, starts, goal, allowed):
        """Cheapest state path from a start into `allowed` to goal; rough states cost 3, others 1."""
        import heapq
        best, prev, pq = {}, {}, []
        for s in starts:
            best[s] = 0
            heapq.heappush(pq, (0, s))
        while pq:
            c, s = heapq.heappop(pq)
            if s == goal:
                break
            if c > best.get(s, 1e9):
                continue
            for n in self.nb(s):
                if n not in allowed:
                    continue
                nc = c + 1 + 4 * self.rough(n)
                if nc < best.get(n, 1e9):
                    best[n], prev[n] = nc, s
                    heapq.heappush(pq, (nc, n))
        if goal not in prev and goal not in starts:
            return []
        out = [goal]
        while out[-1] in prev:
            out.append(prev[out[-1]])
        return list(reversed(out))

    def chain(self, states):
        """The longest chain of neighbouring states within `states` (greedy walk from each start, kept only while
        every step borders the last): a target line the lint reads as side by side."""
        pool = set(states)
        best = []
        for start in sorted(pool):
            out, left = [start], pool - {start}
            while True:
                nxt = sorted((n for n in self.nb(out[-1]) if n in left), key=lambda x: len(self.nb(x) & left))
                if not nxt:
                    break
                out.append(nxt[0])
                left.discard(nxt[0])
            if len(out) > len(best):
                best = out
        return best


def _oob_count(world, tag, y):
    p = world.game.file(f"history/units/{tag}_{y}.txt")
    if not p:
        return None
    with open(p, encoding="utf-8-sig", errors="replace") as fh:
        return len(re.findall(r"^\s*division\s*=\s*\{", fh.read(), re.M))


def divisions_of(world, tag, year):
    """Divisions of `tag` from its history OOB of the nearest year at or before `year` (1936 or 1939 files)."""
    for y in (1939, 1936):
        if y <= year:
            n = _oob_count(world, tag, y)
            if n is not None:
                return n
    try:
        return len(world.oob(tag)["divisions"])
    except Exception:  # noqa: BLE001
        return 0


GROWTH_BAND = 0.3


def divisions_at(world, tag, day):
    """Enemy divisions grown to a war day: the 1936 -> 1939 bookmark growth per year carried on (the country's own
    build-up in the game files), with a band. Our run records refine it when the store is connected."""
    d36, d39 = _oob_count(world, tag, 1936), _oob_count(world, tag, 1939)
    year = derive.date_of(day)[0] + (derive.date_of(day)[1] - 1) / 12.0
    if d36 is None and d39 is None:
        n = divisions_of(world, tag, int(year))
        return {"est": n, "low": n, "high": n, "d": "start OOB only"}
    if d39 is None or d36 is None:
        n = d39 if d39 is not None else d36
        return {"est": n, "low": n, "high": round(n * (1 + GROWTH_BAND)), "d": "one bookmark only"}
    rate = max(0.0, (d39 - d36) / 3.0)
    if year <= 1939:
        est = d36 + rate * max(0.0, year - 1936)
    else:
        est = d39 + rate * (year - 1939)
    est = round(est)
    return {"est": est, "low": round(est * (1 - GROWTH_BAND)), "high": round(est * (1 + GROWTH_BAND)),
            "d": f"1936 {d36} -> 1939 {d39} bookmarks, {round(rate, 1)} a year carried to the war day; band {int(GROWTH_BAND * 100)}%"}


def theatre(mp, me_states, enemy_tags, owner, capital_of, war_year, world, other_hostile, day=None):
    """One war's theatre on its day."""
    enemy = {s for s, o in owner.items() if o in enemy_tags}
    front = {s for s in me_states if mp.nb(s) & enemy}
    a, b = mp.border_provinces(me_states, enemy)
    cores = {s for s in enemy if set(mp.states[s]["cores"]) & set(enemy_tags)}
    worth = round(sum(mp.worth(s) for s in cores), 1)
    need = round(0.8 * worth, 1)
    per_enemy = {}
    for t in sorted(enemy_tags):
        own = {s for s in enemy if owner.get(s) == t}
        cw = round(sum(mp.worth(s) for s in own if t in mp.states[s]["cores"]), 1)
        g = divisions_at(world, t, day) if day is not None else {"est": divisions_of(world, t, war_year)}
        per_enemy[t] = {"core_worth": cw, "need_0_8": round(0.8 * cw, 1), "divisions": g}
    divs = sum(x["divisions"]["est"] for x in per_enemy.values())
    out = {"enemies": sorted(enemy_tags), "enemy_states": len(enemy), "land": bool(front),
           "own_border_provinces": len(a), "enemy_border_provinces": len(b), "front_states": sorted(front),
           "enemy_divisions_est": divs, "per_enemy": per_enemy,
           "surrender": {"core_worth": worth, "need_0_8": need, "per_enemy": {t: x["need_0_8"] for t, x in per_enemy.items()},
                         "d": "core province worth: 0.1 a province + VP; x0.8; each enemy capitulates on its own"}}
    if front:
        # the default axis (index 0) runs to the capital of the enemy worth most; the rest follow by worth
        caps = [capital_of.get(t) for t in sorted(enemy_tags, key=lambda t: -(per_enemy.get(t, {}).get("core_worth") or 0))
                if capital_of.get(t) in enemy]
        top = sorted(enemy, key=lambda s: -sum(mp.states[s]["vps"].values()))[:4]
        axes = []
        for goal in list(dict.fromkeys(caps + top)):
            p = mp.path(front, goal, enemy | front)
            if p:
                axes.append({"to": goal, "states": p, "rough_share": round(
                    sum(mp.rough(s) for s in p[1:]) / max(1, len(p) - 1), 2)})
        out["axes"] = axes[:4]
        dist = mp.bfs(front, enemy)
        acc, depth = 0.0, 0
        main = max(per_enemy, key=lambda t: per_enemy[t]["core_worth"]) if per_enemy else None
        need_main = per_enemy[main]["need_0_8"] if main else need
        main_cores = {s for s in cores if main in mp.states[s]["cores"]} if main else cores
        need = need_main
        for d in sorted(set(dist.values())):
            acc += sum(mp.worth(s) for s, x in dist.items() if x == d and s in main_cores)
            depth = d
            if acc >= need:
                break
        ring = [s for s, x in dist.items() if x == depth]
        out["target_line"] = mp.chain(ring)
        out["line_depth"] = depth
        out["unreachable_by_land"] = sorted(enemy - set(dist))
    attack = max(math.ceil(divs * ATTACK_RATIO), math.ceil(len(a) * HOLD_PER_PROVINCE)) if front else 0
    armies = math.ceil(attack / GENERAL_CAP) if attack else 0
    out["force"] = {"attack_divisions": attack, "armies": armies, "army_groups": math.ceil(armies / MARSHAL_CAP) if armies else 0,
                    "d": f"max(enemy divisions x {ATTACK_RATIO}, {HOLD_PER_PROVINCE} a border province); {GENERAL_CAP} a general, {MARSHAL_CAP} armies a marshal"}
    holds = []
    for t in other_hostile:
        ts = {s for s, o in owner.items() if o == t}
        hs = {s for s in me_states if mp.nb(s) & ts}
        if hs:
            pa, _ = mp.border_provinces(hs, ts)
            holds.append({"facing": t, "states": sorted(hs), "border_provinces": len(pa),
                          "divisions": math.ceil(len(pa) * HOLD_PER_PROVINCE)})
    sh, sh_total = sea_holds(world, mp, owner, me_states, set(enemy_tags) | set(other_hostile), day or 0)
    holds += [dict(h, divisions=h["need_divisions"], border_provinces=0) for h in sh]
    out["coast_hold_total"] = sh_total
    out["holds"] = holds
    if not front:
        ports = sorted((s for s in enemy if mp.states[s]["buildings"].get("naval_base") or
                        any("naval_base" in str(v) for v in mp.states[s].get("province_buildings", {}).values())),
                       key=lambda s: -mp.worth(s))
        out["overseas"] = {"landing_states": ports[:5], "d": "no land border on the war day: a sea landing or a "
                           "land route through allies (judgement J2)"}
    return out


# ---------------------------------------------------------------- D2-D5 simulation (campaign.py carries the state)
def majors(world, mp, n=7):
    """The great powers at the start: the owners with the most factories (civilian + military + dockyards)."""
    score = {}
    for s, r in mp.states.items():
        b = r.get("buildings") or {}
        f = sum(int(b.get(k) or 0) for k in ("industrial_complex", "arms_factory", "dockyard"))
        score[r["owner"]] = score.get(r["owner"], 0) + f
    return [t for t, _ in sorted(score.items(), key=lambda x: -x[1])[:n]]


def landing_techs(world):
    """Techs that raise the naval invasion division cap, with their start years (the sea step's capacity gate)."""
    out = []
    for path in world.game.files("common/technologies"):
        for _k, blk in parse_file(path):
            if not isinstance(blk, list):
                continue
            for name, t in blk:
                if isinstance(t, list) and get1(t, "naval_invasion_division_cap") is not None:
                    out.append({"tech": name, "year": int(float(get1(t, "start_year") or 1936)),
                                "division_cap": float(get1(t, "naval_invasion_division_cap") or 0)})
    return sorted(out, key=lambda x: x["year"])


def war_focuses(world, tag, enemy, cp=None):
    """Focuses of our tree that open only while at war with `enemy`: their `available` is false on the carried
    state without that war and not false with it (the tree's own steps for the war, which an AI frame may leave
    out, e.g. a sea war's preparation focus). Without a carried state, a has_war_with = enemy at the top level."""
    out = []
    trees, _shared = FO._focus_blocks(world)
    t = trees.get(FO.tree_id(world, tag)) or {"focuses": []}
    for b, _p, _ln in list(t["focuses"]):
        av = get1(b, "available")
        if not isinstance(av, list) or not re.search(r"\bhas_war_with\s*=\s*" + enemy + r"\b", _render(av)):
            continue
        # a focus that opens a war of its own on a third country is that war's step, not this war's
        rw = _render(get1(b, "completion_reward") or [])
        if any(t != enemy for t in re.findall(r"(?:create_wargoal|declare_war_on)\s*=\s*\{[^{}]*?target\s*=\s*([A-Z][A-Z0-9]{2})", rw)):
            continue
        if cp is None:
            if any(k == "has_war_with" and v == enemy for k, v in av):
                out.append(get1(b, "id"))
            continue
        pair = frozenset((tag, enemy))
        with_w = cp.fs()
        with_w.wars = set(cp.wars) | {pair}
        without = cp.fs()
        without.wars = set(cp.wars) - {pair}
        if with_w.eval(av, tag, tag) is not False and without.eval(av, tag, tag) is False:
            out.append(get1(b, "id"))
    return out


def simulate(world, tag, order, hints, start, horizon_day, dated=None, external=None):
    """`dated`: {target tag: day} from dated directives: a war on that target is declared no earlier than the day
    (its focus is scheduled to finish before it, by the hint the caller sets)."""
    dated = dated or {}
    from strategist.campaign import Campaign
    mp = Map(world)
    cp = Campaign(world, tag, start, mp, lambda kind, target=None, owner=None: intent(world, kind, target, owner),
                  likely_allies(world, tag))
    tree = FO.tree(world, tag)["focuses"]
    taken, rows, day, skipped, pending, wars = set(), [], start, set(), [], []
    # wars from other countries' frames: declared on us (defence), or a faction leader's war we are called to
    pending += [dict(x) for x in external or []]
    # war goals the start already holds (history create_wargoal): a war we may declare from the first day
    for g_ in world.country(tag).get("wargoals") or []:
        if g_.get("v"):
            pending.append({"focus": None, "focus_name": START_WARGOAL, "target": g_["v"], "day": start,
                            "type": g_.get("type"), "expire": 0, "declared_by": tag, "via": [], "unknown_triggers": 0,
                            "why": f"history: {g_.get('src')}"})
    capital_of = {}
    extra = []          # focuses opened by a war (war_focuses), run as soon as available

    def cap(t):
        if t not in capital_of:
            try:
                capital_of[t] = world.country(t)["capital"]["v"]
            except Exception:  # noqa: BLE001
                capital_of[t] = None
        return capital_of[t]

    have = lambda: taken | cp.focuses  # noqa: E731

    def open_(fid):
        r = tree.get(fid)
        if r is None or fid in have():
            return False
        if set(r.get("exclusive") or []) & have():
            skipped.add(fid)
            return False
        if not all(set(g) & have() for g in r.get("prereq") or []):
            return False
        return cp.available(fid, _focus_block(world, tag, fid))

    def ready(fid):
        h = hints.get(fid)
        return not h or day + int(tree[fid].get("days") or 70) >= derive.day(h)

    def missing(fid, depth=0):
        r = tree.get(fid)
        if r is None or depth > 12 or fid in have():
            return None
        if set(r.get("exclusive") or []) & have():
            return None
        for g in r.get("prereq") or []:
            if set(g) & have():
                continue
            for x in sorted(g, key=lambda y: y in never):
                if x in never:
                    continue
                if open_(x):
                    return x
                y = missing(x, depth + 1)
                if y:
                    return y
        return None

    def flush(until):
        """Start every pending war due by `until`, grouped by focus and day."""
        nonlocal pending
        due = sorted([w for w in pending if w["day"] <= until], key=lambda w: w["day"])
        pending = [w for w in pending if w["day"] > until]
        groups = {}
        for w in due:
            groups.setdefault((w["focus"], w["day"]), []).append(w)
        for (fid, d), ws in sorted(groups.items(), key=lambda x: x[0][1]):
            ws = [w for w in ws if cp.exists(w["target"]) and w["target"] not in cp.at_war and w["target"] != tag]
            # a call to arms holds only while we are in the caller's faction and not allied to the target
            ws = [w for w in ws if w.get("external") != "call" or (cp.factions.get(tag) == cp.factions.get(w["leader"], w["leader"])
                                                                   and w["target"] not in cp.allies())]
            ws = [w for w in ws if w.get("external") != "defence" or w["target"] not in cp.allies()]
            world_ev = [w for w in ws if w.get("external") == "world"]
            ws = [w for w in ws if w.get("external") != "world"]
            for w in world_ev:
                # another country's war we take no part in: its partition, as its own frame computed it
                if set(w["targets_all"]) & (set(cp.at_war) | cp.allies() | {tag}):
                    continue
                got = sorted(st for st, o in w["moved"].items() if o == tag)
                for st, o in w["moved"].items():
                    if cp.owner.get(st) in set(w["targets_all"]):
                        cp.owner[st] = o
                for t in w["targets_all"]:
                    if not cp.exists(t):
                        cp.wars = {p_ for p_ in cp.wars if t not in p_}
                        for dd in (cp.factions, cp.subjects, cp.guarantees):
                            dd.pop(t, None)
                cp.notes.append({"note": f"{w['focus_name']}: {', '.join(w['targets_all'])} partitioned by its own frame"
                                         + (f"; {len(got)} states to us (treaty claims)" if got else ""), "expected": fmt_day(d)})
                if got:
                    cp.assumptions.append({"id": f"world_{w['leader'].lower()}_{'_'.join(t.lower() for t in w['targets_all'])}",
                                           "expected": fmt_day(d), "states": got, "watch": [f"state_owner:{x}={tag}" for x in got[:8]],
                                           "why": f"{w['why']}: the treaty's claims pass to us at that conquest"})
            if not ws:
                continue
            for w in ws:
                cp.start_war(w)
            targets = sorted({w["target"] for w in ws})
            join = sorted({j for w in ws for j in w["joiners"]} - set(targets))
            why = {}
            for w in ws:
                why.update(w["joiners_why"])
            entry = war_entry(d, ws[0], targets, join, why)
            wars.append(entry)
            ext = ws[0].get("external")
            if ext == "defence":
                # the attacker's war on us: its outcome is no frame's to decide; it stays at war and is an
                # assumption with a watch (the closing steps and the planner take it from here)
                entry["kind"] = f"war declared on us by {ws[0]['target']} (its own frame)"
                cp.assumptions.append({"id": f"defence_{ws[0]['target'].lower()}", "expected": fmt_day(d),
                                       "watch": f"at_war_with:{ws[0]['target']}", "why": ws[0].get("why"),
                                       "outcome": "open: the defence holds the front the theatre names"})
                continue
            if ext == "call":
                entry["kind"] = f"war of our faction leader {ws[0]['leader']} (called to arms)"
            for t in sorted(set(targets) | set(entry["attacked_with"]) - set(entry["theatre"].get("sea_targets") or [])):
                since_of[t] = cp.at_war.get(t)
                moved = cp.conquer({t}, d)
                if ext == "call":   # the leader takes what is not ours by core or claim
                    for st in list(moved):
                        r_ = mp.states.get(st) or {}
                        if tag not in (r_.get("cores") or []) and tag not in (r_.get("claims") or []):
                            cp.owner[st] = ws[0]["leader"]
                            moved[st] = ws[0]["leader"]
                capitulate(entry, t, d, moved)
                others = {}
                for st, o in moved.items():
                    if o != tag:
                        others.setdefault(o, []).append(st)
                entry.setdefault("partition", {})[t] = {
                    "to_us": sorted(st for st, o in moved.items() if o == tag), "to_others": {o: sorted(v) for o, v in others.items()},
                    "rule": "W3: states a third party's treaty claims pass to it at conquest; the rest is ours"}
                fold_minor_tails(t, d)
            # the coast after this war's conquests, against every enemy still at war (the period until the next war)
            me_after = {s_ for s_, o in cp.owner.items() if o in ({tag} | cp.subjects.get(tag, set()))}
            sh, sh_total = sea_holds(world, mp, cp.owner, me_after, set(cp.at_war), d)
            entry["coast_after"] = {"holds": sh, "total": sh_total, "from": fmt_day(d)}
            for t in entry["theatre"].get("sea_targets") or []:
                for f in war_focuses(world, tag, t, cp):
                    if f not in have() and f not in extra:
                        extra.append(f)

    _conts = {}
    since_of = {}
    exiled = set()

    def continent_of_states():
        """state -> continent name (map/continent.txt order, the continent column of map/definition.csv)."""
        if _conts:
            return _conts
        try:
            names = [n for n in re.findall(r"\b(\w+)\b", open(world.game.file("map/continent.txt")).read())
                     if n != "continents"]
            pc = {}
            for line in open(world.game.file("map/definition.csv"), encoding="latin-1"):
                f = line.strip().split(";")
                if len(f) >= 8 and f[0].isdigit() and f[7].isdigit() and int(f[7]) > 0:
                    pc[int(f[0])] = names[int(f[7]) - 1] if int(f[7]) - 1 < len(names) else None
            for p_, st in world.game.province_state().items():
                if p_ in pc and st not in _conts:
                    _conts[st] = pc[p_]
        except Exception:  # noqa: BLE001
            pass
        return _conts

    def capitulate(entry, t, d, moved):
        """The game's own capitulation chain for t (common/on_actions on_capitulation and the events it fires,
        answered by their AI weights). A successor country the chain creates takes the states its body names
        (neither ours nor hostile); the frame has no war lengths, so the fall itself is an assumption with a watch
        on t's capital and the flags the chain sets."""
        recs, cond = cp.capitulation(t, tag, d)
        cap_t = capital_of.get(t) if isinstance(capital_of, dict) else None
        succ = [r for r in recs if r["kind"] == "dynamic"]
        given = []
        conts = continent_of_states()
        for r in succ:
            name = f"{t}_successor"
            named = set(r["states"])
            # the body's own rules: states on the named continents, or cores of the named countries, held by t
            for st, rr in mp.states.items():
                if (st in moved or cp.owner.get(st) == t) and (
                        conts.get(st) in set(r["continents"])
                        or set(rr.get("cores") or []) & (set(r["cores_of"]) - {t})):
                    named.add(st)
            for st in sorted(named):
                if st in moved or cp.owner.get(st) == t:
                    cp.owner[st] = name
                    moved.pop(st, None)
                    given.append(st)
        # capitulation is not peace: while t's side fights on, the winner holds only what its armies reach by land;
        # t keeps the overseas rest as a government in exile (they pass at the peace, when the whole side is down)
        was_at_war = since_of.get(t)
        side_on = [e for e in cp.at_war if e != t and cp.factions.get(e) and
                   (cp.factions.get(e) == (cond or {}).get("if_in_faction_of") or cp.factions.get(e) == cp.factions.get(t))]
        exile = []
        if side_on:
            ours = {s_ for s_, o in cp.owner.items() if o == tag and s_ not in moved}
            reach = set(mp.bfs(ours, set(moved) | ours))
            for st in sorted(moved):
                if moved[st] == tag and st not in reach:
                    cp.owner[st] = t
                    moved.pop(st)
                    exile.append(st)
            if exile:   # the government in exile stays at war with us
                exiled.add(t)
                cp.at_war[t] = was_at_war or fmt_day(d)
                cp.wars.add(frozenset((tag, t)))
        flags = sorted({f for r in recs if r["kind"] == "flags" for f in r["flags"]})
        chain = [f"{r['event']}#{r['option']}({r['by']})" for r in recs if r["kind"] == "answer"]
        if not chain and not succ:
            if exile:
                entry.setdefault("capitulation", {})[t] = {"kept_in_exile": exile, "fights_on_with": sorted(side_on)}
            cp.assumptions.append({"id": f"fall_{t.lower()}", "expected": fmt_day(d), "kind": "conquest",
                                      "watch": f"capitulated:{t}",
                                      "why": "the frame has no war lengths: the conquest is assumed on the war's day; "
                                             "re-plan when the next war needs this front free and the watch is false"})
            return
        rec = {"events": chain, "successor_states": sorted(given), "flags": flags, "kept_in_exile": exile,
               "fights_on_with": sorted(side_on),
               "successor_also": [{"continents": r["continents"], "cores_of": r["cores_of"]} for r in succ],
               "condition": cond}
        entry.setdefault("capitulation", {})[t] = rec
        cp.assumptions.append({"id": f"fall_{t.lower()}", "expected": fmt_day(d), "kind": "capitulation chain",
                                  "watch": [f"capitulated:{t}"] + ([f"state_fully_controlled:{cap_t}"] if cap_t else []),
                                  "flags_set": flags,
                                  "chain": chain, "successor_states": sorted(given),
                                  "why": "files: on_capitulation and its events; the conquest day is assumed (no war "
                                         "lengths in the frame)" + (f"; holds only if {', '.join(cond['members'])} joined "
                                                                     f"{cond['if_in_faction_of']}'s faction (AI invitation, "
                                                                     "in no file)" if cond else "")})

    def fold_minor_tails(leader, d):
        """Members of a fallen leader's faction worth under a tenth of it leave the war with it (they hold no
        front of their own); a note records it."""
        lw = sum(mp.worth(s) for s, r in mp.states.items() if leader in r["cores"])
        for e in list(cp.at_war):
            if cp.factions.get(e) in (None,) and e not in cp.at_war:
                continue
            ew = sum(mp.worth(s) for s, o in cp.owner.items() if o == e)
            if e in exiled:
                continue        # a government in exile fights on with its faction (its fall was recorded)
            if e != leader and lw and ew < 0.1 * lw and any(w["targets"] and leader in w["targets"] and e in w["joiners"] for w in wars):
                cp.at_war.pop(e, None)
                cp.wars = {p for p in cp.wars if e not in p}
                cp.notes.append({"note": f"{e} leaves the war with {leader} (worth {round(ew, 1)} under a tenth)", "expected": fmt_day(d)})

    def war_entry(d, w0, targets, join, why):
        ours = {tag} | cp.subjects.get(tag, set())     # puppets' land is a front of ours
        me_states = {s_ for s_, o in cp.owner.items() if o in ours}
        year = derive.date_of(d)[0]
        for t in targets:
            cap(t)
        pool0 = {s_ for s_, o in cp.owner.items() if o in set(targets)}
        reach0 = set(mp.bfs(me_states, pool0))
        land_targets = [t for t in targets if cap(t) in reach0]
        theirs = pool0
        pool = {s_ for s_, o in cp.owner.items() if o in set(targets) | set(cp.at_war)}
        reach = set(mp.bfs(me_states, pool))
        joined_here = sorted(e for e in cp.at_war if e not in targets and cap(e) in reach
                             and any(mp.nb(x) & theirs for x in {s_ for s_, o in cp.owner.items() if o == e}))
        front_enemies = set(land_targets) | set(joined_here)
        hostile_others = sorted(set(cp.at_war) - front_enemies - set(targets))
        th = theatre(mp, me_states, front_enemies or set(targets), cp.owner, capital_of, year, world, hostile_others, d)
        # a sea target that is a subject of a land target falls with its overlord: no landing of its own
        th["sea_targets"] = sorted(t for t in set(targets) - set(land_targets)
                                   if not any(t in cp.subjects.get(o, set()) for o in land_targets))
        if th["sea_targets"]:
            th["sea_landing_states"] = landing_states(mp, cp.owner, th["sea_targets"])
        refused = [r for r in w0.get("via", [])]
        kind = "war"
        if w0.get("declared_by") and w0["declared_by"] != tag:
            kind = f"war declared on us by {w0['declared_by']}"
        elif refused:
            kind = "war (the demand chain ends in our war goal)"
        return {"focus": w0["focus"], "focus_name": w0["focus_name"], "kind": kind, "expected": fmt_day(d),
                "condition": f"focus_completed:{w0['focus']}" if w0["focus"] else "war running", "types": [w0.get("type")],
                "expire_days": w0.get("expire") or 0, "demand_first": bool(refused), "via": w0.get("via", []),
                "targets": targets, "attacked_with": joined_here, "joiners": join, "joiners_why": why, "theatre": th,
                "waited_for": w0.get("waited_for"), "unknown_triggers": w0.get("unknown_triggers", 0)}

    hints = dict(hints)
    never = set(hints.pop("_never", []))
    weak = set(hints.pop("_weak", []))
    # dated directives reserve their focus's slot backwards from the date: the focus and the prerequisites it
    # still lacks are taken early enough to finish by then, even when other focuses moved the schedule
    reserve = [f for f in hints.pop("_reserve", []) if f in hints]

    def fdays(fs):
        return sum(int(tree[g].get("days") or 70) for g in fs)

    def chain_to(fid, depth=0):
        """The focuses still to take for fid (prerequisites first, fid last), shortest per OR group; None
        when an exclusive or `never` focus closes it."""
        r = tree.get(fid)
        if r is None or depth > 12:
            return None
        if fid in have():
            return []
        if set(r.get("exclusive") or []) & have():
            return None
        out = []
        for g in r.get("prereq") or []:
            if set(g) & (have() | set(out)):
                continue
            best = None
            for x in sorted(g):
                if x in never:
                    continue
                c = chain_to(x, depth + 1)
                if c is not None and (best is None or fdays(c) < fdays(best)):
                    best = c
            if best is None:
                return None
            out += [y for y in best if y not in out]
        return out + [fid]

    def reserved():
        for f in reserve:
            c = chain_to(f)
            if not c:
                continue
            # a focus already running can hold the slot up to RESERVE_LEAD more days: start the chain early enough
            if day + fdays(c) >= derive.day(hints[f]) - RESERVE_LEAD:
                first = next((g for g in c if open_(g)), None)
                if first:
                    return first
        return None
    order = [f for f in order if f in tree and f not in never]
    guard = 0
    while guard < 500 and day <= horizon_day:
        guard += 1
        cp.day = day
        flush(day)
        cp.treaty_transfers(day)
        ex = [f for f in extra if open_(f)]
        # an item is due when the hinted items listed before it (same month or earlier) and itself fill the slot
        # up to its month: they then run in list order (the designers' sequence: a treaty listed before a war)
        hinted = [f for f in order if f in hints and f not in weak and open_(f)]
        due_now = []
        for i, f in enumerate(hinted):
            hf = derive.day(hints[f])
            need = sum(int(tree[g].get("days") or 70) for g in hinted[:i + 1] if derive.day(hints[g]) <= hf)
            if day + need >= hf - 14:
                due_now = [next(g for g in hinted[:i + 1] if derive.day(hints[g]) <= hf)]
                break
        rv = None if ex else reserved()
        pick = ex[0] if ex else (rv or (due_now[0] if due_now else next((f for f in order if open_(f) and ready(f)), None)))
        if pick is None:
            pick = next((m for m in (missing(f) for f in order if f not in have()) if m and ready(m)), None)
        if pick is None:
            waiting = [f for f in order if open_(f)]
            if not waiting:
                if pending:
                    day = min(w["day"] for w in pending)
                    continue
                break
            pick = min(waiting, key=lambda f: derive.day(hints[f]) if f in hints else 0)
            due = derive.day(hints[pick]) - int(tree[pick].get("days") or 70) if pick in hints else day
            if due > day:
                if pending and min(w["day"] for w in pending) < due:
                    due = min(w["day"] for w in pending)
                rows.append({"id": None, "idle_until": fmt_day(due), "days": due - day,
                             "note": "the frame has nothing open before its next historical month: the chooser fills it"})
                day = due
                continue
        blk = _focus_block(world, tag, pick)
        byp = get1(blk, "bypass") if blk else None
        if isinstance(byp, list) and byp and cp.fs(day).eval(byp, tag, tag, None, None) is True:
            # the game completes a focus whose bypass holds at once, without its reward (e.g. a 1939 start
            # where the land the focus would take is already ours)
            rows.append({"id": pick, "name": tree[pick].get("name"), "start": fmt_day(day), "end": fmt_day(day),
                         "end_day": day, "days": 0, "hint": hints.get(pick), "effects": [], "bypassed": True})
            taken.add(pick)
            cp.focuses.add(pick)
            continue
        d = int(tree[pick].get("days") or 70)
        end = day + d
        recs, unk = cp.effects(blk, end) if blk else ([], 0)
        # W1: wars waiting for the treaty now in the slot
        partner = cp.is_treaty_with_neighbour_of(recs, [w["target"] for w in pending])
        if partner:
            pstates = {s_ for s_, o in cp.owner.items() if o == partner}
            for w in pending:
                tstates = {s_ for s_, o in cp.owner.items() if o == w["target"]}
                if any(mp.nb(x) & pstates for x in tstates):
                    w["day"] = max(w["day"], end + 1)
                    w["waited_for"] = pick
        new = cp.apply(pick, tree[pick].get("name"), recs, end, unk) if blk else []
        for w in new:
            if w.get("target") in dated and w["day"] < dated[w["target"]]:
                w["day"] = dated[w["target"]]
                w["waited_for"] = "dated directive"
        pending += new
        rows.append({"id": pick, "name": tree[pick].get("name"), "start": fmt_day(day), "end": fmt_day(end),
                     "end_day": end, "days": d, "hint": hints.get(pick), "effects": sorted({r["kind"] for r in recs}),
                     "exclusive": sorted(tree[pick].get("exclusive") or [])})
        taken.add(pick)
        cp.focuses.add(pick)
        day = end
    flush(horizon_day)
    # demands as entries (no war)
    for r in cp.records:
        if r["kind"] == "demand":
            wars.append({"focus": r["focus"], "focus_name": r["focus_name"], "kind": "demand met (the chain hands the land over)",
                         "expected": r["expected"], "condition": f"focus_completed:{r['focus']}", "types": [],
                         "expire_days": 0, "demand_first": True, "targets": r["targets"], "attacked_with": [],
                         "joiners": [], "joiners_why": {}, "states": r["states"], "via": r["via"],
                         "answers": r["answers"], "theatre": {"land": True}})
    wars.sort(key=lambda w: derive.day(w["expected"]))
    return {"path": rows, "blocked": sorted(skipped - taken), "wars": wars, "cp": cp, "mp": mp, "capital_of": capital_of,
            "exiled": sorted(exiled),
            "factions": [r for r in cp.records if r["kind"] == "faction"]}


def landing_states(mp, owner, targets):
    sea = {s_ for s_, o in owner.items() if o in set(targets)}
    ports = sorted((s_ for s_ in sea if mp.states[s_]["buildings"].get("naval_base") or any(
        "naval_base" in json.dumps(v) for v in mp.states[s_].get("province_buildings", {}).values())),
        key=lambda s_: -mp.worth(s_))
    return ports[:5] or sorted(sea, key=lambda s_: -mp.worth(s_))[:3]


# ---------------------------------------------------------------- invasion capacity (both caps) and sea holds
def _cap_techs(world):
    """{tech: (division cap +, plan cap +)} of the technologies the game allows with the DLCs played."""
    def load():
        from hoi4facts import research as RS
        allowed = RS.techs(world)
        out = {}
        for path in world.game.files("common/technologies"):
            for k, blk in parse_file(path):
                if k != "technologies" or not isinstance(blk, list):
                    continue
                for name, t in blk:
                    if name in allowed and isinstance(t, list):
                        dv, pl = get1(t, "naval_invasion_division_cap"), get1(t, "naval_invasion_plan_cap")
                        if dv is not None or pl is not None:
                            out[name] = (float(dv or 0), float(pl or 0))
        return out
    return world.cached("cap_techs", load)


def invasion_caps(world, tag, done, by_day, from_day=None, schedule=True):
    """Both invasion caps (NAVAL_INVASION_PLAN_CAP and BASE_NAVAL_INVASION_DIVISION_CAP plus the
    naval_invasion_*_cap modifiers of researched technologies). With `schedule`, every cap technology whose
    chain can be researched on one slot between `from_day` and `by_day` (minus the preparation days) is planned:
    its chain, days (research.days: cost x BASE_TECH_COST x ahead-of-time penalty) and latest start. Without it,
    an enemy is credited with the cap technologies whose start_year is reached by `by_day` (the AI's pace)."""
    from hoi4facts import research as RS
    base_div = float(world.define("BASE_NAVAL_INVASION_DIVISION_CAP", 4)[0])
    base_plan = float(world.define("NAVAL_INVASION_PLAN_CAP", 1)[0])
    prep = int(float(world.define("NAVAL_INVASION_PREPARE_DAYS", 60)[0]))
    caps = _cap_techs(world)
    ts = RS.techs(world)
    have = set(done)
    year = derive.date_of(by_day)[0]
    rows = []
    end = by_day - (prep if schedule else 0)
    for tech in sorted(caps, key=lambda x: (ts.get(x, {}).get("year") or 0, x)):
        if tech in have:
            continue
        if not schedule:
            if (ts.get(tech, {}).get("year") or 9999) <= year and all(p in have for p in ts[tech]["parents"][:1]):
                have.add(tech)
            continue
        need = [x for x in RS.chain(world, tech, have) if x not in have] + [tech]
        start = end
        for _ in range(4):   # the ahead-of-time penalty counts from the year the research starts
            sy = derive.date_of(start)[0]
            days = [RS.days(world, x, f"{sy}.1.1") or 0 for x in need]
            start = end - int(sum(days))
        if from_day is not None and start < from_day:
            rows.append({"tech": tech, "chain": need, "days": round(sum(days)), "fits": False,
                         "d": f"needs {round(sum(days))} days on one slot before {fmt_day(end)}; does not fit"})
            continue
        have |= set(need)
        rows.append({"tech": tech, "chain": need, "days": round(sum(days)), "fits": True,
                     "latest_start": fmt_day(start), "done_by": fmt_day(end),
                     "adds": {"division_cap": caps[tech][0], "plan_cap": caps[tech][1]}})
        end = start   # one slot: the next chain finishes before this one starts
    div = base_div + sum(caps[t][0] for t in caps if t in have)
    plan = base_plan + sum(caps[t][1] for t in caps if t in have)
    return {"division_cap": int(div), "plan_cap": int(plan), "first_wave_max": int(div * plan), "prepare_days": prep,
            "techs": sorted(t for t in caps if t in have), "research": rows,
            "d": "defines BASE_NAVAL_INVASION_DIVISION_CAP, NAVAL_INVASION_PLAN_CAP + technologies' "
                 "naval_invasion_division_cap / naval_invasion_plan_cap (the game drops divisions past the cap "
                 "and refuses a plan past the plan cap)"}


def invasion_waves(world, tag, th, mp, done, start_day):
    """A landing sized to the caps the game will allow on the day: the cap technologies scheduled before the
    window (when they fit), the first wave = plan cap orders x division cap, the best port among the landing
    states as the first objective (the rest crosses port to port once it is held), and the crossing's needs: naval
    dominance over the crossing sea regions at the game's control ratio, air superiority over them and the landing
    region."""
    d = derive.day(th["execute"])
    cap = invasion_caps(world, tag, done, d, from_day=start_day)
    attack = sum(g.get("attack_divisions") or 0 for g in th["groups"]) if th["kind"] == "sea" else \
        max(len(th["landing_states"]), sum(g.get("attack_divisions") or 0 for g in th["groups"]))
    ls = list(th["landing_states"])
    ports = sorted((s_ for s_ in ls if s_ in mp.states and _is_port(mp, s_)), key=lambda x: -state_value(mp, x))
    order_states = (ports[:1] + [s_ for s_ in sorted(ls, key=lambda x: -state_value(mp, x)) if s_ not in ports[:1]])[:cap["plan_cap"]]
    first = min(attack, cap["first_wave_max"]) if attack else cap["first_wave_max"]
    per = [min(cap["division_cap"], first - cap["division_cap"] * i) for i in range(len(order_states))]
    per = [x for x in per if x > 0]
    orders = [{"target_state": s_, "divisions": n, "port": s_ in ports} for s_, n in zip(order_states, per)]
    ctrl = float(world.define("DOMINANCE_CONTROLLED_THRESHOLD_RATIO", 0.6)[0])
    sea_r = sorted(set(_sea_regions_of(mp, ls)))
    return {"caps": cap, "attack_divisions": attack,
            "first_wave": {"orders": len(orders), "divisions": sum(o["divisions"] for o in orders), "by_order": orders},
            "port_first": ports[0] if ports else None,
            "follow_on": {"divisions": max(0, attack - sum(o["divisions"] for o in orders)),
                          "by": (f"port-to-port transfer once state {ports[0]}'s port is held" if ports else
                                 "further invasion orders (no port among the landing states)")},
            "needs": {"naval_dominance": {"sea_regions": sea_r, "controlled_ratio": ctrl,
                                          "d": "DOMINANCE_CONTROLLED_THRESHOLD_RATIO of the region's dominance, held for the "
                                               "preparation and the crossing"},
                      "air": {"regions": th.get("air_regions") or [], "superiority": True,
                              "d": "superiority over the crossing and the landing region"}}}


def state_value(mp, sid):
    """What a state is worth holding: victory points, factories, resources, ports and supply hubs."""
    r = mp.states[sid]
    b = r.get("buildings") or {}
    pb = json.dumps(r.get("province_buildings") or {})
    fac = sum(int(b.get(k) or 0) for k in ("industrial_complex", "arms_factory", "dockyard"))
    res = sum(float(v or 0) for v in (r.get("resources") or {}).values())
    return round(sum((r.get("vps") or {}).values()) + fac + res / 10.0 + 2 * ("naval_base" in pb or bool(b.get("naval_base")))
                 + 2 * ("supply_node" in pb), 1)


def _is_port(mp, sid):
    r = mp.states[sid]
    return bool((r.get("buildings") or {}).get("naval_base")) or "naval_base" in json.dumps(r.get("province_buildings") or {})


def _sea_regions_of(mp, sids):
    g = mp.graph
    if not g:
        return set()
    out = set()
    for s_ in sids:
        for p in mp.states.get(s_, {}).get("provinces", []):
            for q in g["adj"].get(p, {}):
                gp = g["provinces"].get(q, {})
                if gp.get("type") == "sea" and gp.get("region"):
                    out.add(gp["region"])
    return out


def _region_neighbours(mp, regions):
    g = mp.graph
    out = set(regions)
    if not g:
        return out
    for p, gp in g["provinces"].items():
        if gp.get("type") == "sea" and gp.get("region") in regions:
            for q in g["adj"].get(p, {}):
                gq = g["provinces"].get(q, {})
                if gq.get("type") == "sea" and gq.get("region"):
                    out.add(gq["region"])
    return out


def sea_holds(world, mp, owner, me_states, hostile, day):
    """Coast holds: for every enemy at war with us that has a fleet, our own and occupied coast states on the sea
    regions its coast touches or borders, weighted by what each is worth; the enemy's first-wave capacity
    (both caps, technologies by its start years) is the division count a hold must meet, ports garrisoned first."""
    out = []
    per_state = {}
    for e in sorted(hostile):
        try:
            ships = sum(sum(f.get("ships", {}).values()) for f in world.oob(e).get("fleets", []))
        except Exception:  # noqa: BLE001
            ships = 0
        if not ships:
            continue
        try:
            e_done = set(world.country(e)["techs"])
        except Exception:  # noqa: BLE001
            e_done = set()
        cap = invasion_caps(world, e, e_done, day, schedule=False)
        # a landing needs the sea: the enemy's share of the fleets that meet on its crossing (ours against its)
        try:
            ours_ships = sum(sum(f.get("ships", {}).values()) for t_ in {owner.get(x) for x in me_states} if t_
                             for f in world.oob(t_).get("fleets", []))
        except Exception:  # noqa: BLE001
            ours_ships = 0
        share = ships / float(ships + ours_ships) if ships + ours_ships else 1.0
        theirs = {s_ for s_, o in owner.items() if o == e}
        reach = _region_neighbours(mp, _sea_regions_of(mp, theirs))
        coast = sorted(s_ for s_ in me_states if s_ in mp.states and _sea_regions_of(mp, [s_]) & reach)
        if not coast:
            continue
        vals = {s_: state_value(mp, s_) for s_ in coast}
        ports = [s_ for s_ in coast if _is_port(mp, s_)]
        total_v = sum(vals.values()) or 1.0
        # and an army to land: the divisions its start OOB places in the states it still owns
        try:
            dl = world.oob(e).get("divisions", [])
            kept = sum(1 for dv in dl if dv.get("state") in theirs) / float(len(dl) or 1)
            fielded = int(round((divisions_at(world, e, day).get("est") or len(dl)) * kept))
        except Exception:  # noqa: BLE001
            fielded = cap["first_wave_max"]
        need = int(math.ceil(min(cap["first_wave_max"], fielded) * share))
        if need <= 0:
            continue
        alloc = {s_: 1 for s_ in ports}                     # every port garrisoned first
        rest = max(0, need - len(ports))
        for s_ in sorted(coast, key=lambda x: -vals[x]):
            alloc[s_] = alloc.get(s_, 0) + int(round(rest * vals[s_] / total_v))
        alloc = {s_: n for s_, n in alloc.items() if n > 0}
        for s_, n in alloc.items():
            per_state[s_] = max(per_state.get(s_, 0), n)
        out.append({"facing": e, "kind": "coast", "ships": ships, "our_ships": ours_ships, "sea_share": round(share, 2),
                    "enemy_first_wave": need, "enemy_first_wave_max": cap["first_wave_max"], "enemy_fielded": fielded,
                    "enemy_caps": {"division_cap": cap["division_cap"], "plan_cap": cap["plan_cap"], "techs": cap["techs"]},
                    "states": sorted(alloc), "ports": sorted(ports), "need_divisions": sum(alloc.values()),
                    "by_state": {str(k): v for k, v in sorted(alloc.items())},
                    "d": "enemy first wave = min(both caps (its technologies by start year), its divisions grown to the day x "
                         "the share its start OOB keeps in the states it still owns) x its share of the ships that meet "
                         "(its fleet against ours); ports 1 each first, the rest spread by state value"})
    return out, sum(per_state.values())


# ---------------------------------------------------------------- D5b closing wars, sea steps, great powers
PREPARE_DAYS = 50   # the plan's invasion preparation (full planning bonus; the lint's least is the define)


def quiet_window_spring(d, land_starts):
    """The first day from d with no land war starting within 90 days (the season does not matter)."""
    for _ in range(80):
        if not any(0 <= x - d <= 90 for x in land_starts):
            return d
        d += 15
    return d


def quiet_window(d, land_starts):
    for _ in range(80):
        near = any(0 <= x - d <= 90 for x in land_starts)
        running = any(x <= d for x in land_starts)
        winter = derive.date_of(d)[1] in (11, 12, 1, 2)
        if not near and (not running or winter):
            return d
        d += 15
    return d


PHENOMENA = ("no_phenomenon", "rain_light", "rain_heavy", "snow", "blizzard", "sandstorm")
WEATHER_KEYS = ("naval_hit_chance", "naval_strike", "naval_detection", "naval_speed_factor", "air_mission_efficiency",
                "air_accidents", "air_detection", "air_bombing_targetting", "supply_factor", "org_loss_when_moving",
                "army_attack_speed_factor")


def _weather_mods(world):
    """{phenomenon: {modifier: value}} from common/modifiers (static modifiers named weather_<phenomenon>)."""
    out = {}
    for p in world.game.files("common/modifiers"):
        for k, v in parse_file(p):
            if isinstance(k, str) and k.startswith("weather_") and isinstance(v, list):
                out[k[len("weather_"):]] = {a: float(b) for a, b in v if not isinstance(b, list) and re.match(r"^-?[0-9.]+$", str(b))}
    return out


def weather_profile(world, region_ids, month):
    """Expected weather modifiers over regions in a month: each region's period chances (map/strategicregions,
    normalised over the phenomena) times the static weather modifiers, averaged over the regions; plus the mud
    weight and the temperature range. Numbers from the files only."""
    regs, mods = world.strategic_regions(), _weather_mods(world)
    acc, n, mud, temps, probs = {k: 0.0 for k in WEATHER_KEYS}, 0, 0.0, [], {}
    for rid in region_ids:
        r = regs.get(rid)
        if not r:
            continue
        per = next((x for x in r["periods"] if x.get("start") and x["start"][1] <= month <= (x.get("end") or x["start"])[1]), None)
        if not per:
            continue
        tot = sum(per.get(ph, 0.0) for ph in PHENOMENA) or 1.0
        for ph in PHENOMENA:
            pr = per.get(ph, 0.0) / tot
            probs[ph] = probs.get(ph, 0.0) + pr
            for k in WEATHER_KEYS:
                acc[k] += pr * mods.get(ph, {}).get(k, 0.0)
        mud += per.get("mud", 0.0)
        temps += per.get("temperature") or []
        n += 1
    if not n:
        return None
    return {"month": month, "regions": list(region_ids), "expected": {k: round(v / n, 3) for k, v in acc.items() if v},
            "chances": {k: round(v / n, 2) for k, v in probs.items()}, "mud_weight": round(mud / n, 2),
            "temperature": [min(temps), max(temps)] if temps else None,
            "source": "map/strategicregions periods x common/modifiers weather_*"}


def crossing_regions(world, mp, landing_states, me_states):
    """(sea regions touching both our coast and the landing states' coast, land regions of the landing states)."""
    g = mp.graph
    if not g:
        return [], []
    sea_of = lambda sid: {q for p in mp.states[sid]["provinces"] for q in g["adj"].get(p, {})  # noqa: E731
                          if g["provinces"].get(q, {}).get("type") == "sea"}
    theirs = set().union(*[sea_of(s_) for s_ in landing_states if s_ in mp.states]) if landing_states else set()
    ours = set().union(*[sea_of(s_) for s_ in me_states if s_ in mp.states]) if me_states else set()
    rt = lambda ps: {g["provinces"][p]["region"] for p in ps if g["provinces"].get(p, {}).get("region")}  # noqa: E731
    sea = rt(theirs) & rt(ours) or rt(theirs)
    land = rt(p for s_ in landing_states if s_ in mp.states for p in mp.states[s_]["provinces"])
    return sorted(sea), sorted(land)


def score_sea_window(world, mp, d, enemy, sea_r, land_r, land_wars, ratio=ATTACK_RATIO):
    """Divisions the date demands at once: the sea step's landing force (the enemy grown to d, times the attack
    ratio, divided by the expected weather factor on our air and naval strike over the crossing and the landing
    region) plus what each running land war demands that day: its attack force while its season runs (Mar-Oct),
    its hold in winter (HOLD_PER_PROVINCE on each province of the target line that borders the enemy's land beyond it). Lower is better; every number is printed."""
    m = derive.date_of(d)[1]
    ws, wl = weather_profile(world, sea_r, m), weather_profile(world, land_r, m)
    en = divisions_at(world, enemy, d)
    air = (wl or {}).get("expected", {}).get("air_mission_efficiency", 0.0)
    strike = (ws or {}).get("expected", {}).get("naval_strike", 0.0)
    wf = max(0.2, (1 + air) * (1 + strike / 2))     # our edge is air: CAS on the beaches, naval bombers on the fleet
    sea_need = en["est"] * ratio / wf
    east = 0.0
    parts = []
    started = [w for w in land_wars if derive.day(w["expected"]) <= d]
    # the frame gives no war durations: the latest land war is the running front, earlier ones are taken as closed
    for w in started[-1:]:
        th = w["theatre"]
        offensive = 3 <= m <= 10
        if offensive:
            dem = (th.get("force") or {}).get("attack_divisions", 0)
        else:   # the front stands on the target line: its border provinces with the enemy's land beyond it
            line = set(th.get("target_line") or [])
            beyond = {s_ for s_, r in mp.states.items() if r.get("owner") in set(w["targets"]) and s_ not in line}
            a, _b = mp.border_provinces(line, beyond)
            dem = HOLD_PER_PROVINCE * len(a)
        east += dem
        parts.append({"war": w.get("focus") or w["kind"], "season": "offensive" if offensive else "winter hold",
                      "divisions": round(dem)})
    return {"date": fmt_day(d), "month": m, "enemy_divisions": en, "weather_factor_on_our_strike": round(wf, 3),
            "sea_need": round(sea_need), "concurrent": parts, "total_demand": round(sea_need + east),
            "weather_sea": ws, "weather_land": wl,
            "d": "total = enemy grown x attack ratio / weather factor + the running land war (the latest started; earlier ones taken as closed) (attack force Mar-Oct, "
                 "hold of the target line in winter: HOLD_PER_PROVINCE on its border provinces with the enemy beyond)"}


def closing(world, tag, sim, horizon_day, ally_runs=None, directives=None):
    """After the frame: every enemy still at war gets a step. S1 reachable by land: a land war. S2 not reachable:
    a sea operation step with its gates (landing capacity tech, the tree's own war focuses, sea and air control),
    dated to the first quiet window: no land war starts within 90 days, and when a land war runs, its winter
    (Nov-Feb) when that front stands. G1 every great power outside our wars and our faction is an assumption with a
    watch: its entry date from our allies' own frames when one of them goes to war with it, else open."""
    cp, mp = sim["cp"], sim["mp"]
    wars = sim["wars"]
    land_starts = sorted(derive.day(w["expected"]) for w in wars if w["theatre"].get("land") and not w["kind"].startswith("demand"))
    last = max(land_starts) if land_starts else derive.day(world.date)
    lt = landing_techs(world)
    steps, lever_rows = [], []
    assumptions = list(cp.assumptions)
    # a fall the frame assumes on the war's day is re-planned when the next war that needs the front free comes
    # and its watch is still false
    days = sorted({w["expected"] for w in sim["wars"] if not w["kind"].startswith("demand")})
    for a in assumptions:
        if a.get("kind") in ("conquest", "capitulation chain"):
            nxt = next((x for x in days if derive.day(x) > derive.day(a["expected"])), None)
            a["replan_if"] = {"watch_false_on": nxt or "the horizon",
                              "then": "re-run the route from the save: the next war's start and layout move"}
    # G1 great powers
    gp = majors(world, mp)
    mine = cp.allies() | {tag}
    for g in gp:
        if g in mine or g in cp.at_war or any(g in w["targets"] for w in wars) or not cp.exists(g):
            continue
        entry, src = None, None
        for ally, res in (ally_runs or {}).items():
            for w in res.get("wars", []):
                if g in w["targets"] or g in w.get("joiners", []):
                    entry, src = w["expected"], f"{ally}'s own frame: {w.get('focus') or w['kind']}"
                    break
            if entry:
                break
        assumptions.append({"id": f"entry_{g.lower()}", "country": g, "enters_against_us": entry or "open",
                            "source": src or "no frame of ours or our allies brings it in: open",
                            "watch": f"at_war_with:{g}", "on_entry": "re-plan holds and sea steps; J1 decides any lever (our declaration)",
                            "lever": {"action": "declare", "target": g, "when": "judgement J1 (an owner directive may set it)"},
                            "why": "G1: a hostile great power's entry is an assumption with a watch"})
    pending_entries = [a for a in assumptions if a.get("country")]
    ours = {tag} | cp.subjects.get(tag, set())
    me_states = {s for s, o in cp.owner.items() if o in ours}
    for e in sorted(cp.at_war, key=lambda e: -sum(mp.worth(s) for s, o in cp.owner.items() if o == e)):
        es = {s for s, o in cp.owner.items() if o == e}
        if not es or e in sim.get("exiled", ()):
            continue    # a government in exile: its overseas states pass at the peace with the side it fights on with
        try:
            capital = world.country(e)["capital"]["v"]
        except Exception:  # noqa: BLE001
            capital = None
        reach = set(mp.bfs(me_states, es))
        since = derive.day(cp.at_war[e])
        if capital in reach:
            d = max(last + 120, since)
            th = theatre(mp, me_states, {e}, cp.owner, {e: capital}, derive.date_of(d)[0], world, [], d)
            steps.append({"focus": None, "focus_name": "closing land war", "kind": "closing land war (S1)", "expected": fmt_day(d),
                          "condition": f"at_war_with:{e}", "types": ["annex_everything"], "expire_days": 0, "demand_first": False,
                          "targets": [e], "attacked_with": [], "joiners": [], "joiners_why": {}, "theatre": th})
            continue
        tech = next((t for t in lt), None)
        done_ids = {r.get("id") for r in sim["path"]}
        focuses = [f for f in war_focuses(world, tag, e, cp) if f not in done_ids]
        gate_day = max(since + 90, derive.day(f"{tech['year']}.1.1") if tech else since)
        fdays = sum(int((FO.tree(world, tag)["focuses"].get(f) or {}).get("days") or 35) for f in focuses)
        gate_day = max(gate_day, since + fdays)
        d = quiet_window(gate_day, land_starts)
        lever, window_choice = None, None
        for dv in directives or []:
            if dv.get("kind") == "sea_step_after_entry" and dv.get("target") in (e, "*"):
                ent = dv.get("entry")
                known = next((a for a in pending_entries if a["country"] == ent), None)
                if known and known["enters_against_us"] not in ("open", None):
                    d = max(d, quiet_window(derive.day(known["enters_against_us"]) + PREPARE_DAYS, land_starts))
                elif dv.get("lever"):
                    after = max([x for x in land_starts if x <= max(land_starts or [d])] or [d])
                    lv = quiet_window(max(gate_day, after + 30), land_starts)
                    lever = {"action": "declare", "target": ent, "expected": fmt_day(lv),
                             "condition": {"all": [f"at_war_with:{e}", {"not": f"at_war_with:{ent}"}]},
                             "why": f"directive {dv.get('id')}: the sea step against {e} waits for {ent} at war; its entry is "
                                    f"open in the frame, so our declaration opens it (the lever), in the first quiet window"}
                    d = max(d, lv + PREPARE_DAYS)
                    lever_rows.append(lever)
                d_dir = dv.get("id")
                # the directive fixes the order (after the entry); the value picks the window
                land_wars = [w for w in wars if w["theatre"].get("land") and not w["kind"].startswith("demand")]
                ls_ = landing_states(mp, cp.owner, [e])
                sea_r, land_r = crossing_regions(world, mp, ls_, me_states)
                cands = [d]
                x = d
                while derive.date_of(x)[1] in (11, 12, 1, 2):
                    x += 15
                if x != d:
                    cands.append(quiet_window_spring(x, land_starts))
                scored = [score_sea_window(world, mp, c, e, sea_r, land_r, land_wars) for c in cands]
                best = min(scored, key=lambda r: r["total_demand"])
                d = derive.day(best["date"])
                window_choice = {"candidates": scored, "chosen": best["date"], "sea_regions": sea_r, "land_regions": land_r,
                                 "rule": "the directive fixes the order; the lowest total division demand picks the window"}
        th = theatre(mp, me_states, {e}, cp.owner, {e: capital}, derive.date_of(d)[0], world, [], d)
        th["sea_targets"] = [e]
        th["sea_landing_states"] = landing_states(mp, cp.owner, [e])
        gates = [f"at_war_with:{e}"] + [f"focus_completed:{f}" for f in focuses] + \
                ([f"tech_researched:{tech['tech']}"] if tech else []) + \
                ([f"at_war_with:{lever['target']}"] if lever else []) + \
                ["naval_dominance on the crossing >= enemy x1.5 (assumption)", "air_superiority >= 0.7 over the landing region (assumption)"]
        steps.append({"focus": focuses[0] if focuses else None, "focus_name": "sea operation step", "kind": "sea operation step (S2)",
                      "expected": fmt_day(d), "condition": {"all": [g for g in gates if ":" in g and "(" not in g]}, "gates": gates,
                      "types": ["annex_everything"], "expire_days": 0, "demand_first": False, "targets": [e], "attacked_with": [],
                      "joiners": [], "joiners_why": {}, "theatre": th, "landing_techs": lt[:3], "war_focuses": focuses,
                      "lever": lever, "prepare_days": PREPARE_DAYS, "window_choice": window_choice,
                      "window_rule": "first day with no land war starting within 90 days; in winter (Nov-Feb) while a land war runs"})
    for lv in lever_rows:
        for a in assumptions:
            if a.get("country") == lv["target"]:
                a["enters_against_us"] = lv["expected"]
                a["source"] = "our lever (directive): " + lv["why"]
    return steps, assumptions, gp, lever_rows


# ---------------------------------------------------------------- D8 after
def after_goals(world, tag, owner, limit=12):
    mp = Map(world)
    mine = {s for s, o in owner.items() if o == tag}
    rows = []
    seen = set()
    for s in mine:
        for n in mp.nb(s):
            o = owner.get(n)
            if o and o != tag and o not in seen:
                seen.add(o)
    for o in seen:
        st = [s for s, x in owner.items() if x == o]
        w = sum(mp.worth(s) for s in st)
        d = max(1, divisions_of(world, o, 1939))
        rows.append({"target": o, "worth": round(w, 1), "divisions_1939": d, "worth_per_division": round(w / d, 2)})
    rows.sort(key=lambda r: -r["worth_per_division"])
    return rows[:limit]


# ---------------------------------------------------------------- D10 targets and weights
_AVAIL_NUM = [
    (r"has_army_manpower\s*=\s*\{\s*size\s*[>=]+\s*([0-9.]+)", "manpower.army", "men in the army"),
    (r"num_equipment_in_armies_k@([a-z_0-9]+)\s*[>=]+\s*([0-9.]+)", "stock.in_armies", "thousand in the field"),
    (r"num_of_military_factories\s*[>=]+\s*([0-9.]+)", "industry.mil", "military factories"),
    (r"num_of_civilian_factories\s*[>=]+\s*([0-9.]+)", "industry.civ", "civilian factories"),
    (r"num_of_naval_factories\s*[>=]+\s*([0-9.]+)", "industry.dock", "dockyards"),
    (r"num_divisions\s*[>=]+\s*([0-9.]+)", "force.divisions", "divisions"),
    (r"has_tech\s*=\s*([a-z_0-9]+)", "research.tech", "researched"),
    (r"has_war_support\s*[>=]+\s*([0-9.]+)", "politics.war_support", "war support"),
    (r"has_political_power\s*[>=]+\s*([0-9.]+)", "politics.pp", "political power"),
]


def condition_targets(world, tag, fid, expect, why):
    """Quantities a focus's `available` asks for (the game's own gate), as targets due by the focus's start."""
    b = _focus_block(world, tag, fid)
    av = get1(b, "available") if b else None
    if not isinstance(av, list):
        return []
    text = _render(av)
    out = []
    for pat, kind, unit in _AVAIL_NUM:
        for m in re.findall(pat, text):
            m = m if isinstance(m, tuple) else (m,)
            if kind == "research.tech":
                need = {"tech": m[0]}
            elif kind == "stock.in_armies":
                need = {"equipment": m[0], "amount": float(m[1]) * 1000}
            else:
                need = {"amount": float(m[0])}
            if re.search(r"\b(OR|NOT)\s*=\s*\{[^{}]*" + re.escape(m[-1]), text):
                need["note"] = "inside an OR/NOT in the gate: one alternative, or a limit"
            out.append({"id": f"t_{fid}_{kind.replace('.', '_')}", "kind": kind, "need": need, "unit": unit,
                        "by_condition": f"focus_available:{fid}", "expect": expect, "source": f"{fid} available (game file)",
                        "why": why})
    return out


def targets_and_weights(world, tag, wars, path, levers):
    """D10: what the country needs, by which condition and expected date, with weights between them. No rows:
    the slot and pool owners (executor) value every option by its contribution to the nearest unmet target, the
    plan rows only raise values as priors. Kinds: force.land (divisions by role, band), force.hold, force.navy and
    force.air (relative to the enemy where the crossing or region is fought), research.tech, stock, manpower,
    industry, politics (from the game's own gates). Weight: the war's share of the total surrender need (its
    stake), the same for every target of that war; the owner multiplies by urgency (days to expect)."""
    land = [w for w in wars if w["theatre"].get("land") and not w["kind"].startswith("demand")]
    stake = {id(w): sum(v["need_0_8"] for v in (w["theatre"].get("per_enemy") or {}).values()) for w in wars}
    tot = sum(stake.values()) or 1.0
    out = []
    for w in wars:
        th = w["theatre"]
        if w["kind"].startswith("demand"):
            continue
        wt = round(stake[id(w)] / tot, 3)
        key = (w.get("focus") or "step") + "_" + "_".join(t.lower() for t in w["targets"])
        ready = fmt_day(derive.day(w["expected"]) - PREPARE_DAYS)
        f = th.get("force") or {}
        band = [v["divisions"] for v in (th.get("per_enemy") or {}).values()]
        if th.get("land") and f.get("attack_divisions"):
            ratio = f["attack_divisions"] / max(1, th.get("enemy_divisions_est") or 1)
            out.append({"id": f"t_{key}_land", "kind": "force.land", "war": w.get("focus") or w["kind"],
                        "need": {"attack_divisions": {"est": f["attack_divisions"],
                                                      "low": round(sum(b["low"] for b in band) * ratio),
                                                      "high": round(sum(b["high"] for b in band) * ratio)},
                                 "roles": {"breakthrough": "armour and motorised for each axis (owner values by axis count)",
                                           "line": "the rest"},
                                 "army_groups": f.get("army_groups"), "armies": f.get("armies")},
                        "where": {"front_states": th.get("front_states"), "axes": [a["states"] for a in (th.get("axes") or [])[:3]]},
                        "by_condition": w["condition"] if isinstance(w["condition"], str) else "war start",
                        "expect": ready, "latest": w["expected"], "weight": wt,
                        "source": f"route theatre: {f.get('d', '')}; enemy band {[b['d'] for b in band][:1]}"})
            for h in th.get("holds") or []:
                out.append({"id": f"t_{key}_hold_{h['facing'].lower()}", "kind": "force.hold", "war": w.get("focus") or w["kind"],
                            "need": {"divisions": h["divisions"], "border_provinces": h["border_provinces"]},
                            "where": {"states": h["states"], "facing": h["facing"]}, "expect": ready, "latest": w["expected"],
                            "weight": wt, "source": "route holds: every border with an enemy or a joiner manned"})
            out.append({"id": f"t_{key}_supply", "kind": "supply.front", "war": w.get("focus") or w["kind"],
                        "need": {"divisions_supplied": f["attack_divisions"], "on": th.get("front_states")},
                        "expect": ready, "latest": w["expected"], "weight": wt,
                        "source": "the attack force must be supplied on its front (owner reads supply per state; rail and hubs by cost)"})
        if th.get("sea_targets"):
            for t in th["sea_targets"]:
                out.append({"id": f"t_{key}_navy_{t.lower()}", "kind": "force.navy", "war": w.get("focus") or w["kind"],
                            "need": {"dominance_ratio": 1.5, "against": t, "where": "the crossing to the landing states"},
                            "landing_states": th.get("sea_landing_states"), "expect": ready, "latest": w["expected"], "weight": wt,
                            "source": "gate assumption of the sea step (relative to the enemy's fleet, read live)"})
                out.append({"id": f"t_{key}_air_{t.lower()}", "kind": "force.air", "war": w.get("focus") or w["kind"],
                            "need": {"superiority": 0.7, "where": "the landing region", "roles": ["fighter", "cas"]},
                            "expect": ready, "latest": w["expected"], "weight": wt, "source": "gate assumption of the sea step"})
        for lt in (w.get("landing_techs") or [])[:1]:
            out.append({"id": f"t_{key}_tech_{lt['tech']}", "kind": "research.tech", "need": {"tech": lt["tech"]},
                        "expect": ready, "weight": wt, "source": "landing capacity for the sea step (techs with naval_invasion_division_cap)"})
        for fid in w.get("war_focuses") or []:
            out += [dict(t, weight=wt) for t in condition_targets(world, tag, fid, ready, f"gate of {fid} for {key}")]
    for x in path:
        if x.get("id"):
            out += [dict(t, weight=0.0, note="weight 0: a focus gate, the focus owner raises it when the focus is next")
                    for t in condition_targets(world, tag, x["id"], x.get("start"), "frame focus gate")]
    seen, uniq = set(), []
    for t in out:
        if t["id"] not in seen:
            seen.add(t["id"])
            uniq.append(t)
    return {"targets": uniq, "weights": {
        "rule": "value(option) = sum over unmet targets t of weight_t x urgency_t x contribution(option, t); "
                "urgency_t = 1 / max(1, days from now to t.expect / 30); a plan row naming the option adds its prior",
        "stakes": {(w.get("focus") or w["kind"]) + ":" + ",".join(w["targets"]): round(stake[id(w)] / tot, 3)
                   for w in wars if stake[id(w)]}}}


# ---------------------------------------------------------------- D11 army layout (theatres, for the allocator)
def _regions_of(mp, states):
    g = mp.graph
    if not g:
        return []
    return sorted({g["provinces"][p]["region"] for s_ in states if s_ in mp.states for p in mp.states[s_]["provinces"]
                   if g["provinces"].get(p, {}).get("region")})


def _split(seq, n):
    n = max(1, min(n, len(seq) or 1))
    k, r = divmod(len(seq), n)
    out, i = [], 0
    for j in range(n):
        m = k + (1 if j < r else 0)
        out.append(seq[i:i + m])
        i += m
    return [x for x in out if x]


def army_layout(wars, targets, mp):
    """D11: which theatres exist when, what each must break or hold, and with which force target. One entry per
    war theatre: its window (prepare -> execute -> the next theatre that takes its forces), its army groups (the
    target line split along its length, each with the axis candidates nearest its segment), the holds with their
    need, the air regions, and the target ids that size it. No armies are named: the allocator places them, these
    are its priors (the order of theatres, the objectives, the needs)."""
    tby = {}
    for t in targets:
        tby.setdefault(t.get("war"), []).append(t["id"])
    order = sorted([w for w in wars if (w["theatre"].get("land") or "sea" in w["kind"]) and not w["kind"].startswith("demand")],
                   key=lambda w: derive.day(w["expected"]))
    out = []
    for i, w in enumerate(order):
        th = w["theatre"]
        key = "_".join(t.lower() for t in w["targets"])
        f = th.get("force") or {}
        groups = max(1, int(f.get("army_groups") or 1))
        sea = "sea" in w["kind"]
        line = list(th.get("sea_landing_states") or []) if sea else list(th.get("target_line") or [])
        axes = [] if sea else list(th.get("axes") or [])
        chosen = th.get("axis_chosen")
        segs = _split(line, groups) if line else [[]]
        gl = []
        for j, seg in enumerate(segs):
            cand = sorted(axes, key=lambda a: (a["to"] not in seg, a.get("rough_share", 0)))[:2]
            if j == 0 and chosen:
                cand = [{"states": chosen["states"], "to": chosen["states"][-1], "by": chosen.get("by")}] + cand
            gl.append({"group": f"ag_{key}_{j + 1}", "target_line": seg, "axis_candidates": [a["states"] for a in cand][:3],
                       "attack_divisions": round((f.get("attack_divisions") or 0) / len(segs))})
        nxt = next((x for x in order[i + 1:] if x["theatre"].get("land") or "sea" in x["kind"]), None)
        out.append({
            "id": f"th_{key}", "war": f"war_{key}", "kind": "sea" if "sea" in w["kind"] else "land",
            "enemies": sorted(set(w["targets"]) | set(w.get("attacked_with") or [])),
            "prepare_from": fmt_day(derive.day(w["expected"]) - PREPARE_DAYS), "execute": w["expected"],
            "execute_on": w["condition"] if isinstance(w["condition"], str) else f"at_war_with:{w['targets'][0]}",
            "forces_go_to": f"th_{'_'.join(t.lower() for t in nxt['targets'])}" if nxt else None,
            "front_states": th.get("front_states") or [], "landing_states": th.get("sea_landing_states") or [],
            "groups": gl,
            "holds": [{"id": f"hold_{key}_{h['facing'].lower()}" + ("_coast" if h.get("kind") == "coast" else ""),
                       "kind": h.get("kind", "border"), "facing": [h["facing"]], "states": h["states"],
                       "need_divisions": h["divisions"], "border_provinces": h["border_provinces"],
                       **({k: h[k] for k in ("ports", "by_state", "enemy_first_wave", "enemy_caps", "d") if k in h}
                          if h.get("kind") == "coast" else {})} for h in th.get("holds") or []],
            "coast_hold_total": th.get("coast_hold_total", 0),
            "air_regions": sorted(set(_regions_of(mp, line)) | set((w.get("window_choice") or {}).get("sea_regions") or [])),
            "targets": tby.get(w.get("focus") or w["kind"], []),
            "why": f"{w['kind']} expected {w['expected']}; {len(gl)} group(s) from the force target"})
    return out


# ---------------------------------------------------------------- D7 rows
LATE_DAYS = 60   # a row counts as late this long after its expected date (the plan's `latest`; the planner is told)


def _plus(day_str, n):
    return fmt_day(derive.day(day_str) + n)


def layout_rows(rows, layout):
    """The skeleton's operation rows get the layout's group-level fields (war, group, prepare_from, air,
    on_capitulation, success, hold ids); `formations` stay to the allocator (`allocate: true`)."""
    by_enemy = {}
    for th in layout:
        for e in th["enemies"]:
            by_enemy.setdefault(e, th)
    fd = []
    for op in rows["operations"]:
        th = next((by_enemy[e] for e in op["enemies"] if e in by_enemy), None)
        if not th:
            continue
        nxt = th.get("forces_go_to")
        op.update({"war": th["war"], "group": th["groups"][0]["group"], "prepare_from": f"date >= {th['prepare_from']}",
                   "execution": "auto", "air": {"regions": th["air_regions"] or [0], "superiority": True, "cas": True},
                   "supply": {"motorization": 1, "floor": 30},
                   "on_capitulation": {"next": ("op_" + nxt[3:]) if nxt and any(o["id"] == "op_" + nxt[3:] for o in rows["operations"]) else None},
                   "success": {"capitulated_by": _plus(th["execute"], LATE_DAYS)}, "allocate": True})
        for h, lh in zip(op.get("holds") or [], th["holds"]):
            h["id"] = lh["id"]
        fd.append({"id": th["war"], "enemies": th["enemies"], "start": th["execute"], "kind": "offensive",
                   "axes": len(th["groups"])})
    rows["force_design_wars"] = fd
    return rows


def joiners_ok(war, target):
    """The countries a declaration on target accepts into the war: the route's own D4 joiners of that war (the
    target's faction, guarantors, protectors, overlord and the bloc that follows them, from the game files for any
    country) and the war's other targets, declared on with it. The executor's widening rule refuses a declaration
    that would bring in a country outside this list, and the borders with all of them are the ones it holds."""
    return sorted((set(war.get("joiners") or []) | set(war.get("targets") or [])) - {target})


def _execute_on(enemies):
    return f"at_war_with:{enemies[0]}" if len(enemies) == 1 else {"any": [f"at_war_with:{e}" for e in enemies]}


def plan_rows(tag, wars):
    """Rows in the plan format's dated-row fields: `expect` (the computed date, a prior, never a gate), `latest`, `prior_source`
    on diplomacy, operations, invasions and goals; `assumes` (predicates) on goals and operations. Only rows whose
    order cannot be valued locally (declarations, operations, landings, goals); no economy/research rows."""
    dip, ops, inv, goals, expect = [], [], [], [], []
    for i, w in enumerate(wars):
        th = w["theatre"]
        src = f"route {w['kind']} via {w.get('focus') or 'closing step'} (computed from the game files)"
        joined = [f"at_war_with:{j}" for j in w.get("joiners", []) if j not in w["targets"]]
        gates = [g for g in (w.get("gates") or []) if ":" in g and "(" not in g]
        start_goal = not w["focus"] and w.get("focus_name") == START_WARGOAL
        for t in (w["targets"] if (w["focus"] or start_goal) and w["kind"].startswith("war") and "declared on us" not in w["kind"] else []):
            when = {"all": ([w["condition"]] if w["focus"] else []) + [f"wargoal_against:{t}", {"not": f"at_war_with:{t}"}]}
            dip.append({"id": f"dip_declare_{t.lower()}", "action": "declare", "target": t, "when": when,
                        "joiners_ok": joiners_ok(w, t),
                        "expect": w["expected"], "latest": _plus(w["expected"], LATE_DAYS), "prior_source": src,
                        "why": f"route D5: war goal from {w['focus']} ({'demand first, war if refused' if w['demand_first'] else 'war'}); "
                               f"expected {w['expected']}; joiners {', '.join(w['joiners']) or 'none'}"})
            expect.append({"row": f"dip_declare_{t.lower()}", "expect": w["expected"], "condition": when,
                           "latest": f"war goal expiry {int(w['expire_days'])} days" if w["expire_days"] else "no expiry"})
        for t in th.get("sea_targets") or []:
            inv.append({"id": f"inv_{t.lower()}", "target_states": th.get("sea_landing_states", []),
                        "when": {"all": [f"at_war_with:{t}"] + [g for g in gates if not g.startswith("at_war_with:" + t)]},
                        "expect": w["expected"], "latest": _plus(w["expected"], LATE_DAYS), "prior_source": src,
                        "_note": "landing states derived (ports by worth); route, air and sea gates: J2"})
        if th.get("land"):
            ax = th.get("axes") or []
            if w["kind"].startswith("demand"):
                goals.append({"id": f"g_{'_'.join(t.lower() for t in w['targets'])}", "aim": f"{w['focus_name']}: demand met",
                              "done": f"focus_completed:{w['focus']}", "by": w["expected"], "source": "computed",
                              "expect": w["expected"], "latest": _plus(w["expected"], LATE_DAYS), "prior_source": src,
                              "assumes": [{"not": f"at_war_with:{t}"} for t in w["targets"]],
                              "why": f"route D5: {w['kind']}"})
                continue
            ops.append({"id": f"op_{'_'.join(t.lower() for t in w['targets'])}", "enemies": sorted(set(w["targets"]) | set(w["attacked_with"])),
                        # its own enemies' war, any of them (AU9 F1: an op on at_war_with of one third country went
                        # free the day that country capitulated while its other enemies fought on)
                        "execute_on": _execute_on(list(w["targets"]) + [e for e in w["attacked_with"] if e not in w["targets"]]),
                        "front": {"own_states": th["front_states"]},
                        "offensive": {"axis": ax[0]["states"] if ax else [], "target_line": th.get("target_line", [])},
                        "holds": [{"facing": [h["facing"]], "states": h["states"], "min_per_province": HOLD_PER_PROVINCE}
                                  for h in th["holds"]],
                        "expect": w["expected"], "latest": _plus(w["expected"], LATE_DAYS // 2), "prior_source": src,
                        "assumes": joined,
                        "_force": th["force"], "_axes_candidates": ax, "_assumptions": {
                            "enemy_divisions": th["enemy_divisions_est"], "joiners": w["joiners"],
                            "surrender_need": th["surrender"], "border_provinces": th["own_border_provinces"]}})
        goals.append({"id": f"g_{'_'.join(t.lower() for t in w['targets'])}", "aim": f"{', '.join(w['targets'])} capitulate",
                      "done": {"all": [f"capitulated:{t}" for t in w["targets"]]} if len(w["targets"]) > 1 else f"capitulated:{w['targets'][0]}",
                      "by": w["expected"], "source": "computed", "expect": w["expected"], "prior_source": src + "; the war's start "
                      "(the capitulation date is the combat model's, not derived here)", "assumes": joined,
                      "why": f"route D5: {w['kind']}; the expected date is the war's start"})
    return {"diplomacy": dip, "operations": ops, "invasions": inv, "goals": goals, "_route_expect": expect}


# ---------------------------------------------------------------- judgement hooks (model calls, validated)
JUDGEMENTS = {
    "J1_goals": {"in": "frame wars, after-goals, owner rules, knowledge claims", "out": {
        "keep": "list of war focus ids", "add": "list of {target, after, reason}", "drop": "list of {focus, reason}"}},
    "J2_axes": {"in": "axis candidates per war with rough share, enemy forts, rail", "out": {
        "war": "focus id", "axis": "index into candidates", "reason": "str"}},
    "J3_contingencies": {"in": "per war: joiners, assumptions", "out": {
        "war": "focus id", "contingencies": "list of {when, revise, reason}"}},
}


def judge_default(wars, after):
    """Offline/no-model defaults: keep the frame's wars, the cheapest axis, the derived contingencies."""
    return {"J1_goals": {"keep": [w["focus"] for w in wars], "add": [], "drop": [],
                         "source": "default (no model): the frame's order"},
            "J2_axes": [{"war": w["focus"], "axis": 0, "reason": "default: least rough candidate first"} for w in wars],
            "J3_contingencies": [{"war": w["focus"], "contingencies": [
                {"when": f"{w['condition']} not by +60 days of {w['expected']}", "revise": "quick", "reason": "the gate slipped"}]}
                for w in wars]}


def run(game_dir, tag, date="1936.1.1", mods=(), frame="historical", horizon="1946.1.1", knowledge_paths=(), mode="FAIR",
        allies_depth=1, light=False, directives=None, judge_mode="offline", judge_dir=None, dlcs=None):
    from hoi4facts.content import installed_dlcs
    if dlcs is None:
        dlcs = installed_dlcs(game_dir)      # the DLCs the game is played with decide has_dlc branches
    world = World(Game(game_dir, list(mods)), tag, date, list(dlcs), "fair")
    order, src, hints = frame_path(world, tag, frame)
    source = f"ai_strategy_plans {src}" if order else "none: focus tree by value (no frame file)"
    if not order:
        tree = FO.tree(world, tag)["focuses"]
        order = sorted(tree, key=lambda f: (tree[f].get("y") or 0, tree[f].get("x") or 0))
    start = derive.day(date)
    major_runs, external = {}, []
    if allies_depth > 0:
        # every great power's own frame (light): wars it declares on us, and wars we may be called to
        mp0 = Map(world)
        for m in majors(world, mp0):
            if m == tag:
                continue
            try:
                major_runs[m] = run(game_dir, m, date, mods, frame, horizon, (), mode, 0, light=True, dlcs=dlcs)
            except Exception as e:  # noqa: BLE001
                major_runs[m] = {"wars": [], "error": str(e)[:200]}
            for w in major_runs[m].get("wars", []):
                if w["kind"].startswith("demand") or "sea" in w["kind"]:
                    continue
                d = derive.day(w["expected"])
                if tag in w["targets"]:
                    external.append({"focus": None, "focus_name": f"{m}'s {w.get('focus') or w['kind']}", "target": m,
                                     "day": d, "type": "defence", "expire": 0, "declared_by": m, "via": [],
                                     "external": "defence", "why": f"{m}'s own frame: {w.get('focus')} on {w['targets']}"})
                else:
                    # the war as a world event: its partition changes the map we plan on (when we take no part)
                    moved = {}
                    for t, pt in (w.get("partition") or {}).items():
                        for st in pt.get("to_us") or []:
                            moved[int(st)] = m
                        for o, sts in (pt.get("to_others") or {}).items():
                            for st in sts:
                                moved[int(st)] = o
                    if moved:
                        external.append({"focus": None, "focus_name": f"{m}'s {w.get('focus') or w['kind']}",
                                         "target": w["targets"][0], "targets_all": w["targets"], "day": d, "type": "world",
                                         "expire": 0, "declared_by": m, "via": [], "external": "world", "leader": m,
                                         "moved": moved, "why": f"{m}'s own frame: {w.get('focus')} on {w['targets']}"})
                    for t in w["targets"]:
                        external.append({"focus": None, "focus_name": f"{m}'s {w.get('focus') or w['kind']}", "target": t,
                                         "day": d + 1, "type": "call", "expire": 0, "declared_by": tag, "via": [],
                                         "external": "call", "leader": m,
                                         "why": f"{m}'s own frame: {w.get('focus')} on {w['targets']}"})
    sim = simulate(world, tag, order, hints, start, derive.day(horizon), None, external)
    # dated directives: a war on a target at a date (a prior with a latest date). The focus that opens that war
    # gets a hint so it finishes before the date, and the declaration waits for it; then the frame is re-run.
    dated, dated_notes = {}, []
    for dv in directives or []:
        if dv.get("kind") != "war_date":
            continue
        w0 = next((w for w in sim["wars"] if dv["target"] in w["targets"] and w.get("focus")), None)
        if not w0:
            dated_notes.append({"directive": dv.get("id"), "note": f"no war on {dv['target']} in the frame to date"})
            continue
        dated[dv["target"]] = derive.day(dv["expect"])
        # the focus finishes ahead of the date by the lint's gate slack (a live focus path runs behind its
        # dates: hoi4facts.lint_war_shape GATE_SLACK + GATE_SLACK_PER_YEAR per year from the start)
        from hoi4facts.lint_war_shape import GATE_SLACK, GATE_SLACK_PER_YEAR
        slack = int(GATE_SLACK + GATE_SLACK_PER_YEAR * max(0, derive.day(dv["expect"]) - start) / 365.0)
        hints = dict(hints, **{w0["focus"]: fmt_day(derive.day(dv["expect"]) - slack)})
        hints["_weak"] = [x for x in hints.get("_weak", []) if x != w0["focus"]]
        hints["_reserve"] = sorted(set(hints.get("_reserve", [])) | {w0["focus"]})
        dated_notes.append({"directive": dv.get("id"), "focus": w0["focus"], "was": w0["expected"], "set": dv["expect"],
                            "latest": dv.get("latest")})
    if dated:
        sim = simulate(world, tag, order, hints, start, derive.day(horizon), dated, external)
        for n in dated_notes:
            w1 = next((w for w in sim["wars"] if w.get("focus") == n.get("focus")), None)
            n["now"] = w1["expected"] if w1 else None
    sim["dated"] = dated_notes
    ally_runs = {a: r for a, r in major_runs.items() if a in sim["cp"].allies()}
    directives = list(directives or [])
    steps, assumptions, gp, levers = closing(world, tag, sim, derive.day(horizon), ally_runs, directives)
    judged = {}
    if not light:
        # J1: the goals and the levers. A lever the owner did not direct is the model's call; offline, none.
        from strategist import judge as JG
        open_entries = [a for a in assumptions if a.get("country") and a.get("enters_against_us") == "open"]
        payload = {"tag": tag, "mode": mode, "open_entries": open_entries, "directives": directives,
                   "wars": [{"focus": w.get("focus"), "kind": w["kind"], "expected": w["expected"], "targets": w["targets"],
                             "gates": w.get("gates")} for w in sim["wars"] + steps]}
        default = {"keep": [w["focus"] for w in sim["wars"] if w.get("focus")], "drop": [], "add": [], "levers": []}
        judged["J1_goals"] = JG.judge("J1_goals", payload, default, judge_mode, judge_dir)
        directed = {(d.get("entry"), d.get("target")) for d in directives}
        extra = [{"id": f"j1_lever_{lv['target'].lower()}", "kind": "sea_step_after_entry", "entry": lv["target"],
                  "target": lv["after_war"], "lever": True, "source": "J1 (model)", "why": lv.get("reason", "")}
                 for lv in judged["J1_goals"]["answer"].get("levers", []) if (lv["target"], lv["after_war"]) not in directed]
        if extra:
            directives += extra
            steps, assumptions, gp, levers = closing(world, tag, sim, derive.day(horizon), ally_runs, directives)
    wars = sim["wars"] + steps
    owner = sim["cp"].owner
    notes = sim["cp"].notes
    if light:
        return {"tag": tag, "wars": [dict({k: w[k] for k in ("focus", "kind", "expected", "targets", "joiners")},
                                          partition=w.get("partition") or {}) for w in wars]}
    after = after_goals(world, tag, owner)
    dwars = decision_wars(world, tag)
    rows = plan_rows(tag, wars)
    tw = targets_and_weights(world, tag, wars, sim["path"], levers)
    research = {"claims": [], "source": "offline", "note": "no web research offline"}
    if not light:
        from strategist import judge as JG
        # J2: the axis each land war's main body drives on, among the computed candidates (default: the first,
        # the least rough). The model sees the candidates with their roughness, the target line and the force.
        land = [w for w in wars if w["theatre"].get("land") and w["theatre"].get("axes") and not w["kind"].startswith("demand")]
        p2 = {"tag": tag, "wars": [{"focus": w.get("focus") or w["kind"], "targets": w["targets"], "expected": w["expected"],
                                    "axis_candidates": [{"index": i, **a} for i, a in enumerate(w["theatre"]["axes"][:4])],
                                    "target_line": w["theatre"].get("target_line"), "force": w["theatre"].get("force"),
                                    "per_enemy": w["theatre"].get("per_enemy")} for w in land]}
        d2 = {"axes": [{"war": w.get("focus") or w["kind"], "axis": 0, "reason": "default: least rough candidate"} for w in land]}
        judged["J2_axes"] = JG.judge("J2_axes", p2, d2, judge_mode, judge_dir)
        pick = {a["war"]: a for a in judged["J2_axes"]["answer"]["axes"]}
        for w in land:
            a = pick.get(w.get("focus") or w["kind"])
            if not a:
                continue
            ax = w["theatre"]["axes"][a["axis"]]
            w["theatre"]["axis_chosen"] = {"index": a["axis"], "states": ax["states"], "why": a.get("reason"),
                                           "by": judged["J2_axes"]["source"]}
            for op in rows["operations"]:
                if set(op["enemies"]) & set(w["targets"]):
                    if op["offensive"].get("axis") != ax["states"]:
                        op["offensive"]["axis"] = ax["states"]
                        op["prior_source"] = op.get("prior_source", "") + f"; axis by J2 ({judged['J2_axes']['source']}): {a.get('reason', '')[:120]}"
        # J3: contingencies per war (when a gate slips or an assumption breaks, what to revise)
        p3 = {"tag": tag, "wars": [{"focus": w.get("focus") or w["kind"], "expected": w["expected"], "condition": w["condition"],
                                    "joiners": w["joiners"], "gates": w.get("gates")} for w in wars],
              "assumptions": [{k: a.get(k) for k in ("id", "country", "enters_against_us", "watch", "expected")} for a in assumptions]}
        judged["J3_contingencies"] = JG.judge("J3_contingencies", p3, {"contingencies": judge_default(wars, after)["J3_contingencies"]
                                              and [c for x in judge_default(wars, after)["J3_contingencies"]
                                                   for c in [dict(c0, war=x["war"]) for c0 in x["contingencies"]]]},
                                              judge_mode, judge_dir)
        # web research, one question per sea step (the least-known operations); claims stay unverified
        seas = [w for w in wars if "sea" in w["kind"]][:1]
        if seas:
            q = (f"Hearts of Iron IV, game version {world.game.version() if hasattr(world.game, 'version') else 'current'}: "
                 f"how do players prepare and execute a naval invasion of {', '.join(seas[0]['targets'])} as {tag} "
                 f"(dominance, air, landing techs, divisions, timing)? Cite sources.")
            research = JG.research(q, {"gates": seas[0].get("gates")}, judge_mode, judge_dir)
    for lv in levers:
        rows["diplomacy"].append({"id": f"dip_declare_{lv['target'].lower()}", "action": "declare", "target": lv["target"],
                                  "when": lv["condition"], "expect": lv["expected"], "latest": _plus(lv["expected"], LATE_DAYS),
                                  "prior_source": "route lever (directive or J1)",
                                  "why": f"route lever, expected {lv['expected']}: {lv['why']}"})
        rows["_route_expect"].append({"row": f"dip_declare_{lv['target'].lower()}", "expect": lv["expected"],
                                      "condition": lv["condition"], "latest": "the sea step's window"})
    layout = army_layout(wars, tw["targets"], sim["mp"])
    done0 = set(world.country(tag)["techs"])
    for th in layout:
        if th.get("landing_states"):
            th["waves"] = invasion_waves(world, tag, th, sim["mp"], done0, start)
    rows = layout_rows(rows, layout)
    rows["_research_needs"] = [dict(r, theatre=th["id"]) for th in layout for r in (th.get("waves") or {}).get("caps", {}).get("research", [])
                              if r.get("fits")]
    res = {"tag": tag, "date": date, "frame": frame, "frame_source": source, "path": sim["path"], "blocked": sim["blocked"],
           "wars": wars, "factions": sim["factions"], "assumptions": assumptions, "great_powers": gp, "levers": levers,
           "targets": tw["targets"], "weights": tw["weights"], "layout": layout,
           "directives": directives or [], "dated": sim.get("dated", []),
           "done_at_start": sorted(f["v"] for f in world.country(tag)["completed_focuses"]),
           "allies_frames": {a: r.get("wars", []) for a, r in ally_runs.items()},
           "major_frames": {a: {"wars": [(w["expected"], w["targets"], w.get("focus")) for w in r.get("wars", [])],
                                "error": r.get("error")} for a, r in major_runs.items()},
           "external_wars": [{k: x[k] for k in ("external", "target", "focus_name", "day")} for x in external],
           "decision_wars": dwars, "notes": notes, "after": after, "rows": rows, "judgement": dict(judge_default(wars, after), **{k: v for k, v in judged.items()}),
           "research": research}
    from strategist import knowledge as KN
    kn = KN.attach(res, list(knowledge_paths) or KN.default_paths(), mode=mode)
    res["sources"] = {"game_files": True, "knowledge": kn, "store": False, "web": False, "judgement": judge_mode,
                      "d": "built from the game files" + (" and the claim registers" if kn.get("knowledge") else "")
                           + ("; J1 by the model (validated)" if judge_mode == "model" else "; judgements offline (defaults)")}
    return res


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("--tag", required=True)
    ap.add_argument("--date", default="1936.1.1")
    ap.add_argument("--game", default=os.environ.get("HOI4_GAME_DIR"))
    ap.add_argument("--mod", action="append", default=[])
    ap.add_argument("--frame", default="historical")
    ap.add_argument("--horizon", default="1946.1.1")
    ap.add_argument("--knowledge", action="append", default=[],
                    help="a claims-shaped JSONL (register, intake, post-mortem knowledge lines); repeatable")
    ap.add_argument("--mode", default="FAIR")
    ap.add_argument("--directives", help="JSON list of directives (owner or judgement), e.g. sea_step_after_entry")
    ap.add_argument("--judge", choices=("offline", "model"), default="offline",
                    help="model: J1-J3 through the logged-in agent CLI (never an API key), validated, default on failure")
    ap.add_argument("--judge-dir", help="where judgement prompts and answers are kept (default a temp folder)")
    ap.add_argument("--dlc", action="append", default=None,
                    help="DLC display names to plan with (default: those installed with the game; 'none' for none)")
    ap.add_argument("--out")
    a = ap.parse_args(argv)
    dirs = json.load(open(a.directives)) if a.directives else []
    res = run(a.game, a.tag, a.date, a.mod, a.frame, a.horizon, a.knowledge, a.mode, directives=dirs,
              judge_mode=a.judge, judge_dir=a.judge_dir,
              dlcs=None if a.dlc is None else [d for d in a.dlc if d.lower() != "none"])
    text = json.dumps(res, ensure_ascii=False, indent=1, default=lambda o: sorted(o) if isinstance(o, set) else str(o))
    if a.out:
        os.makedirs(a.out, exist_ok=True)
        with open(os.path.join(a.out, f"route-{a.tag}.json"), "w") as fh:
            fh.write(text)
    else:
        print(text)


if __name__ == "__main__":
    main()
