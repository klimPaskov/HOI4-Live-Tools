---
name: coordinator-start
description: First steps of any coordinating or planning session on this project, after a context reset, a compaction, a model change or a handover. Use before deciding priorities, writing worker briefs or answering the owner about status. Replaces the old continuation prompts.
---
# Coordinator start

The session-start hook already printed the short state. Then, in this order (each step is one command):

1. `python3 -I <work>/c10/loop/state.py` — integration head, board, broken wiring, essentials counts, unowned rows,
   gate answers, usage, live handovers, research debt, dirty worktrees.
2. The newest owner words: the last two `## ` sections of `<work>/c10/loop/OWNER-DIRECTION-*.md` (verbatim; newest wins).
3. `python3 -I <work>/c10/loop/essentials.py` — the 90-row register, ordered by the first objective that needs each row.
   Every BROKEN/ABSENT/UNUSED row needed for the next objective must have a living owner (a running worker with a branch).
4. `python3 -I <work>/c10/loop/scorecard.py` — where the bar stands (benchmarks.json: skilled human marks).
5. The handover files that state.py lists as touched in the last hours (`STATE-*.md`), only the top 40 lines each.

Do not read: the old notes log (rotated to `<work>/archive/`), whole register files, the stream folder.

Then decide:
- Order work by what cost the last games most (board + essentials), not by what was asked last.
- At most as many workers as the merge gate absorbs (watch MERGE-OUT.txt for queued/RED lines and the cargo lock waits).
- A brief = the job, the evidence (record path:line or essentials row), the definition of done, the handover file name.
  The worker type (`.claude/agents/seat-*`) carries the rules: do not retype them.
- Every claim to the owner names the game record that shows it. Failures first.
- An owner decision is needed only for direction, risk or money; ask him then, plainly, with the options.

Before ending your own turn or context: append your decisions to your handover file (what is running, who owns
what, what to check next and when). The memory index holds only standing rules; state lives in the registers.
