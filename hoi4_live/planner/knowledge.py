"""The knowledge parts of the planner's and the strategist's packets: the claims register, the 1.20.x re-check list,
the combat model's numbers, past runs and uncarried claims (seat N's packet_sources.py, owner 13 Dec: the planner
sees the research, the model's numbers and our own past runs).

The registers are private and stay out of the repository: they load from HOI4_KNOWLEDGE_DIR (its packet_sources.py
exports SOURCES = [(name, fn(packet, snap), max_chars)]). Unset or broken: no sources, and the packet says the
knowledge part is absent and why (never a silent gap).
"""

import importlib.util
import os
import sys

ENV = "HOI4_KNOWLEDGE_DIR"
_CACHE = {}


def load():
    """(sources, why_absent): the knowledge sources, or [] and the reason they are absent."""
    d = os.environ.get(ENV)
    if not d:
        return [], "%s is not set: no claims, model numbers or past runs in this packet" % ENV
    path = os.path.join(d, "packet_sources.py")
    if not os.path.isfile(path):
        return [], "%s has no packet_sources.py (%s)" % (ENV, d)
    key = (path, os.path.getmtime(path))
    if key in _CACHE:
        return _CACHE[key]
    try:
        spec = importlib.util.spec_from_file_location("hoi4_knowledge_packet_sources", path)
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        sources = [tuple(s) for s in getattr(mod, "SOURCES", []) if len(tuple(s)) == 3 and callable(tuple(s)[1])]
        got = (sources, None if sources else "packet_sources.py exports no SOURCES")
    except Exception as e:  # a broken register never stops an update
        print("planner: knowledge sources not loaded: %r" % e, file=sys.stderr)
        got = ([], "packet_sources.py failed to load: %s: %s" % (type(e).__name__, str(e)[:160]))
    _CACHE.clear()
    _CACHE[key] = got
    return got


def parts(packet, snap, sources=None):
    """{name: part} for a packet; {"absent": why} when there are no sources; a failing source is left out with its
    reason; each part capped at its max_chars."""
    import json
    why = None
    if sources is None:
        sources, why = load()
    if not sources:
        return {"absent": why or "no knowledge sources"}
    out = {}
    for name, fn, cap in sources:
        try:
            got = fn(packet, snap)
        except Exception as e:
            out[name] = {"unavailable": "%s: %s" % (type(e).__name__, str(e)[:120])}
            continue
        if got is None or got == [] or got == {}:
            continue
        text = json.dumps(got, ensure_ascii=False, default=str)
        out[name] = got if len(text) <= cap else {"truncated": text[:cap]}
    return out


def lines(packet, snap, sources=None, max_chars=9000):
    """The same parts as markdown lines for a prompt (the stage writer's packet)."""
    import json
    got = parts(packet, snap, sources)
    if "absent" in got:
        return ["", "## Knowledge (absent)", "", got["absent"]]
    out = ["", "## Knowledge: claims, the 1.20 re-check list, model numbers, past runs (evidence, not orders; cite "
           "claim ids)"]
    for name, part in got.items():
        out += ["", "### " + name, json.dumps(part, ensure_ascii=False, default=str)]
    text = "\n".join(out)
    return text[:max_chars].split("\n")
