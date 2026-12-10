"""hoi4_metrics, hoi4_series, hoi4_events_query: the bounded campaign-analytics queries (hoi4_live.analytics.mcp).

Read-only, no game access. The role comes from the session: campaign mode is always ``player``; otherwise the
launch environment's HOI4_ANALYTICS_ROLE (default ``analyst``). The store is HOI4_ANALYTICS_STORE or
<artifacts>/analytics/library.sqlite."""

from ..analytics import mcp
from ..errors import ToolError
from .registry import tool

_BY_NAME = {t["name"]: t for t in mcp.TOOLS}


def session_role(session):
    campaign = getattr(session, "mode", "test") == "campaign" or getattr(session, "_campaign_latched", False)
    return mcp.resolve_role(campaign=campaign, default="analyst")


def _store(session):
    cfg = getattr(session, "cfg", None)
    return mcp.default_store(base=getattr(cfg, "artifacts_dir", None))


def _answer(name, session, args):
    out = mcp.call(name, args, session_role(session), _store(session))
    if out["isError"]:
        err = out["body"].get("error") or {}
        raise ToolError(err.get("message") or "analytics call failed", details={"code": err.get("code")})
    return out["body"]


def _register(name):
    spec = _BY_NAME[name]

    @tool(name, spec["description"], schema=dict(spec["inputSchema"]), family="analytics", lock="none", phase=8)
    def handler(session, args):
        return _answer(name, session, args)

    return handler


hoi4_metrics = _register("hoi4_metrics")
hoi4_series = _register("hoi4_series")
hoi4_events_query = _register("hoi4_events_query")
