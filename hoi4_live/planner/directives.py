"""Directives: a typed sentence from a person becomes a typed goal or constraint the campaign layer re-plans around.

Owner, 13 Dec (consultation, plan section 12): an instruction in words is taken within the game day and the layer
reports what it changed. An instruction the agent rates a mistake (its computed odds or its invariants say so) gets an
objection with the numbers and waits for the person to repeat it; unconfirmed it lapses and the agent says so. The
agent never stops playing meanwhile: nothing here blocks a lane, the default plan stays in force.

Entry (any of them):
  * RUN/planner/directives/inbox/<id>.json  {"text", "by", "at"}  (directives.submit, `python -m
    hoi4_live.planner.directives RUN "text"`, or an MCP tool that writes it);
  * the runtime's hoi4_plan {op: request_revision, reason: "direct: <text>"} (already in the build: the feed's
    revision_requested event whose reason starts with "direct:").

The sentence -> request step: a small grammar for the plain forms (tags as the game writes them), else one model
call (the planner's proposer) that writes the typed request; either way every field is validated. The request type
is the one re-goaling uses: it reaches the update as a `directive` trigger (urgent, a new-goals request) carrying the
patch, so the layer re-plans around it at once and the model, when present, leads the rest.

Records: RUN/planner/directives/state.json (every directive with its status), journal.jsonl (each transition).
Nothing here names a country, a state or a date.
"""

import datetime
import json
import os
import re
import threading
import time

from . import assumptions as asm
from .state import date_text, day_of

LAPSE_DAYS = 2          # game days an objected directive waits for the person to repeat it
TAG = r"[A-Z][A-Z0-9]{2}"
ATOM = re.compile(r"^(not:)?[a-z_]+(:[A-Za-z0-9_.]+)?(\s*(>=|<=|>|<|==|=)\s*[-\d.]+)?$")
DATE = re.compile(r"^\d{4}\.\d{1,2}\.\d{1,2}$")
ACTIONS = ("declare_war", "attack", "invade", "justify")


def _now():
    return datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds")


def norm(text):
    return re.sub(r"\s+", " ", re.sub(r"[^\w\s:.]", " ", str(text or "").lower())).strip()


def submit(run_dir, text, by="person"):
    """Write a directive to the run's inbox (the entry every tool and script uses)."""
    d = os.path.join(run_dir, "planner", "directives", "inbox")
    os.makedirs(d, exist_ok=True)
    did = "d%d" % int(time.time() * 1000)
    path = os.path.join(d, did + ".json")
    with open(path + ".tmp", "w", encoding="utf-8") as f:
        json.dump({"id": did, "text": str(text)[:600], "by": by, "at": _now()}, f)
    os.replace(path + ".tmp", path)
    return did


# ------------------------------------------------------------------------------------------- sentence -> request
GRAMMAR = [
    (re.compile(r"^(?:do not|don t|dont|never|no)\s+(?:declare war on|attack|invade|war with|go to war with)\s+(%s)\b"
                % TAG, re.I), "forbid"),
    (re.compile(r"^(?:leave)\s+(%s)\s+alone\b" % TAG, re.I), "forbid"),
    (re.compile(r"^(?:declare war on|attack|invade|conquer|defeat|capitulate)\s+(%s)\b" % TAG, re.I), "war"),
    (re.compile(r"^(?:take|capture|hold|seize)\s+state\s+(\d+)\b", re.I), "state"),
    (re.compile(r"^(?:reach|build|get to)\s+(\d+)\s+factories\b", re.I), "factories"),
]
BY = re.compile(r"\bby\s+(\d{4}\.\d{1,2}\.\d{1,2})\b")


