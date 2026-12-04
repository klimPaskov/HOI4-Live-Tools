"""The in-game player on EXCEPTIONS ONLY (owner, 4 Dec 2026): it is woken only for a case no code owns, reads only
what the wake names, and every case becomes a rule candidate for an engineer.

A case no code owns is a feed row of kind `wake_player` (urgent since builder 218: plan-ignored alerts became
`alert_standing` and never wake; see native/src/resident.rs): a refusal with no rule (`needs_rule`,
`refusal_without_rule:*`), an order given up (`order_given_up:*`), an unknown game alert, a step the plan has no rows
for, a shortage no lane can answer. Revision requests go to the campaign reviewer, not the player.

    python -m hoi4_live.play.exceptions watch RUN [--player-cmd CMD] [--once]
        Reads the leg's feed log (--feed, default RUN/decisions.jsonl as the leg monitor writes it: one feed row
        {seq, kind, urgent, date, game_hour, detail} per line), appends each new case to
        OUT/rule_candidates.jsonl (--out, default RUN) as {case, status: waiting}. With --player-cmd (a command line with {prompt}, e.g.
        the subscription CLI as start_player.sh runs it) it starts ONE short player turn per case with a prompt that
        names only that case, then records what it did (its last answer) and the status `answered`. Without a player
        the cases wait in the list and the leg runs on: the executor and the reviewer never depend on the player.

Nothing here reads periodically on the player's behalf and nothing pauses the game.
"""

import argparse
import json
import os
import subprocess
import sys
import time

CASE_KINDS = ("wake_player",)

PROMPT = """You are the exception handler of a running Hearts of Iron IV campaign. The executor carries the plan; you
are woken only because no code owns this case. Read ONLY what the case names (its evidence and the tool it names);
do not survey the game, do not read on a schedule, never pause the game. The campaign's play-mode rules (FAIR or
META, plan.json constraints) apply; console and test tools are not campaign play.

THE CASE (from the feed):
{case}

Do one of: (1) the single order that settles it, with the tool the case names; (2) if it needs a plan change,
hoi4_plan {{"op":"request_revision","reason":"<one line>"}} (the campaign reviewer takes it); (3) nothing, if it needs
no action. Then answer in THREE lines exactly:
RULE: <the general rule that would let code own this case next time: when <situation>, do <action>, because <why>>
DID: <what you did, with the tool and arguments, or "nothing">
OUTCOME: <the receipt or answer you saw>
"""


def case_of(row):
    """A case dict for a feed row that only the player can answer, else None."""
    if row.get("kind") not in CASE_KINDS:
        return None
    d = row.get("detail") if isinstance(row.get("detail"), dict) else {}
    if (d.get("evidence") or {}).get("plan_ignores"):
        return None
    return {"seq": row.get("seq"), "date": row.get("date"), "game_hour": row.get("game_hour"),
            "reason": d.get("reason"), "rule": d.get("rule"), "message": d.get("message"),
            "evidence": d.get("evidence")}


def parse_answer(text):
    out = {}
    for line in (text or "").splitlines():
        for key in ("RULE", "DID", "OUTCOME"):
            if line.strip().upper().startswith(key + ":"):
                out[key.lower()] = line.split(":", 1)[1].strip()
    return out


class Candidates:
    def __init__(self, run_dir):
        self.path = os.path.join(run_dir, "rule_candidates.jsonl")

    def seen(self):
        if not os.path.exists(self.path):
            return set()
        with open(self.path, encoding="utf-8") as f:
            return {(json.loads(x).get("case") or {}).get("reason") for x in f if x.strip()}

    def add(self, entry):
        with open(self.path, "a", encoding="utf-8") as f:
            f.write(json.dumps(entry, ensure_ascii=False) + "\n")


def feed_rows(path, offset):
    """New feed rows of the feed log from a byte offset; (rows, new offset)."""
    if not os.path.exists(path):
        return [], offset
    rows = []
    with open(path, encoding="utf-8", errors="replace") as f:
        f.seek(offset)
        for line in f:
            line = line.strip()
            if line.startswith("{"):
                try:
                    obj = json.loads(line)
                except ValueError:
                    continue
                rows += obj.get("changes") if isinstance(obj.get("changes"), list) else [obj]
        offset = f.tell()
    return rows, offset


def handle(run_dir, row, candidates, player_cmd=None, runner=None, timeout=300):
    case = case_of(row)
    if not case or case["reason"] in candidates.seen():
        return None
    entry = {"case": case, "status": "waiting", "at": time.strftime("%Y-%m-%dT%H:%M:%S")}
    if player_cmd:
        prompt = PROMPT.format(case=json.dumps(case, ensure_ascii=False, indent=1))
        argv = [a.replace("{prompt}", prompt) for a in player_cmd]
        run = runner or (lambda a: subprocess.run(a, capture_output=True, text=True, timeout=timeout).stdout)
        try:
            answer = run(argv)
        except (OSError, subprocess.TimeoutExpired) as e:
            answer = "OUTCOME: player failed: %s" % e
        entry.update(parse_answer(answer))
        entry["status"] = "answered" if entry.get("rule") else "answered_without_rule"
    candidates.add(entry)
    return entry


def main(argv=None):
    ap = argparse.ArgumentParser(prog="python -m hoi4_live.play.exceptions")
    sub = ap.add_subparsers(dest="cmd", required=True)
    w = sub.add_parser("watch")
    w.add_argument("run")
    w.add_argument("--player-cmd", help="a JSON list: the player command with {prompt} where the prompt goes")
    w.add_argument("--once", action="store_true")
    w.add_argument("--feed", help="the feed log (default RUN/decisions.jsonl)")
    w.add_argument("--out", help="where rule_candidates.jsonl goes (default RUN)")
    w.add_argument("--poll", type=float, default=2.0)
    a = ap.parse_args(argv)
    cmd = json.loads(a.player_cmd) if a.player_cmd else None
    cands = Candidates(a.out or a.run)
    offset = 0
    feed = a.feed or os.path.join(a.run, "decisions.jsonl")
    while True:
        rows, offset = feed_rows(feed, offset)
        for r in rows:
            e = handle(a.run, r, cands, cmd)
            if e:
                print(json.dumps({"case": e["case"]["reason"], "status": e["status"]}), file=sys.stderr)
        if a.once:
            return 0
        time.sleep(a.poll)


if __name__ == "__main__":
    sys.exit(main())
