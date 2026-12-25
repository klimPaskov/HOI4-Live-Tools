"""Mod metric lines from game.log into the analytics store (importer ``game_log_v1``).

General for every mod and the base game: the engine line prefix is read here, everything a mod means is data in
a declarative map (JSON). Nothing in this module knows a particular mod.

The engine prefix
-----------------
The engine writes ``[HH:MM:SS][YYYY.MM.DD.HH]: message``, and for a script ``log =`` line the source file as a third
bracket: ``[HH:MM:SS][YYYY.MM.DD.HH][effectbase.cpp:1783]: message``. A prefix can repeat in front of another on one
physical line, and the LAST prefix before the message wins. Its wall clock has no date: a decrease of more than an hour is
a midnight wrap and is counted. The game date is taken as written (any calendar start year; HOI4's 365-day year,
hours 1..24). A prefix whose second bracket is no date (``[13:01:02][effect.cpp:12]:``) gives the wall time only.

Map format 1 (keys other than ``name`` and ``rules`` are optional)::

  {"format": 1, "name": "power_report",
   "visibility": "OMNI",                 # default: observer/test data, stored in the omni partition
   "player_tag": "OBSERVER",             # the session's campaign tag
   "reload_min_hours": 24,               # a game-date decrease larger than this starts a timeline (reload)
   "crash": ["(?i)\\bcrash(ed)?\\b"],    # crash marker regexes
   "rules": [
     {"name": "camp", "match": {"prefix": "PWR camp:"} | {"regex": "..."},
      "fields": {"syntax": "kv"} | {"syntax": "positional", "names": [...]} | {"syntax": "regex"},
      "kind_field": "kind",              # the field that names the line's kind (optional)
      "series": [                        # numeric fields that become series
        {"kinds": ["month"], "field": "collapse", "id": "mod.pwr.collapse", "unit": "%", "kind": "stock"},
        {"kinds": ["month"], "pattern": "^share_(?P<entity>[a-z]+)$", "id": "mod.pwr.share",
         "entity_kind": "contender", "unit": "%"},
        {"field": "ic", "entity_field": "tag", "entity_kind": "country", "id": "mod.pwr.ic"}],
      "ignore": ["month", "phase"],      # fields read but not stored as series (no unknown-field event)
      "event_kinds": ["start", "victory"]}],   # kinds expected as events (others are counted as unknown kinds)
   "milestones": [{"name": "...", "class": "required|conditional|optional|recorded", "condition": COND,
                   "when": COND, "window": {"from": "Y.M.D", "to": "Y.M.D"}, "not_before": "Y.M.D",
                   "outcome": {"field": "resolved", "values": {"1": "met", "2": "diverged", "3": "skipped"}},
                   "stalled": COND,           # true while `when` is not: the milestone counts as skipped
                   "stalled_reason": "stalled",
                   "untested": ["a part of the contract the log cannot show"],
                   "evidence": [{"event": {...}, "label": "front",   # lines that add evidence, never decide
                                 "pending": "opened, verdict pending",  # status reason while `when` is not met
                                 "fields": {"opened_by": [{"value": "fallback", "finding": "...", "on": ["met"]}],
                                            "timing": [{"value": ["1", "3"], "note": "off window"}]}}],
                   "bands": [{"op": ">=", "value": 60, "status": "met"},   # with a threshold+at `when`:
                             {"op": ">=", "value": 50, "status": "diverged"}]}],   # none matches = missing
   "harness": {"classes": {"normal_end": ["STOP-DATE-REACHED"], "game_fault": ["GAME-DIED"]},
               "findings": [{"cause": ["STOP-DATE-REACHED"], "terminal": false, "text": "..."}]},
   "end": COND,                          # the run's end condition (terminal); none = never terminal
   "classification": [{"label": "victory", "when": COND}], "default_label": "unfinished",
   "tests": [{"name": "close_run", "when": COND}],
   "report": {"compare": ["mod.pwr.share"], "score": ["mod.pwr.collapse"]}}

COND (evaluated on the surviving history: the last timeline plus the parts of earlier ones before each reload):
  {"event": {"rule": R, "kind": K, "where": {field: value | [values]}}, "from": date, "before": date}
  {"threshold": {"metric": ID, "entity": KEY, "op": ">=", "value": N}, "from": date, "before": date}
  {"threshold": {...}, "at": "Y.M" | "Y.M.D"}   # the value of the first point dated in that month or day
  {"all": {"metric": ID, "entities": [KEY...] (default: every entity), "op": ">=", "value": N}}
  {"milestone": NAME, "status": "met"}  {"not": COND}  {"any": [COND...]}  {"every": [COND...]}
Each gives (true/false, first game hour). A condition is settled when no later line can change it: the run is
terminal, or its date bound (``before``, the end of an ``at`` period, a milestone's window) has passed in the log.
Milestone status: met; diverged and skipped (an ``outcome`` field of the line that resolved it, or ``stalled``),
reported apart from met; outside_window; too_early; missing (required or an applicable conditional, settled);
pending (not settled yet: a non-terminal log that has not reached the deadline, or a condition not yet settled);
not_applicable (conditional whose condition is settled false); not_recorded (optional/recorded). ``untested``
texts are carried into the output unchanged.

A log without an end line is non-terminal. Its cause is not read from the log (a crash usually leaves no line):
it comes from the harness record given with the log (``harness``: a JSON object, its ``cause``/``end`` key, stored
whole); crash markers in the log are kept as evidence.

Nothing is dropped silently: a line of a non-series kind is an event ``modlog.<rule>.<kind>`` with all its fields;
fields no series, entity or ignore entry names are an ``unknown_fields`` event; unreadable lines and values are
``unparsed`` / ``value_unparsed`` events; a last line without a newline is never read for values
(``modlog.truncated_line``). Observer/test runs are never clean campaign evidence (session ``clean`` 0); only a run
whose end condition holds is ``complete``.
"""

import bisect
import hashlib
import json
import os
import re
import shlex
import time

from ... import logprefix
from .. import gamehour, registry as registry_mod, store
from ..store import VisibilityError

