---
name: trace-a-decision
description: Audit method that traces one class of game decision through input, authority, delivery, effect and feedback in real game records, to find capabilities that are built but disconnected, unused or without effect. Use when games stay bad although tests pass, when a register row says BROKEN or UNUSED without a cause, or after a campaign.
---
# Trace a decision

Automatic part (already runs after every game): `wiring.py BEDDIR` gives per subsystem P produced, E evaluated,
C consumed, A applied, X effect, F fed back; the board row carries `wiring_broken`. `unused.py` lists tools with no
call or order for many games and dead pub fns. Start from those, not from reading code.

Manual trace, one decision class at a time (e.g. "attack allocation", "civ/mil switch"), on the newest bed with it:
1. **Input**: which reader feeds it? Find the fact in `full/feed.jsonl` / `raw_reads.jsonl`. Absent or stale = break.
2. **Authority**: who decides (executor lane, planner, strategist, model)? Find its row in `full/decision_record.jsonl`
   and check that the input reached that decider (packet/prompt fields). Decided without the fact = break.
3. **Delivery**: the order in `full/game-actions.jsonl` (final status per id: Verified / Diverged / NotApplied /
   refused + detail). Counts by status and the top refusal reasons.
4. **Effect**: did the state move (daily_war.jsonl, end/ vs start/, taken/lost states) inside the decision's window?
5. **Feedback**: does a later decision of the same decider change after the outcome (refusal not resent, lesson
   applied, score read by the planner)? No change = break.

Name the FIRST broken link only, with the record line that proves it and the code line (file:line) that causes it.
Counts, never impressions. Scope each claim to the records read.

Write the result where the decider reads it: the essentials.json row (status, count, evidence, owner) or a new row;
not a new notes file. A finding without an owner is listed for the coordinator in the handover.
