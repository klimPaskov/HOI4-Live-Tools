"""Make the trimmed live1206b fixture (INCREMENT-1 section 8.1).

    python3 tests/fixtures/analytics/extract_mini.py RUN_DIR OUT_DIR

Copies three snapshots (only the subtrees and item fields the registry's live_run_v1 mappings read, plus identity fields;
land.divisions cut to 3), seven calls.jsonl production-line rows reduced to the fields the importer reads, every
clock.jsonl row, the first 200 rows of each event log (strings cut to 200 characters; game-actions keeps `epoch`, the
run identity repeated on every row, on its first row only), session.json, run_spec.json and closed.json. Every key
named ``exe`` is removed, and the script refuses to write anything containing a home-directory path.
"""

import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(os.path.dirname(HERE)))
sys.path.insert(0, ROOT)

from hoi4_live.analytics import registry  # noqa: E402
from hoi4_live.analytics.importers.live_run import strip_key  # noqa: E402

SNAPSHOTS = ("1939.05.10.18", "1939.12.07.15", "1940.11.17.10")
CALL_ROWS = (53, 308, 337, 368, 754, 1117, 2313)
EVENT_LOGS = ("decisions.jsonl", "game-actions.jsonl", "issues.jsonl", "escalations.jsonl", "issue_outcomes.jsonl")
EVENT_ROWS = 200
IDENTITY = ("schema", "utc", "date", "player", "clean_run", "test_marks")
DIVISIONS_KEPT = 3
STRING_CAP = 200  # event-log strings are cut to the store's 200-character summary length
PERSONAL = "/" + "Users" + "/"  # a home-directory path; spelled in parts so audits of this file stay clean


def _paths():
    """{snapshot path: None (keep whole) or set of item fields to keep} from the registry mappings."""
    out = {}
    for m in registry.importer_map(registry.load()).values():
        if m["from"] != "snapshot":
            continue
        if "each" in m:
            fields = out.setdefault(m["each"], set())
            if fields is not None:
                fields.update(f for f in (m["key"], m["field"], m.get("weight")) if f and f != "@key")
        else:
            out[m["path"]] = None
    return out


def _trim_items(value, fields):
    if fields is None:
        return value
    if isinstance(value, list):
        return [{k: v for k, v in it.items() if k in fields} if isinstance(it, dict) else it for it in value]
    if isinstance(value, dict):
        return {key: ({k: v for k, v in it.items() if k in fields} if isinstance(it, dict) else it)
                for key, it in value.items()}
    return value


def _copy_path(src, dst, path, fields=None):
    parts = path.split(".")
    cur_s, cur_d = src, dst
    for p in parts[:-1]:
        if not isinstance(cur_s, dict) or p not in cur_s:
            return
        cur_s = cur_s[p]
        cur_d = cur_d.setdefault(p, {})
    if isinstance(cur_s, dict) and parts[-1] in cur_s:
        cur_d[parts[-1]] = _trim_items(cur_s[parts[-1]], fields)


def trim_snapshot(doc):
    out = {k: doc[k] for k in IDENTITY if k in doc}
    for path, fields in sorted(_paths().items()):
        _copy_path(doc, out, path, fields)
    land = out.get("land")
    if isinstance(land, dict) and isinstance(land.get("divisions"), list):
        land["divisions"] = land["divisions"][:DIVISIONS_KEPT]
    if isinstance(out.get("templates"), list):
        out["templates"] = [{"name": t.get("name")} if isinstance(t, dict) else t for t in out["templates"]]
    return out


def trim_call(row):
    body = row.get("body") if isinstance(row.get("body"), dict) else {}
    lines = []
    for line in body.get("lines") or []:
        out = line.get("output") or {}
        fc = line.get("factory_counters") or {}
        lines.append({"line_kind": line.get("line_kind"), "equipment_id": line.get("equipment_id"),
                      "output": {"ic_last_day": out.get("ic_last_day"), "efficiency": out.get("efficiency")},
                      "factory_counters": {"active_factories_raw_signed": fc.get("active_factories_raw_signed")}})
    return {"tool": row.get("tool"), "utc": row.get("utc"), "isError": row.get("isError"),
            "body": {"offset": body.get("offset"), "next_offset": body.get("next_offset"),
                     "known_line_count": body.get("known_line_count"), "lines": lines}}


def cap_strings(obj, n=STRING_CAP):
    """Copy of obj with every string longer than n cut to n characters (event-log fixture rows only)."""
    if isinstance(obj, dict):
        return {k: cap_strings(v, n) for k, v in obj.items()}
    if isinstance(obj, list):
        return [cap_strings(v, n) for v in obj]
    if isinstance(obj, str) and len(obj) > n:
        return obj[:n]
    return obj


def _check(text, name):
    if PERSONAL in text:
        raise SystemExit("refusing to write %s: it contains a personal path" % name)
    return text


def _dump(obj):
    return json.dumps(obj, separators=(",", ":"), ensure_ascii=False)


def main(run_dir, out_dir):
    os.makedirs(os.path.join(out_dir, "state"), exist_ok=True)
    written = {}

    def write(rel, text):
        _check(text, rel)
        with open(os.path.join(out_dir, rel), "w", encoding="utf-8") as f:
            f.write(text)
        written[rel] = len(text.encode("utf-8"))

    for name in SNAPSHOTS:
        with open(os.path.join(run_dir, "state", name + ".json"), "r", encoding="utf-8") as f:
            doc = json.load(f)
        write("state/%s.json" % name, _dump(trim_snapshot(doc)) + "\n")
    rows = []
    with open(os.path.join(run_dir, "calls.jsonl"), "r", encoding="utf-8") as f:
        for i, line in enumerate(f, 1):
            if i in CALL_ROWS:
                rows.append(_dump(trim_call(json.loads(line))))
            if i >= max(CALL_ROWS):
                break
    assert len(rows) == len(CALL_ROWS), rows
    write("calls.jsonl", "\n".join(rows) + "\n")
    with open(os.path.join(run_dir, "clock.jsonl"), "r", encoding="utf-8") as f:
        write("clock.jsonl", f.read())
    for name in EVENT_LOGS:
        out = []
        with open(os.path.join(run_dir, name), "r", encoding="utf-8") as f:
            for line in f:
                if not line.strip():
                    continue
                rec = cap_strings(strip_key(json.loads(line)))
                if name == "game-actions.jsonl" and out and isinstance(rec, dict):
                    rec.pop("epoch", None)  # the same run identity on every row; the importer reads the first
                out.append(_dump(rec))
                if len(out) >= EVENT_ROWS:
                    break
        write(name, "\n".join(out) + "\n")
    for name in ("session.json", "run_spec.json", "closed.json"):
        with open(os.path.join(run_dir, name), "r", encoding="utf-8") as f:
            doc = strip_key(json.load(f))
        write(name, json.dumps(doc, indent=1, ensure_ascii=False) + "\n")
    total = sum(written.values())
    sys.stderr.write("wrote %d files, %d bytes\n" % (len(written), total))
    return total


if __name__ == "__main__":
    if len(sys.argv) != 3:
        raise SystemExit(__doc__)
    main(sys.argv[1], sys.argv[2])