IMPORTER = "game_log_v1"
DATE = re.compile(r"^(-?\d{1,5})\.(\d{1,2})\.(\d{1,2})(?:\.(\d{1,2}))?$")
DEFAULT_CRASH = (r"(?i)\bcrash(ed)?\b", r"(?i)unhandled exception", r"(?i)assertion failed")
OPS = {">=": lambda a, b: a >= b, "<=": lambda a, b: a <= b, ">": lambda a, b: a > b, "<": lambda a, b: a < b,
       "==": lambda a, b: a == b, "!=": lambda a, b: a != b}
CLASSES = ("required", "conditional", "optional", "recorded")
OUTCOMES = ("met", "diverged", "skipped")
STATUSES = OUTCOMES + ("outside_window", "too_early", "missing", "pending", "not_applicable", "not_recorded")
METRIC_ID = re.compile(r"^mod\.[a-z0-9_]+(\.[a-z0-9_]+)*$")
RAW_CAP = 500
MAPS_DIR = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "maps")


class MapError(ValueError):
    pass


# ---------------------------------------------------------------- engine prefix

def engine_prefix(line):
    """-> (wall seconds or None, game hour or None, message). The last prefix before the message wins."""
    clock, date, _, message, _ = logprefix.split(line)
    w = logprefix.CLOCK_RX.fullmatch(clock or "")
    wall = int(w.group(1)) * 3600 + int(w.group(2)) * 60 + int(w.group(3)) if w else None
    return wall, date_hour(date), message


def date_hour(text):
    """``Y.M.D[.H]`` as written (any year) -> game hour, or None."""
    m = DATE.match(text or "")
    if not m:
        return None
    try:
        return gamehour.hour("%s.%s.%s.%s" % (m.group(1), m.group(2), m.group(3), m.group(4) or "1"))
    except ValueError:
        return None


def _period(text):
    """``Y.M`` (a month) or ``Y.M.D`` (a day) -> (first hour, last hour), or None."""
    parts = str(text).split(".")
    try:
        if len(parts) == 2:
            y, mo = int(parts[0]), int(parts[1])
            lo = gamehour.hour("%d.%d.1.1" % (y, mo))
            hi = gamehour.hour("%d.%d.1.1" % (y + (mo == 12), mo % 12 + 1)) - 1
            return lo, hi
        if len(parts) == 3:
            lo = date_hour(str(text))
            return (lo, lo + 23) if lo is not None else None
    except ValueError:
        return None
    return None


def _day_end(text):
    h = date_hour(text)
    if h is None:
        raise MapError("not a game date: %r" % (text,))
    return h + 23 if len(text.split(".")) == 3 else h


# ---------------------------------------------------------------- the map

def _check_cond(c, where, errors, milestones=()):
    if not isinstance(c, dict) or len([k for k in c if k not in ("from", "before", "at")
                                       and not (k == "status" and "milestone" in c)]) != 1:
        errors.append("%s: a condition has one of event, threshold, all, milestone, not, any, every" % where)
        return
    if ("from" in c or "before" in c) and not ("event" in c or "threshold" in c or "all" in c):
        errors.append("%s: from/before belong on an event, threshold or all condition" % where)
    for k in ("from", "before"):
        if k in c and date_hour(str(c[k])) is None:
            errors.append("%s.%s: not a game date" % (where, k))
    if "at" in c:
        if "threshold" not in c or "from" in c or "before" in c:
            errors.append("%s.at: belongs on a threshold condition, without from/before" % where)
        elif _period(c["at"]) is None:
            errors.append("%s.at: Y.M or Y.M.D" % where)
    if "event" in c:
        e = c["event"]
        if not isinstance(e, dict) or not e.get("rule"):
            errors.append("%s.event: {rule, kind?, where?}" % where)
    elif "threshold" in c or "all" in c:
        t = c.get("threshold") or c.get("all")
        if not isinstance(t, dict) or t.get("op") not in OPS or not isinstance(t.get("value"), (int, float)):
            errors.append("%s: {metric, entity?, op, value}" % where)
        elif "threshold" in c and not (t.get("metric") and t.get("entity")):
            errors.append("%s.threshold: metric and entity" % where)
        elif "all" in c and not (t.get("metric") or t.get("metrics")):
            errors.append("%s.all: metric (+ entities) or metrics [{metric, entity}]" % where)
    elif "milestone" in c:
        if c["milestone"] not in milestones:
            errors.append("%s: unknown milestone %r" % (where, c["milestone"]))
        if c.get("status", "met") not in STATUSES:
            errors.append("%s.status: one of %s" % (where, ", ".join(STATUSES)))
    elif "not" in c:
        _check_cond(c["not"], where + ".not", errors, milestones)
    elif "any" in c or "every" in c:
        items = c.get("any") if "any" in c else c.get("every")
        if not isinstance(items, list) or not items:
            errors.append("%s: any/every take a list" % where)
        else:
            for i, x in enumerate(items):
                _check_cond(x, "%s[%d]" % (where, i), errors, milestones)
    else:
        errors.append("%s: unknown condition %s" % (where, ", ".join(c)))


def shipped_maps():
    """The names of the maps that come with this package (``--map NAME``)."""
    return sorted(f[:-5] for f in os.listdir(MAPS_DIR) if f.endswith(".json"))


def load_map(path_or_doc):
    """A map from a dict, a JSON file, or the name of a map shipped in ``analytics/maps``."""
    if isinstance(path_or_doc, dict):
        return compile_map(path_or_doc)
    path = path_or_doc
    if not os.path.exists(path):
        if path not in shipped_maps():
            raise MapError("no map file %s; the shipped maps are: %s" % (path, ", ".join(shipped_maps())))
        path = os.path.join(MAPS_DIR, path + ".json")
    with open(path, "r", encoding="utf-8") as f:
        return compile_map(json.load(f))


def _problem(matched, undated, points):
    """Why an import read no values, or None. A run without a single value is never a silent zero."""
    if points:
        return None
    if not matched:
        return "no line of the log matches a rule of the map"
    if undated == matched:
        return ("%d line(s) match the rules of the map, but none has a game date in its prefix, so no value was "
                "stored (expected [HH:MM:SS][Y.M.D.H]: or [HH:MM:SS][Y.M.D.H][source]:)" % matched)
    return "%d line(s) match the rules of the map, but none gave a number for a series" % matched


