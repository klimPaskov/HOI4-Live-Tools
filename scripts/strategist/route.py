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
Sources besides the files, each optional and degrading cleanly: seat N's claims register (--knowledge), the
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
                    best = (order, world.rel(path) if hasattr(world, "rel") else path, path, score)
    if not best:
        return [], None, {}
    return best[0], best[1], frame_hints(best[2], best[0])


MONTHS = {m: i + 1 for i, m in enumerate(("JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"))}


def frame_hints(path, order):
    """{focus: 'YYYY.M.1'} from the frame file's own comments ("#70 MAR 38", "in 42"): the month the game's
    designers give for the historical completion. A prior only; absent hints leave the focus unconstrained."""
    out = {}
    ids = set(order)
    try:
        lines = open(path, encoding="utf-8-sig", errors="replace").read().splitlines()
    except OSError:
        return out
    for ln in lines:
        m = re.match(r"\s*([A-Za-z0-9_]+)\s*#(.*)", ln)
        if not m or m.group(1) not in ids:
            continue
        c = m.group(2).upper()
        mm = re.findall(r"\b(JAN|FEB|MAR|APR|MAY|JUN|JUL|AUG|SEP|OCT|NOV|DEC)\b[^0-9]{0,8}?(\d{2})\b", c)
        if mm:
            mon, yy = mm[0][0], mm[0][1]
            # "SEP/OCT 38": take the later month of a range
            rng = re.findall(r"(JAN|FEB|MAR|APR|MAY|JUN|JUL|AUG|SEP|OCT|NOV|DEC)/(JAN|FEB|MAR|APR|MAY|JUN|JUL|AUG|SEP|OCT|NOV|DEC)", c)
            if rng:
                mon = rng[0][1]
            out[m.group(1)] = f"19{yy}.{MONTHS[mon]}.1"
            continue
        y = re.findall(r"\bIN (\d{2})\b", c)
        if y:
            out[m.group(1)] = f"19{y[0]}.1.1"
    return out


def _render(block):
    out = []
    for k, v in block:
        if isinstance(v, list):
            out.append(f"{k} = {{ {_render(v)} }}")
        else:
            out.append(f"{k} = {v}" if k else str(v))
    return " ".join(out)


# ---------------------------------------------------------------- D2 path
def schedule(world, tag, order, start, limit_day=None, hints=None):
    """The frame's order run as the game's AI runs it: each time the slot is free, the first focus of the list
    whose prerequisites are done (exclusives skipped); a hinted focus does not end before its historical month
    (it waits while later items run); when nothing in the list is open, the first missing prerequisite of the
    earliest open item. [{id, name, start, end, end_day, days, hint}] one at a time from `start` (day number)."""
    tree = FO.tree(world, tag)["focuses"]
    hints = hints or {}
    done = {f["v"] for f in world.country(tag)["completed_focuses"]}
    taken, rows, day = set(), [], start
    skipped = set()
    have = lambda: taken | done  # noqa: E731

    def open_(fid):
        r = tree.get(fid)
        if r is None or fid in have():
            return False
        if set(r.get("exclusive") or []) & have():
            skipped.add(fid)
            return False
        return all(set(g) & have() for g in r.get("prereq") or [])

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
            for x in g:
                if open_(x):
                    return x
                y = missing(x, depth + 1)
                if y:
                    return y
        return None

    order = [f for f in order if f in tree]
    guard = 0
    while guard < 400 and (not limit_day or day <= limit_day):
        guard += 1
        due_now = [f for f in order if f in hints and open_(f) and ready(f)
                   and day + int(tree[f].get("days") or 70) >= derive.day(hints[f]) - 14]
        pick = due_now[0] if due_now else next((f for f in order if open_(f) and ready(f)), None)
        if pick is None:
            pick = next((m for m in (missing(f) for f in order if f not in have()) if m and ready(m)), None)
        if pick is None:
            waiting = [f for f in order if open_(f)]
            if not waiting:
                break
            # every open item waits for its month: the slot runs the open item due first
            pick = min(waiting, key=lambda f: derive.day(hints[f]) if f in hints else 0)
            due = derive.day(hints[pick]) - int(tree[pick].get("days") or 70) if pick in hints else day
            if due > day:
                rows.append({"id": None, "idle_until": fmt_day(due), "days": due - day,
                             "note": "the frame has nothing open before its next historical month: the chooser fills it"})
                day = due
        d = int(tree[pick].get("days") or 70)
        rows.append({"id": pick, "name": tree[pick].get("name"), "start": fmt_day(day), "end": fmt_day(day + d),
                     "end_day": day + d, "days": d, "hint": hints.get(pick)})
        taken.add(pick)
        day += d
    return rows, sorted(skipped - taken)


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
    """Who fights beside the targets: their factions, their guarantors, the AI's protectors of them (R-J1), and the
    countries whose AI prepares war on us when a protector joins (R-J2: the bloc against us). A prior."""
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
                out.add(x); why.setdefault(x, "AI prepares war on us and its bloc joins (R-J2)")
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
        """Order states into a chain of neighbours as far as possible (greedy from an end)."""
        left = set(states)
        if not left:
            return []
        ends = sorted(left, key=lambda s: len(self.nb(s) & left))
        out = [ends[0]]
        left.discard(ends[0])
        while left:
            nxt = [n for n in self.nb(out[-1]) if n in left]
            if not nxt:
                nxt = sorted(left, key=lambda s: -len(self.nb(s) & set(out)))[:1]
            n = sorted(nxt, key=lambda s: len(self.nb(s) & left))[0]
            out.append(n)
            left.discard(n)
        return out


