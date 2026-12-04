"""The test report for the coordinating agent (TEST-PLAN-SPEC section 4): report.json and report.md in the run's
folder, screenshots in screens/, every step in steps.jsonl. Findings carry evidence or are not written."""

import datetime
import json
import os

FORMAT = "hoi4-test-report/1"
SEVERITY_ORDER = {"blocker": 0, "major": 1, "minor": 2, "needs_review": 3}


def _has_evidence(f):
    ev = f.get("evidence") or {}
    w = f.get("where") or {}
    return bool(w.get("file") or w.get("line") or any(v not in (None, [], {}, "") for v in ev.values()))


def build(runner, verdict=None):
    v = runner.validation
    findings = [f for f in runner.findings.values() if _has_evidence(f)]
    findings.sort(key=lambda f: (SEVERITY_ORDER.get(f["severity"], 9), -f["count"], f["kind"]))
    for i, f in enumerate(findings, 1):
        f["id"] = f"F{i}"
        if not f["more_evidence"]:
            f.pop("more_evidence")
    claims = runner.claims
    counts = {k: sum(1 for c in claims if c.get("verdict") == k)
              for k in ("PASS", "FAIL", "NOT_CHECKABLE", "NOT_RUN", "PENDING_LOOK")}
    counts["findings"] = len(findings)
    for s in SEVERITY_ORDER:
        counts[s] = sum(1 for f in findings if f["severity"] == s)
    if verdict is None:
        if runner.stopped or counts["FAIL"] or counts["blocker"]:
            verdict = "FAIL"
        elif counts["PENDING_LOOK"]:
            verdict = "PENDING_LOOK"
        elif counts["major"] or counts["NOT_CHECKABLE"]:
            verdict = "PASS_WITH_FINDINGS"
        else:
            verdict = "PASS"
    derived = getattr(runner, "derived", [])
    done = set(runner.items_done)
    return {
        "format": FORMAT, "plan": runner.plan_id, "server": runner.server,
        "written": datetime.datetime.now().isoformat(timespec="seconds"),
        "seconds": round(runner.now() - runner.t0, 1), "steps": runner.steps,
        "game": {"mode": runner.mode}, "verdict": verdict, "stopped": runner.stopped, "counts": counts,
        "validation": {"ok": v.get("ok"), "errors": v.get("errors"), "refused": v.get("refused"),
                       "changed_missing": v.get("changed_missing"), "notes": v.get("notes")},
        "claims": claims, "findings": findings,
        "exploration": {"derived": len(derived), "covered": sum(1 for i in derived if i["id"] in done),
                        "items": [{k: i.get(k) for k in ("id", "kind", "about", "rule", "depth", "fact")}
                                  | {"done": i["id"] in done} for i in derived]},
        "not_covered": runner.not_covered, "baseline": runner.baseline,
        "vanilla_error_lines": getattr(runner, "vanilla_lines", []),
        "map_mode_screens": getattr(runner, "map_shots", []),
        "tool_problems": getattr(runner, "tool_problems", []),
    }