def compile_map(doc):
    """Validate a map and compile its patterns (MapError lists every problem)."""
    errors = []
    if not isinstance(doc, dict):
        raise MapError("a map is a JSON object")
    if doc.get("format", 1) != 1:
        errors.append("format must be 1")
    if not isinstance(doc.get("name"), str) or not doc["name"]:
        errors.append("name is required")
    vis = doc.get("visibility", "OMNI")
    if vis not in registry_mod.VISIBILITY:
        errors.append("visibility must be one of %s" % ", ".join(registry_mod.VISIBILITY))

    def rx(text, where):
        try:
            return re.compile(text)
        except (re.error, TypeError) as exc:
            errors.append("%s: bad regex (%s)" % (where, exc))
            return None

    m = {"name": doc.get("name"), "visibility": vis, "player_tag": doc.get("player_tag") or "OBSERVER",
         "reload_min_hours": doc.get("reload_min_hours", 24),
         "crash": [c for c in (rx(x, "crash") for x in doc.get("crash", DEFAULT_CRASH)) if c],
         "rules": [], "metrics": {}, "source": doc, "report": doc.get("report") or {}}
    rules = doc.get("rules")
    if not isinstance(rules, list) or not rules:
        errors.append("rules: at least one")
        rules = []
    for i, r in enumerate(rules):
        where = "rules[%d]" % i
        if not isinstance(r, dict) or not re.match(r"^[a-z0-9_]+$", str(r.get("name") or "")):
            errors.append("%s: name (lower-case letters, digits, _) is required" % where)
            continue
        if any(x["name"] == r["name"] for x in m["rules"]):
            errors.append("%s: duplicate rule %s" % (where, r["name"]))
        match = r.get("match") or {}
        rule = {"name": r["name"], "prefix": None, "regex": None, "kind_field": r.get("kind_field"),
                "event_kinds": set(r.get("event_kinds") or []), "ignore": set(r.get("ignore") or []),
                "series": []}
        if isinstance(match.get("prefix"), str) and match["prefix"]:
            rule["prefix"] = match["prefix"]
        elif match.get("regex"):
            rule["regex"] = rx(match["regex"], where + ".match.regex")
        else:
            errors.append("%s: match needs prefix or regex" % where)
        f = r.get("fields") or {"syntax": "kv"}
        if f.get("syntax", "kv") not in ("kv", "positional", "regex"):
            errors.append("%s: fields.syntax is kv, positional or regex" % where)
        if f.get("syntax") == "positional" and not f.get("names"):
            errors.append("%s: positional fields need names" % where)
        if f.get("syntax") == "regex" and rule["regex"] is None:
            errors.append("%s: fields.syntax regex needs match.regex" % where)
        rule["fields"] = {"syntax": f.get("syntax", "kv"), "names": list(f.get("names") or [])}
        for j, s in enumerate(r.get("series") or []):
            w = "%s.series[%d]" % (where, j)
            if not isinstance(s, dict) or not METRIC_ID.match(str(s.get("id", ""))):
                errors.append("%s: id must look like mod.<name>[.<name>]" % w)
                continue
            if bool(s.get("field")) == bool(s.get("pattern")):
                errors.append("%s: one of field or pattern" % w)
                continue
            pat = rx(s["pattern"], w + ".pattern") if s.get("pattern") else None
            if pat is not None and "entity" not in pat.groupindex:
                errors.append("%s: pattern needs a named group (?P<entity>...)" % w)
            if s.get("kind", "stock") not in registry_mod.KINDS:
                errors.append("%s: kind must be one of %s" % (w, ", ".join(registry_mod.KINDS)))
            ekind = s.get("entity_kind") or ("world" if not (pat or s.get("entity_field")) else "entity")
            entry = {"id": s["id"], "version": int(s.get("version", 1)), "unit": s.get("unit", ""),
                     "kind": s.get("kind", "stock"), "visibility": vis, "entity": ekind,
                     "definition": s.get("definition") or "%s: %s of rule %s" % (doc.get("name"),
                                                                              s.get("field") or s.get("pattern"),
                                                                              r["name"])}
            prev = m["metrics"].get(entry["id"])
            if prev is not None and registry_mod.definition_sha256(prev) != registry_mod.definition_sha256(entry):
                errors.append("%s: %s is defined twice differently" % (w, entry["id"]))
            m["metrics"][entry["id"]] = entry
            rule["series"].append({"id": s["id"], "field": s.get("field"), "pattern": pat,
                                   "kinds": set(s.get("kinds") or []), "entity_field": s.get("entity_field"),
                                   "entity_kind": ekind, "entity": s.get("entity") or "world"})
        m["rules"].append(rule)
    names = [x.get("name") for x in doc.get("milestones") or [] if isinstance(x, dict)]
    m["milestones"] = []
    for i, ms in enumerate(doc.get("milestones") or []):
        w = "milestones[%d]" % i
        if not isinstance(ms, dict) or not ms.get("name") or ms.get("class", "required") not in CLASSES:
            errors.append("%s: name and class (%s)" % (w, ", ".join(CLASSES)))
            continue
        _check_cond(ms.get("when"), w + ".when", errors, names)
        if ms.get("class") == "conditional":
            _check_cond(ms.get("condition"), w + ".condition", errors, names)
        if ms.get("stalled") is not None:
            _check_cond(ms.get("stalled"), w + ".stalled", errors, names)
        out_spec = ms.get("outcome")
        if out_spec is not None:
            if not (isinstance(out_spec, dict) and out_spec.get("field") and isinstance(out_spec.get("values"), dict)
                    and set(out_spec["values"].values()) <= set(OUTCOMES)):
                errors.append("%s.outcome: {field, values: {text: %s}}" % (w, "|".join(OUTCOMES)))
            elif not _event_like(ms.get("when")):
                errors.append("%s.outcome: needs an event condition (or any of events) in when" % w)
        untested = ms.get("untested") or []
        if not isinstance(untested, list) or not all(isinstance(x, str) for x in untested):
            errors.append("%s.untested: a list of texts" % w)
        evidence = []
        for k, ev in enumerate(ms.get("evidence") or []):
            we = "%s.evidence[%d]" % (w, k)
            if not isinstance(ev, dict) or "event" not in ev:
                errors.append("%s: {event, label?, pending?, fields?}" % we)
                continue
            _check_cond({"event": ev["event"]}, we, errors, names)
            fields = ev.get("fields") or {}
            for fname, rules in fields.items():
                if not isinstance(rules, list) or not all(isinstance(r, dict) and "value" in r and
                                                          ("finding" in r or "note" in r) for r in rules):
                    errors.append("%s.fields.%s: [{value, finding|note, on?}]" % (we, fname))
            evidence.append({"event": ev["event"], "label": ev.get("label") or "evidence",
                             "pending": ev.get("pending"), "fields": fields})
        bands = ms.get("bands")
        if bands is not None:
            if not (isinstance(ms.get("when"), dict) and "threshold" in ms["when"] and "at" in ms["when"]):
                errors.append("%s.bands: need a threshold condition with at" % w)
            elif not (isinstance(bands, list) and bands and all(
                    isinstance(b, dict) and b.get("op") in OPS and isinstance(b.get("value"), (int, float))
                    and b.get("status") in OUTCOMES for b in bands)):
                errors.append("%s.bands: [{op, value, status: %s}]" % (w, "|".join(OUTCOMES)))
        item = {"name": ms["name"], "class": ms.get("class", "required"), "when": ms.get("when"),
                "condition": ms.get("condition"), "label": ms.get("label") or ms["name"],
                "window": None, "not_before": None, "stalled": ms.get("stalled"), "outcome": out_spec,
                "untested": list(untested) if isinstance(untested, list) else [],
                "evidence": evidence, "bands": bands, "stalled_reason": ms.get("stalled_reason") or "stalled"}
        try:
            win = ms.get("window")
            if win:
                item["window"] = (date_hour(str(win["from"])) if win.get("from") else None,
                                  _day_end(str(win["to"])) if win.get("to") else None)
            if ms.get("not_before"):
                item["not_before"] = date_hour(str(ms["not_before"]))
        except (MapError, KeyError, TypeError) as exc:
            errors.append("%s: window/not_before: %s" % (w, exc))
        m["milestones"].append(item)
    hz = doc.get("harness") or {}
    classes = hz.get("classes") or {}
    if not isinstance(classes, dict) or not all(isinstance(v, list) for v in classes.values()):
        errors.append("harness.classes: {class: [cause tokens]}")
        classes = {}
    hfind = hz.get("findings") or []
    if not isinstance(hfind, list) or not all(isinstance(f, dict) and f.get("text") for f in hfind):
        errors.append("harness.findings: [{cause?, class?, terminal?, text}]")
        hfind = []
    m["harness"] = {"classes": classes, "findings": hfind, "field": hz.get("field", "cause")}
    m["end"] = doc.get("end")
    if m["end"] is not None:
        _check_cond(m["end"], "end", errors, names)
    m["classification"] = []
    for i, c in enumerate(doc.get("classification") or []):
        _check_cond(c.get("when") if isinstance(c, dict) else None, "classification[%d].when" % i, errors, names)
        m["classification"].append(c)
    m["default_label"] = doc.get("default_label", "unfinished")
    m["tests"] = []
    for i, t in enumerate(doc.get("tests") or []):
        _check_cond(t.get("when") if isinstance(t, dict) else None, "tests[%d].when" % i, errors, names)
        m["tests"].append(t)
    if errors:
        raise MapError("; ".join(errors))
    return m