def parse_simple(text, snap):
    """The plain forms, no model: (request or None)."""
    t = str(text or "").strip()
    raw = re.sub(r"^direct:\s*", "", t, flags=re.I)
    m_by = BY.search(raw)
    by = m_by.group(1) if m_by else None
    for rx, kind in GRAMMAR:
        m = rx.search(raw)
        if not m:
            continue
        arg = m.group(1)
        if kind == "forbid":
            return {"type": "constraint", "summary": raw[:120],
                    "constraint": {"forbid": ["declare_war:%s" % arg.upper()], "until": by}}
        if kind == "war":
            tag = arg.upper()
            return {"type": "goal", "summary": raw[:120],
                    "goal": {"aim": raw[:160], "done": "capitulated:%s" % tag, "by": by,
                             "assumes": [], "requires_war": [tag]}}
        if kind == "state":
            return {"type": "goal", "summary": raw[:120],
                    "goal": {"aim": raw[:160], "done": "controls_state:%s" % arg, "by": by, "assumes": []}}
        if kind == "factories":
            return {"type": "goal", "summary": raw[:120],
                    "goal": {"aim": raw[:160], "done": "factories:%s >= %s" % (snap.get("player") or "ROOT", arg),
                             "by": by, "assumes": []}}
    return None


MODEL_PROMPT = """A person directs a running Hearts of Iron IV campaign in words. Turn the sentence into one typed
request, as JSON only (no other text), written to `{answer}`:
  {{"type": "goal", "summary": "<one line>", "goal": {{"aim": "<words>", "done": "<condition>", "by": "<Y.M.D or
    null>", "assumes": ["<condition>"], "requires_war": ["<TAG>"]}}}}
or
  {{"type": "constraint", "summary": "<one line>", "constraint": {{"forbid": ["declare_war:<TAG>"], "require":
    ["<condition>"], "until": "<Y.M.D or null>"}}}}
Conditions use the plan's predicate atoms (at_war_with:TAG, not_at_war:TAG, capitulated:TAG, controls_state:N,
factories:TAG >= N, divisions:<template> >= N, date >= Y.M.D, focus_completed:KEY), combined as {{"all": [...]}},
{{"any": [...]}}, {{"not": <condition>}}. Countries are game tags (three capitals). If the
sentence is not an instruction for the campaign, answer {{"type": "none", "summary": "<why>"}}.
The sentence and the state are in `{packet}`."""


def validate(req, snap):
    """(request, errors): every field checked; a bad field is an error the person is told, never guessed."""
    errs = []
    if not isinstance(req, dict):
        return None, ["the request is not an object"]
    typ = req.get("type")
    if typ not in ("goal", "constraint"):
        return None, ["type must be goal or constraint (got %r)" % typ]

    def cond_ok(c, where):
        bad = asm.syntax_errors(c.strip() if isinstance(c, str) else c)
        if not bad:
            return True
        errs.append("%s: %r is not a plan condition (%s)" % (where, c, "; ".join(bad)[:160]))
        return False

    out = {"type": typ, "summary": str(req.get("summary") or "")[:200]}
    if typ == "goal":
        g = req.get("goal") or {}
        if not isinstance(g, dict):
            return None, ["goal must be an object"]
        row = {"aim": str(g.get("aim") or out["summary"])[:200]}
        if cond_ok(g.get("done"), "goal.done"):
            row["done"] = g["done"].strip() if isinstance(g["done"], str) else g["done"]
        by = g.get("by")
        if by not in (None, ""):
            if isinstance(by, str) and DATE.match(by) and day_of(by) is not None:
                row["by"] = by
            else:
                errs.append("goal.by: %r is not a date Y.M.D" % by)
        row["assumes"] = [c.strip() if isinstance(c, str) else c for c in (g.get("assumes") or [])
                          if cond_ok(c, "goal.assumes")]
        wars = [t for t in (g.get("requires_war") or []) if isinstance(t, str)]
        bad = [t for t in wars if not re.match("^%s$" % TAG, t)]
        errs += ["goal.requires_war: %r is not a tag" % t for t in bad]
        row["requires_war"] = [t for t in wars if t not in bad]
        out["goal"] = row
    else:
        c = req.get("constraint") or {}
        if not isinstance(c, dict):
            return None, ["constraint must be an object"]
        forbid = []
        for a in c.get("forbid") or []:
            m = re.match(r"^(%s):(%s)$" % ("|".join(ACTIONS), TAG), str(a))
            if m:
                forbid.append(a)
            else:
                errs.append("constraint.forbid: %r is not <action>:<TAG> (actions %s)" % (a, ", ".join(ACTIONS)))
        req_ = [x.strip() if isinstance(x, str) else x for x in (c.get("require") or [])
                if cond_ok(x, "constraint.require")]
        until = c.get("until")
        if until not in (None, "") and not (isinstance(until, str) and DATE.match(until)):
            errs.append("constraint.until: %r is not a date Y.M.D" % until)
            until = None
        if not forbid and not req_:
            errs.append("a constraint forbids or requires something")
        out["constraint"] = {"forbid": forbid, "require": req_, "until": until or None}
    return (out if not errs else None), errs


