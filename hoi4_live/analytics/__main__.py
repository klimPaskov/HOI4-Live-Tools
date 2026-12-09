"""Command line for the analytics store (not the MCP server). One JSON document on stdout; logs on stderr.

    python -m hoi4_live.analytics import RUN_DIR --store DB [--label L]
    python -m hoi4_live.analytics metrics --store DB [--domain D] [--text T] [--visibility V] [--offset N]
    python -m hoi4_live.analytics series --store DB --metric ID [--entity KEY] [--from DATE] [--to DATE]
                                         [--step raw|day|week|month] [--agg last|mean|min|max|sum]
    python -m hoi4_live.analytics events --store DB [--kind K] [--from DATE] [--to DATE] [--text T]
                                         [--limit N] [--cursor C]
    python -m hoi4_live.analytics export-csv --store DB --metric ID [--metric ID ...] [--entity KEY ...] --out FILE
    python -m hoi4_live.analytics compare --store DB --metric ID --a KIND:ID --b KIND:ID [--entity KEY]
                                          [--step day|week|month] [--align calendar|days_since_start]
    python -m hoi4_live.analytics anomalies --store DB [--session N] [--metric ID ...] [--entity PREFIX] [--top N]
    python -m hoi4_live.analytics report --store DB --out DIR [--session N]
    python -m hoi4_live.analytics manifest FILE         (validate an experiment manifest)

The role comes from HOI4_ANALYTICS_ROLE (default analyst)."""

import argparse
import json
import sys

from . import anomalies, compare as compare_mod, experiment, gamehour, registry, report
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
    c = sub.add_parser("compare", help="one metric on two timelines, sessions or campaigns")
    c.add_argument("--store", required=True)
    c.add_argument("--metric", required=True)
    c.add_argument("--a", required=True, help="timeline:N, session:N or campaign:N")
    c.add_argument("--b", required=True, help="timeline:N, session:N or campaign:N")
    c.add_argument("--entity")
    c.add_argument("--step", choices=("day", "week", "month"), default="week")
    c.add_argument("--align", choices=compare_mod.ALIGNS, default="calendar")
    c.add_argument("--abs-tol", type=float, default=0.0)
    c.add_argument("--rel-tol", type=float, default=0.01)

    n = sub.add_parser("anomalies", help="gap, jump and flat-flow flags with evidence")
    n.add_argument("--store", required=True)
    n.add_argument("--session", type=int)
    n.add_argument("--metric", action="append")
    n.add_argument("--entity", help="entity key prefix, e.g. country:GER")
    n.add_argument("--top", type=int, default=20)

    r = sub.add_parser("report", help="offline HTML report and CSV for one session")
    r.add_argument("--store", required=True)
    r.add_argument("--out", required=True)
    r.add_argument("--session", type=int)

    m2 = sub.add_parser("manifest", help="validate an experiment manifest")
    m2.add_argument("file")
    return p


def _side(text):
    kind, _sep, ident = text.partition(":")
    return {kind: int(ident)}


def run(argv=None):
    args = build_parser().parse_args(argv)
    if args.cmd == "manifest":
        return experiment.validate_file(args.file)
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
        if args.cmd == "compare":
            return compare_mod.compare(conn, args.metric, _side(args.a), _side(args.b), entity=args.entity,
                                       step=args.step, align=args.align, abs_tol=args.abs_tol, rel_tol=args.rel_tol)
        if args.cmd == "anomalies":
            return anomalies.scan(conn, session=args.session, metrics=args.metric, entity_prefix=args.entity,
                                  top=args.top)
        if args.cmd == "report":
            return report.build(conn, args.out, session=args.session)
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
    return 1 if isinstance(result, dict) and result.get("ok") is False else 0


if __name__ == "__main__":
    sys.exit(main())