def divisions_of(world, tag, year):
    """Divisions of `tag` from its history OOB of the nearest year at or before `year` (1936 or 1939 files)."""
    best = None
    for y in (1939, 1936):
        if y <= year:
            p = world.game.file(f"history/units/{tag}_{y}.txt")
            if p:
                best = p
                break
    if not best:
        try:
            return len(world.oob(tag)["divisions"])
        except Exception:  # noqa: BLE001
            return 0
    n = 0
    with open(best, encoding="utf-8-sig", errors="replace") as fh:
        n = len(re.findall(r"^\s*division\s*=\s*\{", fh.read(), re.M))
    return n


def theatre(mp, me_states, enemy_tags, owner, capital_of, war_year, world, other_hostile):
    """One war's theatre on its day."""
    enemy = {s for s, o in owner.items() if o in enemy_tags}
    front = {s for s in me_states if mp.nb(s) & enemy}
    a, b = mp.border_provinces(me_states, enemy)
    cores = {s for s in enemy if set(mp.states[s]["cores"]) & set(enemy_tags)}
    worth = round(sum(mp.worth(s) for s in cores), 1)
    need = round(0.8 * worth, 1)
    divs = sum(divisions_of(world, t, war_year) for t in enemy_tags)
    out = {"enemies": sorted(enemy_tags), "enemy_states": len(enemy), "land": bool(front),
           "own_border_provinces": len(a), "enemy_border_provinces": len(b), "front_states": sorted(front),
           "enemy_divisions_est": divs, "surrender": {"core_worth": worth, "need_0_8": need,
                                                     "d": "core province worth: 0.1 a province + VP; x0.8"}}
    if front:
        caps = [capital_of.get(t) for t in enemy_tags if capital_of.get(t) in enemy]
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
        for d in sorted(set(dist.values())):
            acc += sum(mp.worth(s) for s, x in dist.items() if x == d and s in cores)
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
    out["holds"] = holds
    if not front:
        ports = sorted((s for s in enemy if mp.states[s]["buildings"].get("naval_base") or
                        any("naval_base" in str(v) for v in mp.states[s].get("province_buildings", {}).values())),
                       key=lambda s: -mp.worth(s))
        out["overseas"] = {"landing_states": ports[:5], "d": "no land border on the war day: a sea landing or a "
                           "land route through allies (judgement J2)"}
    return out