def map_sha256(m):
    return hashlib.sha256(json.dumps(m["source"], sort_keys=True).encode("utf-8")).hexdigest()


# ---------------------------------------------------------------- reading the log

def parse_fields(rule, message, mt):
    """-> (fields, extra tokens) or None when the line cannot be read."""
    syn = rule["fields"]["syntax"]
    if syn == "regex":
        return {k: v for k, v in mt.groupdict().items() if v is not None}, []
    body = message[len(rule["prefix"]):] if rule["prefix"] else message[mt.end():]
    try:
        toks = shlex.split(body, posix=True)
    except ValueError:
        return None                       # an unbalanced quote: a cut line
    if syn == "kv":
        fields, extra = {}, []
        for t in toks:
            k, a, v = t.partition("=")
            if a and k:
                fields[k] = v
            else:
                extra.append(t)
        return fields, extra
    names = rule["fields"]["names"]
    if len(toks) < len(names):
        return None
    return dict(zip(names, toks)), toks[len(names):]


def number(text):
    t = str(text).strip().lower()
    if t in ("yes", "true"):
        return 1.0
    if t in ("no", "false"):
        return 0.0
    try:
        v = float(t.rstrip("%"))
    except ValueError:
        return None
    return v if v == v and abs(v) != float("inf") else None


def scan_log(m, path):
    """Read one game.log through a compiled map. Returns the raw facts: records, dated lines, events, run facts."""
    with open(path, "rb") as f:
        data = f.read()
    lines = data.decode("utf-8", errors="replace").split("\n")
    truncated = None
    if lines and lines[-1] == "":
        lines.pop()
    elif lines:
        truncated = len(lines)
    out = {"records": [], "dated": [], "events": [], "lines": len(lines), "bytes": len(data),
           "sha256": hashlib.sha256(data).hexdigest(), "truncated_line": truncated, "crash_lines": [],
           "matched": {}, "wraps": 0, "walls": []}
    wrap, last = 0, None
    for i, raw in enumerate(lines, 1):
        line = raw.rstrip("\r")
        wall, hour, msg = engine_prefix(line)
        if wall is not None:
            if last is not None and wall + wrap < last - 3600:
                wrap += 86400
                out["wraps"] += 1
            wall += wrap
            last = wall
            out["walls"].append(wall)
        if i == truncated:
            out["events"].append(("modlog.truncated_line", hour, i, {"text": line[:RAW_CAP]}))
            continue
        if hour is not None:
            out["dated"].append((i, hour, wall))
        if any(c.search(msg) for c in m["crash"]):
            out["crash_lines"].append(i)
        rule, mt = None, None
        for r in m["rules"]:
            if r["prefix"] is not None:
                if msg.startswith(r["prefix"]):
                    rule = r
                    break
            else:
                mt = r["regex"].search(msg)
                if mt:
                    rule = r
                    break
        if rule is None:
            continue
        out["matched"][rule["name"]] = out["matched"].get(rule["name"], 0) + 1
        parsed = parse_fields(rule, msg, mt)
        if parsed is None:
            out["events"].append(("modlog.%s.unparsed" % rule["name"], hour, i, {"text": line[:RAW_CAP]}))
            continue
        fields, extra = parsed
        kind = fields.get(rule["kind_field"]) if rule["kind_field"] else None
        out["records"].append({"line": i, "rule": rule, "kind": kind, "fields": fields, "extra": extra,
                               "hour": hour})
    return out


