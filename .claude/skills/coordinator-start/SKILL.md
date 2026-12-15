---
name: coordinator-start
description: First steps of any coordinating or planning session on this project, after a context reset, a compaction, a model change or a handover. Use before deciding priorities, writing worker briefs or answering the owner about status. Replaces the old continuation prompts.
---
# Coordinator start

The session-start hook already printed the short state. Then, in this order (each step is one command):

0. `<work>/c10/loop/STATE-COORD.md`: the previous coordinator's handover (objective and dates, what blocks it, decisions that
   bind, promises without an owner). Everything the registers do not show is there.
1. `python3 -I <work>/c10/loop/state.py --open`: every branch with unmerged work, its last gate verdict, its owner file. Adopt
   every ORPHAN RISK row, and every "owner idle" row that is not pending in the gate: start a new seat of the right type
   (`.claude/agents/seat-*`) on that branch and worktree with its STATE file as the brief, or record in STATE-COORD.md why not.
   An "owner LIVE" row (its STATE or SEAT-REPORTS moved within the hour) may be a seat still running: never start a second seat
   in that worktree; look again when it goes idle. Seats of an earlier session cannot be messaged and never report to you:
   they live on only as branch + worktree + STATE file + MERGE-INBOX line + `<work>/c10/loop/SEAT-REPORTS.txt` line.
2. `python3 -I <work>/c10/loop/state.py`: integration head, board, gate answers, usage, handovers, mistakes, open work.
   The newest owner words: the last two `## ` sections of `<work>/c10/loop/OWNER-DIRECTION-*.md` (verbatim; newest wins).
3. `python3 -I <work>/c10/loop/essentials.py` — the 90-row register, ordered by the first objective that needs each row.
   Every BROKEN/ABSENT/UNUSED row needed for the next objective must have a living owner (a running worker with a branch).
4. `python3 -I <work>/c10/loop/scorecard.py` — where the bar stands (benchmarks.json: skilled human marks).
5. The handover files that state.py lists as touched in the last hours (`STATE-*.md`), only the top 40 lines each.

Do not read: the old notes log (rotated to `<work>/archive/`), whole register files, the stream folder.

Then decide:
- Order work by what cost the last games most (board + essentials), not by what was asked last.
- Waiting is yours, not a seat's (a seat cannot sleep through a wait and burns its budget reading logs): run
  `zsh <work>/c10/loop/watch.sh` as ONE background task; it returns on a campaign row, on gate verdicts or at its deadline.
  Start a seat only when what it returns needs work.
- At most as many workers as the merge gate absorbs (watch MERGE-OUT.txt for queued/RED lines and the cargo lock waits).
- A brief = the job, the evidence (record path:line or essentials row), the definition of done, the handover file name.
  The worker type (`.claude/agents/seat-*`) carries the rules: do not retype them.
- Every claim to the owner names the game record that shows it. Failures first.
- An owner decision is needed only for direction, risk or money; ask him then, plainly, with the options.

Before ending your turn or context: let running seats stop with their handover (STATE top + SEAT-REPORTS line) or list them
as still running in `<work>/c10/loop/STATE-COORD.md`; update it (what is running, who owns what, decisions,
what to check next and when), then `python3 -I <work>/c10/loop/handoff_check.py` must say READY before you hand over.
The memory index holds only standing rules; state lives in the registers.
