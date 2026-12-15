---
name: run-rehearsal-or-stream
description: Procedure for the private full rehearsal (Thursday night, local recording only) and the live stream (Saturday midday, Germany 1936 FAIR): preconditions, stopping the test loop, who starts what, the end guard, recording, what nobody may do, and the after-run step. Use for "we rehearse tonight, what has to happen?", "get ready for the stream", "is the stream ready?", "start the rehearsal", and before any recorded or broadcast campaign.
---
# Rehearsal or stream

Sources: memory stream-3-2026-12-19.md, deepseek-fallback-and-stream-end.md, record-only-clean-runs.md, macos-run-setup-
decisions.md, launch-hoi4-without-steam.md; STATE-COORD.md. **Never read, list or search the stream folder** (keys; `forbidden_paths` in `.claude/local.json`).

Preconditions (report each with its record; failures first):
1. The whole campaign proven dynamic in unrecorded runs, not a leg (stream-3 bar: Poland, France, Barbarossa, Sea Lion;
   no cap until the USSR falls). Stream only on his word, at the agreed time; never offer postponement.
2. Before a stream: readiness report to him under six headings (tested; untested and risks; autonomy and recovery;
   recording, analytics, learning; expected usage; what needs him). Usage after the Sat 10:00 reset.
3. Test loop stopped for the whole run: `touch <work>/c10/loop/STOP` (loop daemon), `MERGE-STOP` (merge daemon),
   `STOP-KEEPER` (lock keeper); check they exited (logs); delete the three files afterwards to resume.
4. One game instance (`pgrep -x hoi4`, creation time and executable); Steam closed; game launched from its binary,
   10 DLCs, 1920x1080 settings, app-only display switch; task-port right valid (loop writes NEEDS-RIGHT if missing).
5. Disk: the recording needs its size free (13 Dec offline rehearsal refused at 0 GB: about 1.9 GB/h low profile,
   29 GB for 12 h at 4000k). Start-order dry run read-back: `<work>/c10/rehearsal/<id>/CHECKLIST.md` (10 steps).
6. Armed before start: the end guard (hard facts only: game gone, played country capitulated, game left paused,
   campaign cannot continue; 10-minute card, then a clean end; proven on replay by
   `<work>/c10/endguard/run_scenarios.py`, see FINDINGS.md section 4) and, for streams, the DeepSeek fallback
   (planner, strategist, narrator; the stream says so). Rehearsal = broadcast replaced by a local file. Stream models:
   Sonnet planner, Opus strategist (13 Dec); planner ON; FAIR; no console.

During: no hand orders; nobody ends, pauses or restarts the run or stream without his word (the guard's hard facts
are his standing word); panel and narrator show only relevant values; unit-level zoom. Need him at the Mac: tell him
plainly; do not close the game for it without his word.
After: guard ends or he ends; keep the recording until he has watched it (size, location, game date to video time,
footage-fit or review tape by duplicates/refusals/idle stretches); then the after-a-campaign skill; resume the loop.
UNKNOWN (ask the owner): who runs the stream stack (it lives in the forbidden folder); the recording folder for
Thursday; the Thursday start time (default 20:00, loop stopped 19:00, not confirmed); DeepSeek in the rehearsal;
the exact launch command for a campaign run (find in docs/CAMPAIGN_GUIDE.md on c9/integration, `hoi4-live play`).