# ---------------------------------------------------------------- timelines

def timelines(dated, min_drop):
    """dated: [(line, hour, wall)] in file order -> [{first, last, branch, line}]; a drop > min_drop = reload.

    Smaller drops (engine lines written out of order) are counted, not cut."""
    items, disorder = [], 0
    for ln, h, _w in dated:
        if not items:
            items.append({"first": h, "last": h, "branch": None, "line": ln})
        elif h < items[-1]["last"] - min_drop:
            items.append({"first": h, "last": h, "branch": h, "line": ln})
        elif h < items[-1]["last"]:
            disorder += 1
        cur = items[-1]
        cur["first"], cur["last"] = min(cur["first"], h), max(cur["last"], h)
    return items, disorder


def timeline_of(items, line):
    starts = [it["line"] for it in items]
    return max(0, bisect.bisect_right(starts, line) - 1)


def surviving(items, recs):
    """The records of the surviving history: the last timeline, and of each earlier one what precedes the
    reloads after it."""
    cut = None
    keep = set()
    for k in range(len(items) - 1, -1, -1):
        for idx, r in enumerate(recs):
            if r["tl"] == k and (cut is None or r["hour"] < cut):
                keep.add(idx)
        b = items[k]["branch"]
        if b is not None:
            cut = b if cut is None else min(cut, b)
    return [r for idx, r in enumerate(recs) if idx in keep]


# ---------------------------------------------------------------- conditions

class Facts(object):
    """What conditions are evaluated on: records and series points of the surviving history."""

    def __init__(self, records, points, milestone_status=None, last_hour=None, terminal=False):
        self.records = records                 # [{rule, kind, fields, hour, line}]
        self.points = points                   # {(metric, entity): [(hour, value)] sorted}
        self.milestones = milestone_status or {}
        self.last_hour = last_hour             # the latest game hour the surviving history reached
        self.terminal = terminal               # the end condition holds: nothing more will be written

    def entities(self, metric):
        return sorted(e for (mid, e) in self.points if mid == metric)


def _in_range(h, c):
    if h is None:
        return False
    if "from" in c and h < date_hour(str(c["from"])):
        return False
    if "before" in c and h >= date_hour(str(c["before"])):
        return False
    return True


def _event_like(c):
    return isinstance(c, dict) and ("event" in c or (isinstance(c.get("any"), list) and c["any"]
                                                     and all(isinstance(x, dict) and "event" in x for x in c["any"])))


def _resolving_record(c, facts):
    """The earliest record that makes an event condition (or an any of events) true."""
    recs = [r for r in (_first_event(x, facts) for x in (c["any"] if "any" in c else [c])) if r is not None]
    return min(recs, key=lambda r: (r["hour"], r["line"])) if recs else None


def _first_event(c, facts):
    """The first record an event condition matches (or None)."""
    e = c["event"]
    for r in facts.records:
        if r["rule"]["name"] != e["rule"] or (e.get("kind") is not None and r["kind"] != e["kind"]):
            continue
        ok = True
        for k, want in (e.get("where") or {}).items():
            have = r["fields"].get(k)
            if isinstance(want, list):
                ok = ok and have in [str(x) for x in want]
            elif want == "*":
                ok = ok and have not in (None, "")
            else:
                ok = ok and have == str(want)
        if ok and _in_range(r["hour"], c):
            return r
    return None


def evaluate(c, facts):
    """-> (bool, first hour or None)."""
    if "event" in c:
        r = _first_event(c, facts)
        return (True, r["hour"]) if r is not None else (False, None)
    if "threshold" in c:
        t = c["threshold"]
        if "at" in c:
            lo, hi = _period(c["at"])
            for h, v in facts.points.get((t["metric"], t["entity"]), []):
                if lo <= h <= hi:
                    return bool(OPS[t["op"]](v, float(t["value"]))), h
            return False, None
        for h, v in facts.points.get((t["metric"], t["entity"]), []):
            if OPS[t["op"]](v, float(t["value"])) and _in_range(h, c):
                return True, h
        return False, None
    if "all" in c:
        t = c["all"]
        pairs = [(x["metric"], x["entity"]) for x in t["metrics"]] if t.get("metrics") else \
            [(t["metric"], e) for e in (t.get("entities") or facts.entities(t["metric"]))]
        if not pairs:
            return False, None
        series = [dict(facts.points.get(p, [])) for p in pairs]
        for h in sorted(set(series[0]).intersection(*series[1:])):
            if _in_range(h, c) and all(OPS[t["op"]](s[h], float(t["value"])) for s in series):
                return True, h
        return False, None
    if "milestone" in c:
        st = facts.milestones.get(c["milestone"]) or {}
        return st.get("status") == c.get("status", "met"), st.get("hour")
    if "not" in c:
        ok, _h = evaluate(c["not"], facts)
        return not ok, None
    if "any" in c:
        hits = [evaluate(x, facts) for x in c["any"]]
        hours = [h for ok, h in hits if ok and h is not None]
        return any(ok for ok, _h in hits), (min(hours) if hours else None)
    if "every" in c:
        hits = [evaluate(x, facts) for x in c["every"]]
        hours = [h for ok, h in hits if h is not None]
        ok = all(o for o, _h in hits)
        return ok, (max(hours) if ok and hours else None)
    raise MapError("unknown condition %r" % (c,))


def _passed(bound, facts):
    return bound is not None and facts.last_hour is not None and facts.last_hour > bound


