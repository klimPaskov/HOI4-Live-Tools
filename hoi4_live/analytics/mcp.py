"""The bounded analytics MCP tools (DESIGN.md 6, milestone M2): hoi4_metrics, hoi4_series, hoi4_events_query.

Server-neutral: ``TOOLS`` are the tool definitions, ``call(name, args, role, store_path)`` answers one call as
``{"isError": bool, "body": ...}``. The play server (``hoi4_live/play``) and the Python stdio server
(``hoi4_live/tools/analytics_tools.py``) register them; a native runtime can run ``python -m
hoi4_live.analytics.mcp`` (one JSON request on stdin, one answer on stdout).

The role is never a tool argument. ``resolve_role`` takes it from the launch environment
(``HOI4_ANALYTICS_ROLE``) or the run's ``session.json`` (``analytics_role``), and a campaign session is always
``player`` whatever they say. A player never reads an OMNI metric and never opens the omni partition.
"""

import json
import os
import sys

from . import gamehour, registry as registry_mod
from .query import AGGS, EVENTS_PAGE_MAX, METRIC_PAGE_MAX, POINTS_MAX, STEPS, get_series, list_metrics, query_events
from .store import ROLE_ENV, ROLES, VisibilityError, open_store

STORE_ENV = "HOI4_ANALYTICS_STORE"
SERIES_METRICS_MAX = 8
CAMPAIGN_MODES = ("fair", "meta", "campaign")
DATE = {"type": "string", "description": "game date YYYY.MM.DD.HH (or YYYY.M.D)"}

TOOLS = [
    {"name": "hoi4_metrics",
     "description": "Campaign analytics: the metric registry with what the store holds for each metric (points, "
                    "series, first/last game hour), at most 50 per page. Filter by domain, text, visibility or "
                    "status; page with offset. Read-only; never touches the game.",
     "inputSchema": {"type": "object", "properties": {
         "domain": {"type": "string"}, "text": {"type": "string"},
         "visibility": {"type": "string", "enum": ["OWN", "SEEN", "OMNI", "OPS"]},
         "status": {"type": "string", "enum": ["active", "estimated", "needs_binding", "no_source", "unregistered"]},
         "limit": {"type": "integer", "minimum": 1, "maximum": METRIC_PAGE_MAX},
         "offset": {"type": "integer", "minimum": 0}}, "additionalProperties": False}},
    {"name": "hoi4_series",
     "description": "Campaign analytics: time series of 1 to 8 metrics from the store, at most 16 series per "
                    "metric and 2,000 points in all (coarsened raw > day > week > month with downsampled:true "
                    "before anything is cut). Missing samples stay missing; values to 4 significant digits; every "
                    "result names its unit, visibility and provenance. Entity is a key (country:GER) or a prefix "
                    "ending in ':' (equipment:). Read-only.",
     "inputSchema": {"type": "object", "properties": {
         "metrics": {"type": "array", "minItems": 1, "maxItems": SERIES_METRICS_MAX, "items": {"type": "string"}},
         "entity": {"type": "string"}, "session": {"type": "integer", "minimum": 1},
         "from": DATE, "to": DATE,
         "step": {"type": "string", "enum": list(STEPS)}, "agg": {"type": "string", "enum": list(AGGS)},
         "max_points": {"type": "integer", "minimum": 1, "maximum": POINTS_MAX}},
         "required": ["metrics"], "additionalProperties": False}},
    {"name": "hoi4_events_query",
     "description": "Campaign analytics: recorded events (decisions, executor actions, issues, escalations, "
                    "outcomes) in game-time order, at most 100 per page with a cursor; kind is a prefix "
                    "(decision., action.Verified, issue.open). Returns id, hour, date, kind and a summary of at "
                    "most 200 characters, never the raw record. Read-only.",
     "inputSchema": {"type": "object", "properties": {
         "kind": {"type": "string"}, "from": DATE, "to": DATE, "text": {"type": "string"},
         "session": {"type": "integer", "minimum": 1},
         "limit": {"type": "integer", "minimum": 1, "maximum": EVENTS_PAGE_MAX},
         "cursor": {"type": "string"}}, "additionalProperties": False}},
]
NAMES = frozenset(t["name"] for t in TOOLS)


def error(code, message):
    return {"isError": True, "body": {"error": {"code": code, "message": message}}}


RUN_STORE = "analytics.sqlite"


def _read_json(path):
    try:
        with open(path, "r", encoding="utf-8") as f:
            doc = json.load(f)
        return doc if isinstance(doc, dict) else {}
    except (OSError, ValueError):
        return {}


def is_campaign_run(run_dir):
    """A run folder that records a campaign (run_spec mode fair/meta, or session.json mode campaign)."""
    if not run_dir:
        return False
    spec = _read_json(os.path.join(run_dir, "run_spec.json"))
    sess = _read_json(os.path.join(run_dir, "session.json"))
    for mode in (spec.get("mode"), sess.get("mode"), sess.get("kind")):
        if isinstance(mode, str) and mode.lower() in CAMPAIGN_MODES:
            return True
    return False


def resolve_role(env=None, run_dir=None, campaign=None, default="player"):
    """The analytics role of a server session: never from a tool argument.

    Order: a campaign session is ``player``; else the launch environment's HOI4_ANALYTICS_ROLE; else the run's
    session.json ``analytics_role``; else ``default``. An unknown role falls back to ``player``."""
    env = os.environ if env is None else env
    if campaign is None:
        campaign = is_campaign_run(run_dir)
    if campaign:
        return "player"
    role = (env.get(ROLE_ENV) or "").strip()
    if not role and run_dir:
        role = str(_read_json(os.path.join(run_dir, "session.json")).get("analytics_role") or "").strip()
    role = role or default
    return role if role in ROLES else "player"


