"""One call for agents: the economy analysis of a record (industrial capacity over time, per country).

``economy_analysis(reader, record, baseline=None)`` answers, for every country the record holds, the daily
military and naval IC series (``ind.ic.mil``, ``ind.ic.nav``) as a summary (first and last day, mean, total,
trend by month) and names every missing day instead of skipping it. With a baseline record it adds the
comparison per country and series: the difference of the means, the ratio, and the first day the two diverge.
An empty series is reported as ``status: "empty"``, never as zeros; a series with gaps as ``status: "gaps"``.

The series store is not in this module. ``reader`` is any object with two methods (the interface a series store
binds to):

    countries(record)            -> list of country tags that have series in the record
    daily(record, country, name) -> {"YYYY.MM.DD": value} for the days that have a value, plus optional
                                    source label via ``source(record, country, name)`` (default "unknown")

``TOOLS`` and ``call(name, args, reader)`` follow the other analytics tool modules (server-neutral)."""

import datetime

NAMES = ("ind.ic.mil", "ind.ic.nav")
DIVERGE_REL = 0.01
DIVERGE_ABS = 0.0
TOOL = "hoi4_economy_analysis"


def _day(text):
    y, m, d = (int(x) for x in text.split(".")[:3])
    return datetime.date(y, m, d)


def _days(first, last):
    out, d = [], first
    while d <= last:
        out.append(d)
        d += datetime.timedelta(days=1)
    return out


def _fmt(d):
    return "%04d.%02d.%02d" % (d.year, d.month, d.day)


def _months(first, last):
    out, y, m = [], first.year, first.month
    while (y, m) <= (last.year, last.month):
        out.append(datetime.date(y, m, 1))
        y, m = (y + 1, 1) if m == 12 else (y, m + 1)
    return out


def _summary(values, source, step="day", kind="exact"):
    if not values:
        return {"status": "empty", "days": 0, "missing_days": [], "source": source, "kind": kind}
    days = sorted(_day(k) for k in values)
    have = {_day(k): v for k, v in values.items()}
    expected = _months(days[0], days[-1]) if step == "month" else _days(days[0], days[-1])
    missing = [_fmt(d) for d in expected if d not in have]
    vs = [have[d] for d in days]
    months = {}
    for d in days:
        months.setdefault("%04d.%02d" % (d.year, d.month), []).append(have[d])
    return {"status": "gaps" if missing else "ok", "days": len(days), "first": _fmt(days[0]), "last": _fmt(days[-1]),
            "mean": round(sum(vs) / len(vs), 3), "total": round(sum(vs), 3), "missing_days": missing,
            "monthly_mean": {m: round(sum(v) / len(v), 3) for m, v in sorted(months.items())}, "source": source,
            "kind": kind, "step": step}


def _compare(a, b):
    """Difference b - a over the days both have a value (missing stays missing)."""
    common = sorted(set(a) & set(b), key=_day)
    if not common:
        return {"status": "no_common_days"}
    diffs = [(k, b[k] - a[k]) for k in common]
    first = None
    for k, dv in diffs:
        if abs(dv) > max(DIVERGE_ABS, DIVERGE_REL * abs(a[k])):
            first = k
            break
    ma = sum(a[k] for k in common) / len(common)
    mb = sum(b[k] for k in common) / len(common)
    return {"status": "ok", "common_days": len(common), "mean_baseline": round(ma, 3), "mean_record": round(mb, 3),
            "mean_difference": round(mb - ma, 3), "ratio": round(mb / ma, 4) if ma else None,
            "first_divergence": first}


def economy_analysis(reader, record, baseline=None, countries=None, names=NAMES, step="day"):
    """``step`` "month": the series hold one value per month (keys ``YYYY.MM.01``) and a missing month is named
    like a missing day. Each series says whether it is ``exact`` or an estimate (``reader.kind``, default
    exact), and the result lists the names of each in ``exact_series`` and ``estimate_series``."""
    if step not in ("day", "month"):
        raise ValueError("step must be day or month")
    tags = sorted(countries) if countries else sorted(reader.countries(record))
    out = {"record": record, "baseline": baseline, "countries": {}, "problems": []}
    if not tags:
        out["problems"].append("the record holds no country series")
    for tag in tags:
        entry = {}
        for name in names:
            values = reader.daily(record, tag, name)
            src = reader.source(record, tag, name) if hasattr(reader, "source") else "unknown"
            kind = reader.kind(record, tag, name) if hasattr(reader, "kind") else "exact"
            row = _summary(values, src, step, kind)
            if baseline is not None:
                base = reader.daily(baseline, tag, name)
                row["vs_baseline"] = _compare(base, values) if base and values else {"status": "no_data"}
            if row["status"] != "ok":
                out["problems"].append("%s %s: %s" % (tag, name, row["status"]))
            entry[name] = row
        out["countries"][tag] = entry
    kinds = {}
    for entry in out["countries"].values():
        for name, row in entry.items():
            kinds[name] = row.get("kind", "exact")
    out["exact_series"] = sorted(n for n, k in kinds.items() if k == "exact")
    out["estimate_series"] = sorted(n for n, k in kinds.items() if k != "exact")
    return out


TOOLS = [{
    "name": TOOL,
    "description": "Economy analysis of a recorded campaign or test run: daily military and naval IC per country "
                   "(summary, monthly means, every missing day named, source of each series), and with 'baseline' "
                   "the comparison against a baseline record (mean difference, ratio, first divergence). An empty "
                   "series is reported as empty, never as zero. Read-only; never touches the game.",
    "inputSchema": {"type": "object", "properties": {
        "record": {"type": "string", "description": "run or session id of the record"},
        "baseline": {"type": "string", "description": "run or session id to compare against"},
        "countries": {"type": "array", "items": {"type": "string"}, "maxItems": 64},
        "series": {"type": "array", "items": {"type": "string"}, "maxItems": 16,
                   "description": "series names; default ind.ic.mil and ind.ic.nav"},
        "step": {"type": "string", "enum": ["day", "month"]}},
        "required": ["record"], "additionalProperties": False}}]


def call(name, args, reader):
    """Server-neutral answer: {"isError": bool, "body": ...} like ``analytics.mcp.call``."""
    if name != TOOL:
        return {"isError": True, "body": {"error": "unknown tool %r" % name}}
    try:
        body = economy_analysis(reader, args["record"], args.get("baseline"), args.get("countries"),
                                tuple(args.get("series") or NAMES), args.get("step") or "day")
    except (KeyError, ValueError) as exc:
        return {"isError": True, "body": {"error": "%s: %s" % (type(exc).__name__, exc)}}
    return {"isError": False, "body": body}


def register(reader_for):
    """Register the tool with the Python stdio server. ``reader_for(session)`` returns the series reader (the
    series store's binding); until a store binds one, nothing calls this, so the tool list is unchanged."""
    from ..errors import ToolError
    from ..tools.registry import tool

    spec = TOOLS[0]

    @tool(TOOL, spec["description"], schema=dict(spec["inputSchema"]), family="analytics", lock="none", phase=8)
    def handler(session, args):
        out = call(TOOL, args, reader_for(session))
        if out["isError"]:
            raise ToolError(out["body"]["error"])
        return out["body"]

    return handler