def settled(c, facts):
    """True when no later line of this log can change the condition's value."""
    if facts.terminal:
        return True
    if "event" in c or "threshold" in c or "all" in c:
        if "at" in c:
            lo, hi = _period(c["at"])
            return evaluate(c, facts)[1] is not None or _passed(hi, facts)
        if evaluate(c, facts)[0]:
            return True                                    # seen; a later line cannot unsee it
        return "before" in c and _passed(date_hour(str(c["before"])) - 1, facts)
    if "milestone" in c:
        st = facts.milestones.get(c["milestone"]) or {}
        return st.get("status") not in (None, "pending")
    if "not" in c:
        return settled(c["not"], facts)
    kids = c.get("any") if "any" in c else c.get("every")
    stop = "any" in c                                      # any: one settled true decides; every: one settled false
    if any(evaluate(x, facts)[0] == stop and settled(x, facts) for x in kids):
        return True
    return all(settled(x, facts) for x in kids)


def _value_at(c, facts):
    """(hour, value) of the first point in a threshold condition's ``at`` period, or (None, None)."""
    t = c["threshold"]
    lo, hi = _period(c["at"])
    for h, v in facts.points.get((t["metric"], t["entity"]), []):
        if lo <= h <= hi:
            return h, v
    return None, None


def _evidence(ms, status, facts):
    """Evidence lines of a milestone -> (list of {label, date, line, fields}, findings, notes)."""
    out, findings, notes = [], [], []
    for ev in ms["evidence"]:
        rec = _first_event(ev, facts)
        if rec is None:
            continue
        out.append({"label": ev["label"], "date": gamehour.text(rec["hour"]) if rec["hour"] is not None else None,
                    "line": rec["line"], "fields": dict(rec["fields"])})
        for fname, rules in ev["fields"].items():
            have = rec["fields"].get(fname)
            for r in rules:
                want = r["value"] if isinstance(r["value"], list) else [r["value"]]
                if have is None or have not in [str(x) for x in want]:
                    continue
                if r.get("on") and status not in r["on"]:
                    continue
                text = "%s: %s=%s" % (ev["label"], fname, have)
                if r.get("finding"):
                    findings.append("%s (%s)" % (r["finding"], text))
                if r.get("note"):
                    notes.append("%s (%s)" % (r["note"], text))
    return out, findings, notes


def harness_verdict(m, harness, terminal):
    """The cause token, its class and the findings the map declares for it."""
    if not harness:
        return None, None, []
    raw = harness.get(m["harness"]["field"]) or harness.get("cause") or harness.get("end") or ""
    token = str(raw).split()[0] if str(raw).split() else None
    cls = next((c for c, toks in m["harness"]["classes"].items() if token in toks), None) if token else None
    if token and cls is None and m["harness"]["classes"]:
        cls = "unknown"
    found = []
    for f in m["harness"]["findings"]:
        if "cause" in f and token not in f["cause"]:
            continue
        if "class" in f and cls != f["class"]:
            continue
        if "terminal" in f and bool(terminal) != bool(f["terminal"]):
            continue
        found.append(f["text"])
    return token, cls, found


def milestone_statuses(m, facts):
    """Evaluate the map's milestones in order (later ones may refer to earlier ones) -> list of dicts."""
    out = []
    for ms in m["milestones"]:
        applicable = True
        if ms["class"] == "conditional":
            applicable, _h = evaluate(ms["condition"], facts)
            if not settled(ms["condition"], facts):
                applicable = "pending"
        ok, h = evaluate(ms["when"], facts)
        status, reason, resolved, value = None, None, None, None
        if ms["bands"]:
            h, value = _value_at(ms["when"], facts)
            ok = value is not None
        if ok and ms["bands"]:
            status = next((b["status"] for b in ms["bands"] if OPS[b["op"]](value, float(b["value"]))), "missing")
            if status == "missing":
                reason = "below every band"
        elif ok:
            status = "met"
            if ms["outcome"]:
                rec = _resolving_record(ms["when"], facts)
                resolved = rec["fields"].get(ms["outcome"]["field"]) if rec else None
                status = ms["outcome"]["values"].get(str(resolved), "met") if resolved is not None else "met"
            if status == "met" and h is not None and ms["window"]:
                lo, hi = ms["window"]
                if lo is not None and h < lo or hi is not None and h > hi:
                    status = "outside_window"
            if status == "met" and h is not None and ms["not_before"] is not None and h < ms["not_before"]:
                status = "too_early"
        elif ms["stalled"] is not None and evaluate(ms["stalled"], facts)[0]:
            status, reason, h = "skipped", ms["stalled_reason"], evaluate(ms["stalled"], facts)[1]
        else:
            hi = ms["window"][1] if ms["window"] else None
            open_ = not facts.terminal and not settled(ms["when"], facts) and not _passed(hi, facts)
            if ms["bands"] and not facts.terminal:
                open_ = not _passed(_period(ms["when"]["at"])[1], facts)
            if ms["class"] in ("optional", "recorded"):
                status = "not_recorded"
            elif applicable == "pending" or (open_ and applicable):
                status = "pending"
                seen = [ev for ev in ms["evidence"] if ev["pending"] and _first_event(ev, facts) is not None]
                if seen:
                    reason = seen[0]["pending"]
            elif ms["class"] == "required" or applicable:
                status = "missing"
            else:
                status = "not_applicable"
        row = {"name": ms["name"], "label": ms["label"], "class": ms["class"], "applicable": applicable,
               "status": status, "hour": h, "date": gamehour.text(h) if h is not None else None,
               "window": [gamehour.text(x) if x is not None else None for x in ms["window"]] if ms["window"]
               else None}
        if reason:
            row["reason"] = reason
        if resolved is not None:
            row["resolved"] = resolved
        if ms["untested"]:
            row["untested"] = list(ms["untested"])
        if value is not None:
            row["value"] = value
        if ms["evidence"]:
            row["evidence"], findings, notes = _evidence(ms, status, facts)
            if findings:
                row["findings"] = findings
            if notes:
                row["notes"] = notes
        facts.milestones[ms["name"]] = row
        out.append(row)
    return out


# ---------------------------------------------------------------- the import

