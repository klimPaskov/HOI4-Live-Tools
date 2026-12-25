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
    python -m hoi4_live.analytics modlog --log GAME_LOG --map MAP.json --out DIR [--saves FOLDER] [--run-name N] [--harness RECORD.json]
                                         (mod metric lines -> store, save evidence, report.html and CSVs in DIR;
                                          --map hoi4live_factories is shipped: the companion mod's factory counts)
    python -m hoi4_live.analytics saves --store DB --session N --folder FOLDER [--omni]
    python -m hoi4_live.analytics icg-import --file OUTPUT.txt --store DB [--run-name N]
    python -m hoi4_live.analytics icg-export --store DB --session N --out FILE [--format output|csv] --omni
    python -m hoi4_live.analytics evidence --store DB --run RUN_NAME [--folder F] [--postmortem P] [--checks MD --column C]

icg-import and maps of observer data write the omni partition, omni.sqlite beside DB. Every command that reads a store
takes --omni to read it, e.g. report --store DB --omni --out DIR.
The role comes from HOI4_ANALYTICS_ROLE (default analyst); the role player may never open the omni partition."""

import argparse
import json
import sys

from . import anomalies, compare as compare_mod, experiment, gamehour, registry, report
from .export import export_csv
from .importers import evidence as evidence_mod, game_log, icgraphs, import_run, saves as saves_mod
from .query import AGGS, STEPS, get_series, list_metrics, query_events
from .store import APP_ID_OMNI, file_application_id, omni_path, open_omni, open_store, role_from_env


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

    g = sub.add_parser("modlog", help="mod metric lines of a game.log: import, save evidence and report")
    g.add_argument("--log", required=True)
    g.add_argument("--map", required=True, help="map file, or the name of a shipped map: "
                                                + ", ".join(game_log.shipped_maps()))
    g.add_argument("--out", required=True)
    g.add_argument("--saves", help="folder of save copies (*.hoi4): game date, size and sha256 of each")
    g.add_argument("--store", help="library store (default OUT/library.sqlite; OMNI maps use omni.sqlite beside)")
    g.add_argument("--run-name")
    g.add_argument("--label")
    g.add_argument("--harness", help="the run harness's JSON record of the run's exit (cause of a non-terminal log)")

    ig = sub.add_parser("icg-import", help="import an IC Graphs collector output file (every country's daily IC; "
                                           "omni partition beside --store)")
    ig.add_argument("--file", required=True)
    ig.add_argument("--store", required=True)
    ig.add_argument("--run-name")
    ig.add_argument("--label")

    ie = sub.add_parser("icg-export", help="export a session in the IC Graphs formats (output text file or CSV)")
    ie.add_argument("--store", required=True)
    ie.add_argument("--session", type=int, required=True)
    ie.add_argument("--out", required=True)
    ie.add_argument("--format", choices=("output", "csv"), default="output")
    ie.add_argument("--all-tags", action="store_true", help="also write tags IC Graphs rejects (with digits)")

    v = sub.add_parser("saves", help="record a folder of save copies for a session")
    v.add_argument("--store", required=True)
    v.add_argument("--session", type=int, required=True)
    v.add_argument("--folder", required=True)

    ev = sub.add_parser("evidence", help="add an evidence folder, a post-mortem and a check-table column to a session")
    ev.add_argument("--store", required=True)
    ev.add_argument("--run", required=True, help="the session's run name")
    ev.add_argument("--folder", help="evidence folder: control/*.json, driver.out, rlaunch.out")
    ev.add_argument("--postmortem", help="post-mortem folder: FINDINGS.json, FAULTS.json, LESSONS.json")
    ev.add_argument("--checks", help="markdown check table (one column per run)")
    ev.add_argument("--column", help="the run's column (the header cell's first word)")

    for reader in (m, s, e, x, c, n, r, ie, v, ev):
        reader.add_argument("--omni", action="store_true",
                            help="read the omni partition beside --store (observer data, e.g. of icg-import)")
    return p


def modlog(args):
    import os
    os.makedirs(args.out, exist_ok=True)
    m = game_log.load_map(args.map)
    lib = args.store or os.path.join(args.out, "library.sqlite")
    conn = game_log.open_target(lib, m)
    try:
        rep = game_log.import_game_log(conn, args.log, m, run_name=args.run_name, label=args.label,
                                       harness=args.harness)
        out = {"session": rep["session_id"], "store": conn.path, "summary": rep["summary"],
               "milestones": {r["name"]: r["status"] for r in rep["milestones"]}, "tests": rep["tests"],
               "points": rep["points"], "series": rep["series"], "unknown_fields": rep["unknown_fields"],
               "unknown_kinds": rep["unknown_kinds"]}
        if args.saves:
            out["saves"] = saves_mod.record_saves(conn, rep["session_id"], args.saves)
        built = report.build(conn, args.out, session=rep["session_id"])
        out["html"] = built["html"]
        out["files"] = [os.path.basename(p) for p in built["mod_files"]]
        with open(os.path.join(args.out, "summary.json"), "w", encoding="utf-8") as f:
            json.dump(out, f, indent=1, sort_keys=True)
        return out
    finally:
        conn.close()


def _omni_hint(args):
    """What to add when the data asked for may lie in the omni partition; "" for a player, who may not open it."""
    if getattr(args, "omni", True) or role_from_env() == "player" or file_application_id(omni_path(args.store)) != APP_ID_OMNI:
        return ""
    return "; observer data such as icg-import's is in %s: add --omni" % omni_path(args.store)


def _open(args):
    if getattr(args, "omni", False):
        return open_omni(args.store)
    hint = _omni_hint(args)
    if hint and file_application_id(args.store) in (None, APP_ID_OMNI):
        raise ValueError("%s holds no library%s" % (args.store, hint))
    return open_store(args.store)


def _side(text):
    kind, _sep, ident = text.partition(":")
    return {kind: int(ident)}


def run(argv=None):
    args = build_parser().parse_args(argv)
    if args.cmd == "manifest":
        return experiment.validate_file(args.file)
    if args.cmd == "modlog":
        return modlog(args)
    if args.cmd == "icg-import":
        conn = open_omni(args.store)
        try:
            rep = icgraphs.import_output(conn, args.file, run_name=args.run_name, label=args.label)
            return dict(rep, store=conn.path)
        finally:
            conn.close()
    if args.cmd == "icg-export":
        conn = _open(args)
        try:
            if args.format == "csv":
                return icgraphs.export_csv(conn, args.out, args.session)
            return icgraphs.export_output(conn, args.out, args.session, strict=not args.all_tags)
        finally:
            conn.close()
    conn = _open(args)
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
        if args.cmd == "saves":
            return saves_mod.record_saves(conn, args.session, args.folder)
        if args.cmd == "evidence":
            row = conn.execute("SELECT id FROM session WHERE run_name=? ORDER BY id DESC", (args.run,)).fetchone()
            if row is None:
                raise KeyError("no session named %s" % args.run)
            return evidence_mod.import_evidence(conn, row[0], args.folder, args.postmortem, args.checks, args.column)
        if args.cmd == "export-csv":
            out = export_csv(conn, args.out, args.metric, entity_keys=args.entity, session=args.session)
            out["path"] = args.out
            return out
    except KeyError as exc:
        raise KeyError("%s%s" % (exc.args[0], _omni_hint(args)))
    finally:
        conn.close()
    raise SystemExit(2)


def main(argv=None):
    try:
        result = run(argv)
    except (KeyError, ValueError, OSError, RuntimeError) as exc:
        sys.stdout.write(json.dumps({"error": type(exc).__name__, "message": str(exc)}) + "\n")
        return 1
    sys.stdout.write(json.dumps(result, sort_keys=True) + "\n")
    return 1 if isinstance(result, dict) and result.get("ok") is False else 0


if __name__ == "__main__":
    sys.exit(main())
