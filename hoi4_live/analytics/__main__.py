"""Command line for the analytics store (not the MCP server). One JSON document on stdout; logs on stderr.

    python -m hoi4_live.analytics import RUN_DIR --store DB [--label L]
    python -m hoi4_live.analytics metrics --store DB [--domain D] [--text T] [--visibility V] [--offset N]
    python -m hoi4_live.analytics series --store DB --metric ID [--entity KEY] [--from DATE] [--to DATE]
                                         [--step raw|day|week|month] [--agg last|mean|min|max|sum]
    python -m hoi4_live.analytics events --store DB [--kind K] [--from DATE] [--to DATE] [--text T]
                                         [--limit N] [--cursor C]
    python -m hoi4_live.analytics export-csv --store DB --metric ID [--metric ID ...] [--entity KEY ...] --out FILE

The role comes from HOI4_ANALYTICS_ROLE (default analyst)."""

import argparse
import json
import sys

from . import gamehour, registry
from .export import export_csv
from .importers import import_run
from .query import AGGS, STEPS, get_series, list_metrics, query_events
from .store import open_store


def _hour(text):
    return None if text is None else gamehour.hour(text)


def build_parser():
    p = argparse.ArgumentParser(prog="python -m hoi4_live.analytics", description=__doc__.split("\n")[0])
    sub = p.add_subparsers(dest="cmd")
    sub.required = True

    a = sub.add_parser("import", help="import a recorded run directory")
    a.add_argument("run_dir")
    a.add_argument("--store", required=True)
    a.add_argument("--label")

    m = sub.add_parser("metrics", help="list metrics with coverage")
    m.add_argument("--store", required=True)
    m.add_argument("--domain")
    m.add_argument("--text")
    m.add_argument("--visibility")
    m.add_argument("--limit", type=int, default=50)
    m.add_argument("--offset", type=int, default=0)

    s = sub.add_parser("series", help="one metric's series, bounded")
    s.add_argument("--store", required=True)
    s.add_argument("--metric", required=True)
    s.add_argument("--entity")
    s.add_argument("--session", type=int)
    s.add_argument("--from", dest="from_date")
    s.add_argument("--to", dest="to_date")
    s.add_argument("--step", choices=STEPS, default="raw")
    s.add_argument("--agg", choices=AGGS, default="last")
    s.add_argument("--max-points", type=int, default=2000)

    e = sub.add_parser("events", help="events, bounded and paged")
    e.add_argument("--store", required=True)
    e.add_argument("--kind")
    e.add_argument("--from", dest="from_date")
    e.add_argument("--to", dest="to_date")
    e.add_argument("--text")
    e.add_argument("--limit", type=int, default=100)
    e.add_argument("--cursor")

    x = sub.add_parser("export-csv", help="long-format CSV")
    x.add_argument("--store", required=True)
    x.add_argument("--metric", action="append", required=True)
    x.add_argument("--entity", action="append")
    x.add_argument("--session", type=int)
    x.add_argument("--out", required=True)
    return p


def run(argv=None):
    args = build_parser().parse_args(argv)
    conn = open_store(args.store)
    try:
        if args.cmd == "import":
            rep = import_run(conn, args.run_dir, label=args.label)
            sys.stderr.write("imported %s: %d series, %d points, %d events in %.2f s\n"
                             % (rep["run_name"], rep["series"], rep["points"], rep["events_total"], rep["seconds"]))
            return rep
        if args.cmd == "metrics":
            return list_metrics(conn, registry.load(), domain=args.domain, text=args.text,
                                visibility=args.visibility, limit=args.limit, offset=args.offset)
        if args.cmd == "series":
            return get_series(conn, args.metric, entity=args.entity, session=args.session,
                              from_hour=_hour(args.from_date), to_hour=_hour(args.to_date), step=args.step,
                              agg=args.agg, max_points=args.max_points)
        if args.cmd == "events":
            return query_events(conn, kind_prefix=args.kind, from_hour=_hour(args.from_date),
                                to_hour=_hour(args.to_date), text=args.text, limit=args.limit, cursor=args.cursor)
        if args.cmd == "export-csv":
            out = export_csv(conn, args.out, args.metric, entity_keys=args.entity, session=args.session)
            out["path"] = args.out
            return out
    finally:
        conn.close()
    raise SystemExit(2)


def main(argv=None):
    try:
        result = run(argv)
    except (KeyError, ValueError, PermissionError, RuntimeError) as exc:
        sys.stdout.write(json.dumps({"error": type(exc).__name__, "message": str(exc)}) + "\n")
        return 1
    sys.stdout.write(json.dumps(result, sort_keys=True) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
