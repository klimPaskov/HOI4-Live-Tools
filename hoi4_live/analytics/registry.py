"""The metric registry (DESIGN.md 2.1): data in ``registry.json``, validated on load."""

import hashlib
import json
import os

KINDS = ("stock", "flow", "counter", "cumulative", "event", "state")
VISIBILITY = ("OWN", "SEEN", "OMNI", "OPS")
STATUS = ("active", "estimated", "needs_binding", "no_source")
REQUIRED = ("id", "version", "domain", "definition", "unit", "kind", "entity", "visibility", "status", "evidence",
            "sources")
IMPORTER_SOURCES = ("snapshot", "calls")
IMPORTER_AGGS = ("one", "sum", "max", "wmean")
IMPORTER_OPS = ("value", "len", "sum_values", "war_value")
IMPORTER_DERIVES = ("ic_mil", "ic_nav", "line_ic", "ic_per_effective_factory")
DEFAULT_PATH = os.path.join(os.path.dirname(os.path.abspath(__file__)), "registry.json")


class RegistryError(ValueError):
    pass


def definition_sha256(entry):
    """Hash of the fields that define a metric version (a changed hash needs a new version)."""
    keep = {k: entry.get(k) for k in ("id", "version", "definition", "unit", "kind", "entity", "visibility", "derive")}
    return hashlib.sha256(json.dumps(keep, sort_keys=True).encode("utf-8")).hexdigest()


def _check_importer(entry, where):
    imp = entry.get("importer")
    if imp is None:
        return
    if not isinstance(imp, dict):
        raise RegistryError("%s: importer must be an object" % where)
    m = imp.get("live_run_v1")
    if m is None:
        return
    if entry["status"] not in ("active", "estimated"):
        raise RegistryError("%s: importer mapping on a %s metric" % (where, entry["status"]))
    src = m.get("from")
    if src not in IMPORTER_SOURCES:
        raise RegistryError("%s: importer.from %r not in %s" % (where, src, IMPORTER_SOURCES))
    if src == "snapshot":
        if "each" in m:
            for k in ("key", "entity", "field"):
                if not isinstance(m.get(k), str) or not m.get(k):
                    raise RegistryError("%s: importer each needs %s" % (where, k))
            if m.get("agg", "one") not in IMPORTER_AGGS:
                raise RegistryError("%s: importer agg %r" % (where, m.get("agg")))
            if m.get("agg") == "wmean" and not m.get("weight"):
                raise RegistryError("%s: wmean needs weight" % where)
        else:
            if not isinstance(m.get("path"), str) or not m.get("path"):
                raise RegistryError("%s: importer needs path" % where)
            if m.get("op", "value") not in IMPORTER_OPS:
                raise RegistryError("%s: importer op %r" % (where, m.get("op")))
    else:
        if m.get("derive") not in IMPORTER_DERIVES:
            raise RegistryError("%s: importer derive %r" % (where, m.get("derive")))


def validate(doc):
    metrics = doc.get("metrics") if isinstance(doc, dict) else None
    if not isinstance(metrics, list) or not metrics:
        raise RegistryError("registry needs a non-empty metrics list")
    out = {}
    seen = set()
    for i, e in enumerate(metrics):
        where = "metrics[%d]" % i
        if not isinstance(e, dict):
            raise RegistryError("%s: not an object" % where)
        for k in REQUIRED:
            if k not in e or e[k] is None or e[k] == "":
                raise RegistryError("%s: missing %s" % (where, k))
        where = "%s (%s)" % (where, e["id"])
        if not isinstance(e["version"], int) or e["version"] < 1:
            raise RegistryError("%s: version must be a positive integer" % where)
        if e["kind"] not in KINDS:
            raise RegistryError("%s: kind %r not in %s" % (where, e["kind"], KINDS))
        if e["visibility"] not in VISIBILITY:
            raise RegistryError("%s: visibility %r not in %s" % (where, e["visibility"], VISIBILITY))
        if e["status"] not in STATUS:
            raise RegistryError("%s: status %r not in %s" % (where, e["status"], STATUS))
        if not isinstance(e["sources"], list):
            raise RegistryError("%s: sources must be a list" % where)
        key = (e["id"], e["version"])
        if key in seen:
            raise RegistryError("%s: duplicate id+version" % where)
        seen.add(key)
        _check_importer(e, where)
        prev = out.get(e["id"])
        if prev is None or prev["version"] < e["version"]:
            out[e["id"]] = e
    return out


def load(path=None):
    """Registry file -> {id: entry} (the newest version of each id)."""
    with open(path or DEFAULT_PATH, "r", encoding="utf-8") as f:
        doc = json.load(f)
    return validate(doc)


def importer_map(registry, importer="live_run_v1"):
    """{id: mapping} for the metrics an importer fills."""
    return {k: e["importer"][importer] for k, e in registry.items()
            if isinstance(e.get("importer"), dict) and importer in e["importer"]}