# ---------------------------------------------------------------- D5 calendar
def calendar(world, tag, sched, horizon_day):
    """Wars in path order with the conquests carried forward. Rules (each a prior the judgement may change):
    R-C1 a war goal whose chain can hand land over by demand is assumed accepted in the frame (no joiners);
         a contingency covers the refusal.
    R-C2 annex_everything / puppet goals take the target's land; take_state goals take the states that are our
         cores or claims (else all of the target's states that border us).
    R-C3 an enemy already at war (a joiner of an earlier war) is attacked by the first later war whose theatre
         borders it, else held.
    R-C4 a war goal on a likely ally (both sides' AI alliance intent) is skipped in the frame.
    R-C5 enemies still at war when the calendar ends are closing wars: by land if a border exists, else by sea."""
    mp = Map(world)
    owner = {s_: r["owner"] for s_, r in mp.states.items()}
    capital_of = {}
    notes = []
    wars, at_war = [], {}
    allies = set(likely_allies(world, tag))

    def cap(t):
        if t not in capital_of:
            try:
                capital_of[t] = world.country(t)["capital"]["v"]
            except Exception:  # noqa: BLE001
                capital_of[t] = None
        return capital_of[t]

    def conquer(targets, types):
        for s_, o in list(owner.items()):
            if o not in targets:
                continue
            whole = any(t and ("annex" in t or "puppet" in t or "topple" in t) for t in types)
            r = mp.states[s_]
            if whole or tag in r.get("cores", []) or tag in r.get("claims", []):
                owner[s_] = tag

    def war_row(day, focus, name, targets, types, expire, demand, join, why_join, kind):
        me_states = {s_ for s_, o in owner.items() if o == tag}
        year = int(fmt_day(day).split(".")[0])
        for t in targets:
            cap(t)
        theirs = {s_ for s_, o in owner.items() if o in set(targets)}
        pool0 = {s_ for s_, o in owner.items() if o in set(targets)}
        reach0 = set(mp.bfs(me_states, pool0))
        land_targets = [t for t in targets if cap(t) in reach0]
        # R-C3: enemies at war whose capital our armies reach over land through this theatre fight on its front
        pool = {s_ for s_, o in owner.items() if o in set(targets) | set(at_war)}
        reach = set(mp.bfs(me_states, pool))
        joined_here = sorted(e for e in at_war if e not in targets and cap(e) in reach
                             and any(mp.nb(x) & theirs for x in {s_ for s_, o in owner.items() if o == e}))
        front_enemies = set(land_targets) | set(joined_here)
        hostile_others = sorted((set(join) | set(at_war)) - front_enemies - set(targets))
        th = theatre(mp, me_states, front_enemies or set(targets), owner, capital_of, year, world, hostile_others)
        th["sea_targets"] = sorted(set(targets) - set(land_targets))
        if th["sea_targets"]:
            sea = {s_ for s_, o in owner.items() if o in set(th["sea_targets"])}
            ports = sorted((s_ for s_ in sea if mp.states[s_]["buildings"].get("naval_base") or any(
                "naval_base" in json.dumps(v) for v in mp.states[s_].get("province_buildings", {}).values())),
                key=lambda s_: -mp.worth(s_))
            th["sea_landing_states"] = ports[:5] or sorted(sea, key=lambda s_: -mp.worth(s_))[:3]
        return {"focus": focus, "focus_name": name, "kind": kind, "expected": fmt_day(day),
                "condition": f"focus_completed:{focus}" if focus else "war running", "types": types,
                "expire_days": expire, "demand_first": demand, "targets": targets, "attacked_with": joined_here,
                "joiners": join, "joiners_why": why_join, "theatre": th}

    for row in sched:
        if not row.get("id"):
            continue
        day = row["end_day"]
        if day > horizon_day:
            break
        blk = _focus_block(world, tag, row["id"])
        if not blk:
            continue
        rew = get1(blk, "completion_reward")
        gs = war_goals(world, tag, rew)
        if not gs:
            continue
        targets = sorted({t for g in gs for t in g["targets"] if t not in ("?", tag) and TAG_RE.match(t)})
        targets = [t for t in targets if any(o == t for o in owner.values())]
        if not targets:
            notes.append({"focus": row["id"], "note": "war goal on a dynamic or vanished target: none this frame"})
            continue
        cond_t = {t for g in gs if g.get("if_not_allied") for t in g["targets"]}
        skip = [t for t in targets if t in allies and t in cond_t]
        if skip:
            notes.append({"focus": row["id"], "note": f"R-C4: war goal on likely allies {skip} skipped in the frame"})
            targets = [t for t in targets if t not in allies]
            if not targets:
                continue
        already = [t for t in targets if t in at_war]
        targets = [t for t in targets if t not in at_war]
        if already:
            notes.append({"focus": row["id"], "note": f"targets {already} are already at war with us: the focus is bypassed for them"})
        if not targets:
            continue
        types = sorted({g["type"] for g in gs if g["type"]})
        expire = max((g["expire_days"] or 0) for g in gs)
        outcome = demand_outcome(world, tag, rew, set(targets)) or demand_outcome(world, tag, get1(blk, "select_effect"), set(targets))
        demand = demand_first(world, rew) and outcome != "refused"
        if demand:
            wars.append(war_row(day, row["id"], row["name"], targets, types, expire, True, [], {},
                                "demand decided by a third party (conference), assumed accepted in the frame (R-C1)"
                                if outcome == "third_party" else "demand (assumed accepted in the frame, R-C1)"))
            conquer(set(targets), types)
            continue
        join, why = joiners(world, targets, tag)
        join = [j for j in join if any(o == j for o in owner.values())]
        wars.append(war_row(day, row["id"], row["name"], targets, types, expire, outcome == "refused", join,
                            {k: why[k] for k in join}, "war (the demand is refused by the target's AI)" if outcome == "refused" else "war"))
        conquer(set(targets) | set(wars[-1]["attacked_with"]), types + ["annex_everything"])
        for e in wars[-1]["attacked_with"]:
            at_war.pop(e, None)
        for j in join:
            at_war.setdefault(j, fmt_day(day))
        for t in targets:
            at_war.pop(t, None)
    # R-C5 closing wars
    last = derive.day(wars[-1]["expected"]) + 120 if wars else derive.day(world.date)
    for e in sorted(at_war, key=lambda e: -sum(mp.worth(s_) for s_, o in owner.items() if o == e)):
        if not any(o == e for o in owner.values()):
            continue
        wars.append(war_row(last, None, "closing war", [e], ["annex_everything"], 0, False, [], {}, "closing war (R-C5)"))
    return wars, owner, notes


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


