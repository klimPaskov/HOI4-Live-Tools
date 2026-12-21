"""What the model is shown of its own decisions and of the game since (planfeed, 17 Dec 2026).

Campaign 9de596bb: of 43 directives 2 were applied; the runtime overruled posture/operation priors 553 times and none of
those rows reached the model (strategic.recent_acks read acks.jsonl only; the runtime wrote decision_record.jsonl).
`feedback` reads both, groups the answers by cause (applied, refused with the reason, overruled with the values the
runtime used, adapted, no effect, no reader) and says what changed in the game since the last answer that carried
directives (idle divisions, own and enemy losses). `ages` says how old each part of a packet is, so the model asks for
decisions that still matter when days old; the runtime owns the fast ones (breakthrough, pocket, a border giving way,
idle divisions beside an enemy). Nothing here names a country, state or date.
"""

import json
import os

TAIL_BYTES = 3000000
RUNTIME_KINDS = ("directive_ack", "directive_overruled")
GROUPS = ("applied", "refused", "overruled", "adapted", "no_effect", "cannot_express", "withdrawn", "superseded",
          "retired", "deferred")

# the part of a packet -> how it ages and who owns the fast decisions
OWNED_BY_RUNTIME = ("a breakthrough or a pocket forming", "a border giving way", "divisions idle beside an enemy",
                    "an attack the odds no longer clear (the runtime overrules a prior and says so)")


def _tail_rows(path, kinds, nbytes=TAIL_BYTES):
    try:
        with open(path, "rb") as f:
            f.seek(0, 2)
            size = f.tell()
            f.seek(max(0, size - nbytes))
            lines = f.read().decode("utf-8", "replace").splitlines()[1 if size > nbytes else 0:]
    except OSError:
        return []
    out = []
    for line in lines:
        if not any(('"%s"' % k) in line for k in kinds):
            continue
        try:
            r = json.loads(line)
        except ValueError:
            continue
        if r.get("kind") in kinds:
            out.append(r)
    return out


def runtime_acks(run_dir, record_path):
    """The runtime's own answers to the model's directives from the decision record (ack objects of the rows
    directive_ack / directive_overruled), oldest first."""
    out = []
    for r in _tail_rows(record_path(run_dir), RUNTIME_KINDS):
        a = r.get("ack")
        if isinstance(a, dict) and a.get("id"):
            out.append(dict(a, by="runtime", hour=r.get("hour")))
    return out


def _file_acks(run_dir, strategy_dir):
    try:
        with open(os.path.join(strategy_dir(run_dir), "acks.jsonl"), encoding="utf-8") as f:
            return [json.loads(line) for line in f if line.strip()]
    except (OSError, ValueError):
        return []


def _short(a):
    row = {k: a.get(k) for k in ("id", "kind", "status", "why", "values", "alternative", "lacks", "reader", "date", "day")
           if a.get(k) not in (None, "", [], {})}
    if isinstance(row.get("why"), str):
        row["why"] = row["why"][:260]
    return row


def feedback(run_dir, since_day=None, per_group=5):
    """{group: [ack rows]} for the model's directives, newest answer per directive id; an overruled directive carries
    how many times the runtime overruled it, first and last date, and the last values. {} when nothing was answered."""
    from . import packet as pk
    from . import strategic as sg
    rows = _file_acks(run_dir, sg.strategy_dir)
    rt = runtime_acks(run_dir, pk.record_path)
    # the mirror writes the same runtime rows to acks.jsonl: one copy of each (id, status, hour/date)
    seen, merged = set(), []
    for a in rows + rt:
        key = (a.get("id"), a.get("status"), a.get("hour") or a.get("date") or a.get("day"), a.get("update"))
        if key in seen:
            continue
        seen.add(key)
        merged.append(a)
    merged.sort(key=lambda a: a.get("day") or 0)     # stable: the newest answer to an id wins, whoever wrote it
    if since_day is not None:
        merged = [a for a in merged if (a.get("day") or 0) >= since_day or a.get("by") == "runtime"]
    over = {}
    for a in merged:
        if a.get("status") == "overruled":
            o = over.setdefault(a.get("id"), {"n": 0})
            o["n"] += 1
            o.setdefault("first", a.get("date"))
            o["last"], o["row"] = a.get("date"), a
    newest = {}
    for a in merged:
        newest[a.get("id")] = a      # the last answer for the directive wins (a later applied clears an overrule)
    out = {}
    for did, a in newest.items():
        st = a.get("status")
        if st not in GROUPS:
            continue
        row = _short(a)
        if st == "overruled":
            o = over.get(did) or {}
            row.update(times=o.get("n", 1), first=o.get("first"), last=o.get("last"))
        out.setdefault(st, []).append(row)
    for st in out:
        out[st] = sorted(out[st], key=lambda r: r.get("day") or 0)[-per_group:]
    return out