# ------------------------------------------------------------------------------------------------- assessment
def assess(req, plan, snap, odds=None):
    """Objections with numbers: the instruction against the invariants and the state (and the computed odds when a
    model of them is given: odds(req, plan, snap) -> (p, numbers)). [] when the agent has nothing against it."""
    obj = []
    day = snap.get("day")
    wars = set(snap.get("wars") or [])
    divs = asm._divisions(snap)
    if req["type"] == "goal":
        g = req["goal"]
        if g.get("by") and day is not None and day_of(g["by"]) is not None and day_of(g["by"]) < day:
            obj.append({"why": "the date %s is already past (today %s)" % (g["by"], snap.get("date")),
                        "numbers": {"by": g["by"], "today": snap.get("date")}})
        if g.get("done") and asm.holds(g["done"], snap) is True:
            obj.append({"why": "it already holds (%s)" % g["done"], "numbers": {}})
        new = [t for t in g.get("requires_war") or [] if t not in wars]
        if new and snap.get("armies") is not None and divs == 0:
            obj.append({"why": "a war on %s with no division in the field" % ", ".join(new),
                        "numbers": {"divisions": 0, "new": new}})
        elif new and wars:
            obj.append({"why": "a new war on %s while at war with %s: %d divisions for %d wars" % (
                ", ".join(new), ", ".join(sorted(wars)), divs, len(wars) + len(new)),
                "numbers": {"divisions": divs, "wars_now": sorted(wars), "new": new}})
    else:
        c = req["constraint"]
        tags = {a.split(":")[1] for a in c["forbid"]}
        live = sorted(tags & wars)
        if live:
            obj.append({"why": "already at war with %s: forbidding war on it leaves %d divisions without their "
                               "enemy, and only a peace ends it" % (", ".join(live), divs),
                        "numbers": {"divisions": divs, "at_war_with": live}})
        ops = [o.get("id") for o in plan.get("operations") or [] if isinstance(o, dict) and
               set(o.get("enemies") or []) & tags]
        if ops:
            obj.append({"why": "operations %s are planned against %s" % (", ".join(ops), ", ".join(sorted(tags))),
                        "numbers": {"operations": ops}})
    if odds is not None:
        try:
            p, numbers = odds(req, plan, snap)
            if p is not None and p < 0.5:
                obj.append({"why": "the computed odds are %.0f%%" % (100 * p), "numbers": dict(numbers or {}, odds=p)})
        except Exception as e:  # the odds model never stops a directive
            obj.append({"why": "odds unavailable (%s)" % type(e).__name__, "numbers": {}, "advisory": True})
    return [o for o in obj if not o.get("advisory")]


