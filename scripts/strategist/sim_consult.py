#!/usr/bin/env python3
"""sim_consult.py: the strategist's template choice checked by the battle model (hoi4_sim op=search).

    sim_consult.py --run RUN --game DIR [--binary PATH]      consult for RUN/computed.json, write RUN/sim/
    sim_consult.py --run RUN --gate                          exit 1 when the model was not consulted

The computed step (computed.py) picks the attack template with the Python estimate (hoi4facts.evaluators.template).
This asks the native runtime's battle model the same question with the same inputs: our country's technologies
at its history start, the first enemy's most fielded history template (public files, FAIR: never memory), the
terrain of our border with that enemy, and the estimate's template as the incumbent to beat. The answer, its
record id and the verdict (the model agrees, or prefers another layout and by how much) go to
RUN/sim/template_<role>.json; the strategize gate refuses to plan when that record is missing.

The model runs in the native binary over stdio (the same tool a player calls): --binary, else $HOI4_SIM_BIN, else
native/target/release/hoi4-live-native, else hoi4-live-native on PATH. Stdlib only, Python 3.9+.
"""
import argparse
import json
import os
import re
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
ROLES = ("attacker",)
TOOL = "hoi4_sim"


def binary(given=None):
    for c in (given, os.environ.get("HOI4_SIM_BIN"), os.path.join(ROOT, "native", "target", "release", "hoi4-live-native")):
        if c and os.path.isfile(c) and os.access(c, os.X_OK):
            return c
    return shutil.which("hoi4-live-native")


def enemy_of(why):
    """'FRA Infantry Division (fielded 40)' -> ('FRA', 'Infantry Division'); None when the estimate named none."""
    m = re.match(r"^([A-Z][A-Z0-9]{2}) (.+?)(?: \(fielded \d+\))?$", why or "")
    return (m.group(1), m.group(2)) if m else None


def question(computed, role, game):
    """The hoi4_sim search arguments for one role of RUN/computed.json, or (None, why not)."""
    t = (computed.get("template") or {}).get(role) or {}
    if not t.get("templates"):
        return None, "the estimate chose no %s template" % role
    enemy = enemy_of(t.get("enemy_template"))
    if not enemy:
        return None, "the estimate named no enemy template"
    shares = t.get("terrain_shares")
    if not shares:
        return None, "no terrain: %s" % (t.get("terrain_from") or "unknown")
    inc = t["templates"][0]
    q = {"op": "search", "game_dir": game, "country": computed["tag"],
         "versus": {"template": enemy[1], "country": enemy[0]},
         "terrain": {k: v for k, v in shares.items() if v}, "role": "attack", "top": 3,
         "incumbent": {"name": "computed %s" % role, "regiments": dict(inc.get("battalions") or {}),
                       "support": list(inc.get("support") or [])}}
    if t.get("chosen_width"):
        q["constraints"] = {"width": [max(2, int(t["chosen_width"]) - 10), int(t["chosen_width"]) + 10]}
    return q, None


def call(exe, args, timeout=600):
    msgs = [{"jsonrpc": "2.0", "id": 1, "method": "initialize",
             "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "sim_consult", "version": "1"}}},
            {"jsonrpc": "2.0", "method": "notifications/initialized"},
            {"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": TOOL, "arguments": args}}]
    p = subprocess.run([exe], input="".join(json.dumps(m) + "\n" for m in msgs), capture_output=True, text=True,
                       timeout=timeout)
    for line in p.stdout.splitlines():
        try:
            r = json.loads(line)
        except ValueError:
            continue
        if r.get("id") == 2:
            res = r.get("result") or {}
            text = "".join(c.get("text", "") for c in res.get("content") or [])
            body = json.loads(text) if text.startswith("{") else {"text": text}
            if res.get("isError") or r.get("error"):
                raise RuntimeError(json.dumps(r.get("error") or body)[:600])
            return body
    raise RuntimeError("no answer from %s (exit %s): %s" % (exe, p.returncode, p.stderr[-400:]))


def verdict(answer):
    """agrees / prefers: whether the model's best layout is the incumbent (the estimate's choice)."""
    s = json.dumps(answer)
    inc = re.search(r"incumbent[^.]*?(best|beaten|kept|wins|loses)", s, re.I)
    return {"result": answer.get("result"), "incumbent": (inc.group(0)[:200] if inc else None),
            "record": answer.get("record"), "cite": answer.get("cite")}


def consult(run_dir, game, exe=None):
    computed = json.load(open(os.path.join(run_dir, "computed.json")))
    out_dir = os.path.join(run_dir, "sim")
    os.makedirs(out_dir, exist_ok=True)
    rows = []
    for role in ROLES:
        rec = {"tool": TOOL, "decision": "template", "role": role, "tag": computed.get("tag")}
        q, why = question(computed, role, game)
        exe = binary(exe)
        if q is None:
            rec.update(status="not_consulted", reason=why)
        elif not exe:
            rec.update(status="not_consulted", reason="no hoi4-live-native binary (--binary, $HOI4_SIM_BIN)", question=q)
        else:
            try:
                ans = call(exe, q)
                rec.update(status="consulted", question=q, answer=ans, verdict=verdict(ans))
            except Exception as e:  # noqa: BLE001 - the gate reports it
                rec.update(status="not_consulted", reason="%s: %s" % (type(e).__name__, e), question=q)
        with open(os.path.join(out_dir, "template_%s.json" % role), "w") as f:
            json.dump(rec, f, indent=1, sort_keys=True)
        rows.append(rec)
    return rows


def lines(rows):
    """computed.md lines (tagged [S]) for the strategist."""
    out = []
    for r in rows:
        if r["status"] == "consulted":
            v = r["verdict"]
            out.append("- [S] battle model (hoi4_sim op=search, record %s) on the %s template: %s%s" % (
                v.get("record"), r["role"], v.get("result"), "; cite: %s" % v["cite"] if v.get("cite") else ""))
        else:
            out.append("- [S] battle model NOT consulted on the %s template: %s" % (r["role"], r.get("reason")))
    return out


def gate(run_dir):
    """None when every role's template was checked by the model, else the reason (the strategize gate)."""
    for role in ROLES:
        f = os.path.join(run_dir, "sim", "template_%s.json" % role)
        if not os.path.exists(f):
            return "the battle model was not consulted for the %s template (no RUN/sim/template_%s.json)" % (role, role)
        r = json.load(open(f))
        if r.get("status") != "consulted":
            return "the battle model was not consulted for the %s template: %s" % (role, r.get("reason"))
    return None


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("--run", required=True)
    ap.add_argument("--game")
    ap.add_argument("--binary")
    ap.add_argument("--gate", action="store_true")
    a = ap.parse_args(argv)
    if a.gate:
        why = gate(a.run)
        print(why or "sim gate: the template choice was checked by the battle model")
        return 1 if why else 0
    if not a.game:
        ap.error("--game is needed to consult")
    rows = consult(a.run, a.game, a.binary)
    print("\n".join(lines(rows)))
    return 0 if all(r["status"] == "consulted" for r in rows) else 1


if __name__ == "__main__":
    sys.exit(main())
