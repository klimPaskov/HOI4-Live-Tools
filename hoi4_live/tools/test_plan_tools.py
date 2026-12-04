"""hoi4_test: run a coordinating agent's test plan (hoi4_live/testplan; modding-research TEST-PLAN-SPEC).

One dynamic tool, the plan as data: validate (files and tools, before anything is typed), run (claims, exploration
around what changed, sweeps, report), status, report, verdict (the agent's look at a screenshot check). It calls the
other test tools through the dispatcher, so every guard, lock and run mark applies to each step.
"""

import json
import os

from ..errors import ToolError
from ..gamedata import scriptdb
from ..testplan import modindex, report as report_mod
from ..testplan.runner import Runner
from ..testplan.validate import derive, load_schema, validate_plan
from . import dispatch
from .common import result
from .registry import all_tools, tool

_LAST = {}


def _mcp(d):
    body = d.get("structuredContent") if isinstance(d.get("structuredContent"), dict) else {}
    text = "\n".join(c.get("text", "") for c in d.get("content", []) if c.get("type") == "text")
    return {"ok": not d.get("isError"), "body": body, "text": text}


def _mod_dir(session, plan):
    mods = scriptdb.mods_for(session)
    want = (plan.get("mod") or {})
    if want.get("path"):
        return want["path"], [m["path"] for m in mods if m["path"] != want["path"]]
    name = (want.get("name") or "").lower()
    for m in mods:
        if name and name in (m.get("name") or os.path.basename(m["path"])).lower():
            return m["path"], [x["path"] for x in mods if x is not m]
    if mods:
        return mods[-1]["path"], [x["path"] for x in mods[:-1]]
    raise ToolError("no mod under test: give plan.mod.path or enable the mod in the playset", {"field": "plan.mod"})


@tool("hoi4_test",
      "Run a test plan a coordinating agent sent (format hoi4-test-plan/1: what changed, claims with setup / act / "
      "expect / restore, exploration, budget). op validate: checks the plan against the mod's files and this "
      "server's tools and lists the exploration items derived from the files; nothing is typed. op run: runs it "
      "deliberately (files, error.log baseline, claims, every option and neighbour of what changed, sweeps), a "
      "failed step fails its claim and the rest goes on unless it is a blocker; writes report.json/.md, steps.jsonl "
      "and screens/ and returns the verdict. op status / report: the last run. op verdict: your look at a "
      "screenshot check (judge agent). The tester reports; it never edits the mod.",
      {"properties": {
          "op": {"type": "string", "enum": ["validate", "run", "status", "report", "verdict"]},
          "plan": {"type": "object", "description": "the test plan (schema: hoi4_live/testplan/test_plan.schema.json)"},
          "claim": {"type": "string"}, "check": {"type": "integer", "minimum": 0},
          "ok": {"type": "boolean"}, "note": {"type": "string", "maxLength": 400}},
       "required": ["op"]},
      family="testmode", lock="acting", test_only=True,
      examples=[{"args": {"op": "validate", "plan": {"format": "hoi4-test-plan/1", "id": "t1", "claims": [
          {"id": "C1", "says": "my_mod.1 fires", "act": [{"fire_event": "my_mod.1", "tag": "GER"}],
           "expect": [{"event_open": "my_mod.1"}]}]}}},
                {"args": {"op": "verdict", "claim": "C4", "check": 0, "ok": True, "note": "picture shown"}}])
def hoi4_test(session, args):
    op = args["op"]
    if op in ("status", "report"):
        if not _LAST:
            return result("no test plan has run in this session", ran=False)
        path = os.path.join(_LAST["out"], "report.json")
        rep = {}
        if os.path.exists(path):
            with open(path, encoding="utf-8") as f:
                rep = json.load(f)
        if op == "status":
            return result(f"plan {_LAST['plan']}: {rep.get('verdict', 'running')}", plan=_LAST["plan"],
                          out=_LAST["out"], verdict=rep.get("verdict"), counts=rep.get("counts"))
        return result(f"report of {_LAST['plan']}: {rep.get('verdict')}", report=rep,
                      md=os.path.join(_LAST["out"], "report.md"))
    if op == "verdict":
        if not _LAST or "claim" not in args or "check" not in args or "ok" not in args:
            raise ToolError("verdict needs a run, claim, check and ok", {"field": "claim"})
        rep = report_mod.set_verdict(_LAST["out"], args["claim"], args["check"], args["ok"], args.get("note", ""))
        return result(f"claim {args['claim']}: {next(c['verdict'] for c in rep['claims'] if c['id'] == args['claim'])}",
                      verdict=rep["verdict"], counts=rep["counts"])
    plan = args.get("plan")
    if not isinstance(plan, dict):
        raise ToolError("op validate/run needs the plan", {"field": "plan"})
    mod_dir, others = _mod_dir(session, plan)
    idx = modindex.build(mod_dir, session.cfg.game_dir, others)
    tools = [t.name for t in all_tools()]
    if op == "validate":
        res, clean = validate_plan(plan, idx, tools, "python")
        if clean is not None:
            items, cut = derive(clean, idx)
            res["derived"] = [{k: i[k] for k in ("id", "kind", "about", "rule", "depth", "live")} for i in items]
            res["not_covered"] += cut
        return result(f"plan {'valid' if res['ok'] else 'INVALID'}: {len(res['refused'])} claim(s) refused, "
                      f"{len(res.get('derived', []))} exploration item(s)", **res)
    out = session.artifact_path(f"test_{plan.get('id', 'plan')}")
    os.makedirs(out, exist_ok=True)
    with open(os.path.join(out, "plan.json"), "w", encoding="utf-8") as f:
        json.dump(plan, f, indent=1)
    _LAST.update(plan=plan.get("id"), out=out)
    schemas = {t.name: {"name": t.name, "inputSchema": t.schema} for t in all_tools()}
    rep = Runner(lambda name, a: _mcp(dispatch.call(session, name, a)), idx, plan, out, tools, "python",
                 sleep=session.sleep, tool_schemas=schemas).run()
    return result(f"test plan {plan.get('id')}: {rep['verdict']} ({rep['counts']['findings']} finding(s))",
                  verdict=rep["verdict"], counts=rep["counts"], paths=rep["paths"],
                  findings=rep["findings"][:20], not_covered=rep["not_covered"][:20])


load_schema()  # the shared schema ships with the package; fail at import, not at the first call
