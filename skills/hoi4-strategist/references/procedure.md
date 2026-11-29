# Step 5: the 29-item campaign checklist

A strong player decides all of the items below for every campaign, so the plan decides them too. Work
through them in order. `F` below is `python3 scripts/hoi4facts/facts.py` with the run's global flags
(`--date`, `--mode`, and `--game` / `--userdir` / `--mod` when set). `C` is
`python3 scripts/hoi4facts/calc.py`; run `C <subcommand> --help` for its arguments. Lint rules are the
`rule` names of `scripts/hoi4facts/lint_plan.py --json`.

## Resolution rule (hard rule, SKILL.md step 5)

Every item ends in exactly one of:

* **executor**: a `plan.json` key whose schema tag is `x-owner: executor` (preferred);
* **player**: a player key in `plan.json` with `call: {tool, args}` where the schema allows it, and the
  same call as one line in the brief (`args` without `request_id` / `lease_token`, which the player
  adds). Write the call from `python3 scripts/hoi4facts/tool_schemas.py show <tool>` (argument names,
  types, enums), never from memory, and check it with `tool_schemas.py check-call <tool> '<json>'`;
  step 7 runs `python3 scripts/hoi4facts/check_calls.py RUN` over the plan, the brief and plan.md.
  Shorthand such as `hoi4_air_rebase {wing, state_id}` in this file lists argument names only; never
  copy it as a call. A player item that reads states reads them in bulk with `hoi4_states` (tag, filters
  and sort in one call), never one read per state (`hoi4_state_slots`, a map click);
* **not applicable: <reason>**, where the reason cites a fact (a facts output, a dossier line, the DLC
  list) or a missing tool (name it, e.g. "no tool: production line MIO chooser"). "Later",
  "TBD" and "if needed" are not resolutions.

Items 1, 2 and 29 are never "not applicable". Write every resolution into the coverage table, plan.md
§25 (all 29 rows: resolution, where it lives, the facts command used, the check).

**Every decision names its source (hard rule, lint `playbook.refs`).** Each force, economy, air and political
decision entry (templates, production, politics, politics_auto.order, officer_corps, mio, designs, doctrines,
air_plan, research_path blocks) says in its `why` which row it follows: `[P <reference>.md#<row>]` for a
playbook reference row (the lint checks the file and the row exist), `[R <report> <row>]` for a research row,
`[G <guide> <section>]` for a section of the owner's guides, or `[NONE: <reason>]` for a deliberate departure
with its reason. Read the playbook rows for the country and the arm before writing the decision (the country
reference, templates-equipment-production, economy-build-orders, army-organisation, war-air-naval-peace,
research-doctrines-projects, politics-diplomacy-espionage), and when the research or a guide says something the
playbook lacks, write it as a playbook delta in plan.md §25 rather than inventing a rule. A threshold, cap or
cadence in a plan is a game fact (cite it), a project safety rule, or a value judgement with its reason and
its exception; never a bare number that holds back a better action.

**Key or atom not in the schema yet.** Some items name keys whose executor step a later build item adds
(schema `x-executor-planned`: `xp_budget.*[].cost`, `sea_transfer`, `operations`), keys that do not exist
yet (`commanders`), or predicate atoms the executor cannot read yet (x-atoms `readable: false`:
`var:<name>`, `mission_days:<id>`, `surrender_progress:<TAG>`, `naval_dominance:<region>`,
`naval_intel:<TAG>`, gaps the register lists as not executable until hoi4_wars and hoi4_fleets read
them). Check the
capability list (SKILL.md Inputs). When the key or atom is absent, never write it into `plan.json` (lint
`schema.keys`); write the decision in its plan.md section and put it in the brief as a player line: the
trigger in words, the read that checks it (for example `hoi4_country_status {}`), and the exact call.
The coverage table then says `player (key pending: <key>)`. The wave-2 keys `army_group`, `hold_targets`,
`navy`, `invasions`, `designs`, `production[].design`, `diplomacy`, `faction`, `intelligence`, `mio`,
`trade`, `research_bonuses` and the casualty and air-superiority `manage` thresholds are executor keys:
write them in the shapes below (the schema descriptions and `native/src/plan_military.rs` /
`plan_affairs.rs` module docs are the contract), never as brief lines.

## Commands

The work pack `RUN/pack/index.md` already holds the output of the commands every plan needs (laws,
decisions, missions, hooks, characters, resources, states, OOB and VPs of the tag and its opponents, research
calendar, PP and XP forecasts, ...): read those files instead of running the commands again, and cite them
with the command the index shows.

| Command | Answers |
|---|---|
| `F dossier build --tag T --date D --dlc auto --mods auto --out RUN/dossier` / `F dossier show <section>` | builds the dossier / prints one digest section (0 run context ... 9 theatres) |
| `F focus <id>` / `F focus-tree <TAG> [--branch id] [--depth N]` | focus detail / tree outline |
| `F focus-timeline <TAG> --date D <ids...>` | start and end dates, blocked, exclusive, runtime gates |
| `F tech <id>` / `F research-calendar <TAG> --date D --years Y1-Y2` / `F research-timeline RUN/plan.json` | eligibility, cost, days; startable techs by year; finish dates of the plan's path |
| `F state <id>` / `F states <TAG>` | slots, infrastructure, buildings (naval base, air base), resources, VP, cores, neighbours |
| `F province <id>` / `F route <from> <to> [--avoid-rivers] [--enemy TAG] [--through TAG]` | terrain, river edges, port, hub, railway / cheapest path with crossings over land the country may enter (own, allied, at war with; `--enemy` for a war the plan declares, `--through` for land annexed or opened by then), with the neutral land a shorter path would need |
| `F vp <TAG> [--war-support S]` | VP list, total, surrender threshold with modifiers, the lower thresholds under low war support (at the start value, at S, at zero) and which one holds, capital, mandatory-control rules |
| `F oob <TAG>` / `F characters <TAG> [--role general\|marshal\|admiral\|advisor\|leader]` | templates, divisions per state, wings, fleets / commanders and advisors with traits |
| `F laws <TAG>` / `F idea <id>` / `F decisions <TAG>` / `F missions <TAG>` | costs, gates (`needs has_war_support > ...`), conditions, timers |
| `F politics-slots` | the politics categories and the index of every slot (laws, designers, theorist, political advisors, the three chiefs, high command): the `slot` of every `politics` entry |
| `F hooks <TAG>` / `F event <id>` | scenario reference graph (conditions in full) / event options with name, loc text, trigger, effects, and every caller: where it fires, the receiving scope, delay, conditions |
| `F effect <name>` | a scripted effect's (or trigger's) full body with source, and where it is called |
| `F resources <TAG>` | per-resource balance at the start: owned states, trade-law export share, start lines |
| `F grep <token> [--folder <dir>] [-C N]` / `F defines <KEY>` | every reference to a key with file:line, mod and N context lines (FAIR leaves out `common/ai_*`) / define values with source |
| `C build-order` / `C equipment` / `C pp` | factory compounding / equipment need per template and division count / PP timeline |
| `python3 scripts/hoi4facts/tool_schemas.py show <tool>` / `check-call <tool> '<json>'` | a tool's required and allowed arguments with types and enums / one call checked against the catalogue |

Fact readers being added. Use them when `F --help` lists them; until then use the
fallback named here and tag the result with the file it came from:

| Command | Answers | Until available |
|---|---|---|
| `F terrain-width <TAG\|theatre>` | combat and support width per terrain, terrain mix of the axis provinces | `F province <id>` terrain for each axis province (from `F route`), widths from `F grep combat_width --folder common/terrain` |
| `F units [--category <c>]` | battalion and support stats, width, equipment, regimental-support eligibility, special forces | `F grep <unit key> --folder common/units`; `C equipment --regiments ... --support ...` |
| `F weather <region>` | weather periods per strategic region (mud, snow, cold, heat) | `F grep <region key> --folder map/strategicregions` |
| `F occupation-laws` | occupation laws: requirements, resistance and compliance effects, garrison need | `F grep <law key> --folder common/occupation_laws`; `supply-logistics-deployment.md` §7 |
| `F bop <TAG>` | balance-of-power ranges, sides, the focuses and decisions that move it | `F grep <TAG> --folder common/bop`; `F grep set_power_balance --folder history/countries` |
| `F ports <TAG>` | naval bases and port capacity per state, sea routes, adjacency rules (straits, canals) | `F state <id>` naval base level, `F province <id>` port; `F grep <canal or strait> --folder map` |
| starting experience (dossier §1) | army, air and navy XP at the start date | `F grep army_experience --folder history/countries` and the XP rewards in `F focus <id>`; live `hoi4_doctrines {}` at reconcile |
| law gates (dossier §7) | war support and stability gates as numbers | `F laws <TAG>` (`needs` text), `F idea <id>` |

The strategy knowledge stays in the playbook. Read the reference named in each item; do not copy it into
the plan, and re-check any game number it gives with `F` before you use it. Playbook references (all
under `skills/hoi4-campaign-playbook/references/`): `generic-playbook.md`, `strategy.md`,
`economy-build-orders.md`, `research-doctrines-projects.md`, `war-operating-loop.md`,
`war-air-naval-peace.md`, `supply-logistics-deployment.md`, `army-organisation.md`,
`templates-equipment-production.md`, `politics-diplomacy-espionage.md`, `rules-and-modes.md`, `exploits.md` (META only),
`nation-openers.md`; a scenario reference from `INDEX.md` when one exists. `tactics.md` lists every tactic in
one line with its id (PR01, OP13, ...): scan it once before item 3; the steps below name the ids each item must
decide. Tool status (what is live-verified): `docs/dev/LIVE_VERIFICATION_1_19_4.md`.

Each item below gives: **Facts** (commands), the steps, **Resolution** (the key or call), **Check**
(lint rule or rubric row).

## A. Goal and situation

### 1. Goal
Facts: `F decisions <TAG>`, `F missions <TAG>`, `F hooks <TAG>`, `F vp <ENEMY>`, `F grep <token>`.
SKILL.md step 2 and [goal-patterns.md](goal-patterns.md). Resolution: `goal` (predicates, deadline,
fail predicates, reading, alternatives); plan.md §0; brief "Win" line. Check: lint `win.goal`,
`win.deadline`; rubric row 1.

### 2. Situation
Facts: dossier §1-4 and §8-9; `F hooks <TAG>`, `F event <id>`, `F oob <ENEMY>` (FAIR: counts and
templates only), `F states <TAG>`, `C pp`. SKILL.md step 3. Resolution: `war.enemies`, the first phase's
`enter` and the months-to-war number used by items 3, 10 and 17; the tag's opener in `nation-openers.md` when
it has one (compare, do not copy); plan.md §1 and §7. Check: step 3 gate;
rubric row 2.

## B. Force posture, doctrines, experience

### 3. Force posture
**Dominance, not parity.** The plan steamrolls the AI. The game's own AI (baselines) is a sanity floor, never a
target: economy and force are set from the country's best build and stand well above it on every date, and
every war is planned to be decisive and short (for Germany: Poland in weeks, France quickly, the Soviet Union
destroyed, not held). FAIR and META differ only in timing and the multiplayer list (`rules-and-modes.md`); a FAIR
plan reaches every goal in full and is optimised in everything else. Where the numbers show more is needed, the
plan provides it by the date by the strongest legitimate route; it never doubts or scales down a goal.
Read: `strategy.md` "Force architecture", "Air and naval support"; `templates-equipment-production.md`
§7. Facts: `F dossier show 3` (enemy aggregates: divisions, templates, planes, ships), `F oob <TAG>`
(own divisions, wings, fleets), `F states <TAG>` (dockyards, naval and air bases), `C build-order`
(military factories and dockyards by date).
1. Per phase, the share of military factories on land, air and naval equipment and the share of
   dockyards on convoys, screens, capitals, submarines. Derive it from the goal and the enemy aggregates
   (an enemy with no planes needs no fighters beyond what CAS escort needs; an overseas theatre needs
   convoys before anything else).
2. Name the arms the goal does not need and why; their research and doctrine folders stay out.
3. Every start line, wing and fleet the posture does not use is marked for removal in item 8 (PR08, L18). A
   start ship or expensive item past the game's own finish threshold is finished first: its remove entry
   carries the finish date as `from`, and until then the line counts neither against a 0% share nor in
   the posture shares, so the posture states what the plan chooses to build, not what it inherits.
4. Military factories and dockyards are two pools: a naval line (ships, convoys) in `production` takes
   dockyards and no military factory, and the lint counts each pool on its own. Free dockyards get a line
   (convoys when the theatre is overseas) like free military factories do.