# ------------------------------------------------------------------------------------------------- the patch
def patch_for(rec, plan, snap):
    """The plan patch that carries the directive: a goal row (source owner, the person's words in its why) or a
    constraint switch, plus the plan rows the constraint forbids taken out. Escalated: it is a goal-level change."""
    req, did = rec["request"], rec["id"]
    ops = []
    if req["type"] == "goal":
        g = req["goal"]
        row = {"id": "g_directive_%s" % did, "source": "owner", "aim": g["aim"],
               "why": "directive %s: \"%s\" (%s)" % (did, rec["text"][:160], snap.get("date"))}
        if g.get("done"):
            row["done"] = g["done"]
        if g.get("assumes"):
            row["assumes"] = g["assumes"]
        if g.get("by"):
            row["by"] = g["by"]
        ops.append({"op": "add", "key": "goals", "item": row})
        if g.get("requires_war"):
            enemies = list((plan.get("war") or {}).get("enemies") or [])
            add = [t for t in g["requires_war"] if t not in enemies]
            if add:
                ops.append({"op": "set", "key": "war.enemies", "value": enemies + add})
            planned = {r.get("target") for r in plan.get("diplomacy") or [] if isinstance(r, dict) and
                       r.get("action") in ("declare_war", "declare")}
            for t in g["requires_war"]:
                if t not in planned and t not in set(snap.get("wars") or []):
                    # the war the person asked for: justified, then declared, from now (the executor's diplomacy)
                    ops.append({"op": "add", "key": "diplomacy", "item": {
                        "id": "dip_directive_%s_%s" % (did, t.lower()), "action": "declare_war", "target": t,
                        "when": "date >= %s" % snap.get("date"), "expect": snap.get("date"),
                        "prior_source": "directive %s" % did,
                        "why": "directive %s: \"%s\" [NONE: a person's instruction]" % (did, rec["text"][:120])}})
    else:
        c = req["constraint"]
        tags = {a.split(":")[1] for a in c["forbid"]}
        cons = dict(plan.get("constraints") or {})
        cons["directive.%s" % did] = {"value": c, "source": "roleplay",
                                      "why": "directive %s: \"%s\" (%s)" % (did, rec["text"][:160], snap.get("date"))}
        ops.append({"op": "set", "key": "constraints", "value": cons})
        for r in plan.get("diplomacy") or []:
            if isinstance(r, dict) and r.get("id") and r.get("action") in ("declare_war", "justify_war_goal",
                                                                           "justify") and r.get("target") in tags:
                ops.append({"op": "remove", "key": "diplomacy", "id": r["id"]})
        enemies = list((plan.get("war") or {}).get("enemies") or [])
        if set(enemies) & tags:
            ops.append({"op": "set", "key": "war.enemies", "value": [t for t in enemies if t not in tags]})
    return {"summary": "directive %s: %s" % (did, req["summary"][:120]), "reason": "a person's instruction",
            "escalated": True, "ops": ops}