def default_store(env=None, base=None):
    """HOI4_ANALYTICS_STORE, else <base>/analytics/library.sqlite (base: an install's artifacts folder)."""
    env = os.environ if env is None else env
    if env.get(STORE_ENV):
        return env[STORE_ENV]
    if base:
        return os.path.join(base, "analytics", "library.sqlite")
    return None


def _hour(args, key):
    v = args.get(key)
    return None if v in (None, "") else gamehour.hour(v)


def _metrics(conn, args, reg):
    return list_metrics(conn, reg, domain=args.get("domain"), text=args.get("text"),
                        visibility=args.get("visibility"), status=args.get("status"),
                        limit=args.get("limit") or METRIC_PAGE_MAX, offset=args.get("offset") or 0)


def _series(conn, args, reg, role):
    metrics = args.get("metrics") or []
    if not isinstance(metrics, list) or not 1 <= len(metrics) <= SERIES_METRICS_MAX:
        return error("invalid_arguments", "metrics lists 1 to %d metric ids" % SERIES_METRICS_MAX)
    if role == "player":
        for mid in metrics:
            vis = (reg.get(mid) or {}).get("visibility")
            row = conn.execute("SELECT visibility FROM metric WHERE key=? ORDER BY version DESC LIMIT 1",
                               (mid,)).fetchone()
            if vis == "OMNI" or (row and row[0] == "OMNI"):
                return error("visibility_refused",
                             "%s is an OMNI (omniscient, test-only) metric; a player session may not read it" % mid)
    budget = int(args.get("max_points") or POINTS_MAX)
    per = max(1, min(POINTS_MAX, budget) // len(metrics))
    results, missing = [], []
    for mid in metrics:
        try:
            results.append(get_series(conn, mid, entity=args.get("entity"), session=args.get("session"),
                                      from_hour=_hour(args, "from"), to_hour=_hour(args, "to"),
                                      step=args.get("step") or "raw", agg=args.get("agg") or "last",
                                      max_points=per))
        except KeyError:
            missing.append(mid)
    body = {"results": results, "max_points_per_metric": per}
    if missing:
        body["no_data"] = missing
    return {"isError": not results, "body": body}


def call(name, args, role, store_path, registry=None):
    """One tool call -> {"isError", "body"}. Never raises for a bad request."""
    args = dict(args or {})
    if name not in NAMES:
        return error("tool_not_available", "%s is not an analytics tool" % name)
    if role not in ROLES:
        return error("visibility_refused", "unknown analytics role %r" % (role,))
    if not store_path or not os.path.isfile(store_path):
        return error("no_store", "no analytics store yet: import a run with "
                                 "python -m hoi4_live.analytics import RUN_DIR --store STORE, or set %s" % STORE_ENV)
    try:
        reg = registry if registry is not None else registry_mod.load()
        conn = open_store(store_path, role=role)
    except VisibilityError as exc:
        return error("visibility_refused", str(exc))
    except Exception as exc:  # a broken or newer store answers as an error, never a crash
        return error("store_unavailable", "%s: %s" % (type(exc).__name__, exc))
    try:
        if name == "hoi4_metrics":
            body = _metrics(conn, args, reg)
            body["role"] = role
            return {"isError": False, "body": body}
        if name == "hoi4_series":
            out = _series(conn, args, reg, role)
            if not out["isError"]:
                out["body"]["role"] = role
            return out
        body = query_events(conn, kind_prefix=args.get("kind"), from_hour=_hour(args, "from"),
                            to_hour=_hour(args, "to"), text=args.get("text"),
                            limit=args.get("limit") or EVENTS_PAGE_MAX, cursor=args.get("cursor"),
                            session=args.get("session"))
        body["role"] = role
        return {"isError": False, "body": body}
    except VisibilityError as exc:
        return error("visibility_refused", str(exc))
    except (KeyError, ValueError) as exc:
        return error("invalid_arguments", str(exc).strip("'\""))
    finally:
        conn.close()


def main(argv=None, stdin=None, stdout=None):
    """One request {"name","arguments"} on stdin -> one answer on stdout. Role and store come from the
    environment (HOI4_ANALYTICS_ROLE, HOI4_ANALYTICS_STORE) and --run RUN_DIR; never from the request."""
    import argparse
    p = argparse.ArgumentParser(prog="python -m hoi4_live.analytics.mcp")
    p.add_argument("--run", help="run folder whose run_spec.json/session.json set the session's role")
    p.add_argument("--list", action="store_true", help="print the tool definitions")
    a = p.parse_args(argv)
    stdin = stdin or sys.stdin
    stdout = stdout or sys.stdout
    if a.list:
        stdout.write(json.dumps({"tools": TOOLS}) + "\n")
        return 0
    try:
        req = json.loads(stdin.read() or "{}")
    except ValueError:
        req = {}
    role = resolve_role(run_dir=a.run, default="player")
    store_path = default_store()
    if not store_path and a.run and os.path.exists(os.path.join(a.run, RUN_STORE)):
        store_path = os.path.join(a.run, RUN_STORE)      # the run's own series store, written live during the game
    out = call(req.get("name"), req.get("arguments"), role, store_path)
    stdout.write(json.dumps(out, ensure_ascii=False) + "\n")
    return 1 if out["isError"] else 0


if __name__ == "__main__":
    sys.exit(main())