5. **Force design: the force each planned war needs, by date (`force_design`).** Start from the plan's own
   wars, not from a division count. Run the lint once on the draft: `facts.force.wars` lists every war it
   reads from the plan (declarations grouped by day, the war at the start, `war.enemies`), and
   `facts.force.needs` gives per war the front (targets and bordering joiners, their start divisions, line
   width, tank battalions, planes by kind, surface fleet, from the history files), the theatre terrain,
   the military output to its first day and the rows it needs:
   - **Breakthrough** (offensive wars against a defended line: the front's width fills every strike axis
     twice over): two mobile divisions per strike axis and at least 15% of the front's divisions, half of
     them armoured, ready on the war's first day. A breakthrough template takes its techs, its army
     experience (exercises in peace give it) and 180 days of training: create it a year before the war,
     not on the day of the war.
   - **Bombers where the war uses them** (item 20): in a war planned past 120 days, tactical bombers on
     logistics strike (rail, hubs, air bases behind the front), one wing per axis once fighters and CAS are
     paid; in a war of a year or more, strategic bombers on industry and ports (about 1000 to beat repairs).
     Otherwise `force_design.bomber_why` says why none (lint `force.bombers`).
   - **The enemy as it will be, not as it starts**: the front's divisions are grown from the start order of
     battle to the war's day at the AI's peace rate (facts.force.needs[].front.divisions_est, growth_why), and
     the breakthrough is sized against that. A tank or plane design a line builds carries its `modules`, so its
     cost and the force count are the design's (lint `force.design_cost`).
   - **Decisive by design** (lint `force.decisive`): each offensive war gets `duration_days` (its first day to
     the enemy's capitulation, matching the plan's own capitulation checkpoint and target timetable: a shorter
     label than the timetable is an error) and `decisive`, the reasons it is won fast: the force ratio on the axes
     (breakthrough met), the air (fighters met), the supply, and our divisions against the enemy's estimate
     (at least half, with the axes concentrated) and above the AI's count on that date. A war the numbers do
     not win fast is changed until they do: more military factories earlier, a larger land or air share, a
     later start inside the timeline the mode allows.
   - **Line infantry** for the rest of the front: artillery, engineers, anti-tank where the front fields
     tanks, anti-air where the plan cannot win the air, mountaineers or narrow divisions in mountains.
   - **Air, a first-class arm** (item 20): fighters 1.5x the front's start fighters, as far as 35% of the
     military output to the war pays (fighters first); once they are paid, one wing of close air support per
     breakthrough axis; naval bombers and patrol planes for a landing or blockade against a stronger fleet;
     transports for paratroopers. A war the plan cannot pay air for gets `force_design.air_why`, and
     anti-air in its divisions.
   - **Sea, a first-class arm** (item 21.7): every landing, overseas front, sea region to hold or deny and
     convoy war the goal needs is a `force_design.sea` operation with its date, regions, enemies and means,
     and the fleet, naval strike planes, carrier air, submarines, convoys, landing techs and ports it takes by
     that date. The goal is fixed; the means are the plan's choice, and it picks the strongest one the
     numbers allow (facts.force.navy gives what each costs).
   - **Garrison** for occupied land (item 23).
   Then write `force_design`: `wars` [{`id`, `enemies`, `kind`, `axes`, `duration_days`, `decisive`, `tasks`
   phase by phase, `why`}] (every country the goal or the checkpoints defeat has its war here, even one a later
   horizon fights, with its `start`: the lint holds a planned war to every force check from that day: lint
   `force.required`; one whose capital lies across the sea has its landing in `sea`; a
   `vp_share:TAG <= x` goal has vp_targets that take 1 - x of TAG's victory points: lint `conquest.threshold`), `sea` (item 21.7), `bomber_why` when no bombers,
   `land` [{`template`, `role` (breakthrough, exploit, line, assault, mountain, marine, paratrooper,
   garrison, reserve, anti_tank), `count` (divisions fielded by `ready`, start divisions included), `ready`,
   `war`, `phase`, `why`}], `air` [{`kind`, `equipment`, `count` (planes by `ready`), `ready`, `war`,
   `mission`}], `navy` rows, and `budget` [{`from`, `land`, `air`, `navy`, `why`}]: the military factories'
   split by date with the reason. Then make the rest of the plan carry it out: `training` entries per
   template sized to its rows (one template is never the whole army), `production` lines for every
   equipment the rows use, sized from their ready dates back (one line per equipment, shares by need),
   research that unlocks each template's units and each airframe before its row, `designs` with their
   experience, `templates[].when` early enough. The lint holds the table to the plan's own arithmetic: the
   army forecast by template and the lines' output (`force.readiness`, `force.template_late`). The
   division count against the game's AI is a floor on each war's first day (`force.decisive`), never the aim.
Resolution: executor `production` (factories per line, `from`), `production_priority`,
`phases[].overrides.production_priority`, `research_fallback_exclude`, `doctrines` folders; lint-owned
`force_design` (wars, land, air, navy, budget); plan.md §12. Check: lint `production.factories`,
`research.folders`, `force.required`, `force.breakthrough`, `force.single_template`, `force.readiness`,
`force.template_late`, `force.unused_line`, `force.budget`, `force.bombers`, `force.design_cost`,
`force.decisive`; rubric rows 6, 12, 14 and 17.

### 4. Doctrine path
Read: `research-doctrines-projects.md` §2, §2.2. Facts: `F dossier show 6` (doctrines at start, grand
doctrines and tracks), `F grep <doctrine key> --folder common/doctrines` (`xp_cost`), `F characters
<TAG> --role advisor` (theorists).
1. Per folder (land, air, naval, special forces): the grand doctrine (keep the starting one unless the
   gain beats the mastery reset; a new grand doctrine resets mastery in every track), one subdoctrine
   per track in XP order, which track to master first.
2. A theorist before an expensive adoption (cost reduction) as a `politics` item.
3. Special forces: which branch, or not applicable with the reason (no special-forces templates planned).
4. Land: Mass Assault for a defensive war, Grand Battle Plan for an offensive one; naval and air doctrines follow
   the build (RE06-RE09).
5. **Every track has an owner.** A folder has several tracks (`F dossier show 6` lists them); a track no
   `doctrines` entry names is filled by the executor's doctrine fill (every 14 days, once experience covers
   it above `manage.xp_reserve`) with the first subdoctrine the game offers. For every folder the plan uses
   (land always; naval and air when the posture builds or keeps ships or planes) write
   `doctrine_defaults.<folder>`: the subdoctrine ids in preference order for the tracks the entries leave
   out (lint `doctrines.defaults`). `manage.xp_reserve` {army, navy, air} keeps experience back for templates
   and designs (item 5; default army 30); `manage.off: ["doctrines"]` only with a reason.
Resolution: executor `doctrines` (`id`, `folder`, `grand_doctrine` or `track` + `subdoctrine`, `xp`),
`doctrine_defaults`, `manage.xp_reserve` and `politics` (theorist); plan.md §13. Check: `validate_plan.py` doctrine check; rubric row 13.

### 5. XP budget
Read: `research-doctrines-projects.md` §2.3. Facts: starting experience (dossier §1; until available
`F grep army_experience --folder history/countries` and the XP rewards of the planned focuses),
`F defines MAX_ARMY_EXPERIENCE` (pool cap per branch), the pool gain line of dossier §1 (combat scale, most
combat XP a day, most training XP a day, each by its full define key).
1. Forecast XP per branch (army, air, navy) by month with `calc xp --branch <b> --until <date> --reward
   <date>:<xp>:<focus> --war <from>:<to> [--combat-per-day <xp>] --cost <price>`: floor = start + dated
   rewards + training, ceiling = floor + the most combat XP a day over the days at war, the estimate with
   your daily combat figure [H]; it prints the day each price is first affordable. The country pool has
   its own defines per branch (`NMilitary.FIELD_EXPERIENCE_SCALE` and `FIELD_EXPERIENCE_MAX_PER_DAY` for
   the army, the same names under `NAir` and `NNavy`); `UNIT_EXPERIENCE_PER_COMBAT_HOUR` and
   `UNIT_EXPERIENCE_PER_TRAINING_DAY` are a unit's own veterancy and never feed the pool. A plan at war
   lists an army XP spend (a `doctrines` entry waits for its `xp`, so it needs no certain date): lint
   `xp.unspent`. No pool above the cap: spend before it fills.
2. Order every spend per branch with its month: doctrines (item 4), template edits (item 6), designs
   (item 7), officer-corps spirits. No month spends more than the forecast; keep the reserve for
   designs that the playbook names.
3. XP sources with their costs: exercises of a few cheap divisions to Regular (stop 14 days before the war), one
   air wing on training, naval exercises to about 100 XP, attachés (100 PP + 50 command power), volunteers
   (AR15-AR17, RE10).
Resolution: the `xp` fields of `doctrines` (and of `templates` once that key has one) in spend order,
`xp_budget` (the executor pays its template, design, officer corps and doctrine spends in this order and holds each due earlier spend's cost back); plan.md §13 table. Check: rubric row 12.

## C. Army forces and equipment

### 6. Templates
Read: `templates-equipment-production.md` §1 (width, the terrain-mix method), §3, §4, §8;
`army-organisation.md` §1, §3. Facts: `F terrain-width <TAG|theatre>`, `F units [--category]`,
`F oob <TAG>` (start templates), `F tech <id>` (support-company unlocks), `C equipment`.
1. One template per role and phase: line, assault, mobile, garrison (item 23), mountain or marine where the
   theatre needs it. Width from the axis terrain with the fill table (`templates-equipment-production.md` §1):
   line divisions 18, 24 or 30 by regimental columns, 25 for one-direction mountain axes (hills are as wide as
   plains); 35-40 only off one-direction mountain, marsh and forest battles; fill at least 0.95 on the main
   terrain (AR01, L21).
2. Support companies and the 1.19 regimental-support row, each with the reason (the enemy's armour,
   air, terrain). The template tools have no regimental-support argument yet: record the
   regimental row in plan.md and leave it out of the call.
3. Reinforcement priority (elite for the strike army, reserve for garrisons), the XP cost (item 5),
   the equipment it needs (`C equipment`, unlocked by that date), and when fielded divisions switch.
4. Regimental row: columns of exactly 3 battalions; heavy weapons company by default, AA batteries only up to
   about 55 division air attack against enemy CAS, AT batteries against armour; no line TD or SPA in line
   divisions (AR02-AR04, AR09).
5. Garrison template by hardness: one cavalry battalion, or 2-4 obsolete light tanks or armoured cars; no
   military police (AR10).
6. Fielded veteran divisions get a new template instead of a battalion edit (up to 50% XP lost);
   `allow_in_use` only when the stockpile covers the change for every division (AR13).
Resolution: player `templates` (`name`, `regiments`, `support`, `when`, `call` `hoi4_template_create
{name, regiments, support, priority}` or `hoi4_template_edit {template, regiments, support, priority,
allow_in_use}`); `training.template` (executor); plan.md §14. Not applicable only for a goal with no
land war. Check: lint `schema.player_call`, `production.equipment`, `army.width_terrain`; rubric rows 6 and 13.

### 7. Equipment designs
Read: `research-doctrines-projects.md` §6.2; `templates-equipment-production.md` §2, §5. Facts: dossier
§0 (NSB tank, BBA plane, MtG ship designers), `F designs <TAG> [--kind tank|plane|ship]` (bases with their
module slots, modules unlocked at the date, XP costs, start variants), `F tech <id>` (modules by date).
1. Which designs, when, from which XP (item 5), and which existing line switches to each (a variant
   change keeps 90% efficiency; a new chassis much less).
2. Not applicable when the plan builds no tanks, planes or ships of a designer family, or the DLC is
   not active (cite dossier §0).
3. For each new design: its switch class (variant 90%, family 70%, tier 30%) and whether its line switches at
   once or ramps (item 8); keep one chassis or airframe per role and change modules (PR03-PR05); 1.19.4 tank
   rules (PR35); one design per role per phase (PR27); ships: torpedo destroyer, ASW destroyer, raider
   submarine over 60 torpedo attack (NA07, NA08, NA12); planes: never two engines on a small airframe
   (AI08-AI10).
Resolution: executor `designs` (`id`, `kind` tank / plane / ship / other, `base` an equipment key from
`F designs` or a start variant name, `name`, `modules` {slot: module} for the module designers or
`upgrades` {row: level} without one, `xp`, `when`), made once per id with an XP guard; the line switch is
`designs[].production` (the line's equipment) or `production[].design` (a designs id, with
`accept_progress_loss`); plan.md §15. Check: validate_plan (kind against the base's designer, slots,
modules, upgrade rows); rubric row 6.

### 8. Production
Read: `templates-equipment-production.md` §5-§8; `strategy.md` "Production and shortage repair";
`supply-logistics-deployment.md` §6. Facts: `C equipment` (templates × divisions × reinforcement),
`C build-order` (military factories by date), `F tech <id>` (unlocks), `F ports <TAG>` (convoy need).
1. Lines by phase, sized to cover templates × divisions plus attrition; sum ≤ military factories at that
   date; equipment unlocked by then. **Every equipment family a fielded template needs has a line** (the
   artillery company of an infantry template included), sized so that the start shortfall (each division's
   `start_equipment_factor`) and the losses at war are covered within the first months of the war: lint
   `production.balance` prints the balance per family in `facts.equipment_balance` (start shortfall, theatre
   need, losses a month, output, the date the family is covered). A stockpile target for equipment no line
   builds is a contradiction, not a policy.
2. Removals and replacements of starting lines (obsolete equipment): `production[].remove` closes a line,
   `production[].replace` moves a line to the next type and keeps its factories; on a mature line the
   executor starts the new type beside it and switches the old line whole once its gear covers
   `switch_at_cover_days` (30) of field demand (lint `production.replace`, `production.mature_switch`).
   `designs[].decommission` retires old variants once the new design runs on a line (lint
   `designs.decommission`). Neither is live-verified yet.
3. Stockpile targets in days of cover per item (item 28 defaults), trucks for every `war.motorization`
   level (truck stock ≥ 1.5× wanted), convoys for overseas supply and trade (item 21), aircraft to keep
   wings at strength (item 20).
4. `training`: only what equipment covers (`army-organisation.md` §3); `training_rules` for the guard.
5. **Day 0 (paused, before the first unpause):** every free or freed military factory goes onto a line that
   exists at the start (PR01, L19): `production` entries on start lines, applied by the executor's first pass
   while the game is still paused; otherwise day-0 brief lines with the exact `hoi4_production_set` calls.
6. **Line audit at the start and at every phase change:** every live line is kept, resized or removed with a
   reason; a line no template, wing, fleet or stockpile target uses is removed (PR08, L18).
7. **Finish items in progress first:** start naval lines finish the hull that is nearly done, then go
   (`remove` with a `from` after it); hulls under about 50% the plan does not need go at once; an expensive
   tank or plane in progress finishes before its line switches (PR06, PR07).
8. **Line-switch plan per tier:** for every tier change in the research path (infantry equipment I to II,
   artillery, AT, AA, tank chassis, airframes) the date, switch or ramp, and the reason. Ramp while the old
   gear is still needed in quantity: 3-5 new factories (about 10% of the old line) on the new model, the old
   line untouched; switch the old line whole when its gear covers about 30 days of field demand or quality
   binds. A young line (under 15%) switches at once; variants any time (PR04, L17).
9. **Rebalance in steps:** idle factories to the line with the fewest days of cover in chunks of
   max(2, 20% of the line); factories leave a line only with 90+ days of cover, at most one pull per line per
   30 days; priority lines on top of the list (PR09-PR11, L20).
10. **Stockpile cover targets** per item: critical under 7 days, warning under 30, 30+ days before a
    declaration (PR28, CP01); spare trucks 1.5x, trains 1.2x, convoys 0.25 per sea supply (PR29).
11. **Production starts from the lines the country already has.** The start lines come from the history
    order-of-battle files (`F oob <TAG>`, lint `facts` start lines); `production` is a factory target per
    equipment over all lines, the start ones and the new ones, never a list of lines to append at the bottom.
    A start line is kept with a target, switched with `replace` (a tier change keeps part of its efficiency)
    or removed on a date; one equipment never gets a second add entry or a new tier beside a running line
    of its family (lint `production.start_lines`, `production.duplicate_line`). `production_priority` orders
    every military line, start and new, by what the plan needs first: it is the line order, and the top line
    gets new factories and resources first while a new line joins the bottom (production view text; live
    check 17 Nov) (lint `production.priority_all`). `production[].factories` is a line's starting size; it
    is the target only for equipment no division needs (planes, ships). Army equipment follows the need: the
    executor sizes it from `training[].cap` (the planned force) x each template's equipment, less stock and
    fielded, so name a cap on every training entry (lint `production.need_cap`). `manage.balance_pull_days`
    sets how long a shortfall waits before factories come from a line with twice its need.
12. **Divide the factories by the need, at every date.** Size each family to what the planned divisions,
    wings and losses need by date (lint `facts.production_need`: start shortfall, the divisions the training
    lines add within their caps, losses at war, against the start stockpile and the planned output), as a
    share of the military factories that exist on that date, and re-divide the shares in a phase override
    when the factory count grows. Never park a large request on one line: a line takes up to 150 military
    factories (`NProduction.MAX_MIL_FACTORIES_PER_LINE`), and new factories that land on a large unfilled
    request near the top of the list starve the lines below it for months (seen live: rifles on 44
    factories, artillery and support on 2 each). Lint `production.need_balance` refuses a plan where one
    family is stocked far above its need while another sits far below; `production.parked_request` warns
    when one line holds a factory share far above its share of the need; `production.missing_line` when a
    trained template needs a family no line makes.
Resolution: executor `production`, `production_priority`, `production_min_idle`, `training`; player
`training_rules`; `stockpile_targets`; plan.md §5. Check: lint `production.factories`,
`production.equipment`, `production.trucks`, `production.day0`, `production.cull`, `production.mature_switch`,
`production.balance`, `production.start_lines`, `production.duplicate_line`, `production.priority_all`,
`production.need_balance`, `production.parked_request`, `production.missing_line`, `production.need_cap`;
rubric row 6.

### 9. MIOs
Read: `research-doctrines-projects.md` §6.1; `politics-diplomacy-espionage.md` "Designers and MIOs".
Facts: dossier §0 (Arms Against Tyranny active), `F mio <TAG>` (organisations allowed for the tag, trait
trees, policies, defines).
1. Which organisation per big line (best efficiency trait on the biggest line), the trait order, the
   policies (25 PP each, 180-day lock), the design-team slot.
2. A trait is its key, the trait's `token` in the organisation's script (`F mio <TAG> --id <org>` lists them,
   include and remove_trait applied), e.g. `GER_mio_trait_technical_superiority`; hoi4_mio_trait resolves keys
   through the in-process organisations read. A 0-based `trait_index` as `hoi4_mio_trait {"list":true}`
   numbers the tree is still read. A line's organisation is `mio[].line` (hoi4_mio_line).
3. Not applicable when AAT is not active (dossier §0).
4. Trait order: production first (cap, then cost or output, growth last), then the role stat; combat MIO on
   the design, production MIO on the line; queue traits so the policy prompt appears (RE13-RE17).
Resolution: executor `mio` (`organisation`, `traits` [trait key or trait_index, ...] in queue order, `policy`,
`design_team` true or a slot, `slot`, `when`); plan.md §15. Check: validate_plan (organisation allowed for
the tag, policy, trait keys in the tree, trait index range); rubric row 6.

## D. Economy and research

### 10. Economy timing
Read: `economy-build-orders.md` §1.2, §2, §3, §7, §8; `supply-logistics-deployment.md` §5. Facts:
`C build-order`, `F states <TAG>`, `F state <id>`, `F province <id>`, `F route <from> <to>`.
1. Months to the first war (item 2). The economy is the plan's own levers by date: run the lint on the
   draft and read `facts.economy.forecast` (economy.py: day by day, free civilian factories after consumer
   goods and the import budget, x 5 points x (1 + 0.2 x infrastructure) x every construction-speed modifier the
   plan's laws, advisors, ideas and techs give on that date, plus focus gifts, building-slot techs and
   annexed factories, in every free slot outside the construction risk). It also picks the **switch date** (the
   last day civilian factories pay back, tried monthly to the first war) and lists `facts.economy.levers`:
   laws, advisors, techs and focuses the game offers that the plan leaves out or takes late, each with the
   factories it adds by the first war day. Copy the forecast by quarter into plan.md §4 as `[D forecast]`.
   `C build-order` stays the check for a single item's finish date.
2. **Build where the land is not at risk, not away from every border.** `facts.construction_risk` judges
   each enemy the plan fights within its horizon: its side's factories (the enemy, its start faction partners
   the plan also fights, its overlord and subjects) against ours at the start; at least 1x when the plan
   attacks it, or 0.5x when it defends, puts the own states within 2 province steps of its land at risk
   (lint `construction.front`). Border states next to a weaker enemy the plan attacks are open: an attacker
   that keeps its border states empty throws away its best slots (Germany 1936: 13 border states, 61 free
   slots). A cautious answer comes out of the same rule for the weaker side (Ethiopia 1936: every state near
   Italian land is at risk). Then rank by infrastructure; infrastructure 2 or less gets `infrastructure` first
   or is not used.