def target_partition(m):
    return "omni" if m["visibility"] == "OMNI" else "library"


def open_target(library_path, m, role=None):
    """The store this map's data belong in: the omni file beside the library for OMNI maps."""
    if target_partition(m) == "omni":
        return store.open_omni(library_path, role=role)
    return store.open_store(library_path, role=role)


def _series_values(rule, rec):
    """-> [(metric, entity, raw text)] of one record."""
    out = []
    for s in rule["series"]:
        if s["kinds"] and rec["kind"] not in s["kinds"]:
            continue
        if s["field"]:
            if s["field"] not in rec["fields"]:
                continue                           # missing stays missing
            if s["entity_field"]:
                ev = rec["fields"].get(s["entity_field"])
                if not ev:
                    continue
                ent = "%s:%s" % (s["entity_kind"], ev)
            else:
                ent = s["entity"]
            out.append((s["id"], ent, rec["fields"][s["field"]], s["field"]))
        else:
            for k, v in rec["fields"].items():
                mt = s["pattern"].match(k)
                if mt:
                    out.append((s["id"], "%s:%s" % (s["entity_kind"], mt.group("entity")), v, k))
    return out


def load_harness(harness):
    """The harness record of a run (dict, JSON file path or None) -> dict or None."""
    if harness is None or isinstance(harness, dict):
        return harness
    with open(harness, "r", encoding="utf-8") as f:
        doc = json.load(f)
    if not isinstance(doc, dict):
        raise ValueError("a harness record is a JSON object")
    return doc


