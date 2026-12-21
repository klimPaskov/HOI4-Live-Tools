# Learning workflow: doing what no typed tool covers

Use this when the plan needs something no typed tool does: a mod's own panel or mechanic, a new
DLC or patch, or a base mechanic whose typed tool does not exist yet. A typed tool always comes
first: it is faster and checked. This route only does what a player can do in the interface.

## Never

- No console, no debug buttons, no eval, no fired events, no save editing. The tools refuse them;
  do not look for a way around.
- No fixed screen coordinates. Name a widget by its id or a map place by its id.
- No guessing that it worked. An action counts only when a read of the game shows the change.

## Learn it (about 5 to 7 calls)

1. **Find where it is.** `hoi4_ui_inspect {"search": "<words>"}` (e.g. "raid", "railway gun", a
   word from the mod's panel). Read `hits`: the window, the button, its tooltip text, its
   `shortcut`, `opened_by` (the button or key that opens the window) and `keybinds`.
2. **Open it.** `hoi4_ui_act` on the `opened_by` button (`widget`) or its key
   (`{"action": "key", "key": "<shortcut>"}`). The answer's `changed.windows_opened` names it.
3. **Read it.** `hoi4_ui_inspect {"window": "<id>"}`. Each widget has an `id`, `kind`, `enabled`,
   `text` and `script` (tooltip, the mod's effect, what it spends, whether it can be undone).
   A list row or grid entry (`at_from: "children"`) is clicked by its id like a button.
   If the window is open on screen but not in the answer (a mod's own window manager, a menu a
   right click opened): `hoi4_ui_inspect {"probe": true, "names": ["<window name from search>"],
   "save": true}` finds it and keeps the way to it; from then on the ordinary reading has it.
4. **Pick the read that will prove it.** A typed read that shows the result
   (`hoi4_country_status`, `hoi4_states`, `hoi4_decisions_list`, `hoi4_armies`, ...) or
   `hoi4_ui_inspect` itself (a window opens, a text changes). Choose one value: its dotted `path`.
5. **Do one input with the proof.** `hoi4_ui_act` with `widget` (or `target` for the map:
   `{"province": N}`, `{"state": N}`, `{"strategic_region": N}`, `{"air_base": STATE}`,
   `unit: true` for the unit counter there; `{"division": "<id from hoi4_armies>"}` selects one
   division of a stack alone), the `action` (click, right_click, shift_click,
   ctrl_click, hover, drag with `drag_to`, key, type with `text`) and
   `verify: {"tool": ..., "args": {...}, "path": ..., "expect" | "contains" | "direction": ...}`.
   - `receipt.status` **Verified**: it worked. Go to 6.
   - **Diverged** (`verify_failed`): the input reached the game, the proof did not hold. Read
     `verify[].before/after`; a `path_missing` lists `paths_near`. Fix the path, or try the next
     input (another button, a right click, a target). At most three tries, then report the gap.
   - Refused before input (`target_covered`, `widget_disabled`, `irreversible_needs_confirmation`,
     `dialog_needs_answer_flag`): do what the message says; pass `confirm_irreversible` only when
     the plan means it.
6. **Keep it.** `hoi4_skill_save` with the steps that worked (args with `{param}` for what
   changes between uses, e.g. `"target": {"state": "{state}"}`), `requires` (the windows or
   widgets it needs on screen), at least one `verify` check (the same read), `cost` and
   `reversible`. The game version and mod set are stamped on it. It is saved as a **candidate**.
7. **Prove it.** `hoi4_skill_run {"name": ..., "args": {...}, "trial": true}`. A run whose verify
   checks hold admits it (status `active`); until then no routine run and no plan uses it. A failed
   trial leaves it a candidate: fix the steps or the proof, save again, try again.

## Use it

- `hoi4_skill_run {"name": ..., "args": {...}}`. Its receipt is Verified only when its verify
  checks hold; a step that the game did not take ends the run.
- In a plan: the `learned` list (`{"skill", "args", "when", "max", "every_days"}`). The executor
  runs it like any order: the receipt goes to the journal, a Diverged run waits 3 days and counts
  in the failure ledger; the monitor sees it like any failed order.

## When a skill fails

- `skill_stale` (its window or widget is gone) or `skill_step_failed`: open the panel if it was
  only closed and run again once. If it still fails, `hoi4_skill_retire` with the reason and learn
  it again (steps 1-7). Never edit a skill to skip its verify check.
- Another game version or mod set: the run is refused until `revalidate: true`; one verified run
  moves the skill to the new version. A mod's skills never run on vanilla without that check.

## Turning a skill into a typed tool

A skill that holds (`hoi4_skill_list`: `typed_tool_candidate: true` — at least 5 verified runs,
at most one failure in five) is reported for a typed tool: `hoi4_fact_save {"statement":
"typed_tool_candidate: <skill name>: <purpose>", "source": "learned/skills/<name>.json"}` and one
line in the run's report. A builder turns the skill file (its steps, its proof, its windows) into a
deterministic tool; the skill is then retired with the reason "replaced by <tool>".
