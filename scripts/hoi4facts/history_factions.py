"""Historical faction membership from the game's own data, for any country and faction.

A country T historically joins inviter I's faction when the game's historical AI plans say so:

  inviter side  a focus on I's historical plan (common/ai_strategy_plans/*historical*, `ai_national_focuses`)
                whose completion_reward adds T to the faction (`add_to_faction = T`), or sends T an event whose
                chain (events it fires, a few levels deep) adds a country to a faction;
  target side   a focus on T's historical plan whose completion_reward names I (`I = {`, `original_tag = I`,
                `original_tag_to_check = I`) and joins or forms a faction with it (`add_to_faction`, or an event
                chain that adds one).

A country the inviter's own historical plan makes war on (war_targets: war goals and declarations in its focus
rewards) is never a member; a country only named (a war goal, a claim, a condition) never counts.

members(game, inviter) -> {target: {"focus": id, "side": "inviter" | "target"}}: the focus is the historical
anchor (an inviter-side focus dates the invitation by its own completion in the plan). Nothing here names a
country: tags come from the game files, so mods and other countries work the same way.
"""
import os
import re

_CACHE = {}
EVENT_DEPTH = 3
_TAG = r"[A-Z][A-Z0-9]{2}"


def _blocks(text, key_re):
    """{name: block text} for `<key> = { ... id = name ... }` blocks at any depth (focus, country_event ...)."""
    out = {}
    for m in re.finditer(key_re, text):
        i = text.find("{", m.end() - 1)
        if i < 0:
            continue
        depth, j = 0, i
        while j < len(text):
            c = text[j]
            if c == "{":
                depth += 1
            elif c == "}":
                depth -= 1
                if depth == 0:
                    break
            j += 1
        body = text[i:j + 1]
        idm = re.search(r"\bid\s*=\s*([\w.\-]+)", body)
        if idm and idm.group(1) not in out:
            out[idm.group(1)] = body
    return out


def _strip(text):
    return re.sub(r"#[^\n]*", "", text)


def _read(path):
    try:
        with open(path, encoding="utf-8-sig", errors="replace") as fh:
            return _strip(fh.read())
    except OSError:
        return ""


def _sub(body, key):
    """The first `key = { ... }` block inside body, or ''."""
    m = re.search(r"\b%s\s*=\s*\{" % re.escape(key), body)
    if not m:
        return ""
    i, depth = m.end() - 1, 0
    for j in range(i, len(body)):
        if body[j] == "{":
            depth += 1
        elif body[j] == "}":
            depth -= 1
            if depth == 0:
                return body[i:j + 1]
    return body[i:]


def _data(game):
    key = getattr(game, "root", None) or id(game)
    if key in _CACHE:
        return _CACHE[key]
    focus, events, plans = {}, {}, {}
    for f in game.files("common/national_focus"):
        for k, v in _blocks(_read(f), r"\b(?:focus|shared_focus)\s*=\s*\{").items():
            focus.setdefault(k, v)
    for f in game.files("events"):
        for k, v in _blocks(_read(f), r"\b(?:country_event|news_event)\s*=\s*\{").items():
            events.setdefault(k, v)
    for f in game.files("common/ai_strategy_plans"):
        if "historical" not in os.path.basename(f).lower():
            continue
        txt = _read(f)
        tags = re.findall(r"\boriginal_tag\s*=\s*(%s)\b" % _TAG, _sub(txt, "allowed") or txt[:2000])
        order = re.findall(r"\b([A-Za-z]\w+)\b", _sub(txt, "ai_national_focuses").strip("{}"))
        for t in tags:
            plans.setdefault(t, [])
            plans[t] += [x for x in order if x not in plans[t]]
    _CACHE[key] = (focus, events, plans)
    return _CACHE[key]


def _chain_adds(events, body, depth=EVENT_DEPTH, seen=None):
    """True when body, or an event it fires (up to depth), adds a country to a faction."""
    if "add_to_faction" in body or "create_faction" in body:
        return True
    if depth <= 0:
        return False
    seen = seen if seen is not None else set()
    for eid in re.findall(r"\bid\s*=\s*([\w.\-]+)", body):
        if eid in events and eid not in seen:
            seen.add(eid)
            if _chain_adds(events, events[eid], depth - 1, seen):
                return True
    return False


def _scoped(body, tag):
    """The `tag = { ... }` blocks inside body (a scope on that country)."""
    out = []
    for m in re.finditer(r"\b%s\s*=\s*\{" % tag, body):
        out.append(_sub(body[m.start():], tag))
    return out


def _pact_with(body, inviter):
    """A pact with the inviter in a reward: a guarantee given to it or a non-aggression pact with it (how the
    game scripts treaty membership such as a tripartite pact)."""
    if re.search(r"\bgive_guarantee\s*=\s*%s\b" % inviter, body):
        return True
    for m in re.finditer(r"\bdiplomatic_relation\s*=\s*\{", body):
        blk = _sub(body[m.start():], "diplomatic_relation")
        if re.search(r"\bcountry\s*=\s*%s\b" % inviter, blk) and "non_aggression_pact" in blk:
            return True
    return False