3. Slot gains (focuses, techs, decisions) before the build order needs them; energy: coal states and
   one energy or industrial keystone per state where the files offer it; refineries and fuel silos for
   an oil-poor country (item 19).
4. Resources (`F resources <TAG>` for the start balance): per deficit on a planned line, automatic importing with a budget (executor
   `auto_import {budget}`) or manual purchases (executor `trade`: a list of `{id, resource, amount
   (a number, "max" or "needed"), from (a tag or the name hoi4_trade lists; absent: the partner offering
   most), when}`; automatic importing blocks manual trades while it is on); International Market
   purchases have no tool.
5. Every construction item states its cost in points (`base_cost`, table in `economy-build-orders.md`
   §1.1; `F grep base_cost --folder common/buildings`) and its estimated finish date from
   `C build-order` (5 points per civilian factory per day, at most 15 factories per project,
   × (1 + 0.2 × infrastructure), law and focus speed modifiers as `--bonus`). Name the state of every
   item that is not a factory from the ranking (`naval_base:1@1#<state>`, `supply_node:1#<state>`,
   `infrastructure:1#<state>`): the calculator takes that state's infrastructure, and a date printed
   under `WARNING` or with `ASSUMED` rests on a guessed level and may not go into the plan.
6. Supply construction on the attack axis is item 19: railways first, then a port where no supply
   reaches the shore, trucks, and a hub only after the cost and time check there. Idle-factory check: no date where civilian factories have no queued project
   (`construction` filler list).
7. **Civilian first to the switch date the forecast gives** (`facts.economy.forecast.switch`); no civilian
   factories queued in the last 18 months before the war or once it runs unless it will last over a year; at
   war convert civilian to military factories when slots are full (EC01-EC03). The executor builds every job
   of the active construction list side by side, so the base list holds only civilian jobs (and supply, rail,
   infrastructure) and the `arms_factory` job sits in a phase whose `overrides.construction` starts at the
   switch date (lint `construction.switch`).
8. Slots: every concentrated or dispersed industry level adds +20% building slots; count them when ranking
   states (EC04). Expensive buildings in infrastructure-5 or dam states (EC05).
9. Energy: coal and energy techs for the planned factory count; check coal before each economy-law step
   (EC11, EC12).
10. Trades in blocks of 8 from several sellers, never from a planned enemy; auto-import budget, priority and
    accepted shortages; obsolete gear sold on the market when a tool exists (EC14, EC15, PR22).
11. Under bombing: repair order and factory spread (EC08, EC21, PR33).
12. Free civilian factories by quarter: civilian factories minus consumer goods minus trade. Consumer goods
    come from the economy law and every scripted factor of the country (a variable that rises each month, a
    national spirit); `F laws <TAG>`, `F idea <id>`, `F focus <key>` and `F decisions <TAG>` give the
    numbers. Compare each trade and economy law route, and each focus branch that changes them, by free
    factories x construction speed over the months to the war, not by the law's own bonus: a law or focus
    that closes a branch also closes the decisions behind it. Every decision the plan takes must be one
    the path makes visible (its own and its category's `visible`/`allowed`/`available` focuses on a focus
    list; lint `decision.unreachable`). Every construction-speed advisor the country can hire while civilian
    factories are built, judged by its trait's modifiers in the files (`F idea <trait>`): a "construction
    company" trait may speed only infrastructure and railways, not factories.
    Lint `facts.economy` prints the start share with the dynamic modifiers the history adds (their variables
    resolved) and names the scripts that change it later (info `economy.consumer_goods`): copy the share by
    quarter into plan.md §4 and plan what lowers it.
13. **Slots for every factory the targets need.** The free slots of the states the construction list names
    cover every civilian and military factory the horizon targets add, or `construction_fallback_any_own_state`
    is true (lint `construction.capacity`, error).
