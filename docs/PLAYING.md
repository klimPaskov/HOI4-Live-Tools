# Plans and the executor: how the agent plays

A campaign in Hearts of Iron IV is thousands of small decisions a month: which factory to build, which research to
start when a slot frees up, which line to switch, which division to move. A language model that clicked through each
of them would be slow and expensive, and would forget half of them. HOI4 Live Tools splits the work in three:

| Part | Who | What it does |
| --- | --- | --- |
| **The plan** | written before the game (shipped, or by the strategist) and revised during it | The campaign as data: goals, rules, phases with dates, research and focus order, production and construction, templates and designs, operations, checkpoints, contingencies |
| **The executor** | the native runtime, every game day | Carries the routine part of the plan out with the tools, checks every effect from memory, and reports what it could not do |
| **The player** | the agent in your MCP client | Reads the situation, decides what no rule covers, revises the plan, and handles events and surprises |

`hoi4-live play` sets all three up: it picks the plan, attaches to your game, switches the executor on and gives your
agent one instruction (the run's `BRIEF.txt`).

## The plan

A plan is a JSON file (`plan.json` in the run folder) checked against
[`plan.schema.json`](../skills/hoi4-campaign-playbook/plan.schema.json). Its main parts:

- **Goals and rules**: what counts as winning (`goal`, `win_condition`, `surrender_goal`), the rule set (FAIR or META)
  and what the plan must never do (`constraints`).
- **Phases and checkpoints**: dated stages (build-up, war, occupation) and the numbers the campaign should reach by a
  date (factories, divisions, a capitulation). A missed checkpoint is reported, never silently skipped.
- **Economy**: construction (`construction_plan`), production lines and floors, trade, resource sources,
  stockpile targets, military industrial organisations.
- **Research and focus**: the research path with fallbacks, the focus path with deadlines, doctrines and special
  projects.
- **Politics and diplomacy**: laws and advisers, decisions, diplomacy, factions, intelligence operations.
- **Army, navy and air**: templates and designs, the army layout and commanders, training, operations (start lines,
  objectives, battle plans, encirclements), invasions, air and naval missions, a fuel reserve.
- **Contingencies**: what to do when something goes wrong (a front breaks, a war comes early, an event fires).
- **Idle resources**: when the plan has nothing due for a resource that piles up (political power, army experience),
  the executor spends it by computed value unless the plan names a dated saving.

WHEN to commit a resource is a computed choice: a production line that starts later with a better design, or a law
bought after the economy laws, is not a fault. A fault is something the plan's own reasoning made due and that was not
carried out.

## The executor

The executor runs inside the native runtime, on the game's own clock. Each game day it reads the state once and works
through lanes in a fixed order (war first while an operation runs, then research, focus, production, construction,
politics, and the rest), each lane doing only what the plan makes due today. Every action:

- goes through a typed tool (by ordinary input, or through the [in-game command module](IN_GAME_MODULE.md) when it is
  loaded and the family is live-tested),
- is verified from the game's memory and recorded with a receipt (Verified, NotApplied with the game's reason, or
  Unconfirmed),
- is never repeated blindly: a refused action rests and is retried by its reason, not every tick.

It also keeps the game speed to the workload (faster in peace, slower in a war it manages) and never fights a speed a
human sets.

What the executor cannot decide lands on the agent's change feed: an alert the plan does not cover, a missed
checkpoint, an event without a rule, a refused order. The agent answers with tools or revises the plan
(`hoi4_plan`), and the executor picks the revision up at once.

## The player and the brief

`BRIEF.txt` tells the agent how to play this run: the goal, the rules, the plan's phases, how to read the situation,
when to act and when to let the executor work. A small, fast model plays well this way; the shipped briefs were
written for one. The program pauses the game only at the run's ends, or when the agent has made no call for a while (the idle pause,
15 minutes by default); the agent's next call lifts it.

## Shipped plans

| Plan | Country | Rules | Span |
| --- | --- | --- | --- |
| `italy-ethiopia-1936` | Italy | FAIR | conquer Ethiopia, 1936 |
| `ethiopia-italy-1936` | Ethiopia | FAIR | hold against Italy, 1936 |
| `germany-fair-1936-1938` | Germany | FAIR | build-up 1936-1938 |
| `china-fair-1936-1938` | Nationalist China | FAIR | 1936-1938 |
| `poland-meta-1936-1938` | Poland | META | 1936-1938 |

They live in [`skills/hoi4-campaign-playbook/plans/`](../skills/hoi4-campaign-playbook/plans/), each with a readable
`.md` beside the `.plan.json`.

## A plan for anything else: the strategist

For another country, start date or a mod, the strategist writes a plan first. It reads the game's (and the mod's)
files, researches the country, writes the plan, and a second model reviews it. It runs from a checkout of this
repository:

```sh
python scripts/strategist/strategize.py --run FOLDER --tag TAG --goal "your goal"
hoi4-live play TAG "your goal" --plan FOLDER
```

[The strategist skill](../skills/hoi4-strategist/SKILL.md) explains the steps, and the
[campaign playbook](../skills/hoi4-campaign-playbook/SKILL.md) holds the strategy it draws on (rules and modes,
economy, research, templates, supply, war, politics, nation openers).

## Learning a mod

A mod's own resources, buildings and panels have no typed tool. The agent can inspect any open window
(`hoi4_ui_inspect`), try a button (`hoi4_ui_act`) and keep what worked as a skill (`hoi4_skill_save`) that a plan can
run later. [Playing a mod the tools have never seen](LEARNING.md) walks through it.

## More

- [Play a campaign](CAMPAIGN_GUIDE.md): the step-by-step guide for players.
- [How `hoi4-live play` works](PLAY_FLOW.md): the design of the command, the supervisor and the proxy.
