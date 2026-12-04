"""The test plan runner (TEST-PLAN-SPEC section 2-4): files first, then baseline, claims, exploration, sweeps, restore,
and the report. It calls the existing test tools through `call(tool, args)`, so the same runner drives the Python
server in process (hoi4_test) and the native server through a command (the CLI's --call).

`call` returns {"ok": bool, "body": dict, "text": str}. A failed step fails its claim and the run goes on, unless the
claim is a blocker. Nothing is reported without evidence; duplicates are merged.
"""

import json
import os
import re
import shutil
import time

from . import validate as V
from .report import write_report

RAW_KEY = re.compile(r"^[A-Za-z0-9_.\-]+$")
UNRESOLVED = [(re.compile(r"\$[A-Za-z0-9_|.]+\$"), "a $VARIABLE$ left in the text"),
              (re.compile(r"\[[^\]]*(Get|\?|Root|ROOT|This|THIS|From|FROM)[^\]]*\]"), "a [scripted text] left literal"),
              (re.compile(r"§[A-Za-z!]"), "a colour code printed as text")]
CRASH = re.compile(r"not running|process (is )?gone|process exited|no game (process|window)|game_exited", re.I)


def clean_loc(value):
    """A loc value as the game shows it, when it holds nothing the game resolves at runtime; else None."""
    if value is None or "$" in value or "[" in value or "£" in value:
        return None
    v = re.sub(r"§[A-Za-z0-9!]", "", value).replace("\\n", " ")
    return " ".join(v.split())


def _short(v, n=300):
    s = v if isinstance(v, str) else json.dumps(v, default=str, sort_keys=True)
    return s if len(s) <= n else s[:n] + "..."


def _path_get(body, path):
    cur = body
    for part in re.findall(r"[^.\[\]]+|\[\d+\]", path):
        if part.startswith("["):
            i = int(part[1:-1])
            cur = cur[i] if isinstance(cur, list) and i < len(cur) else None
        else:
            cur = cur.get(part) if isinstance(cur, dict) else None
        if cur is None:
            return None
    if isinstance(cur, dict):                       # native numbers: {raw, raw_signed, ...}
        for k in ("value", "raw_signed", "raw"):
            if isinstance(cur.get(k), (int, float)):
                return cur[k]
    return cur


def error_lines(body):
    """New error.log lines an answer carries (native logs.error_log.lines, Python errors)."""
    out = []
    if not isinstance(body, dict):
        return out
    logs = body.get("logs") if isinstance(body.get("logs"), dict) else {}
    rows = ((logs.get("error_log") or {}).get("lines") or []) + (body.get("errors") or [])
    for r in rows:
        out.append(r.get("line") if isinstance(r, dict) else str(r))
    return [x for x in out if x]


def log_lines(body):
    rows = body.get("lines") if isinstance(body, dict) else None
    out = []
    for r in rows or []:
        if isinstance(r, dict):
            out += [r.get("line") or r.get("text") or ""] * max(1, int(r.get("count") or 1))
        else:
            out.append(str(r))
    return [x for x in out if x]


def open_events(body):
    """[{event, title, options, description}] from a native events_open/hoi4_events or Python popups answer."""
    if not isinstance(body, dict):
        return []
    src = body.get("events_open") if isinstance(body.get("events_open"), dict) else body
    rows = src.get("events") or src.get("popups") or []
    out = []
    for r in rows:
        if isinstance(r, dict):
            opts = r.get("options") or []
            out.append({"event": r.get("event"), "title": r.get("title") or "",
                        "description": r.get("description") or r.get("text") or "",
                        "options": [o if isinstance(o, str) else (o.get("text") or o.get("label") or "")
                                    for o in opts],
                        "option_keys": list(r.get("option_keys") or []),
                        "answerable": r.get("answerable", True)})
    return out


def _norm_line(line):
    return re.sub(r"^\[[^\]]*\]\[[^\]]*\]:\s*", "", line).strip()


