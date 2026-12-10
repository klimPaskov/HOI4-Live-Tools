"""The owner's corrections as admitted principles: general, in our words, with their root cause.

    python -m hoi4_live.planner.principles check --store LEARNED [--memory DIR]

A principle is one row of `<learned store>/principles.jsonl` (outside the repository, beside the lessons):

  {"id", "principle", "why", "domain", "source", "since"}

  principle  what to do, as a general rule for any country and campaign (never the owner's words verbatim, never
             the single example he gave)
  why        the root cause the correction pointed at (what goes wrong without it)
  domain     strategy, land, air, navy, economy, research, diplomacy, logistics, command or method
  source     the correction it generalises (the name of a feedback note in the corrections register)
  since      the day of the correction

A row {"source", "skip": reason} accounts for a correction that is not about play (process, publicity, tooling).
The owner's word is the admission: a principle needs no measured effect (decision D9 governs lessons the system
teaches itself, not his corrections). `check` refuses a row that quotes (quotation marks), lacks its why or its
domain, and lists the corrections in the register that no row accounts for yet (pending: to generalise).

The register is a folder of notes with a front matter `type: feedback` (the knowledge routine's register of his
corrections). Nothing here is written into the repository; tests use invented rows.
"""

import argparse
import glob
import json
import os
import re

FILE = "principles.jsonl"
DOMAINS = ("strategy", "land", "air", "navy", "economy", "research", "diplomacy", "logistics", "command", "method")
MAX_CHARS = 320
QUOTES = re.compile(r"[\"“”«»]")


def path_of(store):
    return os.path.join(store, FILE)


def load(path):
    rows = []
    try:
        with open(path, encoding="utf-8") as fh:
            for line in fh:
                line = line.strip()
                if not line:
                    continue
                try:
                    r = json.loads(line)
                except ValueError:
                    continue
                if isinstance(r, dict):
                    rows.append(r)
    except OSError:
        pass
    return rows


def problems(row):
    """Why a row cannot be admitted ([] when it can)."""
    if row.get("skip"):
        return [] if row.get("source") else ["a skip row names its source"]
    out = []
    for k in ("id", "principle", "why", "domain", "source"):
        if not isinstance(row.get(k), str) or not row[k].strip():
            out.append(f"no {k}")
    if row.get("domain") and row["domain"] not in DOMAINS:
        out.append(f"domain {row['domain']!r} not in {DOMAINS}")
    for k in ("principle", "why"):
        v = row.get(k) or ""
        if QUOTES.search(v):
            out.append(f"{k} quotes (a principle is in our words, never his verbatim)")
        if len(v) > MAX_CHARS:
            out.append(f"{k} longer than {MAX_CHARS} characters")
    return out


def admitted(rows, domains=None):
    """The admissible principle rows (skip rows and refused rows left out), in id order."""
    out = [r for r in rows if not r.get("skip") and not problems(r)
           and (domains is None or r.get("domain") in domains)]
    return sorted(out, key=lambda r: r["id"])


PACKET_LIMIT = 8


def for_packet(store, domains=(), limit=PACKET_LIMIT):
    """The admitted principles a planning packet carries ({id, domain, principle, why}): those of `domains` first
    (the domains the packet is about), then the rest, at most `limit`. Empty without a store or a file."""
    if not store:
        return []
    rows = admitted(load(path_of(store)))
    first = [r for r in rows if r.get("domain") in set(domains or ())]
    rest = [r for r in rows if r not in first]
    return [{k: r.get(k) for k in ("id", "domain", "principle", "why")} for r in (first + rest)[:limit]]


def feedback_notes(memory_dir):
    """Names of the register's correction notes (front matter `type: feedback`)."""
    out = []
    for f in sorted(glob.glob(os.path.join(memory_dir or "", "*.md"))):
        try:
            with open(f, encoding="utf-8") as fh:
                text = fh.read(4000)
        except OSError:
            continue
        m = re.match(r"^---\n(.*?)\n---", text, re.S)
        if m and re.search(r"^\s*type:\s*feedback\s*$", m.group(1), re.M):
            out.append(os.path.basename(f)[:-3])
    return out


def pending(memory_dir, rows):
    """Corrections in the register that no principle or skip row accounts for."""
    covered = {r.get("source") for r in rows}
    return [n for n in feedback_notes(memory_dir) if n not in covered]


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("cmd", choices=["check"])
    ap.add_argument("--store", required=True, help="the learned store (principles.jsonl inside)")
    ap.add_argument("--memory", default=None, help="the corrections register (notes with type: feedback)")
    a = ap.parse_args(argv)
    rows = load(path_of(a.store))
    bad = {r.get("id") or r.get("source"): problems(r) for r in rows if problems(r)}
    out = {"rows": len(rows), "admitted": len(admitted(rows)), "skipped": sum(1 for r in rows if r.get("skip")),
           "refused": bad, "pending": pending(a.memory, rows) if a.memory else None}
    print(json.dumps(out, indent=1))
    return 1 if bad else 0


if __name__ == "__main__":
    raise SystemExit(main())