def _outside_scopes(body, keep):
    """body with every country-scoped block `XXX = { ... }` removed except the scopes named in keep."""
    out, i = [], 0
    for m in re.finditer(r"\b(%s|FROM|PREV|ROOT|THIS)\s*=\s*\{" % _TAG, body):
        if m.start() < i or m.group(1) in keep:
            continue
        blk = _sub(body[m.start():], m.group(1))
        out.append(body[i:m.start()])
        i = m.start() + len(m.group(0)) - 1 + len(blk)
    out.append(body[i:])
    return "".join(out)


def _joins_here(text, scope_is_inviter, inviter, target):
    """In a block whose own scope is the inviter (scope_is_inviter) or the target: the effects that put the
    target in the inviter's faction or a pact with it. A target that is only named (a war goal, a claim, a
    condition) does not count. An effect_tooltip counts: the game shows there the outcome its event chain
    carries out (event targets the scan does not follow)."""
    if scope_is_inviter:
        # the inviter adds the target: `add_to_faction = <target>` in its own scope (not inside another country's)
        own = _outside_scopes(text, {inviter})
        return bool(re.search(r"\badd_to_faction\s*=\s*(?:%s|FROM)\b" % target, own))
    # the target's own scope: it is added by the inviter (`<inviter|FROM> = { add_to_faction = ROOT|THIS }`),
    # or it guarantees the inviter / signs a non-aggression pact with it
    for who in (inviter, "FROM"):
        for blk in _scoped(text, who):
            if re.search(r"\badd_to_faction\s*=\s*(?:ROOT|THIS|PREV|%s)\b" % target, blk):
                return True
    own = _outside_scopes(text, {target})
    if re.search(r"\bgive_guarantee\s*=\s*(?:%s|FROM)\b" % inviter, own):
        return True
    return _pact_with(own, inviter)


def _adds_target(events, body, inviter, target):
    """The inviter's focus reward (scope: the inviter) adds the target to its faction or binds it by a pact:
    directly, or by an event it fires on the target (scope: the target, FROM: the inviter) whose options do."""
    if _joins_here(body, True, inviter, target):
        return True
    for blk in _scoped(body, target):
        for eid in re.findall(r"\bcountry_event\s*=\s*\{[^}]*?\bid\s*=\s*([\w.\-]+)", blk) + \
                re.findall(r"\bcountry_event\s*=\s*([\w.\-]+)", blk):
            ev = events.get(eid, "")
            if ev and _joins_here(ev, False, inviter, target):
                return True
    return False


def _target_joins(events, body, inviter, target):
    """The target's focus reward (scope: the target) joins the inviter's faction or makes a pact with it:
    directly, or by an event it fires on the inviter (scope: the inviter, FROM: the target) that adds it."""
    if _joins_here(body, False, inviter, target):
        return "pact" if not any(re.search(r"\badd_to_faction", b) for b in _scoped(body, inviter) + _scoped(body, "FROM")) else "faction"
    for blk in _scoped(body, inviter):
        for eid in re.findall(r"\bid\s*=\s*([\w.\-]+)", blk):
            ev = events.get(eid, "")
            if ev and _joins_here(ev, True, inviter, target):
                return "faction"
    return None


def members(game, inviter):
    focus, events, plans = _data(game)
    out = {}
    anchors = {}
    for f in plans.get(inviter, []):
        reward = _sub(focus.get(f, ""), "completion_reward")
        if not reward:
            continue
        for t in set(re.findall(r"\b(%s)\s*=\s*\{" % _TAG, reward)) | set(
                re.findall(r"\badd_to_faction\s*=\s*(%s)\b" % _TAG, reward)):
            if t == inviter:
                continue
            if t not in out and _adds_target(events, reward, inviter, t):
                out[t] = {"focus": f, "side": "inviter", "anchor": f, "how": "faction"}
                anchors.setdefault(t, f)
            elif any("country_event" in b for b in _scoped(reward, t)):
                anchors.setdefault(t, f)   # the inviter's diplomatic approach to the target (its historical moment)
    names = re.compile(r"\b(?:%s\s*=\s*\{|original_tag(?:_to_check)?\s*=\s*%s\b)" % (inviter, inviter))
    for t, order in plans.items():
        if t == inviter or t in out:
            continue
        for f in order:
            reward = _sub(focus.get(f, ""), "completion_reward")
            if not reward or not names.search(reward):
                continue
            how = _target_joins(events, reward, inviter, t)
            if how:
                out[t] = {"focus": f, "side": "target", "anchor": anchors.get(t), "how": how}
                break
    # a country the inviter's own historical plan makes war on is no historical member of its faction
    for t in war_targets(game, inviter) & set(out):
        del out[t]
    return out


def war_targets(game, tag):
    """Countries the tag's historical plan makes war on: war goals and declarations in its plan's focus rewards."""
    focus, _, plans = _data(game)
    out = set()
    for f in plans.get(tag, []):
        reward = _sub(focus.get(f, ""), "completion_reward")
        for m in re.finditer(r"\b(?:create_wargoal|declare_war_on)\s*=\s*\{", reward):
            blk = _sub(reward[m.start():], m.group(0).split("=")[0].strip())
            out |= set(re.findall(r"\btarget\s*=\s*(%s)\b" % _TAG, blk))
    return out - {tag}


def leads_own(game, tag):
    """True when the country's historical plan creates a faction of its own (it heads another side)."""
    focus, _, plans = _data(game)
    return any("create_faction" in _sub(focus.get(f, ""), "completion_reward") for f in plans.get(tag, []))
