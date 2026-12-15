---
name: land-a-fix
description: The definition of done for any product change on this project, and how to submit it through the merge gate and prove it in a game. Use whenever anyone asks whether a fix, feature or change is done, finished, ready or can be merged (also "it passes tests, is it done?"), before calling anything finished, before appending to MERGE-INBOX.txt, and when reviewing a worker's report of "done".
---
# Land a fix

A fix is done only when all five hold. Passing tests alone is never done.

1. **Mechanism**: the cause is fixed in the runtime or tools for the whole fault class, for any country and mod
   (nothing hardcoded). A hand order, a plan patch or a one-bed special case is not a fix.
2. **Wired**: every new reader, tool, plan key or rule has its caller/reader in the same change. Check:
   `python scripts/hoi4facts/plan_keys.py check` (plan keys) and `grep -rn <new fn> native/src | wc -l` > 1.
3. **Regression test**: a test that fails before and passes after (unit test or a scenario replay from a real record).
4. **Gate**: worker runs only `check` + `test --lib <module>` + `cargo fmt --check` through cargo_locked.sh, fixes the
   lints visible in its own files, commits (owner identity, no AI attribution), merges `c9/integration`, then appends
   `<branch> <sha> | <what; which test>` to `<work>/c10/loop/MERGE-INBOX.txt` and reads `MERGE-OUT.txt`.
   RED names the failing test or lint: fix, resubmit. STALE: merge the integration head, resubmit.
5. **Game evidence + knowledge**: after MERGED, the head is queued automatically. Show the effect from the board:
   the row's `wiring_broken` no longer lists the subsystem, the essentials row's count moved, or an A/B pair
   (`QUEUE.txt` line with `plan:` override + `ab.py`). Then update the knowledge row: the essentials.json row's
   status/evidence (or a new row), the research register row to `used`, or a claim with its source.

Report in four lines: sha + gate answer; test name; the board row that shows the effect (or "pending: queued at <t>");
the register row changed. If the game does not show the effect, the fix is not done: say so and keep the row open.