# ---------------------------------------------------------------- D7 rows
def plan_rows(tag, wars):
    dip, ops, inv, goals, expect = [], [], [], [], []
    for i, w in enumerate(wars):
        th = w["theatre"]
        for t in (w["targets"] if w["focus"] and not w["kind"].startswith("demand") else []):
            when = {"all": [w["condition"], f"wargoal_against:{t}", {"not": f"at_war_with:{t}"}]}
            dip.append({"id": f"dip_declare_{t.lower()}", "action": "declare", "target": t, "when": when,
                        "why": f"route D5: war goal from {w['focus']} ({'demand first, war if refused' if w['demand_first'] else 'war'}); "
                               f"expected {w['expected']}; joiners {', '.join(w['joiners']) or 'none'}"})
            expect.append({"row": f"dip_declare_{t.lower()}", "expect": w["expected"], "condition": when,
                           "latest": f"war goal expiry {int(w['expire_days'])} days" if w["expire_days"] else "no expiry"})
        for t in th.get("sea_targets") or []:
            inv.append({"id": f"inv_{t.lower()}", "target_states": th.get("sea_landing_states", []),
                        "when": {"all": [f"at_war_with:{t}"]}, "_note": "landing states derived (ports by worth); route, air and sea gates: J2"})
        if th.get("land"):
            ax = th.get("axes") or []
            if w["kind"].startswith("demand"):
                goals.append({"id": f"g_{'_'.join(t.lower() for t in w['targets'])}", "aim": f"{w['focus_name']}: demand met",
                              "done": f"focus_completed:{w['focus']}", "by": w["expected"], "source": "computed",
                              "why": f"route D5: {w['kind']}"})
                continue
            ops.append({"id": f"op_{'_'.join(t.lower() for t in w['targets'])}", "enemies": sorted(set(w["targets"]) | set(w["attacked_with"])),
                        "execute_on": f"at_war_with:{w['targets'][0]}", "front": {"own_states": th["front_states"]},
                        "offensive": {"axis": ax[0]["states"] if ax else [], "target_line": th.get("target_line", [])},
                        "holds": [{"facing": [h["facing"]], "states": h["states"], "min_per_province": HOLD_PER_PROVINCE}
                                  for h in th["holds"]],
                        "_force": th["force"], "_axes_candidates": ax, "_assumptions": {
                            "enemy_divisions": th["enemy_divisions_est"], "joiners": w["joiners"],
                            "surrender_need": th["surrender"], "border_provinces": th["own_border_provinces"]}})
        goals.append({"id": f"g_{'_'.join(t.lower() for t in w['targets'])}", "aim": f"{', '.join(w['targets'])} capitulate",
                      "done": {"all": [f"capitulated:{t}" for t in w["targets"]]} if len(w["targets"]) > 1 else f"capitulated:{w['targets'][0]}",
                      "by": w["expected"], "source": "computed", "why": f"route D5: {w['kind']}; the expected date is the war's start"})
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


