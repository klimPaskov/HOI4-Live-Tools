---
name: after-a-campaign
description: What happens after a campaign, a long leg or a battery night ends: the automatic post-game steps, the post-mortem, and turning results into register rows, benchmarks and the next plan. Use when a campaign or a night of beds finishes, or when the owner asks how a run went.
---
# After a campaign

Already automatic per game (loop daemon post-game step; nothing to run by hand):
board row with verdict, regressions vs baselines, headline vs target and previous; rule outcomes; wiring and
`wiring_broken`; essentials register counts; unused tools / dead code / plan-key drift (unused.py); results file.

The coordinator then, in this order:
1. `python3 -I <work>/c10/loop/morning.py --hours N` and `scorecard.py`: per suite pass/fail, the worst numbers,
   the bar (benchmarks.json, skilled human marks: capitulation dates, casualty ratio, taken/lost, actions per day).
2. Post-mortem from records, not from memory: for each objective missed, trace the decision class that lost it
   (skill trace-a-decision; worker type seat-audit for several classes). Failures first.
3. Each finding becomes exactly one of: an essentials row (status/evidence/owner), a research register row, a
   benchmark change (benchmarks.json, only with a source), or a lesson in the playbook as a computed principle.
   No restated rules and no bare numbers; nothing goes only into a notes file.
4. Lessons that change play: the runtime must read them (a plan key with a reader, or code). A playbook line the
   runtime does not read changes nothing: check with `plan_keys.py check` or the code reference.
5. Next plan: rank the open rows by what the missed objective cost; assign owners; queue the A/B beds that will
   prove each fix (QUEUE.txt with `plan:` overrides, `ab.py`).
6. When the bar is met with margin, raise it: next objective (Poland, France, Britain, USSR, world), harder setting,
   or the skilled-human mark instead of our best run.

Report to the owner: result per objective with the record that shows it, what broke first, what is being fixed by
whom, and when the next game will show it.