# ------------------------------------------------------------------------------------------------- what changed since
def snapshot_marks(snap):
    """The few numbers a later packet compares against: idle divisions at war, own and enemy losses."""
    idle = snap.get("idle") if isinstance(snap.get("idle"), dict) else {}
    loss = snap.get("losses") if isinstance(snap.get("losses"), dict) else {}
    if loss and all(isinstance(v, dict) for v in loss.values()):    # the runtime's picture: {tag: {own, enemy}}
        tot = {}
        for k in ("own", "enemy"):
            vals = [v[k] for v in loss.values() if isinstance(v.get(k), (int, float))]
            if vals:
                tot[k] = sum(vals)
        loss = tot
    marks = {"date": snap.get("date"), "day": snap.get("day"), "idle_divisions": idle.get("divisions"),
             "idle_total": idle.get("total")}
    for k in ("own", "enemy", "ours", "theirs"):
        if isinstance(loss.get(k), (int, float)):
            marks["losses_" + k] = loss[k]
    if isinstance(snap.get("loss_ratio"), (int, float)):
        marks["loss_ratio"] = snap["loss_ratio"]
    return {k: v for k, v in marks.items() if v is not None}


def write_marks(run_dir, snap, update, ids):
    from . import strategic as sg
    row = dict(snapshot_marks(snap), update=update, directives=list(ids))
    try:
        with open(os.path.join(sg.strategy_dir(run_dir), "marks.jsonl"), "a", encoding="utf-8") as f:
            f.write(json.dumps(row, ensure_ascii=False) + "\n")
    except OSError:
        pass


def since(run_dir, snap):
    """What changed in the game since the model's last answer that carried directives: idle divisions, losses, with
    the stated directives' ids. {} when no earlier mark exists."""
    from . import strategic as sg
    try:
        with open(os.path.join(sg.strategy_dir(run_dir), "marks.jsonl"), encoding="utf-8") as f:
            rows = [json.loads(line) for line in f if line.strip()]
    except (OSError, ValueError):
        return {}
    if not rows:
        return {}
    then, now = rows[-1], snapshot_marks(snap)
    out = {"since": then.get("date"), "directives": then.get("directives"), "days": None}
    if isinstance(then.get("day"), (int, float)) and isinstance(now.get("day"), (int, float)):
        out["days"] = now["day"] - then["day"]
    for k in ("idle_divisions", "losses_own", "losses_enemy", "losses_ours", "losses_theirs", "loss_ratio"):
        if k in then and k in now:
            out[k] = {"then": then[k], "now": now[k]}
    return out


def view(run_dir, snap=None, since_day=None):
    """The packet's "feedback" part: answers grouped by cause, and what changed since."""
    out = {}
    fb = feedback(run_dir, since_day)
    if fb:
        out["answers"] = fb
    if snap:
        sc = since(run_dir, snap)
        if sc:
            out["game_since_last_directives"] = sc
    return out


# ------------------------------------------------------------------------------------------------------------- age
CUM = (0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334)


def hour_of_date(text):
    """The runtime hour of "Y.M.D[.H]" (365-day years from -5000, as exec_units/directives.rs hour_of_date)."""
    try:
        p = [int(x) for x in str(text).strip().split(".")[:4]]
        h = p[3] if len(p) > 3 else 0
        return (((p[0] + 5000) * 365 + CUM[p[1] - 1] + p[2] - 1) * 24) + h
    except (ValueError, IndexError):
        return None


def date_of_hour(hour):
    days = int(hour) // 24
    y, rest = divmod(days, 365)
    m = max(i for i in range(12) if CUM[i] <= rest)
    return "%d.%d.%d" % (y - 5000, m + 1, rest - CUM[m] + 1)


def ages(packet, snap):
    """Per part of the packet, how many game days old it was read, and which decisions the runtime owns because they
    cannot wait for a model. A part with no read time is absent, never guessed."""
    now = hour_of_date(snap.get("date")) if snap else None
    out = {"now": snap.get("date") if snap else None, "days_old": {}}

    def put(name, hour):
        if now is not None and isinstance(hour, (int, float)):
            out["days_old"][name] = round(max(0, now - hour) / 24.0, 1)

    war = packet.get("war") or {}
    put("war", hour_of_date(war.get("read")) if war.get("read") else None)
    fr = packet.get("fronts") or {}
    put("fronts", fr.get("read_hour"))
    mil = packet.get("military") or {}
    dec = [d.get("hour") for d in mil.get("decisions") or [] if isinstance(d, dict) and d.get("hour") is not None]
    put("military_decisions", max(dec) if dec else None)
    out["rule"] = ("your answer lands days after this packet (a day or two for the planner's own call, more when the "
                   "model lane is busy): ask for decisions that still matter then: an operation's shape and order, "
                   "concentration, reserve, production, a theatre's posture. The runtime decides at once, without "
                   "you: " + "; ".join(OWNED_BY_RUNTIME))
    return out