def import_game_log(conn, log_path, mapping, run_name=None, label=None, harness=None):
    """Import one game.log through a map (path, dict or compiled map) into ``conn``. One transaction.

    ``harness``: the record the run harness wrote about the run's exit (dict or JSON path); its ``cause`` (or
    ``end``) names why a non-terminal log stopped."""
    harness = load_harness(harness)
    t0 = time.time()
    m = mapping if isinstance(mapping, dict) and "rules" in mapping and "source" in mapping else load_map(mapping)
    want = target_partition(m)
    have = getattr(conn, "partition", "library")
    if have != want:
        raise VisibilityError("map %s holds %s data: they belong in the %s partition, not %s"
                              % (m["name"], m["visibility"], want, have))
    sc = scan_log(m, log_path)
    items, disorder = timelines(sc["dated"], m["reload_min_hours"])
    run_name = run_name or os.path.basename(os.path.dirname(os.path.abspath(log_path))) or "game.log"
    rep = {"importer": IMPORTER, "map": m["name"], "map_sha256": map_sha256(m), "run_name": run_name,
           "points": 0, "series": 0, "events": {}, "unknown_fields": {}, "unknown_kinds": {}, "undated": 0,
           "hour_replacements": 0, "date_disorder": disorder, "report": m["report"]}

    # values per record
    recs = []
    for rec in sc["records"]:
        if rec["hour"] is None:
            rep["undated"] += 1
            sc["events"].append(("modlog.%s.undated" % rec["rule"]["name"], None, rec["line"],
                                 {"fields": rec["fields"]}))
            continue
        rec["tl"] = timeline_of(items, rec["line"])
        recs.append(rec)

    conn.execute("BEGIN IMMEDIATE")
    try:
        old = conn.execute("SELECT id FROM session WHERE run_name=? AND game_pid IS NULL AND game_start_ticks IS "
                           "NULL AND importer=?", (run_name, IMPORTER)).fetchone()
        if old:
            store.delete_session(conn, old[0])
            rep["replaced_session"] = True
        camp = store.get_or_create_campaign(conn, "gamelog:%s:%s" % (m["name"], run_name), m["player_tag"],
                                            mode="observer", label=label)
        sess = conn.execute(
            "INSERT INTO session(campaign_id, build_id, run_name, game_pid, game_start_ticks, origin_save_sha256, "
            "status, clean, first_hour, last_hour, imported_utc, importer) VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
            (camp, None, run_name, None, None, None, "incomplete", 0, None, None, time.time(), IMPORTER)).lastrowid
        tl_ids = []
        for it in items or [{"first": None, "last": None, "branch": None}]:
            parent = tl_ids[-1] if tl_ids else None
            tl_ids.append(conn.execute(
                "INSERT INTO timeline(session_id, parent_id, branch_hour, reason, first_hour, last_hour) "
                "VALUES(?,?,?,?,?,?)", (sess, parent, it["branch"], "start" if parent is None else "reload",
                                        it["first"], it["last"])).lastrowid)
        src = conn.execute("INSERT INTO source(session_id, kind, path, sha256, bytes) VALUES(?,?,?,?,?)",
                           (sess, "game_log", os.path.basename(log_path), sc["sha256"], sc["bytes"])).lastrowid
        map_text = json.dumps(m["source"], sort_keys=True)
        conn.execute("INSERT INTO source(session_id, kind, path, sha256, bytes) VALUES(?,?,?,?,?)",
                     (sess, "log_map", "map:%s" % m["name"], rep["map_sha256"], len(map_text)))
        metric_ids = {mid: store.get_or_create_metric(conn, e, registry_mod.definition_sha256(e))
                      for mid, e in m["metrics"].items()}
        ents, series, buffers, events = {}, {}, {}, []

        def event(kind, hour, line, detail, tl=None):
            events.append((tl_ids[tl] if tl is not None else None, src, hour, None, kind,
                           ("line %d" % line) if line else kind,
                           json.dumps(dict(detail, line=line), separators=(",", ":"), ensure_ascii=False)))
            rep["events"][kind] = rep["events"].get(kind, 0) + 1

        for kind, hour, line, detail in sc["events"]:
            event(kind, hour, line, detail, timeline_of(items, line) if items and hour is not None else None)
        for rec in recs:
            rule, h, tl = rec["rule"], rec["hour"], rec["tl"]
            used = {rule["kind_field"]} | rule["ignore"]
            vals = _series_values(rule, rec)
            for mid, ent, raw, field in vals:
                used.add(field)
                s_ent = [s["entity_field"] for s in rule["series"] if s["entity_field"]]
                used.update(s_ent)
                v = number(raw)
                if v is None:
                    event("modlog.%s.value_unparsed" % rule["name"], h, rec["line"],
                          {"field": field, "value": str(raw)[:RAW_CAP]}, tl)
                    continue
                sk = (mid, ent, tl)
                sid = series.get(sk)
                if sid is None:
                    sid = store.get_or_create_series(conn, metric_ids[mid], store.get_or_create_entity(conn, ent,
                                                     ents), tl_ids[tl], src)
                    series[sk] = sid
                    buffers[sid] = {}
                if h in buffers[sid]:
                    rep["hour_replacements"] += 1          # the later line of the same hour wins
                buffers[sid][h] = (h, v, 0)
                rec.setdefault("values", []).append((mid, ent, v))
            if not vals:
                # a line of a non-series kind: an event with all its fields
                k = rec["kind"] if rec["kind"] is not None else "line"
                if rule["kind_field"] and rec["kind"] not in rule["event_kinds"]:
                    rep["unknown_kinds"][k] = rep["unknown_kinds"].get(k, 0) + 1
                d = {"fields": rec["fields"]}
                if rec["extra"]:
                    d["tokens"] = rec["extra"]
                event("modlog.%s.%s" % (rule["name"], k), h, rec["line"], d, tl)
                continue
            unknown = {k: v for k, v in rec["fields"].items() if k not in used}
            if unknown or rec["extra"]:
                d = {"fields": unknown, "kind": rec["kind"]}
                if rec["extra"]:
                    d["tokens"] = rec["extra"]
                event("modlog.%s.unknown_fields" % rule["name"], h, rec["line"], d, tl)
                for k in list(unknown) + (["(tokens)"] if rec["extra"] else []):
                    rep["unknown_fields"][k] = rep["unknown_fields"].get(k, 0) + 1
        for sid, rows in buffers.items():
            store.put_points(conn, sid, rows.values())
        rep["series"] = len(series)
        rep["points"] = sum(len(r) for r in buffers.values())

        # the surviving history: milestones, end, classification, tests
        alive = surviving(items, recs) if items else []
        pts = {}
        for r in alive:
            for mid, ent, v in r.get("values", []):
                pts.setdefault((mid, ent), {})[r["hour"]] = v
        facts = Facts(alive, {k: sorted(v.items()) for k, v in pts.items()},
                      last_hour=max((r["hour"] for r in alive), default=None))
        milestone_statuses(m, facts)                           # a first pass: the end may name milestones
        terminal, end_h = evaluate(m["end"], facts) if m["end"] else (False, None)
        facts.terminal, facts.milestones = terminal, {}
        rep["milestones"] = milestone_statuses(m, facts)
        label_ = m["default_label"]
        for c in m["classification"]:
            if evaluate(c["when"], facts)[0]:
                label_ = c["label"]
                break
        rep["tests"] = []
        for t in m["tests"]:
            row = {"name": t["name"], "passed": evaluate(t["when"], facts)[0], "settled": settled(t["when"], facts)}
            if t.get("untested"):
                row["untested"] = list(t["untested"])
            rep["tests"].append(row)
        token, cause_class, harness_findings = harness_verdict(m, harness, terminal)
        cause = None
        if not terminal:
            cause = token or ("crash_marker_in_log" if sc["crash_lines"] else ("no_harness_record" if harness is None
                                                                             else "unknown"))
        crash = [c for c in sc["crash_lines"]]
        end = "clean_end" if terminal else ("crash" if crash else "non_terminal")
        hours = [h for _l, h, _w in sc["dated"]]
        walls = sc["walls"]
        game_days = sum(it["last"] - it["first"] for it in items) / 24.0 if items else 0.0
        real = (walls[-1] - walls[0]) if len(walls) >= 2 else None
        rep["summary"] = {
            "first_date": gamehour.text(min(hours)) if hours else None,
            "last_date": gamehour.text(hours[-1]) if hours else None,
            "max_date": gamehour.text(max(hours)) if hours else None,
            "real_seconds": real, "midnight_wraps": sc["wraps"],
            "game_days_per_real_hour": round(game_days / (real / 3600.0), 3) if real else None,
            "end": end, "terminal": terminal, "end_date": gamehour.text(end_h) if end_h is not None else None,
            "classification": label_, "cause": cause, "harness": harness, "harness_cause": token,
            "cause_class": cause_class, "harness_findings": harness_findings,
            "crash_lines": crash[:20], "truncated_line": sc["truncated_line"],
            "timelines": len(items), "reloads": [gamehour.text(it["branch"]) for it in items[1:]],
            "lines": sc["lines"], "matched": sc["matched"], "undated": rep["undated"]}
        problem = _problem(sum(sc["matched"].values()), rep["undated"], rep["points"])
        if problem and m["metrics"]:        # a map of events only stores no values by design
            rep["summary"]["problem"] = problem
        for ms in rep["milestones"]:
            event("milestone.%s" % ms["name"], ms["hour"], None, ms,
                  len(items) - 1 if items and ms["hour"] is not None else None)
        event("run.classification", None, None, {"label": label_, "end": end, "tests": rep["tests"]})
        conn.executemany("INSERT INTO event(timeline_id, source_id, hour, utc, kind, summary, detail) "
                         "VALUES(?,?,?,?,?,?,?)", events)
        conn.execute("UPDATE session SET status=?, first_hour=?, last_hour=? WHERE id=?",
                     ("complete" if terminal else "incomplete", min(hours) if hours else None,
                      max(hours) if hours else None, sess))
        rep["session_id"] = sess
        rep["seconds"] = round(time.time() - t0, 3)
        conn.execute("INSERT INTO import_log(session_id, utc, report) VALUES(?,?,?)",
                     (sess, time.time(), json.dumps(rep, sort_keys=True)))
        conn.execute("COMMIT")
    except BaseException:
        conn.execute("ROLLBACK")
        raise
    return rep


def import_report(conn, session):
    """The import report of a game_log session (None for other sessions)."""
    row = conn.execute("SELECT report FROM import_log WHERE session_id=? ORDER BY id DESC LIMIT 1",
                       (session,)).fetchone()
    if not row:
        return None
    rep = json.loads(row[0])
    return rep if rep.get("importer") == IMPORTER else None
