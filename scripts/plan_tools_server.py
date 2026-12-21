#!/usr/bin/env python3
"""Resident plan-tool worker: the planner's gates ask it to run validate_plan.py or lint_plan.py in a process that
stays up, so the game files are read and parsed once per process and not once per plan.

Protocol (stdout carries protocol JSON only, one object per line):
  in : {"id": n, "tool": "lint" | "validate", "argv": [the tool's own arguments, as on its command line]}
  out: {"id": n, "rc": exit status, "out": stdout + stderr of the tool}   (and {"ready": true} once at start)
The answer is the tool's own main() with the tool's own printing, so it is the text the command line gives; only
load_game differs: it returns the Game of the same (folder, mods) it built before, with its parsed files.

Usage: python3 -I plan_tools_server.py        (the planner starts it; see hoi4_live/planner/gates.py)
"""
import io
import json
import os
import sys
from contextlib import redirect_stderr, redirect_stdout

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

_GAMES = {}


def _caching(real):
    """load_game(game_dir, userdir, mod_args) that builds each Game once per process."""
    def load_game(game_dir, userdir=None, mod_args=()):
        key = (os.path.abspath(game_dir), userdir, tuple(mod_args))
        if key not in _GAMES:
            _GAMES[key] = real(game_dir, userdir, mod_args)
        return _GAMES[key]
    return load_game


def tools():
    from hoi4facts import lint_plan
    import validate_plan
    lint_plan.load_game = _caching(lint_plan.load_game)
    validate_plan.load_game = _caching(validate_plan.load_game)
    return {"lint": lint_plan.main, "validate": validate_plan.main}


def run_one(fns, tool, argv):
    out, err = io.StringIO(), io.StringIO()
    rc = 0
    try:
        with redirect_stdout(out), redirect_stderr(err):
            rc = fns[tool](list(argv))
    except SystemExit as e:  # the tools exit on usage problems: the message and the status, as the command line
        code = e.code
        if isinstance(code, str):
            err.write(code + "\n")
            rc = 1
        else:
            rc = 0 if code is None else int(code)
    except BaseException as e:  # noqa: BLE001 - a traceback as the command line prints it, status 1
        import traceback
        err.write(traceback.format_exc())
        rc = 1
        if isinstance(e, KeyboardInterrupt):
            raise
    return rc if isinstance(rc, int) else (1 if rc else 0), out.getvalue() + err.getvalue()


def main():
    proto = sys.stdout
    sys.stdout = sys.stderr  # nothing but the protocol reaches the real stdout
    fns = tools()
    proto.write(json.dumps({"ready": True}) + "\n")
    proto.flush()
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            req = json.loads(line)
            rc, text = run_one(fns, req["tool"], req.get("argv") or [])
            reply = {"id": req.get("id"), "rc": rc, "out": text}
        except Exception as e:  # noqa: BLE001
            reply = {"id": None, "rc": 70, "out": "plan_tools_server: %s: %s" % (type(e).__name__, e)}
        proto.write(json.dumps(reply) + "\n")
        proto.flush()
    return 0


if __name__ == "__main__":
    sys.exit(main())