def run(game_dir, tag, date="1936.1.1", mods=(), frame="historical", horizon="1946.1.1", knowledge_paths=(), mode="FAIR"):
    world = World(Game(game_dir, list(mods)), tag, date, (), "fair")
    order, src, hints = frame_path(world, tag, frame)
    source = f"ai_strategy_plans {src}" if order else "none: focus tree by value (no frame file)"
    if not order:
        tree = FO.tree(world, tag)["focuses"]
        order = sorted(tree, key=lambda f: (tree[f].get("y") or 0, tree[f].get("x") or 0))
    start = derive.day(date)
    sched, blocked = schedule(world, tag, order, start, derive.day(horizon), hints)
    wars, owner, notes = calendar(world, tag, sched, derive.day(horizon))
    after = after_goals(world, tag, owner)
    dwars = decision_wars(world, tag)
    rows = plan_rows(tag, wars)
    res = {"tag": tag, "date": date, "frame": frame, "frame_source": source, "path": sched, "blocked": blocked,
           "wars": wars, "decision_wars": dwars, "notes": notes, "after": after, "rows": rows, "judgement": judge_default(wars, after)}
    from strategist import knowledge as KN
    kn = KN.attach(res, list(knowledge_paths) or KN.default_paths(), mode=mode)
    res["sources"] = {"game_files": True, "knowledge": kn, "store": False, "web": False,
                      "d": "built from the game files" + (" and the claim registers" if kn.get("knowledge") else "")
                           + "; store and web not connected (offline route)"}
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
    ap.add_argument("--out")
    a = ap.parse_args(argv)
    res = run(a.game, a.tag, a.date, a.mod, a.frame, a.horizon, a.knowledge, a.mode)
    text = json.dumps(res, ensure_ascii=False, indent=1, default=lambda o: sorted(o) if isinstance(o, set) else str(o))
    if a.out:
        os.makedirs(a.out, exist_ok=True)
        with open(os.path.join(a.out, f"route-{a.tag}.json"), "w") as fh:
            fh.write(text)
    else:
        print(text)


if __name__ == "__main__":
    main()