class Runner:
    def __init__(self, call, idx, plan, out_dir, tools, server=None, now=time.time, sleep=time.sleep,
                 tool_schemas=None):
        self.call_fn, self.idx, self.out = call, idx, out_dir
        self.sleep, self.tool_schemas = sleep, tool_schemas
        self.tools = set(tools) if tools is not None else None
        self.server = server or V.server_kind(self.tools or [])
        self.now = now
        self.validation, self.plan = V.validate_plan(plan, idx, self.tools, self.server)
        self.plan_id = (self.plan or plan).get("id", "plan")
        self.steps = 0
        self.findings = {}
        self.claims = []
        self.not_covered = list(self.validation.get("not_covered", []))
        self.items_done = []
        self.mark = f"plan-{self.plan_id}"[:64]
        self.mode = None
        self.baseline = None
        self.stopped = None
        self.screens = 0
        self.tool_problems = []
        os.makedirs(os.path.join(out_dir, "screens"), exist_ok=True)
        self.t0 = now()

    # -- calls ------------------------------------------------------------------------------------------------------
    def call(self, tool, args, phase, about):
        t = self.now()
        try:
            res = self.call_fn(tool, args)
        except Exception as e:                       # a transport failure is a failed step, never a crash of the run
            res = {"ok": False, "body": {}, "text": f"{type(e).__name__}: {e}"}
        body = res.get("body") if isinstance(res.get("body"), dict) else {}
        if body.get("already_done"):
            res = {"ok": False, "body": body, "text": "the broker's repeat guard answered instead of the game "
                                                       "(serve with MACPLAY_ALL=1)"}
        self.steps += 1
        files = [self._keep_file(f, about) for f in self._files(body)]
        row = {"n": self.steps, "phase": phase, "about": about, "tool": tool, "args": args, "ok": bool(res.get("ok")),
               "seconds": round(self.now() - t, 2), "summary": _short(res.get("text") or "", 200),
               "error_lines": error_lines(body)[:20], "files": files}
        with open(os.path.join(self.out, "steps.jsonl"), "a", encoding="utf-8") as f:
            f.write(json.dumps(row, default=str) + "\n")
        res["row"] = row
        if not res.get("ok") and CRASH.search(res.get("text") or "") and not self.stopped:
            self.stopped = f"crash during {about}"
            self.crashed(about, res)
        return res

    def _files(self, body):
        out = []
        for k in ("file", "path", "screenshot"):
            v = body.get(k)
            if isinstance(v, str) and v.lower().endswith(".png"):
                out.append(v)
        for v in body.get("screenshots") or []:
            if isinstance(v, str):
                out.append(v)
        return out

    def _keep_file(self, path, about):
        self.screens += 1
        name = f"{self.screens:03d}_{re.sub(r'[^A-Za-z0-9_.-]+', '_', about)[:40]}.png"
        dest = os.path.join(self.out, "screens", name)
        try:
            shutil.copyfile(path, dest)
            return "screens/" + name    # the report's own relative path: the same on every OS
        except OSError:
            return path

    def finding(self, severity, kind, what, where, evidence, repro, confidence, source="live"):
        key = (kind, where.get("file"), where.get("key") or where.get("element") or what)
        f = self.findings.get(key)
        if f:
            f["count"] += 1
            if evidence not in f["more_evidence"] and len(f["more_evidence"]) < 10:
                f["more_evidence"].append(evidence)
            return f
        f = {"severity": severity, "kind": kind, "what": what, "where": where, "evidence": evidence,
             "repro": repro, "confidence": confidence, "source": source, "count": 1, "more_evidence": []}
        self.findings[key] = f
        return f

    def out_of_time(self):
        mins = ((self.plan or {}).get("budget") or {}).get("real_minutes")
        return bool(mins) and (self.now() - self.t0) > mins * 60

    def set_mark(self, name):
        if self.tools is None or "hoi4_logs" in self.tools:
            self.call("hoi4_logs", {"set_mark": name[:64]}, "mark", name)

    # -- detectors on what the game shows --------------------------------------------------------------------------
    def look_at_events(self, events, repro, sweeps):
        if "event_text" not in sweeps and "loc" not in sweeps:
            return
        known = {k for keys in self.idx.loc.values() for k in keys} if self.idx else set()
        for ev in events:
            eid = ev.get("event")
            fe = self.idx.events.get(eid) if (self.idx and eid) else None
            # a title with trigger-chosen variants has no one key; shown options map to the file's by the
            # script names the game reports, by index only when no option of the file can be hidden
            title_key = fe["title"] if (fe and not fe.get("title_conditional")) else None
            by_index = bool(fe) and all(not o["has_trigger"] for o in fe["options"])
            keys = ev.get("option_keys") or []

            def okey(i):
                if keys:
                    return keys[i] if i < len(keys) else None
                if by_index and i < len(fe["options"]):
                    return fe["options"][i]["name"]
                return None
            texts = [("title", ev["title"], title_key)] + \
                [(f"option {i + 1}", t, okey(i)) for i, t in enumerate(ev["options"])]
            if ev.get("description"):
                texts.append(("description", ev["description"], fe and fe["desc"]))
            for part, shown, key in texts:
                where = {"file": fe["file"] if fe else None, "line": fe["line"] if fe else None,
                         "element": f"event {eid} {part}", "key": key or None}
                s = (shown or "").strip()
                if s and RAW_KEY.match(s) and ("_" in s or "." in s) and (s in known or s == key):
                    self.finding("major", "raw_loc_key", f"event {eid} shows the key {s!r} as its {part}", where,
                                 {"shown": s, "loc_found": s in known}, repro, "certain")
                    continue
                for rx, why in UNRESOLVED:
                    if rx.search(s):
                        self.finding("major", "unresolved_variable", f"event {eid} {part}: {why}", where,
                                     {"shown": s[:200]}, repro, "certain")
                if "event_text" in sweeps and key and self.idx:
                    want = clean_loc(self.idx.loc_value(key))
                    if want is not None and s and " ".join(s.split()) != want:
                        self.finding("minor", "loc_mismatch", f"event {eid} {part} differs from the mod's "
                                     f"localisation of {key}", where, {"shown": s[:200], "file_value": want[:200]},
                                     repro, "likely")

    def mod_error_lines(self, lines, repro, about, forced=False):
        """forced: the lines follow an event the test fired out of its own context (a neighbour of the change)."""
        seen = self.__dict__.setdefault("_seen_lines", set())
        for line in lines:
            if line in seen:                               # overlapping marks show one line many times
                continue
            seen.add(line)
            f = V.ids_in_line(line, self.idx) if self.idx else None
            if f:
                ev = {"log": [line], "during": about}
                if forced:
                    ev["from_forced_setup"] = "the event was fired by the test outside the context the mod fires it in"
                self.finding("major", "error_log_line", _norm_line(line)[:200], {"file": f}, ev, repro,
                             "likely" if forced else "certain")

    # -- phases -----------------------------------------------------------------------------------------------------
    def files_phase(self, items):
        idx = self.idx
        for lang, (n, top) in sorted(idx.partial_languages().items()):
            self.finding("needs_review", "partial_language", f"the mod ships {lang} with {n} of {top} keys: "
                         "checked as partial, not key by key", {"key": f"l_{lang}"}, {"keys": n, "fullest": top}, [],
                         "certain", "static")
        for it in items:
            k = it["kind"]
            if k == "loc":
                missing = [lang for lang in idx.languages() if it["key"] not in idx.loc.get(lang, {})]
                if missing:
                    self.finding("major", "missing_loc", f"{it['key']} ({it['owner']}) has no localisation in "
                                 f"{', '.join(missing)}", {"key": it["key"], "file": self._owner_file(it["owner"])},
                                 {"languages": missing, "searched": "localisation/ of the mod and the game"}, [],
                                 "certain", "static")
                for lang in idx.languages():
                    e = idx.loc.get(lang, {}).get(it["key"])
                    if not e:
                        continue
                    v = e["value"]
                    if v.strip() == "":
                        self.finding("minor", "missing_loc", f"{it['key']} is empty in {lang}",
                                     {"key": it["key"], "file": e["file"], "line": e["line"]}, {"value": v}, [],
                                     "certain", "static")
                    opens, closes = len(re.findall(r"§[A-Za-z0-9]", v)), v.count("§!")
                    if opens != closes:
                        self.finding("minor", "loc_format", f"{it['key']} in {lang}: {opens} colour code(s) "
                                     f"opened, {closes} closed", {"key": it["key"], "file": e["file"],
                                                                  "line": e["line"]}, {"value": v[:200]}, [],
                                     "certain", "static")
                    for ref in re.findall(r"\$([A-Za-z0-9_.]+)\$", v):
                        if ref not in idx.loc.get(lang, {}) and not ref.isupper():
                            self.finding("needs_review", "loc_format", f"{it['key']} in {lang} refers to ${ref}$, "
                                         "which is no loc key (a scripted value?)", {"key": it["key"],
                                         "file": e["file"], "line": e["line"]}, {"value": v[:200]}, [], "likely",
                                         "static")
            elif k == "sprite":
                s = idx.sprites.get(it["name"])
                where = {"file": it.get("file"), "line": it.get("line"), "element": it["owner"], "key": it["name"]}
                if not s:
                    self.finding("major", "missing_sprite", f"{it['name']} ({it['owner']}) is defined in no "
                                 "interface/*.gfx", where, {"searched": "interface/**/*.gfx of the mod and the game"},
                                 [], "certain", "static")
                elif s["texture_exists"] is False:
                    self.finding("major", "missing_texture", f"{it['name']}'s texture {s['texture']} is in "
                                 "neither the mod nor the game folder", {"file": s["file"], "line": s["line"],
                                                                        "key": it["name"]},
                                 {"texture": s["texture"], "note": "DLC archives are not searched"}, [], "likely",
                                 "static")
            elif k == "unknown_event_call":
                self.finding("major", "unknown_id", f"{it['owner']} fires {it['event']}, which no events file "
                             "defines", {"file": it["file"], "line": it["line"], "key": it["event"]}, {}, [],
                             "certain", "static")
            elif k == "unknown_focus_ref":
                self.finding("major", "unknown_id", f"{it['owner']} names focus {it['focus']}, which no focus file "
                             "defines", {"file": it["file"], "line": it["line"], "key": it["focus"]}, {}, [],
                             "certain", "static")
            elif k == "flag":
                sets = [p for p in idx.flags_set.get(it["flag"], []) if p["op"] == "set"]
                reads = idx.flags_read.get(it["flag"], [])
                if reads and not sets:
                    r = reads[0]
                    self.finding("needs_review", "flag_never_set", f"flag {it['flag']} is read ({len(reads)} "
                                 "place(s)) but set nowhere in the mod or the game", {"file": r["file"],
                                 "line": r["line"], "key": it["flag"]}, {"read_by": reads[:5]}, [], "likely",
                                 "static")
                if sets and not reads:
                    s = sets[0]
                    self.finding("minor", "flag_never_read", f"flag {it['flag']} is set but no trigger reads it",
                                 {"file": s["file"], "line": s["line"], "key": it["flag"]}, {"set_by": sets[:5]}, [],
                                 "likely", "static")
            elif k in ("gui_text", "gui_window"):
                self.not_covered.append({"item": f"{k} {it['about']}", "reason": V.GAP["gui"]})
                continue
            elif k == "define":
                self.not_covered.append({"item": f"define {it['about']}", "reason": V.GAP["define"]})
                continue
            else:
                continue
            self.items_done.append(it["id"])

    def _owner_file(self, owner):
        kind, _, ident = owner.partition(" ")
        table = {"event": self.idx.events, "focus": self.idx.focuses, "decision": self.idx.decisions,
                 "idea": self.idx.ideas}.get(kind, {})
        ident = ident.split(" ")[0]
        return table[ident]["file"] if ident in table else None

    def start(self):
        self.set_mark(self.mark)
        if self.tools is None or "hoi4_logs" in self.tools:
            r = self.call("hoi4_logs", {"log": "error", "since": "session", "limit": 2000}, "baseline", "baseline")
            lines = log_lines(r.get("body"))
            self.baseline = {"error_lines": len(lines),
                             "mod_lines": [x for x in lines if self.idx and V.ids_in_line(x, self.idx)][:30]}
        if self.tools is None or "hoi4_check_trigger" in self.tools:
            r = self.call("hoi4_check_trigger", {"trigger": "is_debug = yes"}, "mode", "launch mode")
            res = (r.get("body") or {}).get("check", r.get("body") or {}).get("result")
            self.mode = {True: "debug", False: "normal"}.get(res, "unknown")

    def run_claim(self, c, refused, sweeps):
        row = {"id": c["id"], "says": c["says"], "verdict": None, "checks": [], "first_step": self.steps + 1}
        if refused:
            row.update(verdict="NOT_CHECKABLE", reason=refused)
            return row
        mark = f"claim-{c['id']}"[:64]
        self.set_mark(mark)
        repro, failed, last, before = [], [], None, {}
        for part in ("setup", "act"):
            if part == "act" and not failed and not self.stopped:
                for i, ch in enumerate(c["expect"]):      # a delta reads its value after setup, before the act
                    if "read" in ch and "delta" in ch:
                        r = self.call(ch["read"]["tool"], dict(ch["read"].get("args") or {}), "read-before",
                                      f"{c['id']} before")
                        before[i] = _path_get(r.get("body") or {}, ch["read"]["path"])
            for s in c.get(part, []):
                tool, args = V.step_call(s, self.server, self.tools, self.idx)
                r = self.call(tool, args, part, f"{c['id']} {part}")
                repro.append({"tool": tool, "args": args})
                if not r.get("ok"):
                    failed.append(f"{part} step {tool} failed: {_short(r.get('text'), 200)}")
                if tool in ("hoi4_fire_event",):
                    last = r.get("body")
                    self.look_at_events(open_events(last), list(repro), sweeps)
                if self.stopped:
                    break
            if failed or self.stopped:
                break
        for i, ch in enumerate(c["expect"]):
            if failed or self.stopped:
                row["checks"].append({"check": _short(ch, 120), "ok": None, "note": "not reached"})
                continue
            row["checks"].append(self.check(c, i, ch, mark, last, before, repro, sweeps))
        for s in c.get("restore", []):
            try:
                tool, args = V.step_call(s, self.server, self.tools, self.idx)
            except V.Refused:
                continue
            self.call(tool, args, "restore", f"{c['id']} restore")
        oks = [x["ok"] for x in row["checks"] if "not_checkable" not in x or x["ok"] is False]
        if failed or self.stopped:
            row.update(verdict="FAIL", reason="; ".join(failed) or self.stopped)
        elif not oks and row["checks"]:
            row.update(verdict="NOT_CHECKABLE", reason="; ".join(x["not_checkable"] for x in row["checks"]
                                                                 if x.get("not_checkable")))
        elif any(o is False for o in oks):
            row["verdict"] = "FAIL"
        elif any(o is None for o in oks):
            row["verdict"] = "PENDING_LOOK"
        else:
            row["verdict"] = "PASS"
        row["last_step"] = self.steps
        if row["verdict"] == "FAIL":
            self.finding("blocker" if c.get("blocker") else "major", "claim_failed",
                         f"claim {c['id']} failed: {c['says']}", {"element": f"claim {c['id']}"},
                         {"checks": [x for x in row["checks"] if x["ok"] is False] or row.get("reason"),
                          "steps": f"steps.jsonl {row['first_step']}-{row['last_step']}"}, repro, "certain", "claim")
        return row

    def check(self, c, i, ch, mark, last, before, repro, sweeps):
        label = next((k for k in ("trigger", "event_open", "read", "log", "screenshot") if k in ch), "?")
        out = {"check": f"{label} {_short(ch.get(label), 120)}", "ok": False}
        if "trigger" in ch:
            args = {"trigger": ch["trigger"]}
            if ch.get("scope"):
                args["scope"] = ch["scope"]
            r = self.call("hoi4_check_trigger", args, "check", f"{c['id']} trigger")
            body = r.get("body") or {}
            res = body.get("check", body).get("result")
            want = ch.get("is", True)
            out.update(ok=(res is want), observed=res, expected=want,
                       evidence={"unmet": body.get("check", body).get("unmet"), "step": r["row"]["n"]})
            if res is None:
                out.update(ok=False, note="the trigger was not answered: " + _short(r.get("text"), 200))
        elif "event_open" in ch:
            evs = open_events(last) if last else []
            if not evs:
                tool = "hoi4_events" if self.server == "native" else "hoi4_popups"
                r = self.call(tool, {} if tool == "hoi4_events" else {"action": "read"}, "check", f"{c['id']} events")
                evs = open_events(r.get("body"))
            fe = self.idx.events.get(ch["event_open"]) if self.idx else None
            conditional = bool(fe and fe.get("title_conditional"))
            title = clean_loc(self.idx.loc_value(fe["title"])) if (fe and fe["title"] and not conditional) else None
            if title == "":
                title = None
            hit = [e for e in evs if e["event"] == ch["event_open"] or (title and e["title"] == title)]
            out.update(observed=[{"event": e["event"], "title": e["title"], "options": len(e["options"])}
                                 for e in evs])
            problems = []
            if not hit:
                problems.append("the event window is not open")
            else:
                e = hit[0]
                if ch.get("title_from_loc") and title is not None and e["title"] != title:
                    problems.append(f"title {e['title']!r}, the loc file says {title!r}")
                if "options" in ch and len(e["options"]) != ch["options"]:
                    hidden = [f"{o['name'] or '?'}: {_short(o['trigger'], 120)}" for o in (fe or {}).get("options", [])
                              if o.get("trigger")]
                    if hidden and len(e["options"]) < ch["options"]:   # hidden by their trigger: never a FAIL
                        out["not_checkable"] = (f"{len(e['options'])} of {ch['options']} option(s) shown; options with "
                                                f"a trigger may be hidden for this country: {'; '.join(hidden)}")
                    else:
                        problems.append(f"{len(e['options'])} option(s), expected {ch['options']}")
            out["ok"] = not problems
            notes = list(problems)
            if conditional and ch.get("title_from_loc"):
                notes.append("the title has trigger-chosen variants: not compared with one loc key")
            if notes:
                out["note"] = "; ".join(notes)
        elif "read" in ch:
            r = self.call(ch["read"]["tool"], dict(ch["read"].get("args") or {}), "check", f"{c['id']} read")
            val = _path_get(r.get("body") or {}, ch["read"]["path"])
            out["observed"] = val
            ok = isinstance(val, (int, float)) or "equals" in ch
            if "equals" in ch:
                ok = val == ch["equals"]
                out["expected"] = ch["equals"]
            if "delta" in ch:
                b = before.get(i)
                scale, tol = ch.get("scale", 1), ch.get("tolerance", 0)
                if isinstance(val, (int, float)) and isinstance(b, (int, float)):
                    d = (val - b) / scale
                    out.update(observed=d, expected=ch["delta"], evidence={"before": b, "after": val, "scale": scale})
                    ok = abs(d - ch["delta"]) <= tol
                else:
                    ok = False
                    out["note"] = "no number read before and after (a delta needs a setup step to read before)"
            if "min" in ch and isinstance(val, (int, float)):
                ok = ok and val / ch.get("scale", 1) >= ch["min"]
            if "max" in ch and isinstance(val, (int, float)):
                ok = ok and val / ch.get("scale", 1) <= ch["max"]
            out["ok"] = bool(ok)
        elif "log" in ch:
            since = {"claim": mark, "plan": self.mark, "session": "session"}[ch.get("since", "claim")]
            args = {"log": ch["log"], "since": since, "limit": 500}
            r = self.call("hoi4_logs", args, "check", f"{c['id']} log")
            lines = log_lines(r.get("body"))
            if ch.get("grep"):
                lines = [x for x in lines if ch["grep"].lower() in x.lower()]
            mod = [x for x in lines if self.idx and V.ids_in_line(x, self.idx)]
            if ch.get("from_mod") == "none":
                out.update(ok=not mod, observed=len(mod), evidence={"lines": mod[:10]})
                self.mod_error_lines(mod, repro, f"claim {c['id']}")
            else:
                pool = mod if ch.get("from_mod") == "any" else lines
                want = ch.get("count")
                out.update(ok=(len(pool) == want) if want is not None else bool(pool), observed=len(pool),
                           evidence={"lines": pool[:10]})
        elif "screenshot" in ch:
            sc = ch["screenshot"]
            args = {"name": f"{self.plan_id}_{c['id']}"[:48]}
            if sc.get("region"):
                args["region"] = sc["region"]
            if sc.get("panel"):
                args["panel"] = sc["panel"]
            if self.server == "python":
                args.pop("panel", None)
            r = self.call("hoi4_screenshot", args, "check", f"{c['id']} screenshot")
            files = r["row"]["files"]
            out.update(ok=None if (r.get("ok") and files) else False, look_for=ch.get("look_for"),
                       evidence={"screenshot": files[0] if files else None})
            if not files:
                out["note"] = "no screenshot file came back: " + _short(r.get("text"), 160)
            elif out["ok"] is None:                       # the testing agent looks: the image and a precise question
                out["question"] = (f"Look at {files[0]}: {ch.get('look_for')}? Answer with hoi4_test op=verdict "
                                   f"claim={c['id']} check={i} ok=true or false and a note saying what you saw.")
        return out

    def explore_item(self, it, sweeps):
        mark = f"x-{it['id']}"
        self.set_mark(mark)
        if it["kind"] == "event_option":
            fire = {"fire_event": it["event"]}
            if it.get("tag"):
                fire["tag"] = it["tag"]
            # native events are chosen by the option's script name (hidden options shift the indexes)
            option = it["option_key"] if (self.server == "native" and isinstance(it.get("option_key"), str)) \
                else it["option"]
            try:
                tool, args = V.step_call(fire, self.server, self.tools, self.idx)
                ctool, cargs = V.step_call({"choose": {"event": it["event"], "option": option}}, self.server,
                                           self.tools, self.idx)
            except V.Refused as r:
                self.not_covered.append({"item": f"event_option {it['about']}", "reason": r.reason})
                return
            repro = [{"tool": tool, "args": args}]
            r = self.call(tool, args, "explore", it["about"])
            evs = open_events(r.get("body"))
            self.look_at_events(evs, repro, sweeps)
            if not any(e["event"] == it["event"] for e in evs) and self.server == "native":
                self.finding("major", "event_not_shown", f"{it['event']} did not open a window when fired",
                             {"file": self.idx.events[it["event"]]["file"], "line": self.idx.events[it["event"]]["line"],
                              "key": it["event"]}, {"open_after_fire": [e["event"] for e in evs],
                                                    "step": r["row"]["n"]}, repro, "likely")
            elif any(e["event"] == it["event"] and e.get("option_keys") and it.get("option_key") not in e["option_keys"]
                     for e in evs):
                # not offered to this country in this state (its trigger is false): not a defect
                fe = self.idx.events[it["event"]]
                trig = next((o.get("trigger") for o in fe["options"] if o["name"] == it.get("option_key")), None) or ""
                self.not_covered.append({"item": f"event_option {it['about']}", "reason": "NOT_CHECKABLE: the option "
                                         f"is not shown to this country in this state; its trigger: {_short(trig, 200)}"})
                self.drain_events(repro, sweeps)
            else:
                repro.append({"tool": ctool, "args": cargs})
                c = self.call(ctool, cargs, "explore", it["about"])
                if not c.get("ok") and "input_readback_failed" in (c.get("text") or ""):
                    c = self.call(ctool, cargs, "explore", it["about"])   # a first click not taken: once more
                if not c.get("ok"):                                     # the tool's or the input's problem, not the mod's
                    self.tool_problems.append({"tool": ctool, "what": f"choosing {it['about']} failed",
                                               "answer": _short(c.get("text"), 200), "step": c["row"]["n"],
                                               "key": it.get("option_key")})
                self.drain_events(repro, sweeps)
            lg = self.call("hoi4_logs", {"log": "error", "since": mark, "limit": 300}, "explore", it["about"])
            self.mod_error_lines(log_lines(lg.get("body")), repro, it["about"], forced=it.get("depth", 0) > 0)
        elif it["kind"] == "trigger_fact":
            args = {"trigger": it["trigger"]}
            if it.get("tag"):
                args["scope"] = it["tag"]
            try:
                V.check_tools({"trigger": it["trigger"]}, self.server, self.tools)
            except V.Refused as r:
                self.not_covered.append({"item": f"trigger {it['about']}", "reason": r.reason})
                return
            r = self.call("hoi4_check_trigger", args, "explore", it["about"])
            body = r.get("body") or {}
            it["fact"] = {"result": body.get("check", body).get("result"), "unmet": body.get("check", body).get("unmet")}
            self.mod_error_lines(error_lines(body), [{"tool": "hoi4_check_trigger", "args": args}], it["about"])
        self.items_done.append(it["id"])

    def drain_events(self, repro, sweeps, rounds=5):
        """Answer what the run left open (chained events), reading each window first."""
        for _ in range(rounds):
            if self.server == "native":
                r = self.call("hoi4_events", {}, "drain", "open events")
                evs = [e for e in open_events(r.get("body")) if e["event"] and e.get("answerable", True)]
                if not evs:
                    return
                self.look_at_events(evs, repro, sweeps)
                e = evs[-1]
                self.call("hoi4_event_choose", {"event": e["event"], "option": 0}, "drain", f"answer {e['event']}")
            else:
                if self.tools is not None and "hoi4_popups" not in self.tools:
                    return
                r = self.call("hoi4_popups", {"action": "read"}, "drain", "open popups")
                evs = open_events(r.get("body"))
                if not evs:
                    return
                self.look_at_events(evs, repro, sweeps)
                self.call("hoi4_popups", {"action": "answer", "option": 0}, "drain", "answer popup")

    # -- the risky sweeps: time, map modes, an old save (each can crash the game; Road to 56 on 1.20) --------------
    def alive(self, about):
        """One liveness read after a risky step; a game that is gone becomes a blocker finding with the crash log."""
        if self.stopped:
            return False
        tool = "hoi4_overview" if self.server == "native" else "hoi4_status"
        if self.tools is not None and tool not in self.tools:
            return True
        for _ in range(2):                                 # one failed read is not a crash (w187a5's monitor fault)
            r = self.call(tool, {}, "alive", about)
            if r.get("ok"):
                return True
        self.crashed(about, r)
        return False

    def crashed(self, about, answer):
        ev = {"tool_answer": _short(answer.get("text"), 300)}
        for log, n in (("exceptions", 80), ("error", 30)):
            r = self.call("hoi4_logs", {"log": log, "tail": n}, "crash", f"{log}.log tail")
            ev[f"{log}_tail"] = log_lines(r.get("body"))[-n:]
        try:
            with open(os.path.join(self.out, "steps.jsonl"), encoding="utf-8") as f:
                ev["last_actions"] = [json.loads(x) for x in f.read().splitlines()[-15:]]
        except OSError:
            pass
        ev["crash_folders"] = "userdata crashes/ and exceptions/ of the run (listed by the live engineer)"
        self.finding("blocker", "crash", f"the game is gone after {about}", {}, ev,
                     [{"tool": a.get("tool"), "args": a.get("args")} for a in ev.get("last_actions", [])
                      if a.get("phase") not in ("alive", "crash", "mark")][-6:], "certain")
        self.stopped = f"crash after {about}"

    def schema_enum(self, tool, prop):
        s = (self.tool_schemas or {}).get(tool) or {}
        p = ((s.get("inputSchema") or s.get("schema") or {}).get("properties") or {}).get(prop) or {}
        return p.get("enum")

    def risky_sweeps(self, sweeps):
        ex = (self.plan.get("explore") or {})
        if "old_save" in sweeps:
            if not ex.get("old_save"):
                self.not_covered.append({"item": "sweep old_save", "reason": "the plan names no old save "
                                         "(explore.old_save: a save made on the previous mod or game version)"})
            elif self.tools is not None and "hoi4_load" not in self.tools:
                self.not_covered.append({"item": "sweep old_save", "reason": "the server has no save-load tool "
                                         "(native: PLAN items 4 and 13)"})
            else:
                self.call("hoi4_load", {"save": ex["old_save"]}, "sweep", "old_save load")
                if self.alive("loading the old save"):
                    self.run_time(ex, "the old save unpaused")
        if "run_time" in sweeps and not self.stopped:
            self.run_time(ex, "run_time")
        if "map_modes" in sweeps and not self.stopped:
            modes = self.schema_enum("hoi4_map_mode", "mode")
            if not modes:
                self.not_covered.append({"item": "sweep map_modes", "reason": "the server advertises no "
                                         "hoi4_map_mode with an enumerated mode list (pass its tool schemas)"})
            else:
                for m in modes:
                    self.call("hoi4_map_mode", {"mode": m}, "sweep", f"map mode {m}")
                    if not self.alive(f"opening map mode {m}"):
                        break
                    shot = self.call("hoi4_screenshot", {"name": f"mapmode_{m}"[:48]}, "sweep", f"map mode {m}")
                    self.map_shots = getattr(self, "map_shots", []) + shot["row"]["files"]
                else:
                    self.call("hoi4_map_mode", {"mode": modes[0]}, "sweep", "map mode back")
                self.not_covered.append({"item": "map modes beyond the F-keys", "reason": "only the modes the "
                                         "server's hoi4_map_mode lists were opened"})
        if "topbar_windows" in sweeps:
            self.not_covered.append({"item": "sweep topbar_windows", "reason": V.GAP["gui"]})

    def run_time(self, ex, about):
        if self.server == "native":
            secs = ex.get("run_seconds", 60)
            if self.tools is not None and "hoi4_time" not in self.tools:
                self.not_covered.append({"item": f"sweep {about}", "reason": "no hoi4_time"})
                return
            self.call("hoi4_time", {"paused": False}, "sweep", f"{about} unpause")
            left = secs
            while left > 0 and not self.stopped:           # a liveness read every 15 s of real time
                self.sleep(min(15, left))
                left -= 15
                if not self.alive(f"{about} ({secs} s unpaused)"):
                    return
            self.call("hoi4_time", {"paused": True}, "sweep", f"{about} pause")
            self.drain_events([], ["event_text", "loc"])
        else:
            days = ((self.plan.get("budget") or {}).get("game_days")) or 30
            self.call("hoi4_time", {"action": "step", "days": days}, "sweep", f"{about} {days} days")
            self.alive(f"{about} ({days} days)")

    def sweeps_end(self, sweeps):
        if "error_log" in sweeps and (self.tools is None or "hoi4_logs" in self.tools):
            r = self.call("hoi4_logs", {"log": "error", "since": self.mark, "limit": 2000}, "sweep", "error_log")
            lines = log_lines(r.get("body"))
            self.mod_error_lines(lines, [], "the whole run")
            self.vanilla_lines = [x for x in lines if not (self.idx and V.ids_in_line(x, self.idx))][:30]
        if "illegal_position" in sweeps:
            if self.server == "python":
                self.not_covered.append({"item": "sweep illegal_position",
                                         "reason": "the Python hoi4_logs does not read system_debug.log"})
            else:
                r = self.call("hoi4_logs", {"log": "system_debug", "since": "session", "grep": "illegal position",
                                            "limit": 2000}, "sweep", "illegal_position")
                for line in log_lines(r.get("body")):
                    m = re.search(r"([\w/\\.-]+\.gui)\(line (\d+)\): Object \"([^\"]+)\"", line)
                    if m and self.idx and V.ids_in_line(m.group(1), self.idx):
                        self.finding("minor", "illegal_position", _norm_line(line)[:200],
                                     {"file": V.ids_in_line(m.group(1), self.idx), "line": int(m.group(2)),
                                      "element": m.group(3)}, {"log": [line]}, [], "certain")

    def run(self):
        v = self.validation
        if not v["ok"] or self.plan is None:
            return self.finish(verdict="INVALID")
        sweeps = (self.plan.get("explore") or {}).get("sweeps") or V.DEFAULT_SWEEPS
        items, cut = V.derive(self.plan, self.idx) if self.idx else ([], [])
        self.derived = items
        self.not_covered += cut
        if self.idx:
            self.files_phase([i for i in items if not i["live"]])
        self.start()
        refused = {r["claim"]: r["reason"] for r in v["refused"]}
        blockers = set(self.plan.get("blockers", []))
        claims = self.plan["claims"]
        for n, c in enumerate(claims):
            if self.stopped or self.out_of_time():
                self.claims.append({"id": c["id"], "says": c["says"], "verdict": "NOT_RUN",
                                    "reason": self.stopped or "budget: real minutes spent"})
                continue
            row = self.run_claim(c, refused.get(c["id"]), sweeps)
            self.claims.append(row)
            if row["verdict"] == "FAIL" and (c.get("blocker") or f"claim:{c['id']}" in blockers):
                self.stopped = f"blocker claim {c['id']} failed"
            # what is left open is answered before the next claim acts; a next claim with no steps of its own
            # checks the state this one left (an event window, say)
            nxt = claims[n + 1] if n + 1 < len(claims) else None
            if nxt is None or nxt.get("setup") or nxt.get("act"):
                self.drain_events([], sweeps)
        for it in [i for i in items if i["live"]]:
            if self.stopped or self.out_of_time():
                self.not_covered.append({"item": f"{it['kind']} {it['about']}",
                                         "reason": self.stopped or "budget: real minutes spent"})
                continue
            self.explore_item(it, sweeps)
        if not self.stopped:
            self.risky_sweeps(sweeps)
        if not self.stopped:
            self.sweeps_end(sweeps)
            skipped = {n["item"] for n in self.not_covered}
            for it in items:
                if it["kind"] == "sweep" and it["id"] not in self.items_done and f"sweep {it['about']}" not in skipped:
                    self.items_done.append(it["id"])
        self.set_mark(f"{self.mark}-end")
        return self.finish()

    def finish(self, verdict=None):
        report = write_report(self, verdict)
        return report
