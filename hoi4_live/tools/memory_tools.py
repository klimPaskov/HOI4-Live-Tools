"""Observations of the current game. No tool accepts a PID, path or native method name."""

from ..errors import ToolError
from ..platform.native_reader import clock, economy_fields
from .registry import ToolResult, tool

READS = {"overview": "hoi4_overview", "economy": "hoi4_economy", "divisions": "hoi4_army",
         "research": "hoi4_research", "focus": "hoi4_focus_completed", "events": "hoi4_events"}
MEMBERSHIP = {"research": "researched", "focus": "completed"}


def _membership(reader, query):
    """Return all completed IDs or refuse the whole read if successive pages disagree."""
    field = MEMBERSHIP[query]
    tool = READS[query]

    def torn():
        return ToolError(f"The completed {query} list changed or was incomplete. Pause the game and retry.",
                         {"error": "torn_read", "source": "native"})

    with reader._lock:
        page = first = reader.read(tool)
        key, client = reader._key, reader._client
        count = first.get(field + "_count")
        if type(count) is not int or count < 0:
            raise torn()
        rows, seen = [], set()
        while True:
            part = page.get(field)
            if (not isinstance(part, list) or type(page.get("offset")) is not int or page["offset"] != len(rows)
                    or key != reader._key or client is not reader._client
                    or any(page.get(k) != first.get(k) for k in
                           ("date", "build_id", "player", field + "_count", "research_slots", "slots", "active_key"))):
                raise torn()
            for row in part:
                name = row.get("id") if field == "researched" and isinstance(row, dict) else row
                if not isinstance(name, str) or not name or name in seen:
                    raise torn()
                seen.add(name)
            rows.extend(part)
            offset = page.get("next_offset")
            if offset is None:
                if len(rows) != count:
                    raise torn()
                result = dict(first, next_offset=None)
                result[field] = rows
                result.pop("limit", None)
                return result
            if (not part or type(offset) is not int or offset != len(rows) or offset >= count
                    or not first.get("build_id") or not isinstance(first.get("date"), dict)
                    or type(first["date"].get("raw")) is not int):
                raise torn()
            page = reader.read(tool, {"offset": offset})


@tool("hoi4_memory",
      "Read the current player, clock, economy, divisions, research, national focus or open events without "
      "moving the mouse. Only fields verified on this system are returned. The default is the player snapshot.",
      {"properties": {"query": {"type": "string", "enum": ["snapshot", *READS], "default": "snapshot"}}},
      family="understanding", lock="none", phase=8,
      examples=[{"args": {"query": "economy"}}, {"args": {"query": "divisions"}}])
def hoi4_memory(session, args):
    query = args.get("query", "snapshot")
    if query in READS:
        data = (_membership(session.native_reader, query) if query in MEMBERSHIP
                else session.native_reader.read(READS[query]))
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
