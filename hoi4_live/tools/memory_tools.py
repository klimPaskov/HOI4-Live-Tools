"""Observations of the current game. No tool accepts a PID, path or native method name."""

from ..errors import ToolError
from ..platform.native_reader import clock, economy_fields
from .registry import ToolResult, tool

READS = {"overview": "hoi4_overview", "economy": "hoi4_economy", "divisions": "hoi4_army",
         "research": "hoi4_research", "focus": "hoi4_focus_completed", "events": "hoi4_events"}


@tool("hoi4_memory",
      "Read the current player, clock, economy, divisions, research, national focus or open events without "
      "moving the mouse. Only fields verified on this system are returned. The default is the player snapshot.",
      {"properties": {"query": {"type": "string", "enum": ["snapshot", *READS], "default": "snapshot"}}},
      family="understanding", lock="none", phase=8,
      examples=[{"args": {"query": "economy"}}, {"args": {"query": "divisions"}}])
def hoi4_memory(session, args):
    query = args.get("query", "snapshot")
    if query in READS:
        data = session.native_reader.read(READS[query])
        if query == "overview":
            data.update(clock(data))
        elif query == "economy":
            data.update(economy_fields(data))
        return ToolResult(f"Live {query}", data)
    snapshot = session.memory_snapshot()
    country = snapshot.get("country") or {}
    return ToolResult("memory: " + (country.get("name") or "played country unavailable"), snapshot)


@tool("hoi4_factories",
      "Rank countries by the factories in the states they own. Each row gives civilian factories, military "
      "factories and dockyards. Give a country tag to check just its row. Test mode only. Trade and occupation "
      "can change what a country can use.",
      {"properties": {
          "country": {"type": "string", "pattern": "^[A-Za-z0-9]{3}$"},
          "sort": {"type": "string", "enum": ["military", "civilian", "naval"], "default": "military"},
          "limit": {"type": "integer", "minimum": 1, "maximum": 4096}}},
      family="understanding", lock="none", test_only=True, phase=8,
      examples=[{"args": {"sort": "military", "limit": 5}}, {"args": {"country": "GER"}}])
def hoi4_factories(session, args):
    data = session.native_reader.read("hoi4_factories")
    if data.get("visibility") or data.get("date_moved_during_read"):
        raise ToolError("A complete, single-hour world ranking is unavailable. Check the game's test mode and retry.")
    sort = args["sort"]
    rows = sorted(data["countries"], key=lambda row: (-row["owned"][sort], row["tag"]))
    if "country" in args:
        tag = args["country"].upper()
        rows = [row for row in rows if row["tag"] == tag]
        data.update(country=tag, owns_states=bool(rows))
        if not rows:
            data.update(countries=[], returned=0)
            return ToolResult(f"No state is owned by {tag}. A country without land can still exist.", data)
    data["countries"] = rows[:args.get("limit")]
    data["sort"] = sort
    data["returned"] = len(data["countries"])
    return ToolResult(f"{len(rows)} countries ranked by {sort} factories in owned states", data)


@tool("hoi4_flags",
      "Read script flags and variables for a country (default player), state or the whole game. "
      "Choose one scope. Query filters names. Test mode only.",
      {"properties": {"country": {"type": "string", "maxLength": 8},
                      "state": {"type": "integer", "minimum": 1}, "global": {"type": "boolean"},
                      "query": {"type": "string", "maxLength": 128},
                      "limit": {"type": "integer", "minimum": 1, "maximum": 5000}}},
      family="understanding", lock="none", test_only=True, phase=8,
      examples=[{"args": {"global": True}}, {"args": {"country": "GER"}}])
def hoi4_flags(session, args):
    data = session.native_reader.read("hoi4_flags", args)
    return ToolResult(f"{data['flag_count']} flags and {data['variable_count']} variables before filtering", data)
