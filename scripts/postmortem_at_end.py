"""The post-mortem at a run's end, for the harness: no model call, nobody asks.

  python3 -I scripts/postmortem_at_end.py RUN [--wait] [--out OUT] [--max-hours H]

Writes hoi4_live.observe.postmortem's output beside the run folder (OUT, default RUN.postmortem) once the run has
ended: closed by the harness (endrun.sh's closed.txt), ended by the launcher's lifetime cap, died (the supervisor's
closed.json without a harness close, or the game gone with no record) or failed to launch (failure.json). The end
cause and its class go into OUT/END.json and the page's first line.

--wait  started with the run (deploybin.sh): wait for any of those ends, then write. Without it (endrun.sh) the
        run must have ended already; a run still running is left alone.
One writer per run (a lock beside OUT); a run that already has its post-mortem is not done again.
"""

import argparse
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

from hoi4_live.errors import LockBusy  # noqa: E402
from hoi4_live.observe import postmortem as P  # noqa: E402
from hoi4_live.platform.filelock import file_gate  # noqa: E402

GRACE = 90      # seconds a supervisor's closed.json waits for the harness's closed.txt (endrun writes it after)


def wait_for_end(run, max_hours, poll=10.0, grace=GRACE, clock=time.time, sleep=time.sleep):
    stop = clock() + max_hours * 3600
    seen_sup = None
    while True:
        end = P.end_cause(run)
        if end["cause"] in ("STOP", "LAUNCH-FAILED"):
            return end
        if end["cause"] != "RUNNING":
            seen_sup = seen_sup or clock()
            if clock() - seen_sup >= grace:
                return end
        if clock() >= stop:
            return dict(end, text=end["text"] + f" (gave up waiting after {max_hours} h)")
        sleep(poll)


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("run")
    ap.add_argument("--out")
    ap.add_argument("--wait", action="store_true")
    ap.add_argument("--max-hours", type=float, default=14.0)
    a = ap.parse_args(argv)
    run = os.path.abspath(a.run.rstrip("/\\"))
    out = os.path.abspath(a.out or run + ".postmortem")
    if not os.path.isdir(run):
        print(json.dumps({"skipped": "no run folder", "run": run}))
        return 1
    try:
        with file_gate(out + ".lock", timeout=0):     # the portable lock: flock on POSIX, msvcrt on Windows
            return _write(run, out, a)
    except LockBusy:
        print(json.dumps({"skipped": "another writer has this run", "run": run}))
        return 0


def _write(run, out, a):
    if os.path.exists(os.path.join(out, "END.json")):
        print(json.dumps({"skipped": "the post-mortem exists", "out": out}))
        return 0
    end = wait_for_end(run, a.max_hours) if a.wait else P.end_cause(run)
    if end["cause"] == "RUNNING":
        print(json.dumps({"skipped": "the run has not ended", "run": run, "end": end}))
        return 0
    t0 = time.time()
    try:
        # the run scan first (seconds): the fundamentals' lines exist even if the replay below fails
        from hoi4_live.observe.runscan import scan_run
        scan_run(run, out, capabilities=True)
    except Exception as ex:  # noqa: BLE001 - the replay still runs
        print(json.dumps({"scan_failed": f"{type(ex).__name__}: {ex}"}), file=sys.stderr)
    try:
        res = P.run_postmortem(run, out)
        summary = {"ok": True, "findings": [r["text"] for r in res["findings"]], "faults": res["faults"]["counts"]}
    except Exception as ex:  # the end record is written whatever failed
        os.makedirs(out, exist_ok=True)
        summary = {"ok": False, "error": f"{type(ex).__name__}: {ex}"}
    rec = dict(summary, end=end, run=os.path.basename(run), seconds=round(time.time() - t0, 1),
               written_at=time.strftime("%Y-%m-%dT%H:%M:%S"))
    with open(os.path.join(out, "END.json"), "w", encoding="utf-8") as f:
        json.dump(rec, f, ensure_ascii=False, indent=1)
    print(json.dumps({"out": out, "end": end["cause"], "ok": summary["ok"]}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