14. **The game's own AI is the floor, never the target.** Where `skills/hoi4-campaign-playbook/baselines/<TAG>-<year>.json`
    exists (the AI playing the same country and start, read from its own saves), civilian, military and total
    factory targets and checkpoints, and the forecast of the plan's own levers, are at or above its marks on
    the same dates (lint `plan.ai_baseline`, error). A written reason does not lift the factory floor: only a
    hard game constraint in `goal.ai_baseline_constraint` that the lint confirms (`no_free_slots` by a date,
    or `law_unavailable` for a law not offered or gated shut under the plan's timeline). Close a gap with the
    levers (`facts.economy.levers`): economy and trade laws as early as their gates open, construction
    advisors, construction and building-slot techs early, the focuses that give factories, slots or speed, a
    smaller import budget. Divisions are held to the AI up to the first war day (error; later marks a warning
    `goal.ai_baseline_why` can answer) as EQUIPPED divisions: the forecast starts a division only with its
    whole need in stock, and the executor trains the same way (it waits for one batch's need of every
    equipment the template uses, beyond the plan's `only_if_stockpile`). The AI's count is not equipped
    strength (it fields under-equipped divisions), so meet it with lines sized to the factory-days each
    equipment takes per division, the binding one first, not with more training lines.
15. **Targets are the forecast.** Horizon targets for civilian and military factories match what the plan's
    levers give on that date: above it by more than 10% is a target the plan does not back (warning
    `economy.unbacked`), below it is a plan that aims low (warning `economy.below_forecast`). Count annexed
    and gifted factories (they need no slot) when reading the gap to the AI.
Resolution: executor `construction`, `construction_plan` (stable `id`s), `construction_min_idle`,
`construction_queue_depth`, `auto_import`, `trade`, `goal.ai_baseline_constraint`; plan.md §4. Check: lint
`construction.front`, `construction.infrastructure`, `construction.capacity`, `construction.switch`,
`decision.unreachable`, `plan.ai_baseline`, `economy.unbacked`, `economy.below_forecast`; rubric row 4.

### 11. Research
Read: `research-doctrines-projects.md` §1, §3.1, §3.5, §4.4, §7.
1. `F research-calendar <TAG> --date <start> --years <Y1-Y2>`. Blocks by year: industry and
   construction first (one slot on them until the next tier is done), then what the war plan needs
   (support companies, artillery, logistics). Nothing with `start_year` after its block year.
2. `F tech <id>` for any tech with several parents; order the path so the ALL reading holds.
3. `F research-timeline RUN/plan.json`; every block finishes before the next block year. Do not copy the
   timeline into plan.md: the gates write it for the final plan to `RUN/plan.timelines.md`; plan.md §3
   cites it (`[D research-timeline]`) and names only the dates its argument rests on.
4. **Slots busy by default, idle only for a named reason.** Research serves the whole campaign, not only the
   current war: the game goes on after the goal, and the economy compounds. List enough techs that no slot
   waits by accident until the horizon. When a block runs out before the next block year, fill the slots first
   with in-year techs of other folders the campaign uses (industry, construction, electronics, support
   companies, logistics, equipment the templates use). Pull a tier forward only when it pays, and say so in
   plan.md §3: research speed is 1 / (2 x years ahead + 1), so half a year ahead doubles the time and one year
   triples it, and ordinary bonuses do not reduce it (only ahead-of-time bonuses do; `F tech <id>` shows the
   days) (RE01). Order by pay-off for this campaign: industry and construction usually come early, then the
   equipment the planned templates use, then what the war plan needs; never cut an industry tech because "it
   does not help this war". A slot held empty on purpose is good play when it waits for something named: a
   focus or decision bonus that lands on an expensive tech (keep 100% bonuses for tools, concentrated industry
   and construction rather than letting a cheap tech eat them), a tech that opens on a date, a re-order. Write
   it in `research_waits` [{tech or date, slot, days, why}]: an empty slot banks up to
   BASE_RESEARCH_POINTS_SAVED (30) days, so a longer wait loses research (lint warns). `alarms.research_slot_empty`
   stays on: while the plan lists research the executor owns the slots, so the alarm waits
   `alarms.slot_empty_grace_days` for the executor to fill a slot and leaves a list that ran out to
   `research_slot_idle_plan_exhausted`. Lint `research.idle` fails a plan whose unplanned slot-time comes with
   in-time techs left unlisted and no named wait (the idle share is reported, never the verdict); it names
   them.
5. `research_fallback` false, or restricted with `research_fallback_prefixes` to the same families; it is
   a safety net, not the plan. No naval or air folder techs unless item 3 needs them.
6. Limited-use research bonuses (focus and decision rewards): `research_bonuses` {"<bonus category or
   name>": [techs]} (`F tech <id>` gives the categories), or `true` for the category word match only.
   Spend a limited bonus on the most expensive matching tech (RE02).
7. Concentrated or dispersed industry with the reason: dispersed when two or more big line swaps a year,
   bombing, licences or war within a year; else concentrated (PR15).
8. A plan that builds ships lists its naval techs itself: hull, snorkel, torpedo, transport and landing craft,
   radar (RE18).
Resolution: executor `research_path`, `research_priority`, `research_fallback*`, `research_bonuses`,
`special_projects` (a facility at start, else not applicable with the reason). Check: lint `research.start_year`,
`research.prerequisites`, `research.throughput`, `research.idle`, `research.fallback`, `research.folders`;
rubric row 5.

### 12. Focus and balance of power
Read: the country section of `economy-build-orders.md` §10 when it exists; dossier §5. Facts:
`F focus-tree <TAG> --depth 3`, `F focus <id>`, `F focus-timeline <TAG> --date <start> <ids...>`,
`F bop <TAG>`.
1. `focus_path` in order: no exclusive pair; each focus after its prerequisites; every runtime
   `available` gate true in the phase that reaches it. The gates write the focus timeline of the final plan
   to `RUN/plan.timelines.md`; plan.md §6 cites it (`[D focus-timeline]`) with the dates the phases rest on,
   not a copied table. `focus_fallback` for a blocked focus.
   **The focus slot never idles:** the two lists together keep it busy from the start to the horizon
   under the plan's own conditions. A focus that waits for something (peace, a flag, land not yet held)
   has focuses that can start meanwhile listed after it, and the fallback list holds focuses whose
   prerequisites are done by then and whose `available` gate holds in the state the plan is in when the
   path runs out (at war when the war is still on). A focus the game only completes by script
   (`available` `always = no`) is listed nowhere. Read each gate with `F focus <id>`; lint
   `focus.available`, `focus.idle` and `focus.unconfirmed` walk the slot day by day and name every
   blocked focus with the line that blocks it.
   **Every gate against the plan's own timeline** (lint `focus.condition`, `focus.condition_unchecked`). The
   lint reads each scheduled focus's `available` gate (if/else branches, scopes) under what the plan says:
   the land its dated checkpoints expect to hold, the first war it dates, the start government and ideas, and
   the army its training lines can field by each day (`facts.army_forecast`, an upper bound). Army gates become
   numbers by date: `has_army_manpower` is army manpower; an army-strength ratio over another country
   (`fighting_army_strength_ratio`, its ratio often a global variable the game sets at start) is that ratio
   times the other country's start army manpower, about N of the plan's divisions. Date the focus when the
   training reaches it, or size the training lines (queue, caps, rifles behind them) so it does, and count
   only equipped divisions. A gate line the plan cannot decide offline (another country's state, a flag,
   stability, a factory count) needs a dated checkpoint: `focus_completed:<id>` by the date the plan counts
   on, or an atom on the same quantity (`stability`, `war_support`, `factories`) by the focus's start. A gate
   on civilian or military factories alone (`industrial_complex > 49`) is not the `factories` total: a
   horizon target of that kind at or above the gate by then, or the focus checkpoint.
2. Balance of power, when the tag has one at the start date or a planned focus creates one: the side
   the plan wants, the range edges that matter, and the focuses and decisions that move it; consistent
   with the focus path. Not applicable: `F bop <TAG>` (until available `F grep <TAG> --folder common/bop`)
   finds no balance for the tag and no planned focus sets one.
Resolution: executor `focus_path`, `focus_fallback`; player `decision_rules` (BoP decisions with `when`;
atom `bop:<id>`); plan.md §6 and §16. Check: lint `focus.exclusive`, `focus.order`,
`focus.gates`, `focus.available`, `focus.idle`, `focus.unconfirmed`; rubric row 3.

## E. Politics

**Political power is budgeted over the whole horizon** (L26): laws, advisors and decisions together, so that
the projected balance never sits above about 100 PP with no planned buy for more than 60 days (lint
`politics.pp_budget`). The plan's `politics` picks are the dated buys; `politics_auto` is the standing order for
what they leave unspent (default: every vacant military staff seat; laws and political advisors only when the
order names them). After the order, the executor fills every vacant advisor seat with the first advisor the game
enables there, political advisors first (`politics_auto.fill_vacant`, default true; `never` holds), and an order
entry whose seat holds a law it does not rank takes its idea at another vacant seat that offers it; a military staff or design seat held by an advisor the entry does not rank is given to the entry's advisor (a naval officer in a high command seat the order gives Rommel is replaced). Every idea the
plan names must be an idea or an advisor's idea_token or character id (lint `politics.unknown_idea`: 'raeder' or
'manstein' are never offered, GER_erich_von_manstein is). The executor holds back the cost of each `politics` pick that could be bought now (its `when`
holds and the game has not just refused it) and lets `politics_auto` spend only above that; a gated or refused
pick holds nothing back and is paid for once it opens, from the power there is then. So bank for a gated law
with `politics_auto.threshold`, not with the pick. Inside `politics_auto.order` an entry with a `when` that holds (a stability advisor under
`when: "stability < 0.5"`) is saved for: the entries after it spend only the power above its cost. A pick that can never be taken (an advisor whose `available`
gate needs a focus the plan never completes, lint `politics.available`) is tried again and again and never
bought: check each pick's gate (`F characters <TAG> --role advisor` prints `available`) against the focus path. The lint simulates the income to the horizon the executor's way
(`facts.pp_budget`: income, spent, reserved at the end); give `politics_auto.order` enough entries (political
advisors, the next laws, high-command seats) to absorb what the dated picks leave. Name the political advisors that fit
the plan (PP, stability, war support or production traits from `F characters <TAG> --role advisor`) in
`politics_auto.order`, since the executor cannot read an advisor's trait from its token; list in
`politics_auto.never` the ideas the plan must not take. Every `politics` and `politics_auto.order` entry carries
the exact `category` and `slot`: the index is the slot's position in its category (`F politics-slots`), and a
law or advisor is taken from a slot of its own kind (`F laws` and `F characters --role advisor` print it, e.g.
`hire: military_staff slot 3-5`).

### 13. Gated laws
Read: `economy-build-orders.md` §5; `politics-diplomacy-espionage.md` "Economy, trade and conscription
laws". Facts: `F laws <TAG>` (current law and the `needs` gate of each), `F idea <id>`, `C pp`.
1. Economy, trade and conscription laws in buy order with `cost` and a PP date (`C pp`, plan.md §2.1
   as `[D pp]`). A running focus costs 1 PP a day: if `C pp` does not subtract it, subtract it yourself
   (PO01). Never bank past a purchase that is needed.
2. Each law with a gate (war support, stability, war, government) gets `when` as a predicate; until
   the `war_support` / `stability` atoms exist, the brief carries it: "when `hoi4_country_status {}`
   shows war support > X: `hoi4_politics_choose {category, slot, idea}`".
3. Output cost of the top conscription laws against the manpower plan (item 17).
4. **Law jumps:** plan only the target law of each phase; gates never require the previous law (PO04).
5. Gates as the files state them, including the enemy-industry ratio of War Economy and Total Mobilisation and
   surrender progress for the top conscription laws; war-only laws (Closed Economy, National Defence State)
   before the peace (PO12, PO13, PO15). The `when` atoms for those branches: `industry_ratio:<enemy> > 0.4`
   (the enemy's factories against the own; another country's count is estimated from the states it holds)
   and `own_surrender_progress > 0.25` (the share of the own victory points the enemy holds).
6. Trade law with the reason: Free Trade (open to every country) in the 1936 build-up unless the export share
   starves the plan's own lines (EC14).
7. **No conscription law the plan does not need:** Service by Requirement -10%, All Adults Serve -30%, Scraping
   the Barrel -40% output; set `manage.conscription_laws` to the laws the manpower plan allows (PO14, L22).
Resolution: executor `politics` (`id`, `category`, `slot`, `idea`, `cost`) with player-owned `when`;
`politics_auto`; `manage.conscription_laws`. Check: lint `politics.unneeded_conscription`,
`politics.pp_budget`; rubric rows 3 and 10.

### 14. Stability and war support
Read: `politics-diplomacy-espionage.md` §2. Facts: dossier §1 (stability, war support, spirits with
their exits), `F defines BASE_STABILITY_WAR_FACTOR`, `F idea <spirit>`, `F decisions <TAG>`.
1. The gates the plan needs (item 13 laws, item 22 justification) and what keeps each value above them:
   advisors, spirit removals, decisions, propaganda. At war: an offensive war costs war support, a
   defensive one adds it (`politics-diplomacy-espionage.md` §2 "Drivers").
2. Stability floor (50% unless the plan argues otherwise) and what happens below it.
3. **Stability and war support at or above 50%:** both are multipliers (stability above 50% up to +20%
   factory output, below it down to -50%; war support below 50% lowers the surrender limit by up to 30
   points and cuts command power gain by up to 95%, both in proportion to the gap and in full at zero)
   (PO16, PO17). Name the source that holds each above 50%.
4. **War-support routes** for democracies and neutrals short of a 25% or 50% gate: an attaché to the Spanish
   Civil War or the Sino-Japanese War after improving relations to 20 (`diplomacy` `improve_relations`, then
   `send_attache`), war propaganda, focuses (PO19, PO21). Improve Worker Conditions when stability is under
   80% and war is over 12 months away, at most twice (PO18).
5. **A stability owner from day one** when the country starts under the floor: the first `politics` pick is the
   cheapest advisor, law or decision that raises stability (`F characters <TAG> --role advisor` traits, `F idea`),
   with a `when` that reads stability. An owner only in `politics_auto.order` waits behind every dated pick, and on
   a small income it is never bought: a live war ran under the floor all year that way (lint
   `manage.stability_owner`, `manage.stability_first`).
Resolution: executor `politics`, `decisions`, `diplomacy` (attaché); player `decision_rules`; `contingencies` with the atom
pending; plan.md §16. Check: rubric row 9.

### 15. Advisors and high command
Read: `politics-diplomacy-espionage.md` §4. Facts: `F characters <TAG> --role advisor`, dossier §7.
1. Political advisors, theorists (item 4), designers (items 7-9), army, navy and air chiefs and high
   command, in buy order with cost and the date from `C pp`; each with its `category` and `slot` index and the
   reason. The chief of army, navy and air force and the high command each have their own slots (in the base
   game `military_staff` 0, 1, 2 and 3-5): a plan that only fills slot 0 leaves the high command empty.
2. The chief of army among the first three hires of a land power; each advisor passes the payback test
   (cost / daily gain under half the horizon); officer-corps spirits bought before the hires they discount
   (PO07, PO08, PO10).
3. **Only advisors the game will show.** Read each role's `visible`, `available` and `allowed`
   (`F characters <TAG> --role advisor`, the character file): a role with `visible = { always = no }` is never
   offered, a role gated on a focus is offered only after that focus, and `<character> = { is_hired_as_advisor
   = no }` makes two advisors exclusive (lint `politics.visible`, `politics.exclusive`). A character the plan
   also commands with (general or marshal) holds one role: choose it (lint `politics.dual_role`). Name the idea
   by its `idea_token` when the character has more than one advisor role. Every `politics_auto.order` entry
   that names ideas has a fallback: an alternative idea, or an entry without `ideas` for the same seat.
Resolution: executor `politics`; the remaining hires in buy order in `politics_auto.order`. Check: validate_plan
(each entry's slot index holds the idea's slot kind); lint `politics.pp_budget`, `politics.visible`,
`politics.exclusive`, `politics.dual_role`; rubric row 10.

## F. Army organisation and manpower

### 16. Army organisation
Read: `army-organisation.md` §1-§5; `war-operating-loop.md` §1, §3, §5b; `supply-logistics-deployment.md`
§4, §8. Facts: `F oob <TAG>`, `F characters <TAG> --role general`, `F characters <TAG> --role marshal`,
dossier §9.
0. **Concentrate command.** Generals gain experience and traits from the battles of the divisions they
   lead, a field marshal from the armies of his group, and an army without a general gets no leader
   bonus at all. So plan a few standing formations per theatre (by default at most 3 under one field
   marshal, each of at least 3 divisions), each with a sector, a purpose and a general who keeps it all
   war. Guard posts, corridor holds and border watches are tasks of a formation (`task_of`: the
   formation's name_hint; its front line covers those states), not armies of their own. Plans written
   as one army per task get concentrated by the executor anyway (`armies.max_per_group`,
   `armies.min_divisions`, `armies.concentrate: false` to keep a layout as written).
1. `army_layout` uses only start template names, `count` ≤ divisions of those templates in that state,
   `role` strike or guard. Every own state bordering an enemy is covered: by a formation's own state,
   `axis`, `covers` or `guard_states_in_order`, or by a task (`task_of`) whose state is there.
2. Strike armies ≤ 24 divisions, also sized to the supply on the axis.
2a. **Divisions outside an army are gathered, not scattered into new armies.** `armies.gather_into` names
   the formation (a layout `name_hint`) that takes every division left outside an army in one action (new
   trainees, divisions freed by a disband or a lost army) when the formation whose region (state, axis,
   `covers`, guard posts) holds them has no room; the executor tries that regional formation first, then
   `gather_into`, then the fullest formation with room; `armies.gather: false` only with a reason (lint
   `armies.gather`). Give each training `deploy_state` a formation that covers it.
3. **Name only commanders the game shows on the start date.** A general or marshal whose role has a
   `visible` trigger the start does not meet (Germany 1936: Guderian and Hoth only after
   GER_adopt_new_panzer_doctrine) is unknown to hoi4_army_commander until then; name him in a phase from the
   day his trigger holds, a commander shown from the start before that (lint `army.generals`).
   One general per formation, chosen once by traits for its role (no reassignment later); the executor
   gives every other army the best free general, so commanders do not sit idle. One army group per
   theatre over all its formations: executor `army_group` (`id`, `name`, `armies`: 2 to 12 army_layout
   name_hints, `marshal`: a name or names tried in order, `when`), grouped once and led once, never
   churned; when no listed marshal is free the executor takes the best free field marshal. A marshal who
   is only a general is promoted by the tool for command power; one who also commands a layout army is
   skipped (`F characters <TAG> --role marshal`). A listed army still missing after 30 game days no longer
   holds the group back: the armies present form it. Plan an army group in peace too: the assignable
   traits command power buys first (logistics_wizard, offensive_doctrine, ...) are field-marshal traits,
   and a corps commander is offered traits only after he earns a parent trait (common/unit_leader
   any_parent), so without a field marshal command power sits at its cap.
3a. Offensives are battle plans: front, offensive line, planning, execute. `vp_targets` name the state the
   offensive goes for; direct province moves only with `war.direct_moves` or as the stall response. A
   target's `path` (the `F route` provinces from own land to the target, each touching the next) is the
   route the executor takes: the first waypoint not held is the next objective, attacked from the held
   waypoint before it (the army goes there first), and after each captured waypoint the next leg waits
   until the army's supply is back at `war.supply_resume` (at most `war.rest_max_days` above
   `war.supply_hold`). A waypoint held by a country the plan is not at war with closes the path and the
   executor routes on its own (run result `war` note `route:<army>`), so give the path that is open when
   the target comes up, and a contingency with the other path where an annexation or a declaration opens
   one. Without a `path` the executor picks its own way to the target's state. An
   army keeps a move for `war.move_commit_days` (3) and gets at most `war.move_budget` (3) moves in
   `war.move_window_days` (10); every move costs organisation.
4. Planned trait assignments and command-power use (15 CP per trait, 20 per preferred tactic): no tool
   yet: plan.md only, `commanders` key pending.
5. `disband`: decide every start division outside the theatre, one by one, from what the campaign needs:
   the force the theatre can use and feed, home defence against threats real within the horizon,
   garrisons, the equipment and manpower a disband frees, and whether shipping it to the front beats its
   equipment. Useless divisions go (`disband.templates`, `keep_states`, `max`, `why`); each kept group
   is named in `disband.keep` with a `role` (home_defence, garrison, reserve, ship, training) and a
   `why`. Never divisions overseas (75% of their equipment is lost) or in a pocket. Lint
   `force.home_divisions` refuses a division with neither.
   A defender short of the item every template needs (fielded need above fielded have, stockpile at
   zero) also decides the theatre's own divisions: a division disbanded on own land returns its
   equipment and manpower to the stockpile, which reinforces the rest, so fewer, fuller divisions
   fight better than many empty ones. Name the weakest templates to go and the fill the rest must
   reach (`disband.consolidate` {until_fill, keep}: the weakest divisions on own land go, as few as
   bring the rest to that fill; the game refuses to disband a template the history locks, which
   `disband.locked` names), and train nothing that draws that item while the front is short
   (`training.only_if_stockpile`). Set `production_priority` to that item: a resource its lines lack
   raises the import budget at once (`auto_import.budget_max` caps it).
5b. A defender (the target of a war that runs on the first day) until its counter-attack phase:
   `war.posture` "defend" (no line on enemy land, no retake of lost states in a hold; a retake is an
   attack; lint `war.defend_posture`); the defensive branch of mutually exclusive focuses before the
   offensive one when the attack comes later (Ethiopia: falling_back, -15% attack and -25% speed for
   the attacker in seven border states for 60 days, against renewed_offensive); armies stand on
   mountains, hills and behind rivers on front lines (`guard_states`, `defense_lines`) and are not
   moved, so entrenchment builds; every factory on the item the divisions lack from day one; and every
   decision that brings arms or a general the layout names in `decision_rules` with its date (a
   general a decision recalls is refused as unknown until it is taken).
   Before anything else, list every way the war can end from the defender's side, from the game files
   (peace events, decisions of either side with their AI weights and dates, focuses that offer peace,
   escalation or war-weariness counters and what each level does, mission timers): what each needs and by
   when, and choose the route the goal is reached by; the phases follow its milestones (for example: hold
   the provinces a mission counts until its timer ends, survive past the date the attacker's withdrawal
   decision opens, take what the peace transfers before it fires). A defender's hold leaves the line to
   the executor: every theatre army keeps one front on the contact line as it moves (`war.posture`
   "defend", `war.defend_per_state`); contingencies do not pull every army onto the capital (one guard
   formation holds it, not a `war.reserve` army, which leaves for the fronts: lint `war.capital_open`;
   no road from enemy land to the capital or a hold post through states no day-one army holds: lint
   `war.open_path`). Commanders and marshals are ones the game shows on the first day: a role with a
   `visible` trigger (a focus, a ruler, a character flag set by an event) is unknown to the commander
   tool until it holds (lint `army.generals`). The counter-attack is a later phase with axes entered
   by measurable conditions (a date, `casualty_ratio:<enemy>`, `own_surrender_progress`, a focus the focus
   path reaches), never by a focus the chosen branch excludes: the focus path and every gate take one
   branch of each mutually exclusive pair (lint `focus.unreachable_gate`, `war.counter_attack`).
6. One deployed HQ per strike army close to its front (no HQ costs 20% planning cap and speed); generals
   chosen once, divisions swapped between generals rather than unassigned (GN03, GN04); no HQ tool yet:
   plan.md and a brief line.
7. Guards also on ports and hubs in reach of an enemy navy (OP42).
Resolution: executor `armies`, `army_layout`, `army_group`, `disband`, `war.guards`, `war.guard_states`;
plan.md §2 army table. Check: lint `army.templates`, `army.counts`, `army.guards`, `army.strike_size`,
`army.generals` (marshals too), `army.formations`, `army.marshal`; validate_plan (group armies are layout name_hints, one group per army);
rubric rows 6 and 8.

### 17. Manpower
Read: `politics-diplomacy-espionage.md` "Conscription law". Facts: dossier §1-2 (manpower, state
population), `F laws <TAG>`, `C equipment` (manpower per template).
1. Divisions planned per phase × manpower per division, plus 2 months of losses at war [H]; the
   conscription law dates that cover it, with their gates (item 13).
2. What stops when manpower runs short (training first, then the next law).
3. The highest conscription law the plan allows and the trigger for it (training blocked by manpower or the
   front under 80% manpower), with its output cost (item 13, L22).
Resolution: executor `politics` (conscription with `when`), `training`, `manage.conscription_laws`; atom `manpower` pending for the
contingency; plan.md §16. Check: rubric row 6.

## G. War

### 18. Operations
Read: `war-operating-loop.md` §2-§6; `war-air-naval-peace.md` §1-§4; `strategy.md` "Land operations";
`generic-playbook.md` §4. Facts: `F vp <ENEMY>`, `F route <from> <to> [--avoid-rivers]`,
`F province <id>`, `F weather <region>`, `F terrain-width <theatre>`.
00. **Quality before numbers.** A force that matches the AI's division count can deal a fifth of its damage.
   Per war day (lint `facts.force.quality`, `facts.force.firepower`, `facts.force.dominance`; rules
   `force.template_floor`, `force.staff`, `force.exercise`, `force.firepower`, `force.regular`, `force.idle_xp`,
   `force.idle_pp`, `force.staff_domain`, `force.cas_generation`, `force.air_range`, `force.dominance`).
   The AI's marks are a FLOOR, never the target: level with the AI is a loss. Size every attacking template
   with the calculator (`python3 scripts/hoi4facts/divstats.py --tag <TAG> --battalions ... --support ...
   --equipment ...`: soft attack, breakthrough, HP, defence, width from the game files) so its soft attack and
   breakthrough beat both the AI's template for our country on that date and the enemy's main template by
   `force_design.dominance_margin` (default 10%): a second line artillery battalion where production allows,
   one tank battalion more than the AI's, support companies it lacks. Fighters and close air support staged
   over the operation, military factories and divisions above the AI's by the margin on every war day; no
   baseline date with fewer total or military factories than the AI. Where the arithmetic cannot give a
   margin on an axis by the war day, say which axis, the best reachable figure and what it costs elsewhere,
   and put quality on the attacking formations first. Air wings over an operation are based on states that
   touch its front or the enemy (inland bases did not reach the border regions in the bed). Then:
   the main line template carries line artillery (at least what the game's own AI fields on that date:
   baselines `templates`) with the artillery line sized to it; the armoured divisions carry the best tank the
   date allows (medium chassis research, design and line dated back from the war day, at least half the
   armoured divisions) in a template no smaller than the AI's; close air support at the plan's own
   `force.air_support` need and of the newest airframe; army, navy and air experience spent on a schedule
   (templates, `officer_corps` spirits, doctrine: none left idle); every advisor seat named with a pick of the
   right branch and a date before the first war (theorist, army chief, three high command, designers), no
   political power idle; every army exercised to Regular (about 80 days, `xp_budget.army` purpose exercise,
   stopped 30 days before an operation's `prepare_from`), with the exercise attrition counted in production.
0. **Operation or strikes: decide it first, per war.** A land war against more than about 30 enemy divisions
   (lint `facts.force.needs[].front.divisions_est`) is an **operation** (`operations[]`, `war-operating-loop.md`
   "Large wars: operations"); a smaller theatre keeps `war.axes`, `vp_targets` and `war.strike` (step 7). Per
   army orders do not carry a large war: the game's own plan execution does, when the plan is one army-group
   front and one group offensive drawn across the whole enemy country. Write, per operation:
   A war larger than one army group (five armies of 24, plus the mobile and wing armies) is fought by several
   operations of the same `war`, one per army group, each with its own front sector and target line; the lint
   judges the lines' union against the surrender, and the placement, attack ratio and armour over all of them,
   so the whole forecast army stands on an operation, a hold or the reserve (no lowered `attack_ratio` for want
   of command slots).
   a. **The line.** `front` {`enemy`, `own_states`}: the border the strike group stands on. `offensive`
      {`axis`, `target_line`}: `target_line` is the enemy states in order from one edge of the country to the
      other (a river line, a rail line, the far border), far enough that the states in and in front of it hold
      the enemy's surrender threshold, or followed by `phase_lines` that do (lint fact
      `facts.force.operations[].surrender`: `first_line`, `all_lines`, `vp_needed`). Never a line one state
      deep, never a stroke at one city's depth. `axis` is the main effort: own start state, then the enemy
      states the arrow runs through (`F route`).
   b. **The war-day placement.** `formations` [{`army`, `role`, `divisions` {template: count}}]: every army of
      the attack with what stands in it that day, from the army forecast by template (`facts.force.army_mix`).
      `line` armies belong to the `group` and carry no orders of their own. All armour and motorised divisions
      stand in `mobile` armies (at most 24 divisions each) with their own narrow `front` and `offensive` on the
      main axis. A separate border (an exclave, a second country of the same war) is a `wing` with its own
      front and line. The attack carries `force_design.wars[].attack_ratio` x the enemy front estimate (default
      1.0); when the plan's force cannot, raise the force, not the hope.
   c. **The holds.** `holds` [{`id`, `facing`, `group`, `armies` with `divisions`, `states`, `min_per_province`}]:
      every other border with a country at war that day or likely to join (joiners, guarantors, enemies of
      earlier wars), in an army group of its own, at 2 or more divisions a border province (3 or more facing a
      major). A hold is never executed. What is neither attack nor hold is `reserve` with a station and a
      release predicate.
   d. **Timing.** `prepare_from` at least 30 days before the war day (plans drawn in peace, the planning bonus
      full); `execute_on` the declaration (`at_war_with:<TAG>`); the declaration's focus gate done 14 days
      earlier (lint `war.declaration_gate`); army groups formed before `prepare_from` and never regrouped: the
      strike group is the same armies in every operation, `on_capitulation.next` names the operation it turns
      to.
   e. **Air and supply.** `air.regions`: the strategic regions of the target line and the axis, with `air_plan`
      rows that fly superiority and close air support over them from the war day; `supply` {`motorization`,
      `floor`}.
   f. **Wars without an operation** (a small theatre, a war reached by sea) state their war day in
      `force_design.wars[].placement` [{`army`, `role` attack | hold | garrison, `divisions` {template: count}}]:
      the rows name the forecast army, the armour is among the attackers, and in a land war the attack carries
      the ratio. The army layout holds the opening only (its `when` reads `owner:<state>=<TAG>`, never a date).
      A war reached by sea needs no land axis while an `invasions` entry lands in the target's land.
   Until the executor's operation step is built the key is carried out from the brief: one brief line per
   operation with the draw order (delete old orders, mobile and wing armies first, then the group front and the
   group offensive, then the holds) and the execute. Lint `war.operation_required`, `war.operation_refs`,
   `war.operation_timing`, `war.operation_line`, `war.operation_support`, `war.attack_force`, `war.hold_sector`,
   `war.objective_not_at_war`.
1. **Capitulation aim, then the cheapest set.** Take only enough VP to capitulate the enemy, the easiest and
   most valuable first. In order:
   a. **Lower the threshold first.** List every lever in lint `facts.capitulation_levers` (enemy war support
      under 50%: casualties, strategic bombing, propaganda; each operation that adds collaboration, with the
      agency, recruitment, network and operation days from the defines) in `goal.capitulation.levers`: `use`
      true with `start`, `ready_by`, `cost`, `effect_vp`, `tools`, or `use` false with `why`. A lever that pays
      within the run is used unless the plan says why not. Collaboration needs the `intelligence` key: the
      agency on day 1, the training-centres upgrade, two operatives with `build_intel_network` on enemy states
      the armies take last (a captured state loses its network), then the operation. A lever no tool carries
      (lint `conquest.tool_gap`; the gap register's not-executable rows, listed in RUN/blocked-levers.md) keeps
      `tool_gap` set and goes in RUN/tool-gaps.md. The same holds for every other lever in RUN/blocked-levers.md
      (lint `gap.blocked`): planned and reported, never silently left out.
   b. **State the aim.** `goal.capitulation` {`enemy`, `vp_needed`, `war_support`, `collaboration`}: the
      threshold at the war support and collaboration the used levers give (`F vp <TAG> --war-support S`).
   c. **Pick the cheapest set to the aim.** Start from lint `facts.vp_selection.reference` (greedy by VP on
      the route over cost: terrain, infrastructure and rivers on the route, supply short of 1.0, and in
      META only the enemy's start divisions in the state; a FAIR plan never cites per-state enemy positions) and keep the main targets to the set that reaches the aim, in value-for-difficulty
      order per army. A target that is not needed is dropped; a target the aim needs only if the levers fail
      is `reserve` true and goes after the main set, so all targets still reach the unlowered threshold
      (`conquest.threshold`). Every target carries `running_vp`, the enemy VP held after it.
   d. Every mandatory control state is taken, needed or not. The `F vp` rows for low war support are also
      the `goal_reached` checkpoint. No leg, path or supply line crosses a neutral country's land (no unit
   crosses a neutral border; lint `conquest.neutral_land`): take the `F route` path, and plan a leg over
   land that opens later (an annexation, a new war) only behind the predicate that opens it. `by` dates from distance, terrain and river counts (`[D route]`),
   non-decreasing per army; more than 2 river crossings on a leg is a warning to answer.
2. Weather and season: no offensive planned into mud, snow or extreme cold on the axis (from
   `F weather <region>`); the season named per phase.
3. **Planning wait:** per offensive, draw the front and offensive line and wait 12-15 game days (planning
   +2% a day to 30%, x0.8 without a deployed HQ) before executing; exceptions named (deadline or mission timer
   under 20 days, an enemy about to dig in) (OP01, L13). Keys `war.planning_wait` (default on, waits for 90%
   of the 30% cap), `war.planning_max_days` (default 15) and `war.planning_skip_days` (default 20).
3b. **Encirclement:** the executor closes pockets on its own (`war.encircle`, default on at `measured`):
   it reads the pockets the front offers, commits two driven armies as pincers into the neck with the planning
   wait and launches them together, pins the pocket with a third army (the anvil) when one is free, holds the
   ring and reduces the pocket, then resumes the advance. Set `war.encircle.boldness` from the front: `cautious`
   when the line is thin or supply is short (one neck state, the full arm strength, one army kept free), `bold`
   against a collapsing enemy with good supply (up to three neck states, half-strength arms). Name the armies
   that may be committed (`war.encircle.armies`, army_layout name_hints) when guards or a second front must stay.
3a. **Rest, resume, stall:** rest at about 30% of max org, resume at about 80% (executor defaults
   `war.rest_below_pct` 0.3 and `war.resume_above_pct` 0.8 of the highest organisation seen; the absolute
   `war.rest_below` / `war.resume_above` replace them when set) or rest at 60% strength; at a
   stall rest if supply or org is under 50%, else replan on the next target with two directions; a direct move
   only into an empty adjacent province with a guard behind (OP03, OP08).
3b. **Supply floor:** `war.supply_floor` 50 (no new offensive below it); below 35% stop and pull 25-50% of the
   divisions out of the overdrawn province; resume at 70% (OP09, OP10, L14).
3c. **Advance in bounds:** each push ends just past a captured hub or port and rests until it connects (about
   8-12 days) with its railway queued on top (OP11, L16).
3d. Two attack directions where possible, engineers for river crossings, pinning attacks beside the breach,
   equipment fill 90%+ before an offensive (OP04-OP06, OP17, OP20).
4. Defence: hold targets on rivers and mountains, the corridor rule when targets run more than 2
   provinces past own land (a guard follows the strike army), encirclement opportunities from
   `hoi4_encirclement_candidates {enemy}` at war (no executor step yet: player call). A hold post is
   `hold_targets` {`id`, `army` (army_layout name_hint), `provinces` along the corridor, rear first, each
   touching the one before, `when`, `until`}: the army stands in the most forward listed province the
   player controls and follows as the corridor grows; it replaces the layout guard post of that army.
   Only a formation holds a corridor; a hold named for a task is covered by its formation's front.
4a. **Pocket step:** for each pocket from `hoi4_encirclement_candidates`, the pincers at the neck from two
   directions, the anvil pinning, then the reduction: an explicit offensive into every pocket province (the
   battle plan clears only empty pockets of 2 provinces or fewer), pocket ports first (OP13). Own fall-back
   at 50% hostile share or a neck of 2 own provinces or fewer, the HQ first (OP16, L15).
4b. Defensive sectors: fallback lines behind rivers, a mobile reserve one state behind, retakes by the reserve
   not the strike army (OP19, OP31, OP36).
4c. **War-readiness gate** before each declaration: fronts on every border, plans drawn 15 days earlier,
   fighters up 7-14 days earlier, laws at their gates, stockpile cover 30+ days (CP01).
5. Phase-specific `war` in `phases[].overrides.war`.
6. Naval invasions are item 21 (`invasions`).
7. **War step: battle plans or objective strikes** (`war-operating-loop.md` §5c). Decide it for every war and
   write the reason. Against a defender with few divisions, no continuous line and victory points far apart
   (a colonial or minor war, a collapsing enemy, a counter-offensive into thinly held land) set `war.strike`:
   `after_vp` (the enemy VP the opening battle plans take first), `stack` (at most 4 divisions strike or assemble
   from one province: the game's own AI never stacks more and keeps its supply), `widen` true (left-over
   divisions take the provinces beside the army), `cover` (divisions each formation keeps on every own state it
   covers while that state touches enemy land), `state_weight`, `why`. Each strike army gets its `vp_targets`
   rows (`army` = its layout name_hint) in the order its road opens, the first `path` province on fed land, and
   state capitals early (holding half the enemy's states can start a scripted surrender clock). Against a
   continuous line keep battle plans and encirclement and set `war.strike` false with the reason in `war.why`.
   A phase may switch it (`phases[].overrides.war.strike`). Lint `war.strike_choice`. A strike formation
   keeps `strike.cover` on each own covered state and a task's `count` on that task's states while they touch
   enemy land; only the rest strike. Count the stack from lint fact `strike_posts` (lint `war.strike_posts`).
8. **Defence first** (a defender, or every front the plan does not attack on):
   a. Per enemy front, the line on the best ground: rivers, mountains, forests and hills from `F province` and
      `F route --avoid-rivers`, as short as the force can man. `defense_lines` {`id`, `army`, `kind`: `fallback`
      on that line or `area_defense` over the victory points, ports and the capital, `states`, `settings` (area
      defence only), `when`}; the army goes in `war.reserve` so the war step does not drive it off the line
      (lint `orders.defense_reserve`). A corridor or a pass held by a formation is a `hold_targets` post.
   b. Every victory point whose loss moves the own surrender progress toward the limit is inside a line, a hold
      or a guard state; the capital always. Say in plan.md §7 at which VP count the country would surrender
      (`F vp <TAG> --war-support S`) and how far the plan stays from it.
   c. One reserve formation one state behind the most threatened sector: it retakes lost provinces and
      counter-attacks a breach, never the line army.
   d. When to attack: the switch to the offensive is a phase whose `enter` is a predicate the executor reads
      (an enemy bonus or timer ended, the line holds, equipment fill and supply above the floor), with the
      counter-offensive's `vp_targets` rows and `war.strike` when the land it enters is thinly held. Until
      then the war step only retakes own land.
   e. A small economy fights with what it has: production on the one or two items the front lacks most,
      purchases and volunteers from decisions (`decision_rules` with `when` and political power), the
      scripted missions it can win (each held mission is a checkpoint), and the escalation or outside help the
      enemy's actions trigger (contingencies on the predicate that reads it, or the brief when no atom does).
Resolution: executor `war` (with `war.strike`), `vp_targets`, `phases`, `hold_targets`, `defense_lines`;
`operations` for every large land war (brief lines until its executor step is built); player `retake_rules`; plan.md §7, §7.1, §8. Check: lint `war.strike_choice`, `orders.defense_reserve`, `conquest.vp_selection`, `conquest.levers`, `conquest.tool_gap`, `conquest.threshold`,
`conquest.mandatory`, `conquest.adjacency`,
`conquest.by_order`, `conquest.rivers`, `army.guards` (a hold post outside its army's guard states),
`war.planning_wait`, `war.supply_floor`, the `war.operation_*` rules, `war.attack_force`, `war.hold_sector`,
`war.axes_missing`, `war.guarantor`, `war.declaration_gate`; validate_plan (hold corridors touch on the map
graph, armies known); rubric rows 7 and 8.

### 19. Supply and logistics
Read: `supply-logistics-deployment.md` §1, §5, §6, §10; `strategy.md` "Economy compounds only if the
army survives". Facts: `F province <id>` (hub, railway, port), `F route <from> <to>`, `F ports <TAG>`,
`F states <TAG>` (oil, naval base levels).
Supply order (`supply-logistics-deployment.md` §5 "Supply construction order"); every item states its
cost in points, its estimated finish date (`C build-order`) and the source:
1. **Railway levels** (170 points plus 130 per extra level, days each) on each axis in
   `construction_plan`, from existing or captured hubs and ports along the `F route` path, with capture
   triggers (`province_controlled:<p>`, `state_fully_controlled:<s>`, `owner:<s>=<TAG>`, or a date).
2. **A port, or a port level**, on a coastal province near the front where no supply reaches the shore
   (`naval_base`, 5000 points plus 1000 per extra level: about 7-10 weeks with 15 civilian factories;
   initial supply flow 3.3 against a hub's 2.8, but reach falls off faster inland). Conditions: the
   province is coastal and owned or controlled; free convoys cover 0.25 per supply point
   (`SUPPLY_CONVOY_FACTOR`); the sea route is not blocked by enemy navy or air. `F ports <TAG>` and
   `F province <id>` (coastal, port). Size the convoys: lint `supply.convoy_size` adds the supply use
   of every division standing overseas times `SUPPLY_CONVOY_FACTOR` and the planned imports, compares
   the sum with the start convoys and prints it under `facts.convoys` (before range: a long lane needs
   more); cite those numbers in plan.md.
3. **Motorisation and trucks**: `war.motorization` per army and a truck line from day 1, with the truck
   stock it needs (item 8): the cheap way to carry supply beyond the railhead.
4. **A supply hub** (`supply_node`, 20000 points: about 190-270 days with 15 civilian factories at
   infrastructure 2 to 0, longer under a construction-speed malus) only when
   `C build-order --order supply_node:1#<state>` shows it finishes before the date it is needed and no port or
   railway can serve the same provinces. Never on day 1 of a short war; only where the game can build
   it when the trigger fires (no enemy-held province in the state).
5. Overseas theatres: naval base level and throughput at each landing port, convoys (item 8) and
   escort (item 21).
6. Fuel: refinery or import plan when the plan runs motorised, air or naval forces on little oil.
7. Railway level 5 on the main axis before a large offensive; a fully motorised hub uses 60 trucks; consumption
   cuts (logistics companies, a Logistics Wizard marshal) in poor-supply theatres (LO04, LO06, LO09).
8. **Pace the advance to supply reach.** Supply flow starts at a node (capital 5.0, port 3.3, hub 2.8
   plus up to 2.2 when motorised) and loses a share at every province it enters, more in rough terrain,
   less at high infrastructure, more across rivers; about 1.0 fully supplies a province. Only hubs,
   ports and the capital are nodes: a railway carries supply between nodes and adds throughput, it does
   not feed the provinces between them. So for each axis state ask which node will feed it when the
   armies arrive (held at the start, built by then, or captured earlier on the axis) and how far it is.
   Lint `supply.axis_reach` prints the estimate per axis state in `facts.supply_reach`; where it is
   below 1.0, stop the axis at the last supplied state until a port, a railway to a nearer node or
   trucks are in place, or write why the shortfall is accepted (a short push to a capital that
   surrenders).
9. **A railway starts at a node.** The first `path` province of a railway item is a supply hub, a naval
   base, the capital, or a hub or port the plan builds there first; the last is the province to reach
   (`F province <id>` shows hub and port). The executor moves a start that is no node to the nearest fed
   node and says so, so the line built is not the one planned.
10. **What the executor does on its own.** An army below `war.supply_floor` for
   `war.relief_after_days` (2) gets a railway level from the nearest fed node to its province, then one
   more motorisation level; after `war.relief_report_days` (10) it raises `army_out_of_supply`
   (`war.supply_relief: false` keeps only the report). A `construction_plan` item refused three times is
   given up and raises `construction_item_blocked`; a revision that changes the item (another start,
   a port, trucks) brings it back. Plan for these levers instead of counting on them: they react after
   the army has started to starve.
Resolution: executor `construction_plan`, `war.motorization`, `war.supply_floor`, `war.supply_first`,
`war.supply_relief`, `war.relief_after_days`, `war.relief_report_days`; `stockpile_targets`; plan.md §4
and §17. Check: lint `construction.hub`, `construction.hub_cost`, `construction.railway`,
`construction.railway_node`, `construction.trigger_route`, `supply.axis_reach`, `production.trucks`;
rubric rows 7 and 14.

### 20. Air plan
Read: `war-air-naval-peace.md` §5; `strategy.md` "Air and naval support". Facts: `F oob <TAG>` (wings),
`F dossier show 3` (enemy planes), `F states <TAG>` (air bases), dossier §9 (strategic regions).
1. Wings, base per region (base capacity per level; build air bases with `construction`), missions by
   phase (air superiority before an offensive, CAS over the axis, interception, naval or port strikes),
   the switch trigger per wing, ground AA when the enemy has planes.
   Wing names are made at runtime: write `air_plan[].wing` as `"<variant> at <state id>"` from the
   dossier OOB (`F oob <TAG>`: each wing's variant and base state). `scripts/strategist/reconcile.py`
   expands each selector to the live wings on day one (SKILL.md step 9). `region` in
   `hoi4_air_mission` is the region's name (a string).
2. Not applicable only when the country has no wings, plans none, and the enemy has no planes
   (cite `F oob` and dossier §3).
3. **Composition rules:** fighters first, about 1.5x the enemy's fighters over the decisive region 1-2 weeks
   before the offensive; CAS at most 3 per enemy combat width of the expected battles (6% of production or
   less against AA-heavy enemies); naval bombers only against fleets; no strategic bombers in a war shorter
   than a year; bases at 70% capacity or less; logistics strike when no attack runs; interception only
   against bombers; bombers change region at most monthly (AI01-AI14).
4. **The air force is an arm, not a line item.** From `force_design.air` (item 3.5), each with a date and an
   owner in the plan:
   - the factory share for aircraft against land and sea (`force_design.budget`, with the reason), lines
     ramped from the war date back: a fighter line takes months to reach its output;
   - airframe research before the row's date and one design per role (modules for the role, the air
     experience it costs; variants later, never a second airframe for the same role) (item 7);
   - an air doctrine and its tracks (`doctrines` folder air or `doctrine_defaults.air`), an air chief, a
     theorist before an expensive adoption;
   - air bases where the wings must stand: our states on the border with the war's targets, levels at the
     start plus `construction` queued in time (200 planes a level), never a base in land not yet taken;
   - radar and state anti-air where the enemy bombs;
   - fuel for the sorties (refineries, oil trade, `auto_import` with `manage.fuel_floor`) and aluminium and
     rubber for the plane lines (`F resources <TAG>`);
   - `air_plan` entries with `deploy` so the planes the lines make become wings (the start wings only refill),
     wing sizes and the number of wings per region within base capacity.
5. **Use by phase:** per war and phase, which wings fly which mission over which region from which base:
   superiority first over the breakthrough axes on the war's first day, then CAS over the same axes, then
   logistics strike once the front breaks; the superiority and CAS entries follow the front
   (`follow_region`, or `then_region` with `switch_when`); naval strike and patrol over the sea regions a
   landing crosses from 50 days before it; what to do when superiority is lost (the air superiority rule
   stays on: `manage.enemy_air_superiority`, `air_hold_days`). A minor gets a small fighter and support arm
   it can afford and fuel, or `force_design.air_why`.
Resolution: executor `air.war_missions`; player `air_plan` (`wing`, `base_state`, `mission`, `region`,
`switch_when`, `call` `hoi4_air_mission {wing, mission, region}` or `hoi4_air_rebase {wing,
state_id}`); lint-owned `force_design.air`, `force_design.air_why`; plan.md §18. Check: lint
`schema.player_call`, `force.air`, `force.air_support`, `force.air_use`, `force.air_deploy`, `force.air_losses`,
`force.air_bases`, `force.air_research`, `force.air_design`, `force.air_doctrine`, `force.air_fuel`,
`force.invasion`; rubric row 14.

### 21. Naval plan
Read: `war-air-naval-peace.md` §6, §7; `strategy.md` "Naval invasion state machine";
`economy-build-orders.md` §8. Facts: `F oob <TAG>` (fleets), dossier §1 (convoys at start),
`F ports <TAG>`, `F states <TAG>` (dockyards, naval bases).
1. Fleets and task forces, missions per sea region (patrol, strike_force, convoy_raiding,
   convoy_escort, mine_laying, mine_sweeping, training, invasion_support, hold), admirals, repair rule;
   dockyard and hull plan (item 3). `navy` {`posture`, `fleets`: [{`fleet` (a start fleet name from
   `F oob`), `admiral`, `state_id`, `missions`: [{`mission`, `regions` (sea region display names, or
   {`region`, `state_id`}), `task_force`, `when`}]}], `convoy_escort` {`fleet`, `regions`, `when`},
   `repair_below` / `repair_until`}: per task force the first mission entry whose `when` holds.
2. Overseas theatres (mandatory): sea transfers of armies. The executor ships home divisions by
   `sea_transfer.routes` [{`id`, `to_state` (a port state of the theatre), `templates`, `count`,
   `from_state`?, `join`? (the formation the shipped army merges into on landing)}]: it forms or detaches
   an army of the route's divisions at home, sends one `hoi4_army_move {army, state_id}` (the readback
   reports `sea_transfer_unverified` until the troops land, three to four weeks across one canal) and
   never disbands a division a route still wants. Ship the home divisions that fight well in the theatre
   in the first weeks and disband the rest (`disband`, other templates); check that the theatre's ports
   and hubs feed the larger front. Convoys and escort for the route, the landing ports (item 19). Naval invasions: `invasions` [{`id`, `from_state` (own coastal
   state), `target_state` (`F province <id>` names the state of the landing province), `target_province`,
   `armies`, `fleet` (its task forces get invasion_support), `when`}], one at a time; list the armies in
   `war.reserve` too.
3. Or "no navy: <reason>" (`{"posture": "none", "reason": ...}`; no coastline or naval base in
   `F states <TAG>`; no overseas theatre and no naval threat in dossier §3).
4. **Composition rules:** one patrol task force per region to control, started 50+ days before an invasion
   or blockade; a strike force only where a patrol runs, at most 2 regions; 3 screens per capital or carrier;
   torpedo destroyers with 1 cruiser per 4; submarines in groups of 8-12, one per deep-ocean region, only
   against a convoy-dependent enemy; escorts 1 per 12 convoys per region; carriers only for UK, USA and
   Japan with a full fleet (NA01-NA17, NA28).
5. **Invasions:** capacity and preparation from the techs owned (divisions/plans/days 4/1/60, 6/2/50,
   10/5/40, 15/9/30); the invasion army detached from front and fallback lines; 60% control and 40% naval
   intel on every route region; radar on the route coast (NA20-NA23, L23).
6. Start naval queue: each start ship line finished, cut or removed with a date (PR07).
7. **The navy as an arm (force design).** From the plan's wars and goal, list every sea operation in
   `force_design.sea` [{`id`, `kind` (invasion, overseas_supply, sea_control, deny, raid, escort), `war`, `by`
   (or the `invasion` / `route` that dates it), `regions` (else the route from `from_state` to
   `target_state`), `enemies` (else the war's enemy side), `means` (surface, air, carrier, submarine),
   `divisions`, `fallback`, `why`}]. A landing a later horizon makes (Sea Lion, an island) is an operation now,
   with its date. For each, `lint_plan.py` (facts.force.navy) gives the enemy side's start fleet (capital ships,
   carriers, screens, submarines, surface hull IC from history/units) and what each means takes by the date:
   - surface: our surface hull IC at parity with the enemy's (start fleet plus the dockyard lines' output),
     with the years it takes at the plan's dockyards;
   - air: 12 naval strike planes per enemy capital ship or carrier (AI20), with air superiority over the
     route and base range to the regions;
   - carrier: carrier air counts 6 times (the naval strike bonus with its carrier present, half sortie), up to
     the decks (deck points x 10 planes); one capital ship per carrier, carrier-capable plane lines for the
     air groups (lint `force.carrier_air`);
   - submarine (deny, raid): 8 per region, task forces of 8-12, raid only convoy-dependent enemies;
   - always: a patrol group of 8 screens per region (only patrols build dominance, 50+ days ahead) plus 3
     screens per capital ship or carrier; convoys for the lift (6 per division, the game's own estimate) and 1
     escort per 12 convoys; landing techs for the divisions per landing by the date; a port in the landing
     state or `with_harbor`.
   Choose the means that win each operation soonest for the factories it costs (Germany against Britain:
   land-based naval bombers and submarines win the Channel sooner than a surface race against a fleet several
   times larger; Japan: carriers with their air groups and land-based naval bombers, screens at the ratio), then
   the building programme: one dockyard line per hull type sized from the operation's date back (`force_design.
   navy` rows with `operation`, `design`), designs and refits with navy experience, the naval doctrine and its
   tracks, admirals (one per fleet, submarines apart), task forces by mission in `navy.fleets`, ports and
   naval bases, fuel. Each operation lists the tools it rests on from the gap register; a lever no tool carries
   yet gets a `fallback` the working tools carry (lint `force.navy_tools`).
Resolution: executor `navy`, `invasions`; `sea_transfer` (player key, executor step pending W1-14):
`hoi4_army_move`; convoy lines in executor `production`; plan.md §19. Check: lint `navy.required`,
`navy.overseas`, `army.generals` (admirals); validate_plan (fleets in the start OOB, sea region names,
coastal invasion states), lint `navy.invasion_prep`, `force.sea_required`, `force.sea_control`,
`force.sea_screens`, `force.sea_lift`, `force.sea_port`, `force.sea_patrol`, `force.sea_raid`,
`force.carrier_air`, `force.navy_unused`, `force.navy_readiness`, `force.navy_design`, `force.navy_tools`, `force.sea_air_cover` (a sea won
from the air has naval strike or patrol wings over every region of the route by its date);
rubric row 14.

## H. Diplomacy, occupation, intelligence, peace

### 22. Diplomacy
Read: `politics-diplomacy-espionage.md` §6, §7; `war-air-naval-peace.md` §8. Facts: dossier §1
(guarantees, faction, access, subjects), dossier §3, `F diplomacy <TAG>` (world tension, ideology tension
gates, war goals), `F factions <TAG>` (templates), `F defines TENSION_CB_WAR` and
`F defines WARGOAL_WORLD_TENSION_REDUCTION` (tension and justification costs).
1. War goals: target, justification start and declaration dates against the world-tension gates of the
   ideology; who joins the target (the executor checks `hoi4_war_risk` before declaring).
2. Factions (join, create, goals), guarantees, non-aggression pacts, access, volunteers, lend-lease.
   **Members: help or burden** (`politics-diplomacy-espionage.md` §7): invite (`diplomacy` action
   `invite_to_faction`) the countries the wars use, never a planned target; decide which members are called
   into each war: `faction.call_allies` ("all", a list of tags, or "none"; absent = nobody is called and the
   executor notes the members left out each week), and a dated single call as a `diplomacy` item with
   action `call_to_arms`. Leave out a member whose joining opens a front the plan cannot hold (lint
   `faction.call_allies`).
2a. Incoming proposals: `incoming_proposals` rules come first, then the executor's standing answers (an
   unasked binding offer is refused, a call to arms accepted, a `faction_join_request` from a planned war
   target refused and any other accepted, a `join_war_offer` accepted, a peace offer goes to the player).
   Write a rule for each class where a standing answer is wrong for this campaign (a member that would be a
   burden, a war the plan stays out of).
3. Not applicable for any part only with the reason (for example "already at war on day 1 with the
   only enemy; no faction is open to the tag").
4. **World-tension gates** by ideology for every justify, guarantee, faction join, lend-lease and volunteer
   item (`when` with `world_tension`); justify on claims and cores (Conquer expires 60 days after completion);
   one justification at a time; AI allies called only where `faction.call_allies` says the plan wants
   them in (DI01-DI03, DI08).
5. Attaché, volunteer and lend-lease routes with their costs and recall dates (PO19, DI07, DI09).
6. **Every border a declaration waits on is held.** Before declaring, the executor reads `hoi4_war_risk`: an own
   border state with the target or an accepted joiner that is empty, or fewer than 2 divisions per border
   state, holds the declaration (`borders_not_held`) unless `accept_widening` is true. Land the plan gains by
   then (an annexation, a partition) moves the border: list the states each gain brings in a dated checkpoint
   (`owner:<state>=<TAG>`) and put the ones next to the target, or one foreign state away from it, in
   `war.guard_states` or an army's `covers` (lint `diplomacy.borders_unheld`).
Resolution: executor `diplomacy`, in list order, once per `id`: [{`id`, `action` (justify, declare,
guarantee, nap, access, offer_access, docking, improve_relations, send_attache, invite_to_faction, or a
hoi4_diplomacy row), `target` (tag), `when`, `world_tension_max`; justify: `war_goal` (the type as
hoi4_diplomacy lists it) and 1-5 `states` names; declare: `justify_days`, `joiners_ok`, `widen_ratio`,
`accept_widening`, `expiry_warn_days`, `rejustify`}]; a declaration waits for the target's justify items
and the widening check. Executor `faction` {`join` (tag or ANY), `create` {`name`, `template`, `invite`},
`when`, `call_allies`}; `incoming_proposals` [{`class`, `from`, `answer`, `when`}]. Plan.md §20. Check: validate_plan (tags, justify fields); rubric row 10.

### 23. Occupation
Read: `supply-logistics-deployment.md` §7; `army-organisation.md` §6; `strategy.md` "Occupation, peace
and endgame". Facts: `F occupation-laws`, dossier §2 (own non-core states and their compliance;
colonies can resist from day one), `F vp <ENEMY>` (VP states that will resist).
1. Default law per phase (laws the government can use, from `F occupation-laws`, including ideology laws
   such as colonial police); the switch rules: a state's resistance target at 25 or more → a harsher law;
   milder only at peace (Local Police, then Civilian Oversight at about 20% compliance); supply routes and
   states the armies cross get the strongest suppression (OC02-OC05).
2. **Occupation per state:** Harsh Quotas on factory states, Forced Labour on resource states, Military
   Governor on populous states, Martial Law on supply routes (OC01); no per-state tool yet: plan.md and a
   brief line, the default law meanwhile.
2a. A garrison template by hardness (item 6, AR10) and its count; accept the collaboration-government event
   at 80% compliance unless the plan needs that land's dockyards (OC06).
3. Not applicable only when the plan conquers nothing and no own state resists (dossier §2).
Resolution: player `occupation` (`law`, `when`, `call` `hoi4_occupation_law {law}`), `templates`
(garrison); `garrison_template` (the executor step waits on its tool, gap register
occupation.garrison_template); plan.md §22. Check: rubric row 15.

### 24. Intelligence
Read: `politics-diplomacy-espionage.md` §8. Facts: dossier §0 (La Resistance active), dossier §1 (agency
at start), `F agency` (upgrades by branch with their levels, operations, defines).
1. Agency yes or no (it costs civilian factories for about a month), the upgrade order, operatives and
   their missions (network, counter-intelligence), the decryption target (plan.md only: no tool).
2. Not applicable: LaR inactive (dossier §0), or the goal ends before an agency pays off (state the
   dates).
3. Upgrades: training centres, then cheap upgrades to 5 for the extra operative; intel networks in the states
   just behind the front of the main offensive 3-6 months ahead; collaboration operations on the main target
   from the year before the war (non-democracies; no tool yet); decryption timed to the main offensive
   (IN02, IN03, IN06, IN10).
Resolution: executor `intelligence` {`agency`, `upgrades` in order ("<branch>:<upgrade>" or the key; a
key twice is its second level), `operatives` (a count, or one entry per operative: `mission` with
`state_id` for build_intel_network, quiet_intel_network, root_out_resistance, `target` for
control_trade, diplomatic_pressure, propaganda, counter_intelligence), `when`}; plan.md §21. Check:
validate_plan (upgrade keys, branch, levels, mission targets); rubric row 15.

### 25. Peace aims
Read: `war-air-naval-peace.md` §9; `generic-playbook.md` §5. Facts: `F vp <ENEMY>`, `F hooks <TAG>`
(scripted peace events and mediation), `F event <id>`.
1. Per enemy: ranked demands (states to take, puppet, release), annex vs puppet with the reason,
   mandatory states of the goal first.
2. The answer to scripted peace offers and white peace (an `event_rules` entry each) and the rule for
   when to accept.
3. **Bidding:** occupy first; take order own cores, claims, occupied states, uncontrolled last (x10);
   contested cores in round one, uncontested wants early, a contest at most 1-2 turns; capital and VP
   provinces to own armies for participation; the faction peace rule set before the conference; capital ships
   last (PC01-PC06, PC11, DI13).
Resolution: player `peace` (`take`, `puppet`; the brief carries `hoi4_peace_take {states, puppet,
release, max_cost}`, `hoi4_peace_submit {}`, `hoi4_peace_exit {}`); `event_rules`; plan.md §23. Every
enemy in `war.enemies` has a peace entry. A country tag in `take`, `puppet` or `liberate` stands for every
state it owns (`"puppet": ["ETH"]` puppets the whole country). Check: rubric row 15.

## I. Events, contingencies, continuous management, FAIR

### 26. Events and decisions
Read: `politics-diplomacy-espionage.md` §5, §10; the scenario reference when one exists. Facts:
`F hooks <TAG>`, `F event <id>`, `F decisions <TAG>`, `F missions <TAG>`.
1. `event_rules` by `option_name` (never by index), with `why`, a `condition` predicate when the choice
   depends on the state, and `fallback_option_name` when the option can be hidden. `auto_events` for
   news and single-option events; `event_options` only where an index is certain.
2. `decisions`: only decisions that are always good when enabled. Guarded or targeted ones go to
   `decision_rules` with `when` / `target`.
3. **Never-take list**: every decision or event option whose effect ends the war on bad terms, cedes
   states, or fails a mission (search the effects with `F decisions <TAG>` and `F event <id>`):
   `decision_rules` entry with `never: true`, and a do-not line in plan.md §10 and the brief.
4. Missions with timers become checkpoints at their deadlines (item 27).
Resolution: executor `decisions`, `auto_events`, `event_options`; player `event_rules`,
`decision_rules`. Check: lint `events.options`; rubric row 9.

### 27. Checkpoints and contingencies
Read: [lessons.md](lessons.md); `war-operating-loop.md` §3; `strategy.md` "Economy compounds only if
the army survives".
1. One `checkpoint` per mission deadline, per phase target date and per VP-target `by` that matters;
   `must` uses schema predicates; `else` is `revise`, `phase:<id>` or `contingency:<id>`.
2. One `contingency` per likely failure: own core or border province lost, an axis stalls past its
   date, a scripted escalation, a new war or ally call, supply below the floor on the axis, manpower or
   equipment short. Each has a `trigger` predicate and a `phase`, `overrides` or `revise` response.
   A phase with neither `enter` nor `exit` lasts only while a contingency that names it is active; then
   the phases are judged again from the first. Give a holding phase an `exit` only when it must outlast
   its trigger, never leave the offensive waiting on a phase nothing ends.
3. Every lesson that applies is covered by a lint rule, a contingency or a do-not item; name which in
   plan.md §9 or §10.
4. One phase per expected capitulation with overrides for war (free the guards, new axes), production (the
   cull of item 8) and occupation (CP07, CP09).
5. Cut the run into `horizons`. The first is the detail horizon: about one game year, or up to the first
   major checkpoint, and `_validator.stop_date` is its `until`; research, focus, PP and production items
   are listed in full only up to it. Each later horizon gets `intent` (what it is for, what the first
   update in it extends first) and numeric `targets` (divisions, factories, equipment fill, PP reserve,
   VP or states held), never item lists. The goal, phases, checkpoints and war axes still cover the
   whole run. In a supervised campaign the rolling planner extends the detail from the live state
   before each horizon ends and raises a deviation when one ends behind its targets (docs/dev/ROLLING_PLAN.md).
   The detail horizon's end is `_validator.stop_date` only: never write `stop_on_date` before the run's end,
   because the executor pauses the game there and a campaign run never pauses itself (lint `plan.stop_date`).
6. A dated checkpoint for every focus gate the plan cannot decide offline (item 12) and one `owner:` atom per
   state each annexation or partition is expected to bring (item 22): the lints read the plan's land from them.
Resolution: `checkpoints`, `contingencies`, `phases`, `horizons` (player keys; executor evaluation is build item
15). Check: rubric row 9.

### 28. Continuous management
Read: `strategy.md` "Production and shortage repair"; `operating-loop.md`; `war-operating-loop.md` §4,
§5b. For each rule below give the campaign's value or "default" with a reason in plan.md §24. `manage`
thresholds run in `plan_manage.rs` and `plan_military.rs` (the casualty and air-superiority rules); a
threshold the schema marks `x-executor-planned` is not run yet: until it is, the rule is a brief line (read,
threshold, call) when the player must act.

| Rule | Default threshold | Key today |
|---|---|---|
| Idle research slot, focus, factories, PP | judged by value, not a count: a free factory always has a line; political power and experience buy the best available pick at once early in a campaign and are held only for a named costlier pick (write it: `politics[]` with its date, `politics_auto.threshold_why`); the alarm defaults in `native/src/alarms.rs` (civs ≥ 4, mils ≥ 2, PP > 150) are wake-up noise floors, not targets, and a run is never judged good because they stayed quiet; an alarm is never switched off to stop noise: one set to false needs `alarms.why` naming it with the reason (lint `alarms.silenced`), and a noisy alarm goes into the tool-gap list | `alarms` |
| Game alert row (`hoi4_alerts {}`) | any named alert → its fix; officer corps, MIO, admiral alerts wake the player | `manage` |
| Armies and generals | few formations (≤ 3 per marshal, ≥ 3 divisions, ≤ 24), small roles are tasks inside them, a general on every army | `armies`, `army_layout` |
| Rest and resume | rest below 30% of the army's highest organisation seen, resume at 80% and 70% supply; at most 20 days (not while supply is under 35%). These are the executor defaults; absolute `rest_below` / `resume_above` replace the shares | `war.rest_below_pct`, `war.resume_above_pct`, `war.supply_resume`, `war.rest_max_days` |
| Supply floor | no new offensive below 50% supply; below 35% nothing attacks (attrition). Executor defaults | `war.supply_floor`, `war.supply_hold` |
| Planning wait | the execute order waits until the planning bonus reaches 90% of its 30% cap (about 14 game days), at most 15 days; skipped near the goal deadline | `war.planning_wait`, `war.planning_cap`, `war.planning_share`, `war.planning_gain`, `war.planning_max_days`, `war.planning_skip_days` |
| Advance in bounds | after a captured hub, port or railway the army's next advance waits until it feeds the front (rail dead about 10 days, 5 on cores), at most 12 days | `war.bound`, `war.bound_rail_days`, `war.bound_core_days`, `war.bound_max_days` |
| Encirclement | every 2 game days without an operation: the best pocket at or above the score whose two arms have a fit army each within reach gets the pincers (planning wait, launched together, anvil pins), ring held, pocket reduced, advance resumed; given up after 30 days or when an arm starves | `war.encircle` (`boldness`, `armies`, `keep_free`, `reduce`, `sync_days`, `close_max_days`) |
| Stalled attack / forming pocket | 8 days without a province taken: the plan is stopped and planned again (twice per target), then a second direction, then the direct move (with `war.stall_rush: true` an executing plan is first set to rush, once per army: a plan decision for a weak or broken enemy line, since rush attacks every province of the plan, lengthens the front and can gather an army in one unsupplied province); fall back at 50% of the surrounding land held by others when at most one own land province is left around the army | `war.stall_days`, `war.stall_rush`, `war.replans`, `war.second_direction`, `war.pocket_share`, `war.avoid_pockets` |
| Factory rebalance | idle military factories to the line the divisions lack most, 3 per action, re-chosen; never pulled from a line; day 0 to the kept starting lines | `production_priority`, `production_min_idle`, `manage.rebalance_step`, `manage.day0_production` |
| Supply line first at war | supply construction ahead of other lines | `war.supply_first` |
| Front equipment fill | army mean < 80% → disband home divisions, elite priority, factories to the short item (`strategy.md`) | `manage` |
| Stockpile days of cover | < 7 critical, < 30 warning (`strategy.md`) | `stockpile_targets` |
| Training only what equipment covers | stockpile guard and cap | `training_rules` |
| Trucks | stock < 1.5× wanted → truck line, lower motorisation (`supply-logistics-deployment.md` §10) | `manage` |
| Manpower | free manpower < 2 months of losses → next conscription law only if the plan allows it (output cost) | `manage.manpower_months`, `manage.conscription_laws` |
| Laws when the gate opens | the `needs` gate of `F laws` | `politics[].when` |
| Stability / war support drift | below a plan gate, or either below 50% (both are multipliers) | `manage.stability_floor` |
| Resource deficit on a priority line | any → auto-import budget, else trade | `auto_import` |
| Occupation | resistance target ≥ 25 → harsher; milder only at peace | `occupation` |
| Air wings idle at war / air plan switch | standing-by wing; `switch_when`; base over capacity | `air.war_missions` / `air_plan` |
| Enemy air superiority on our front | > 60% → fighters to the region, delay the offensive (reported unknown until a tool maps it) | `manage.enemy_air_superiority`, `air_front_regions`, `air_hold_days` |
| Convoys for overseas armies | free convoys < 10% of total (or a need above the stock) → idle dockyards to the convoy line or a new one; no idle dockyard wakes the player (lint `manage.convoys`) | `manage.convoys_free` |
| Fuel | < 25% of capacity (FUEL_PENALTY_START_RATIO) → auto-import on (oil covers fuel); no auto_import, or still low after `deficit_wake_days`, wakes the player for training missions and refineries (lint `manage.fuel`) | `manage.fuel_floor` |
| Auto-import budget | the game cuts it when civilian factories fall and never raises it: re-sent when the civilian count moves by `budget_step` | `auto_import.budget`, `auto_import.budget_step` |
| Doctrines and template edits | XP ≥ the next planned spend | `doctrines` / `templates` |
| Scenario variable, mission timer, BoP | the plan's thresholds (escalation level, mission days < 15, BoP range edge) | `contingencies` |
| Peace conference open | open → peace step or wake the player | `peace` |
| Casualty ratio | own/enemy losses above the limit (2.0) over 14 days, at least 1000 own losses → the front's attacking armies rest 7 days | `manage.casualty_ratio_max`, `casualty_window_days`, `casualty_min_losses`, `casualty_rest_days` |
| War goal expiry, world-tension gates | goal older than ~50 days; tension crosses a plan gate | `diplomacy[].expiry_warn_days`, `rejustify`, `world_tension_max` |
| Idle task forces, damaged ships | no mission; strength < 50% → mission; port | `navy.fleets[].missions`, `navy.repair_below` / `repair_until` |
| Incoming proposals | pop-up → the plan's rules, then the standing answers (item 22) | `incoming_proposals` |
| Allies outside our war | weekly: call the members the plan wants in | `faction.call_allies` |
| Divisions outside an army | gathered into one formation | `armies.gather_into` |
| Empty doctrine tracks | every 14 days, once XP covers it above the reserve | `doctrine_defaults`, `manage.xp_reserve` |
| Command power near the cap | ≥ 70 of 80 → planned trait or ability; wake the player | `manage` |
| Agency upgrade idle | no upgrade running → next upgrade | `intelligence.upgrades` |
| Refused action | 3 refusals in 10 days → wake the player with the evidence (failure ledger) | executor default |

**Every game alert has an owner.** The executor answers a game alert (`hoi4_alerts`) with a step only when the
plan sets a key that step needs (`native/src/plan_manage.rs` `route`): `no_national_focus` → `focus_path`;
`missing_equipment_production` → `production`; `insufficient_resources` → `auto_import`;
`air_wings_without_mission` → `air` or `air_plan`; `no_divisions_in_training` → `training`; `unassigned_divisions` →
`armies`; `decisions_available` → `decisions` or `decision_rules`; `doctrines_available` → `doctrines`. Without the key
the alert stays open all run and only wakes the player (lint `alerts.owner`; an alert the plan leaves open goes in
`manage.alerts_ignore` with its reason). Also
decide, per country: every start air wing (outside the theatre the default war missions never reach it: an
`air_plan` entry, or a reason in `air.why`; lint `air.idle_wings`); doctrines with the experience that pays for them
(item 5, never an entry the army experience cannot reach); idle dockyards (`free_dockyards`: convoys or ships in
`production`, item 21); an admiral for every fleet (`navy.admirals`; `admiral_assignable`); the officer-corps and
high-command seats (`modify_officer_corps`: `politics_auto.order` entries for the free `military_staff` slots).
The last three only wake the player: give each a key or a brief line.

**Every inventory item has an owner (lint `manage.owner`).** `python3 scripts/hoi4facts/manage_inventory.py show
--tag <TAG> --game <dir> [--plan RUN/plan.json]` lists everything this country must spend or manage, built from
the game content and its start (political power, command power, army, navy and air experience, research slots,
construction, consumer goods, trade, military and naval lines, manpower, training, industrial organisations,
special projects and scientists, operatives, decisions, government and military seats, doctrines, the officer
corps, laws, faction membership and requests, calling allies, war goals, the focus slot, armies, air wings,
fleets, convoys, stockpile, fuel, occupation, designs, stability) and every game alert the alert reader names,
each with the plan keys the executor reads for it, the standing rule that runs it, and the gap rows of the parts
no tool carries yet. Give each one a key, keep its rule on, or write `manage.unowned_why.<item>` with what
happens instead (a brief line with the exact call for a lever without a tool, or why the country does without
it). Silence is never a resolution: faction invitations, allies to call, organisation traits and command power
are decided like everything else.

Resolution: executor `alarms`, `war` thresholds, `training_rules`, `manage`, `navy`, `diplomacy`,
`intelligence`; brief lines for what no key runs yet; `manage.unowned_why`; plan.md §24. Check: lint
`manage.thresholds`, `manage.owner`; rubric row 16.

### 29. FAIR boundary
Read: `rules-and-modes.md`. SKILL.md hard rule 3. Every enemy fact used in items 2, 3, 6, 18 and 20-22
is `public` or `aggregate` in fair mode, and plan.md tags it. Resolution: the source tags in plan.md (the run
spec's `mode` decides the classes allowed); no per-division enemy position, no `common/ai_strategy`. Check: rubric
row 2.

META checklist (only when the run spec says `mode: meta`): read `exploits.md` and decide each line with status
**works** for this tag (use it, or say in plan.md §11 why not); an **unclear** line is used only as a journalled one-time
test with a FAIR fallback; never a **patched** line or one marked *needs pause*. List the chosen exploits with their
MX id or name in plan.md §11, and keep the house bans in `rules-and-modes.md` for every line a fair run would refuse.
