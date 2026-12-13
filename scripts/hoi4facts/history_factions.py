"""Historical faction membership from the game's own data, for any country and faction.

A country T historically joins inviter I's faction when the game's historical AI plans say so:

  inviter side  a focus on I's historical plan (common/ai_strategy_plans/*historical*, `ai_national_focuses`)
                whose completion_reward adds T to the faction (`add_to_faction = T`), or sends T an event whose
                chain (events it fires, a few levels deep) adds a country to a faction;
  target side   a focus on T's historical plan whose completion_reward names I (`I = {`, `original_tag = I`,
                `original_tag_to_check = I`) and joins or forms a faction with it (`add_to_faction`, or an event
                chain that adds one).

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


def _adds_target(events, body, target):
    """An add_to_faction of the target in body or in the events it fires on the target (one level)."""
    if re.search(r"\badd_to_faction\s*=\s*%s\b" % target, body):
        return True
    for blk in _scoped(body, target):
        for eid in re.findall(r"\bid\s*=\s*([\w.\-]+)", blk):
            if re.search(r"\badd_to_faction\s*=\s*(?:ROOT|THIS|%s)\b" % target, events.get(eid, "")):
                return True
    return False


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
            anchors.setdefault(t, f)
            if t not in out and _adds_target(events, reward, t):
                out[t] = {"focus": f, "side": "inviter", "anchor": f, "how": "faction"}
    names = re.compile(r"\b(?:%s\s*=\s*\{|original_tag(?:_to_check)?\s*=\s*%s\b)" % (inviter, inviter))
    for t, order in plans.items():
        if t == inviter or t in out:
            continue
        for f in order:
            reward = _sub(focus.get(f, ""), "completion_reward")
            if not reward or not names.search(reward):
                continue
            how = "faction" if _chain_adds(events, reward) else "pact" if _pact_with(reward, inviter) else None
            if how:
                out[t] = {"focus": f, "side": "target", "anchor": anchors.get(t), "how": how}
                break
    return out


def leads_own(game, tag):
    """True when the country's historical plan creates a faction of its own (it heads another side)."""
    focus, _, plans = _data(game)
    return any("create_faction" in _sub(focus.get(f, ""), "completion_reward") for f in plans.get(tag, []))