def _md(rep):
    c = rep["counts"]
    out = [f"# Test report: {rep['plan']}", "",
           f"**{rep['verdict']}**: claims {c['PASS']} pass, {c['FAIL']} fail, {c['NOT_CHECKABLE']} not checkable, "
           f"{c['NOT_RUN']} not run, {c['PENDING_LOOK']} waiting for a look; findings {c['findings']} "
           f"({c['blocker']} blocker, {c['major']} major, {c['minor']} minor, {c['needs_review']} to review).", "",
           f"Server {rep['server']}, launch mode {rep['game']['mode'] or 'unknown'}, {rep['steps']} steps, "
           f"{rep['seconds']} s, written {rep['written']}." + (f" STOPPED: {rep['stopped']}." if rep["stopped"] else ""),
           ""]
    val = rep["validation"]
    if val["errors"] or val["refused"]:
        out += ["## Plan validation", ""]
        out += [f"- error: {e}" for e in val["errors"] or []]
        out += [f"- {m['kind']} `{m['id']}`: {m['reason']}" for m in val.get("changed_missing") or []]
        out += [f"- claim {r['claim']} refused ({r['code']}): {r['reason']}" for r in val["refused"] or []]
        out.append("")
    out += ["## Claims", "", "| claim | verdict | says | evidence |", "|---|---|---|---|"]
    for cl in rep["claims"]:
        ev = cl.get("reason") or "; ".join(
            f"{x['check']}: {'ok' if x['ok'] else ('LOOK' if x['ok'] is None else 'NO')}"
            + (f" (observed {json.dumps(x.get('observed'), default=str)[:80]})" if x["ok"] is False else "")
            + (f" {x['note']}" if x.get("note") else "")
            + (f" [{x['evidence']['screenshot']}]({x['evidence']['screenshot']})"
               if isinstance(x.get("evidence"), dict) and x["evidence"].get("screenshot") else "")
            for x in cl.get("checks", []))
        out.append(f"| {cl['id']} | {cl['verdict']} | {cl['says'].replace('|', '/')} | {ev.replace('|', '/')} |")
    out += ["", "## Findings", ""]
    if not rep["findings"]:
        out.append("None.")
    for f in rep["findings"]:
        w = f["where"]
        place = ", ".join(f"{k} {w[k]}" for k in ("file", "line", "element", "key") if w.get(k) is not None)
        out.append(f"- **{f['id']} {f['severity']} {f['kind']}** ({f['confidence']}, {f['source']}"
                   + (f", x{f['count']}" if f["count"] > 1 else "") + f"): {f['what']}")
        if place:
            out.append(f"  - where: {place}")
        out.append(f"  - evidence: `{json.dumps(f['evidence'], default=str)[:400]}`")
        if f["repro"]:
            out.append("  - repro: " + "; ".join(f"{r['tool']} {json.dumps(r['args'])}" for r in f["repro"][:8]))
    ex = rep["exploration"]
    out += ["", f"## Exploration: {ex['covered']} of {ex['derived']} derived items covered", ""]
    for i in ex["items"]:
        fact = f" -> {json.dumps(i['fact'], default=str)[:120]}" if i.get("fact") else ""
        out.append(f"- {'x' if i['done'] else ' '} {i['id']} {i['kind']} {i['about']} ({i['rule']}){fact}")
    if rep.get("tool_problems"):
        out += ["", "## Tool problems (not mod findings)", ""]
        out += [f"- {t['what']} (step {t['step']}): {t['answer']}" for t in rep["tool_problems"]]
    out += ["", "## Not covered", ""]
    out += [f"- {n['item']}: {n['reason']}" for n in rep["not_covered"]] or ["Nothing."]
    b = rep["baseline"]
    out += ["", "## Baseline", "",
            f"error.log lines before the plan: {b['error_lines'] if b else 'not read'}"
            + (f", of which naming the mod: {len(b['mod_lines'])}" if b else ""), ""]
    if rep["vanilla_error_lines"]:
        out += [f"New error.log lines that name no mod file ({len(rep['vanilla_error_lines'])}, not findings):", ""]
        out += [f"    {x}" for x in rep["vanilla_error_lines"][:15]]
    return "\n".join(out) + "\n"


def write_report(runner, verdict=None):
    rep = build(runner, verdict)
    with open(os.path.join(runner.out, "report.json"), "w", encoding="utf-8") as f:
        json.dump(rep, f, indent=1, default=str)
    with open(os.path.join(runner.out, "report.md"), "w", encoding="utf-8") as f:
        f.write(_md(rep))
    rep["paths"] = {"json": os.path.join(runner.out, "report.json"), "md": os.path.join(runner.out, "report.md"),
                    "steps": os.path.join(runner.out, "steps.jsonl"), "screens": os.path.join(runner.out, "screens")}
    return rep


def set_verdict(out_dir, claim, check, ok, note=""):
    """The testing agent's verdict on a `judge: agent` screenshot check; the claim's verdict and the files follow."""
    path = os.path.join(out_dir, "report.json")
    with open(path, encoding="utf-8") as f:
        rep = json.load(f)
    cl = next((c for c in rep["claims"] if c["id"] == claim), None)
    if cl is None or not (0 <= check < len(cl.get("checks", []))):
        raise KeyError(f"no check {check} in claim {claim}")
    x = cl["checks"][check]
    x["ok"], x["note"] = bool(ok), (note or x.get("note") or "") + " (agent's look)"
    oks = [c["ok"] for c in cl["checks"]]
    cl["verdict"] = "FAIL" if False in oks else ("PENDING_LOOK" if None in oks else "PASS")
    counts = rep["counts"]
    for k in ("PASS", "FAIL", "PENDING_LOOK"):
        counts[k] = sum(1 for c in rep["claims"] if c.get("verdict") == k)
    if counts["FAIL"]:
        rep["verdict"] = "FAIL"
    elif rep["verdict"] == "PENDING_LOOK" and not counts["PENDING_LOOK"]:
        rep["verdict"] = "PASS_WITH_FINDINGS" if (counts.get("major") or counts.get("NOT_CHECKABLE")) else "PASS"
    with open(path, "w", encoding="utf-8") as f:
        json.dump(rep, f, indent=1, default=str)
    with open(os.path.join(out_dir, "report.md"), "w", encoding="utf-8") as f:
        f.write(_md(rep))
    return rep
