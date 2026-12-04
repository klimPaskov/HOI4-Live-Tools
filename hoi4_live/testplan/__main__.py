"""Command line: validate a test plan against a mod's files, or run it against a server through a call command.

  python -m hoi4_live.testplan validate PLAN --mod DIR [--game DIR] [--tools TOOLS.json]
  python -m hoi4_live.testplan run PLAN --mod DIR [--game DIR] --tools TOOLS.json --call "CMD ..." --out DIR

`--call` is a command that takes a tool name and its JSON arguments as its last two arguments and prints the answer as
JSON ({"isError", "body"} or an MCP result), e.g. the live engineer's `python3 -I macplay.py RUN call` (serve it with
MACPLAY_ALL=1 so every tool is forwarded and no repeat guard answers for the game). `--tools` is the server's tool
list as JSON: a list of names, a list of {name, inputSchema} (`hoi4-live-native --list-tools`), or {"tools": [...]}.
"""

import argparse
import datetime
import json
import os
import shlex
import subprocess
import sys

from .modindex import build
from .runner import Runner
from .validate import derive, validate_plan


def load_tools(path):
    if not path:
        return None, None
    with open(path, encoding="utf-8") as f:
        data = json.load(f)
    if isinstance(data, dict):
        data = data.get("tools") or data.get("result", {}).get("tools") or []
    names, schemas = [], {}
    for t in data:
        if isinstance(t, str):
            names.append(t)
        elif isinstance(t, dict) and t.get("name"):
            names.append(t["name"])
            schemas[t["name"]] = t
    return names, schemas


def normalise(out):
    """{ok, body, text} from a broker line ({isError, body}) or an MCP tools/call result."""
    try:
        data = json.loads(out)
    except ValueError:
        return {"ok": False, "body": {}, "text": out.strip()[:2000]}
    if not isinstance(data, dict):
        return {"ok": False, "body": {}, "text": str(data)[:2000]}
    if "result" in data and isinstance(data["result"], dict):
        data = data["result"]
    body = data.get("body", data.get("structuredContent"))
    text = "\n".join(c.get("text", "") for c in data.get("content", []) if isinstance(c, dict))
    if isinstance(body, str):
        try:
            body = json.loads(body)
        except ValueError:
            text, body = text or body, {}
    if not isinstance(body, dict):
        body = {"value": body}
    if not text:
        text = json.dumps(body, default=str)[:2000]
    return {"ok": not data.get("isError"), "body": body, "text": text}


def command_call(prefix, timeout=300):
    argv = shlex.split(prefix)

    def call(tool, args):
        p = subprocess.run(argv + [tool, json.dumps(args)], capture_output=True, text=True, timeout=timeout)
        if p.returncode != 0 and not p.stdout.strip():
            return {"ok": False, "body": {}, "text": (p.stderr or "").strip()[-2000:] or f"exit {p.returncode}"}
        return normalise(p.stdout.strip().splitlines()[-1] if p.stdout.strip() else "")
    return call


def main(argv=None):
    ap = argparse.ArgumentParser(prog="python -m hoi4_live.testplan")
    ap.add_argument("op", choices=["validate", "run"])
    ap.add_argument("plan")
    ap.add_argument("--mod", required=True, help="the mod folder under test")
    ap.add_argument("--game", help="the game folder (vanilla fallbacks)")
    ap.add_argument("--other-mods", nargs="*", default=[], help="other mods of the playset, in load order")
    ap.add_argument("--tools", help="the server's tool list (JSON)")
    ap.add_argument("--server", choices=["native", "python"])
    ap.add_argument("--call", help="command that calls one tool: CMD TOOL ARGS_JSON")
    ap.add_argument("--out", help="report folder (default RUN-less: ./tests-out/<plan id>/<stamp>)")
    a = ap.parse_args(argv)
    with open(a.plan, encoding="utf-8") as f:
        plan = json.load(f)
    idx = build(a.mod, a.game, a.other_mods)
    tools, schemas = load_tools(a.tools)
    if a.op == "validate":
        res, clean = validate_plan(plan, idx, tools, a.server)
        if clean is not None:
            items, cut = derive(clean, idx)
            res["derived"] = [{k: i[k] for k in ("id", "kind", "about", "rule", "depth", "live")} for i in items]
            res["not_covered"] += cut
        print(json.dumps(res, indent=1, default=str))
        return 0 if res["ok"] else 1
    if not a.call or tools is None:
        ap.error("run needs --call and --tools")
    stamp = datetime.datetime.now().strftime("%Y%m%d_%H%M%S")
    out = a.out or os.path.join("tests-out", plan.get("id", "plan"), stamp)
    os.makedirs(out, exist_ok=True)
    with open(os.path.join(out, "plan.json"), "w", encoding="utf-8") as f:
        json.dump(plan, f, indent=1)
    rep = Runner(command_call(a.call), idx, plan, out, tools, a.server, tool_schemas=schemas).run()
    print(json.dumps({"verdict": rep["verdict"], "counts": rep["counts"], "paths": rep["paths"]}, indent=1))
    return 0 if rep["verdict"] in ("PASS", "PASS_WITH_FINDINGS", "PENDING_LOOK") else 2


if __name__ == "__main__":
    sys.exit(main())