# ------------------------------------------------------------------------------------------------- the desk
class Directives:
    """The directive desk of one run. `step(plan, snap, events)` takes new directives (inbox and feed), turns them
    into typed requests, assesses them, and returns `directive` events for the trigger layer: one per directive
    ready to apply (its patch in the detail) and one per objection or lapse (told, nothing applied)."""

    def __init__(self, run_dir, model=None, odds=None, note=None, clock=time.time, background=True):
        self.run_dir = run_dir
        self.dir = os.path.join(run_dir, "planner", "directives")
        self.model, self.odds = model, odds   # model(folder) -> request dict or None (runs in a thread)
        self.note = note or (lambda text: None)
        self.clock, self.background = clock, background
        self.state = self._read(os.path.join(self.dir, "state.json")) or {}
        self.pending = {}   # id -> thread of a running model parse

    @staticmethod
    def _read(path):
        try:
            with open(path, encoding="utf-8") as f:
                return json.load(f)
        except (OSError, ValueError):
            return None

    def _save(self, rec, what):
        os.makedirs(self.dir, exist_ok=True)
        rec.setdefault("history", []).append({"at": _now(), "status": rec["status"], "what": what[:300]})
        path = os.path.join(self.dir, "state.json")
        with open(path + ".tmp", "w", encoding="utf-8") as f:
            json.dump(self.state, f, indent=1, ensure_ascii=False)
        os.replace(path + ".tmp", path)
        with open(os.path.join(self.dir, "journal.jsonl"), "a", encoding="utf-8") as f:
            f.write(json.dumps({"id": rec["id"], "status": rec["status"], "what": what, "date": rec.get("date")},
                               ensure_ascii=False) + "\n")

    def _intake(self, events, snap):
        new = []
        inbox = os.path.join(self.dir, "inbox")
        if os.path.isdir(inbox):
            for name in sorted(os.listdir(inbox)):
                if not name.endswith(".json"):
                    continue
                path = os.path.join(inbox, name)
                doc = self._read(path)
                try:
                    os.replace(path, os.path.join(self.dir, "taken-" + name))
                except OSError:
                    continue
                if isinstance(doc, dict) and doc.get("text"):
                    new.append(doc)
        for ev in events or []:
            if ev.get("kind") == "revision_requested":
                reason = str((ev.get("detail") or {}).get("reason") or "")
                if reason.lower().startswith("direct:"):
                    new.append({"id": "f%d_%d" % (snap.get("day") or 0, len(new)), "text": reason[7:].strip(),
                                "by": "runtime tool"})
        return new

    def step(self, plan, snap, events=()):
        out, day = [], snap.get("day")
        for doc in self._intake(events, snap):
            rec = self._confirmation(doc, snap)
            if rec is not None:
                out += self._decide(rec, plan, snap, confirmed=True)
                continue
            did = str(doc.get("id") or "d%d" % len(self.state))
            rec = {"id": did, "text": doc["text"], "by": doc.get("by"), "norm": norm(doc["text"]),
                   "received_day": day, "date": snap.get("date"), "status": "received"}
            self.state[did] = rec
            self._save(rec, "received: %s" % doc["text"][:200])
            req = parse_simple(doc["text"], snap)
            if req is not None:
                rec["parsed_by"] = "grammar"
                out += self._typed(rec, req, plan, snap)
            elif self.model is not None:
                rec["status"] = "parsing"
                self._save(rec, "asked the model for the typed request")
                self._parse_async(rec, snap)
            else:
                rec["status"] = "refused"
                rec["errors"] = ["no grammar form matched and no model is present to read it"]
                self._save(rec, rec["errors"][0])
                out.append(self._event(rec, "not understood: %s" % rec["errors"][0]))
        # model parses that came back
        for did, th in list(self.pending.items()):
            if th.is_alive():
                continue
            self.pending.pop(did)
            rec = self.state[did]
            req = rec.pop("_model_answer", None)
            rec["parsed_by"] = "model"
            if not isinstance(req, dict) or req.get("type") == "none":
                rec["status"] = "refused"
                rec["errors"] = ["the model read no campaign instruction in it (%s)" % (
                    (req or {}).get("summary") if isinstance(req, dict) else "no answer")]
                self._save(rec, rec["errors"][0])
                out.append(self._event(rec, "not understood: %s" % rec["errors"][0]))
                continue
            out += self._typed(rec, req, plan, snap)
        # objections that lapse
        for rec in self.state.values():
            if rec.get("status") == "objected" and day is not None and day >= (rec.get("lapse_day") or day + 1):
                rec["status"] = "lapsed"
                self._save(rec, "lapsed: not repeated within %d game days" % LAPSE_DAYS)
                out.append(self._event(rec, "lapsed: the instruction was not repeated after the objection (%s)" %
                                       "; ".join(o["why"] for o in rec.get("objections") or [])[:200]))
        return out

    def _parse_async(self, rec, snap):
        folder = os.path.join(self.dir, "parse-%s" % rec["id"])
        os.makedirs(folder, exist_ok=True)
        with open(os.path.join(folder, "packet.json"), "w", encoding="utf-8") as f:
            json.dump({"sentence": rec["text"], "state": {k: snap.get(k) for k in (
                "date", "player", "country", "wars", "factories_total")}}, f)
        with open(os.path.join(folder, "prompt.md"), "w", encoding="utf-8") as f:
            f.write(MODEL_PROMPT.format(answer=os.path.join(folder, "patch.json"),
                                        packet=os.path.join(folder, "packet.json")))

        def run():
            try:
                rec["_model_answer"] = self.model(folder)
            except Exception as e:  # a failed parse is told, never retried silently
                rec["_model_answer"] = {"type": "none", "summary": "model call failed: %s" % type(e).__name__}
        th = threading.Thread(target=run, daemon=True)
        self.pending[rec["id"]] = th
        if self.background:
            th.start()
        else:
            run()
            th = threading.Thread(target=lambda: None)
            th.start()
            th.join()
            self.pending[rec["id"]] = th

    def _typed(self, rec, req, plan, snap):
        clean, errs = validate(req, snap)
        if clean is None:
            rec["status"] = "refused"
            rec["errors"] = errs
            self._save(rec, "refused field by field: %s" % "; ".join(errs))
            return [self._event(rec, "not taken: %s" % "; ".join(errs)[:300])]
        rec["request"] = clean
        return self._decide(rec, plan, snap, confirmed=False)

    def _decide(self, rec, plan, snap, confirmed):
        if not confirmed:
            objections = assess(rec["request"], plan, snap, self.odds)
            if objections:
                rec["status"] = "objected"
                rec["objections"] = objections
                rec["lapse_day"] = (snap.get("day") or 0) + LAPSE_DAYS
                rec["lapse_date"] = date_text(rec["lapse_day"])
                text = "objection: %s. Repeat the instruction by %s to have it carried out; until then the plan " \
                       "stands and play goes on" % ("; ".join(o["why"] for o in objections), rec["lapse_date"])
                self._save(rec, text)
                return [self._event(rec, text)]
        rec["status"] = "confirmed" if confirmed else "accepted"
        rec["patch"] = patch_for(rec, plan, snap)
        self._save(rec, "%s: %s" % (rec["status"], rec["patch"]["summary"]))
        return [self._event(rec, ("carried out over the objection (repeated): " if confirmed else "") +
                            rec["request"]["summary"], patch=rec["patch"])]

    def _confirmation(self, doc, snap):
        """A repeated instruction (the same words, or "confirm <id>") confirms an objected one."""
        n = norm(doc["text"])
        m = re.match(r"^(?:confirm|yes do it|do it anyway)\s*(\w+)?$", n)
        for rec in self.state.values():
            if rec.get("status") != "objected":
                continue
            if n == rec["norm"] or (m and (m.group(1) in (None, rec["id"].lower()))):
                return rec
        return None

    def _event(self, rec, what, patch=None):
        self.note("directive %s (%s): %s" % (rec["id"], rec["status"], what))
        detail = {"id": rec["id"], "status": rec["status"], "text": rec["text"][:200], "what": what,
                  "request": rec.get("request")}
        if patch:
            detail["patch"] = patch
        return {"kind": "directive", "day": None, "detail": detail}

    def applied(self, did, result, version=None):
        """The update reports what the directive changed (or why it did not)."""
        rec = self.state.get(did)
        if rec is None:
            return
        rec["status"] = "applied" if str(result).startswith("applied") else "not_applied"
        rec["result"] = result
        self._save(rec, "%s: %s" % (rec["status"], result))
        self.note("directive %s %s: %s" % (did, rec["status"], result))


def main(argv=None):
    import sys
    args = list(sys.argv[1:] if argv is None else argv)
    if len(args) < 2:
        print("usage: python -m hoi4_live.planner.directives RUN \"<instruction>\"", file=sys.stderr)
        return 2
    print(json.dumps({"id": submit(args[0], " ".join(args[1:]))}))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
