#!/usr/bin/env python3
"""Deterministic plan lint (strategist design 4.2): strategy rules a schema-valid plan can still break.

Usage:
    lint_plan.py PLAN.json [--game DIR] [--userdir DIR] [--mod PATH ...] [--front-distance K] [--json] [--hand]
                 [--start-snapshot FILE]

A plan for a loaded save names its start with --start-snapshot (or _validator.start_snapshot, a path relative to
the plan): the world starts from the save's own readings (start_snapshot.py; scripts/collect_start_snapshot.py
writes the file) instead of the scenario start. Without one nothing changes.

validate_plan.py checks that every key is something the game and the executor know. The lint checks
that the plan is a sound strategy against the game files: nothing researched ahead of time, no
factory on a front, every border guarded, enough victory points for a capitulation, routes that
connect, a goal with predicates. Every number comes from the effective game content (install plus
mods) through hoi4facts.Game and hoi4facts.derive; nothing is country specific.

Rules (error unless marked; rule ids match skills/hoi4-campaign-playbook/references/lessons.jsonl):
  research.start_year      research_path tech with start_year after its block year
  research.idle            slot time to the horizon (taken 15% larger than the calendar gives: the game
                           researches faster than base days) left unplanned while in-time techs the country
                           can research are not listed and no research_waits entry names the technology or
                           date a slot is held for (an idle slot waiting for a named tech is good play; the
                           share is reported, never the verdict); a research_waits entry without its target
                           or reason, or waiting for a tech the plan never lists; (warning) a wait longer
                           than BASE_RESEARCH_POINTS_SAVED banks, or unplanned time with nothing in-time left
  research.throughput      (warning) a block's base research days do not fit the slots before the
                           next block year (research_cost x BASE_TECH_COST, no speed bonus)
  research.prerequisites   prerequisite not at the start or earlier in the path under either parent
                           reading; warning when only the any-parent reading allows it
  research.folders         (warning) naval or air folder techs without a naval or air goal
  research.fallback        research_fallback on without research_fallback_prefixes/categories
  focus.exclusive          two mutually exclusive focuses in focus_path / focus_fallback
  focus.order              a focus planned before its prerequisites (timeline from the focus costs)
  focus.gates              (info) focuses with a runtime `available` gate, with the planned start
  focus.available          a listed focus (focus_path, focus_fallback) that can never start before the plan
                           horizon under the plan's own conditions: its `available` trigger, prerequisites
                           or exclusions read from the game files against the plan's date, war state (the
                           start wars until the planned capitulation), completed focuses and start flags
  focus.idle               the focus slot has nothing it can start for more than 7 days (every listed
                           focus is blocked then, e.g. the fallbacks all need peace while the plan is at
                           war), or the lists run out more than 30 days before the horizon
  focus.unreachable_gate   a phase, contingency or checkpoint gate on focus_done:K while the focus path takes a
                           focus that rules K out (mutually exclusive with it or with a whole prerequisite group)
  decision.unreachable     a decision in decisions or decision_rules whose visible/allowed/available trigger (or
                           its category's) needs a focus that no focus list of the plan takes
  focus.unconfirmed        (warning) the slot rests on a focus whose gate cannot be decided from the plan
                           (ownership, control, variables) while no focus that is certainly available is
                           listed for that time; or a listed focus waits for a prerequisite only the game
                           completes by script
  construction.front       factory in a state at construction risk: within K province steps of the land of an
                           enemy the plan fights within its horizon whose side (the enemy, its start faction
                           partners the plan also fights, its subjects and overlord) owns at least
                           ATTACK_RISK_RATIO (1.0) x our start factories when the plan attacks it, or
                           DEFEND_RISK_RATIO (0.5) x when it defends (economy.py); adjacency alone is no risk, so an
                           attacker builds in its border states (facts.construction_risk lists every border state
                           with its verdict)
  construction.infrastructure  factory in a state with infrastructure <= 2 and no infrastructure
                           queued before it there
  construction.idle        (warning) the executor `construction` list names states but
                           construction_fallback_any_own_state is not true: once they are full the civilian
                           factories stand idle
  construction.railway     railway path provinces not touching, or not controlled when the
                           trigger fires (start control plus the vp_targets taken by then)
  construction.railway_node  a railway whose start province is no supply hub, naval base or capital and
                           no hub or port the plan builds there (the game runs a railway from a node; the
                           executor would move the start to the nearest node)
  construction.trigger_route  a province_controlled: trigger off every vp target route
  construction.item_state  a construction_plan item whose province_controlled trigger has no state (or to_state)
                           holding that province, or a railway item without from_state and to_state (the executor
                           sends 0 and the railway tool refuses it)
  construction.hub         supply hub in a province or state an enemy still holds when it fires
  production.factories     production lines need more factories than the plan has, each pool on its own:
                           land and air lines against the military factories the economy forecast gives on each
                           line date (the start count on day 0), naval lines (ships, convoys) against the dockyards
  production.equipment     unknown equipment, or equipment no planned tech unlocks
  production.trucks        war.motorization set but no motorized (truck) line
  production.balance       an equipment family the start divisions need (sub-unit `need` x the OOB templates)
                           that no line builds while the divisions start short of it (start_equipment_factor,
                           less the history stockpile), the theatre's divisions lose it at war or
                           stockpile_targets names it; or planned output (factories x Lint.factory_speed x
                           efficiency / build cost: start lines at their efficiency, new ones from the start
                           efficiency, growing to the cap the plan's techs give, Lint.efficiency) that leaves the family short at the
                           goal deadline or horizon, or covers the start shortfall and the losses (5% a month
                           of the theatre divisions' equipment assumed) only more than 120 days into the war
                           (warning from 90 days); facts.equipment_balance has the numbers. A gap larger than
                           every military factory could close at full efficiency from day 0 is a warning (the
                           army is larger than the industry can equip: a force-sizing decision, not a line)
  army.guards              own state bordering an enemy with no guard (layout guard role,
                           war.guard_states or war.guards); warning: a hold_targets post outside the guard
                           states of the layout guard it moves (that border loses the guard while the hold runs)
  army.templates           layout template not in the start order of battle
  orders.defense_reserve   (warning) a defense_lines army the war step may still drive (not in war.reserve and
                           not a war.guards army): it would pull the army off its fallback line or area; a
                           settings list on a fallback entry (only area_defense has the settings window)
  army.counts              layout count above the divisions of its templates in its state (warning
                           when the entries of one state together need more than it has)
  army.generals            general, army_group marshal or navy admiral unknown or not a commander of the tag; a
                           marshal with no land role, an admiral with no navy_leader role; one person in two
                           posts (info: a marshal who is a general is promoted by hoi4_army_commander); (warning)
                           a marshal whose field_marshal role has a visible trigger not met at the start
  army.strike_size         strike entry above 24 divisions
  army.formations          (warning) command not concentrated: an army_layout entry below MIN_FORMATION divisions
                           without a general that is not a task (task_of), or more than MAX_FORMATIONS formations
                           in one theatre (the whole layout, or each army group when there are several); the
                           executor folds them into tasks of the nearest formation either way
  army.marshal             (warning) two or more formations and no army_group over them (one field marshal per
                           theatre); (info) a group with no marshal: the executor picks the best free field marshal
  conquest.threshold       vp_targets below the enemy's surrender threshold, or below 1 - x of a vp_share:TAG <= x goal (base limit plus its
                           starting surrender_limit modifiers), when the goal is a capitulation; the
                           threshold is the one at war support 50% or more (low war support lowers it, and
                           facts.surrender.war_support gives the lower numbers for earlier checkpoints)
  conquest.vp_selection    a capitulation goal with no goal.capitulation aim (enemy, vp_needed, the war support and
                           collaboration it rests on, levers); an aim below what those leave the enemy asking; a
                           war support under the split or a collaboration with no used lever behind it; running_vp
                           on a vp target that is not the enemy VP held after it; main targets (reserve not set)
                           short of the aim; a main target the others do not need to reach the aim; a main target
                           while a skipped enemy VP province worth as much costs VP_DOMINANCE of it or less; and,
                           for one army, a target taken before a later one worth as much at that share of the
                           cost. A target that names the pocket it closes (closes_pocket) is kept, as info: the
                           price below does not hold the armies a closed pocket destroys. Cost = route cost (terrain, infrastructure, rivers) from the land held by then +
                           VP_GARRISON_COST per enemy start division in the state (META plans only: positions
                           are private in FAIR) + VP_SUPPLY_COST per point of
                           estimated supply under REACH_OK; facts.vp_selection gives each target's cost and value,
                           and the reference set greedy by value for difficulty (targets that lie on a later
                           target's leg or in a goal state are exempt from the need, skip and order checks)
  conquest.levers          a way to lower the enemy's surrender threshold the game files give (war support under the
                           split; an operation that adds collaboration, with its agency, recruitment, network and
                           operation days from the defines) missing from goal.capitulation.levers; one that pays
                           within the run left unused with no why; a used one without start, cost or effect_vp; a
                           used operation without the agency, its operatives and a network on the enemy in the
                           intelligence key (intelligence.networks counts), or with no intelligence.operations entry
                           that runs it on the enemy; a used lever no tool carries without tool_gap
                           (facts.capitulation_levers)
  conquest.tool_gap        (warning) a used lever no tool carries yet (LEVER_TOOL_GAPS, from the gap register's
                           not-executable rows): report it in RUN/tool-gaps.md
  playbook.refs            (lint_refs.py) a force, economy, air or political decision entry (templates, production,
                           politics, politics_auto.order, officer_corps, mio, designs, doctrines, air_plan,
                           research_path) whose why names no source: a playbook row [P file#row], a decision table
                           row [D row], a research row [R report row], a guide section [G guide section], or a
                           departure [NONE: reason]; a [P ...] or [D ...] reference to a row that does not exist
  decisions.coverage       (lint_refs.py, when the plan has a decision table: decisions.md beside plan.json or
                           --decisions) a table row the plan neither cites ([D row]) nor lists in
                           _meta.decision_departures with a game-fact or arithmetic reason; a departure whose reason
                           is a lint
  gap.blocked              (warning, lint_gaps.py) a plan key that relies on a lever the gap register lists as not
                           executable: report it in RUN/tool-gaps.md and plan a workaround the tools carry
  conquest.mandatory       a state the goal must control has no vp target (warning: provinces of a
                           fully-controlled state left out)
  conquest.adjacency       target (or the first province of its path) not next to own land or an
                           earlier target, and not on a planned landing's beach (invasions target_province, else
                           its target_state); path provinces not touching
  conquest.neutral_land    a vp target or path province in the land of a country the plan neither fights nor
                           is allied to at the start (no unit crosses a neutral border); warning when a plan
                           predicate names that country gone, beaten or at war (the leg waits for it)
  conquest.rivers          (warning) more than 2 river crossings on one leg
  conquest.by_order        (warning) `by` dates going backwards for one army
  conquest.skipped_near    (warning) an enemy VP province next to own land or a planned target is never
                           taken while the plan takes targets farther away
  plan.continuous          a campaign plan (any mode but test) without continuous planning on
                           (continuous.enabled true): the executor's revise duties then only wake the
                           player, and a run never re-plans (live zwo1-3, 10 Dec 2026: 116 of them)
  plan.origin              (warning) a campaign plan with no pipeline manifest beside it (lint_cut.py)
  plan.coverage            a cut plan lacking an operation or vp_targets rows the full plan (--full or
                           _validator.full_plan) has inside the cut's dates (J2c: plan-1211 dropped
                           Weserübung; the hand cut of the 1940 leg lost its window's vp_targets)
  plan.horizons            horizons out of order, overlapping or not starting at the start (lint_horizons.py)
  win.goal                 no goal.predicates
  win.deadline             goal.deadline differs from a scenario mission timer (info when the goal
                           has no deadline and timers exist)
  events.options           event_rules option names / event_options indexes that the event lacks
  schema.keys              schema errors (unknown keys, except _-prefixed)
  schema.player_call       player-owned items without a `call` (the tool call they stand for)
  schema.lint_keys         keys the plan sets inside executor-owned keys that the executor does not act on
                           (info: lint keys shape these estimates only, planned keys have no executor step
                           yet; plan_keys.py); a warning when vp_targets `order` differs from the list order
                           the executor follows

Coverage-build rules (coverage audit section 3 "Check" column; W1-2):
  coverage.checklist       no top-level _coverage, a checklist id c1..c29 missing, a value that is not
                           key:<plan key>[,...] | call[:<key>] | md:<plan.md section> | na:<reason>, a key
                           the plan lacks, or na: "missing ..." (a gap, not a reason)
  posture.shares           (warning) production factory shares of a force_posture phase more than 15
                           points from the posture (start lines that only complete a unit in progress are
                           left out); error when a posture phase does not sum to 100
  navy.required            a coastal country (an owned coastal province) without a navy key
  navy.overseas            an army state the capital cannot reach over own land, without a navy key,
                           a convoy plan (convoy production line or sea_transfer.convoys) and a port plan
                           (sea_transfer.ports or a port building queued there)
  navy.shape               navy.fleets[] with merge and task_force_max together (a merge undone by splits, every
                           week); a task force planned into two fleets (navy.fleets[].task_forces), or planned into a
                           fleet and into navy.reserve (the executor would move it back and forth)
  supply.port_convoys      the plan builds a port or relies on one (sea_transfer.ports, an overseas army)
                           but has no convoy item (convoy production line or manage.convoys_free);
                           sea supply needs SUPPLY_CONVOY_FACTOR convoys per supply
  supply.convoy_size       the convoys the plan's sea supply and sea trade need, against the convoys the country
                           starts with: divisions standing in states the capital cannot reach over own land
                           (start OOB and army_layout) x the supply use of their templates (sub-unit
                           supply_consumption) x SUPPLY_CONVOY_FACTOR, plus the planned imports (auto_import
                           budget x 8 units a factory, trade deal amounts) x 0.1 convoy a unit; error when the
                           need is above the start convoys or above sea_transfer.convoys; the sizing is always
                           in facts.convoys (before range: CONVOY_RANGE_FACTOR x the route length is not modelled)
  xp.unspent               (warning) a plan at war from the start that spends no army experience although the
                           country pool can pay the cheapest land doctrine before the war ends: start + the
                           focus_path rewards + FIELD_EXPERIENCE_MAX_PER_DAY x days at war (the NMilitary
                           country-pool defines; UNIT_EXPERIENCE_* is a division's veterancy); facts.xp
                           holds the floor and the ceiling
  alarms.silenced          an alarm switched off (false or null in alarms, or in the alarms of a phase or
                           contingency override) whose code the same object's `why` does not name with a
                           reason: an alarm is a safety net, and one that seems noisy is a defect to report,
                           not to silence. research_slot_empty and no_active_focus already stay quiet while
                           the executor owns the slot (alarms.slot_empty_grace_days)
  supply.axis_reach        an axis state (war, war_by_phase, phase overrides) whose main province gets an estimated supply
                           flow below 1.0 from the best node held by then (start nodes, planned hubs and
                           ports, nodes of earlier axis states), from the NSupply defines, terrain, state
                           infrastructure, rivers and war.motorization (warning: an estimate; error when no
                           node is held or planned within 14 steps); each state once, at its first axis
  construction.hub_cost    a supply hub (or any building of base_cost >= 15000) finishes after the goal
                           deadline or the plan horizon: base_cost / (min(15, free civs) x points per civ
                           x infrastructure speed); warning above 120 days, or when an existing or
                           capturable hub within 3 steps could serve the same provinces by railway; the
                           finding names the port alternative when an own coastal province is 3 steps away
  air.base_capacity        (warning) air_plan planes on a base above its capacity (level at the start plus
                           queued levels, x AIRBASE_CAPACITY_MULT)
  air.deploy               an air_plan entry with `deploy` and no `airframe` (the reserve is matched by airframe),
                           or with no base to found the wing at (base_state, base_region or follow_region); an
                           entry with `follow_region` and no `region`; (warning) a deploy base_state without an
                           air base at the start or queued (the planes wait in reserve until one exists)
  templates.equipment     a template unit or its equipment unlocked by no tech at the start or in the
                           research plan (warning when the tech comes after the template's date)
  templates.xp             a template with xp and no xp_budget.army spend ref template:<id>
  templates.xp_cost        a template row priced below what the game charges: a create (no `base`, or a base the
                           start OOB and earlier rows do not make) whose `xp` (or budget cost) is under 5 per
                           battalion + 10 per company + 25 per column after the first (hoi4_template_create on this
                           build), or an edit whose `xp` is under the tool's pre-check floor of 5 per battalion
                           added, replaced or removed against the template it edits (refused insufficient_experience
                           before any click, also when a spirit makes the battalions free); and (lint_firepower) a
                           template spend the army pool forecast cannot pay at that price before the first war day
  templates.locked         a template whose base is obsolete (decommissioned) or is_locked in the history
                           OOB: the game offers no Edit for it
  templates.cleanup        a template_cleanup entry that deletes or renames a template the plan still trains
                           (training), makes or edits (templates[] name or base) or lays out (army_layout), or
                           renames to a name another start or plan template has (the game refuses it);
                           (warning) a template neither in the start OOB nor made by the plan (nothing to clean)
  projects.keys            a special_projects priority or stop project that is no project key of
                           common/special_projects/projects; (warning) a project both in priority and in a stop
                           entry (the executor never starts a stopped project again)
  politics.law_gates       an economy or conscription law with an `available` gate bought without a
                           `when` predicate (other gated laws: warning; warning when `when` skips the
                           gate's war support / stability; info when the gate also opens on an enemy's
                           industry (ic_ratio) or the own surrender progress and `when` tests neither
                           industry_ratio nor own_surrender_progress)
  diplomacy.incoming       incoming_proposals: a `from` sender that is no country tag; refusing the faction
                           invitation faction.join waits for; (warning) a rule an earlier unconditional rule
                           already answers (never reached); accepting every lend-lease or manpower request
                           without `from` (equipment or men to anyone who asks)
  doctrines.defaults       doctrine_defaults names a folder the game has not, or a subdoctrine that is not one or sits
                           in another folder; (warning) a folder the plan uses (land always; air and naval when the
                           posture uses them; any folder with a doctrines entry) without doctrine_defaults while
                           the doctrine fill is on: its other tracks take the first subdoctrine the game offers
  armies.gather            (warning) armies.gather_into names no army_layout formation; a plan that trains or
                           frees divisions with an army_layout and no gather_into (the default army takes them)
  faction.call_allies      faction.call_allies lists a planned enemy or no country tag; (warning) a plan in a
                           faction (at the start, faction.join or faction.create) with a war and no call_allies
                           (nobody is called to arms)
  occupation.required      states resisting at the start, or states the plan conquers, without an
                           occupation key
  occupation.law_shown     (warning) an occupation law the plan names whose `visible` trigger does not hold for
                           the country at the start (ideology from its history, tag, DLC): the game does not
                           offer it
  peace.enemies            an enemy without a peace item (one of its states, or its tag, in peace.take,
                           puppet or liberate)
  manage.thresholds        no manage key (plan_manage.rs runs the manpower, stability, equipment and
                           stockpile rules only with it; {} takes every default); warning for a threshold
                           whose rule is in manage.off or that the executor does not run yet
  production.replace        a `replace` entry that cannot run: an unknown equipment key, the line's own equipment, a
                           `remove` on the same entry, or equipment no tech at the start or in the research plan
                           unlocks; (warning) no line of `equipment` in force on its date (start lines and earlier
                           entries: the executor waits for one), or a tier change of a mature line with
                           switch_at_cover_days false (the old line keeps building and the factories never move)
  designs.decommission     a designs[].decommission list on an item without a `name` (the executor finds the new
                           design by name), naming the item's own design, or naming a design a production entry or
                           another designs item still puts on a line; (warning) an item whose design no line builds
                           (no `production` on it, no production[].design naming it): the decommission waits for
                           a line for good
  supply.overdrawn         (warning) manage.overdrawn_floor below the supply where attrition starts
                           (SUPPLY_THRESHOLD_FOR_ARMY_ATTRITION): an overdrawn stack is thinned only after attrition
                           already bites; or the overdrawn rule switched off in a plan at war with no why naming it
  manage.convoys           the plan relies on sea supply (a port it builds or relies on, an overseas army), no
                           production line builds convoys and the convoy rule cannot build any: the rule is in
                           manage.off or manage.convoys_free is 0, or the country has no dockyard at the start and
                           builds none (the rule only puts idle dockyards on convoys)
  manage.fuel              (warning) manage.fuel_floor below the game's FUEL_PENALTY_START_RATIO (the armies fight
                           with the out-of-fuel penalty before the rule reacts); a fuel_floor the plan sets while
                           auto_import allows no import (the rule can only wake the player)
  air.idle_wings           (warning) a plan at war leaves start air wings outside war.theatre, war.guard_states and
                           the axes with no air_plan entry: the default war missions never reach them
  war.strike_choice        (warning) vp_targets name armies and no war.strike is set in war, a phase or a
                           contingency override: the war step runs battle plans without the plan deciding it
  contingency.stall        a phase only a contingency enters that overrides war.axes with [] and has no exit
  predicates.unreadable    (warning) a goal, fail predicate, checkpoint, phase or contingency that can never
                           hold because it rests on atoms the executor cannot read yet (x-atoms readable:
                           false: var, mission_days, surrender_progress,
                           naval_dominance, naval_intel)

Tactics rules (the strong-player habits the plan can state; numbers from the defines and files):
  production.mature_switch an entry that moves a mature line (a start line, or one 30+ days old) to another
                           tier of its family at once (replace or a design on another tier with switch_mature
                           true, or a remove plus an add within 14 days) instead of starting the new tier on new
                           factories: a switch keeps 30% (parent/child) or 20% (same archetype) of the line's
                           efficiency, new factories start at 10%; (info) without switch_mature the executor starts
                           the new tier on a separate line and switches the old line whole at switch_at_cover_days
  production.cull          a start line whose equipment no template (plan or kept start template), air_plan
                           wing, design, stockpile target, training guard, plan line or production_priority
                           prefix uses, and no remove entry (naval lines: when navy.posture is none; trucks
                           with war.motorization; convoys for overseas supply); and any line, start or plan,
                           of a domain a force_posture phase gives 0% on that phase's date, except a start
                           line that only completes its unit in progress (a remove entry waits for the
                           finish date production.in_progress asks for): it is neither culled early nor
                           counted in the posture shares
  production.day0          free military factories at the start (military factories minus the start lines,
                           plus those freed by start removals) not put on kept start lines by the day-0
                           production entries (they join a start line at its efficiency while paused)
  production.in_progress   a removal that throws away a unit in progress: a start line's ship or expensive
                           item past the game's own finish threshold (10%; cheap items 75%) removed without a
                           `from` or before it finishes (base factory speed, hull cost); (warning) any naval
                           line removed without a `from`
  production.naval_cap     a naval line asking for more dockyards than one line takes (capital ships 5,
                           convoys 15, others 10: *_MAX_NAV_FACTORIES_PER_LINE)
  army.width_terrain       a plan template (not garrison), or the start templates army_layout fields, whose
                           width fills the theatre's battles (terrain mix of war.theatre, axes and target
                           states; over-width and stacking penalties) 0.05 below the best width (error at 0.10)
  army.width_stack         (warning) a line or armour template whose full stack (the divisions the game feeds into
                           one battle up to the over-width cap) passes the main terrain's battle width (combat
                           width + combat support width per extra direction) by half the over-width cap (16%) or
                           more at 1 or 2 directions, while an operation lets more divisions than fit stand on one
                           province
  war.counter_attack       (warning) a defender (war.posture defend) with no reachable phase that has axes
  disband.locked           a disband template the history locks (is_locked), or disband.consolidate when every start
                           division uses a locked template: the game refuses to disband them
  war.open_path            (warning) a country attacked on the first day where enemy land reaches the capital or a
                           hold_targets province over own land through no state the day-one layout holds
  war.capital_open         (warning) a country attacked on the first day whose capital state no guard holds (a
                           guard or task army_layout entry there that is not a war.reserve army, war.guard_states,
                           war.guards, or a hold_targets province in it)
  war.supply_floor         war.supply_floor (base, war_by_phase, overrides) below the supply where attrition
                           starts (SUPPLY_THRESHOLD_FOR_ARMY_ATTRITION, 35%); (warning) the attack threshold
                           (supply_floor, or an attack-supply key) below 50%
  war.planning_wait        offensives (vp_targets or axes) with no planning wait: a planning-days key missing
                           or 0 (warning below two thirds of PLANNING_MAX / PLANNING_GAIN days); (warning)
                           war.direct_moves; (info) no such key in the schema yet
  war.pocket_threshold     pocket fall-back switched off (avoid_pockets false) or a pocket-share key above
                           50%; (info) the executor's 70% when no key exists
  war.encircle             offensives with encirclement off (war.encircle false or enabled false) or turned off by
                           war.direct_moves; keep_free leaving fewer than two strike roles of army_layout to
                           commit; an `armies` entry that is neither an army_layout name_hint nor an army name
                           the plan uses; a reach under one state's width (60 map units); (warning) bold with an
                           abort line or a supply floor under the attrition line; (info) the measured default
  politics.pp_budget       the PP income over the whole run simulated the way the executor spends it (calc.pp_rates:
                           (base + gain) x (1 + factor + stability) minus the running focus's cost): politics,
                           decisions and decision_rules picks once due, affordable and open, every pick that could
                           be taken now (due, gate open) keeping its cost in reserve, politics_auto.order buying only
                           above that reserve
                           and its threshold; a pick the income cannot pay by the horizon; power above the
                           cheapest pick still to buy (a named pick being saved for keeps its cost) with
                           nothing bought for as long as the income alone would pay another pick (a forgone
                           buy); (warning) a politics_auto threshold above its cheapest entry with no
                           threshold_why; a dated buy affordable more than 30 days late
  templates.column_height  a template column with more battalions than the designer opens (MIN_DIVISION_BRIGADE_HEIGHT)
  politics.unknown_idea    an idea named by politics or politics_auto.order that is neither in common/ideas nor
                           an advisor (character id or idea_token) of the tag
  politics.open_seat       (warning) every politics_auto.order entry names its ideas: when the game disables
                           them all, power piles up; add entries without `ideas` for seats worth filling
  politics.available       a politics pick or every idea of a politics_auto.order entry whose `available` gate
                           (advisor or law, game files) stays closed to the horizon under the plan's facts: the
                           focuses the focus slot walk completes, the date, the war (plan_gates); the executor
                           would try such a pick again and again and never buy it
  politics.unneeded_conscription  a politics conscription law above the lowest law whose recruitable
                           manpower covers the plan's divisions plus manage.manpower_months of losses (15% a
                           month assumed); (warning) manage.conscription_laws unset or listing laws with an
                           output penalty above that need
  research.ahead           (warning; error from a year) a tech of a year-less research_path block started more
                           than half a year before its start year on the plan's slot timeline (each year ahead
                           adds BASE_YEAR_AHEAD_PENALTY_FACTOR times the time) while startable in-year techs of
                           the plan's folders stay unplanned; techs listed in research_bonuses are left out
  navy.invasion_prep       an invasion with prepare_days below the preparation the start techs allow
                           (NAVAL_INVASION_PREPARE_DAYS plus naval_invasion_prep_days), or armies above the
                           division cap (BASE_NAVAL_INVASION_DIVISION_CAP plus naval_invasion_division_cap)
  navy.sea_control         an invasion whose shortest sea route crosses a region no navy patrol or
                           strike_force mission names (control needs DOMINANCE_CONTROLLED_THRESHOLD_RATIO)
  construction.war_civs    (warning) a civilian factory queued at war with less than a year to the goal
                           deadline or plan horizon
  navy.strike_without_patrol  (warning) a strike_force mission in a sea region no own patrol mission covers
                           (a strike force engages only what patrols spot)
  intelligence.operations  an intelligence.operations entry the game would never let the plan prepare: an operation
                           key not in common/operations; an operation whose `allowed` names a has_rule the plan
                           country's starting ideology sets to no (e.g. collaboration government for a
                           democracy); an operation that also picks a state or region (coup, sabotage, coordinated
                           strike: the tool refuses it); no agency (intelligence.agency false); (warning) more
                           operatives than the
                           agency can hold with the planned upgrades (1 slot, one more per
                           AGENCY_UPGRADE_PER_OPERATIVE_SLOT upgrades, at most MAX_OPERATIVE_SLOT_FROM_AGENCY_UPGRADES more;
                           advisors and spirits add others) or than intelligence.operatives recruits; (warning) more
                           intelligence.operatives than those slots, with or without operations
  peace.order              (info) peace.take ranks states the plan does not hold at the conference (no vp target
                           or axis there, not owned) ahead of a state it holds
  force.home_divisions     a war plan accounts for every start division outside its theatre: disbanded
                           (disband.templates outside disband.keep_states, up to disband.max) or kept by a
                           disband.keep entry (states and/or templates, optional count, role home_defence |
                           garrison | reserve | ship | training, and a why). Divisions neither disbanded nor
                           kept are an error, as are a disband block without a why, a keep entry without a
                           why and a keep entry that matches no start division; a `ship` entry also needs
                           sea_transfer.ports (the ports the divisions land at)

The plan against the game's own conditions (lint_conditions.py), the management inventory (lint_manage.py) and
production and economy by arithmetic (lint_economy.py) and the force against its wars (lint_force.py); each
module's docstring has the detail:
  focus.condition          a planned focus whose available/bypass gate the plan's own timeline keeps closed
  focus.condition_unchecked  a planned focus gate the plan cannot decide offline, with no dated checkpoint
  decision.condition       a planned decision closed (or opening late) under the plan's timeline
  politics.visible         an advisor or law the game never shows or allows the plan country
  politics.held_at_start   a plan pick whose idea the country already holds at the start (its history)
  construction.requires_tech  a construction_plan building no start technology unlocks (lint_support.py)
  projects.facility        a special project of a specialisation with no facility at the start (lint_support.py)
  supply.trains            no train line from the start (lint_support.py)
  supply.hubs              an operation's motorization without logistics.hubs (lint_support.py)
  formations.keep          a formations.keep name that is neither a start nor a plan template (lint_support.py)
  diplomacy.borders_unheld  a declaration whose border states (gained ones included) no army covers
  plan.stop_date           stop_on_date before the run's end in a no-pause run
  plan.start_snapshot      (error) the start snapshot cannot be read or is of another country; (info) the plan's
                           start_date differs from the snapshot's day (the lint starts on the snapshot's day)
  force.enemy_unread       (warning) a plan from a save whose snapshot holds no player read of an enemy's divisions
                           (start_snapshot.enemy_view: another country's strength is only what the player sees)
  manage.owner             an inventory item or alert with neither owner nor written reason
  production.start_lines   a start line no production entry names
  production.duplicate_line  a second add, or a new tier beside a running line of the family (with
                           production_floors true, adds of one equipment on distinct `from` dates are its dated
                           floors, not second lines)
  production.priority_all  production_priority leaves military lines unordered
  production.missing_line  a family the planned divisions need that no line makes or stocks
  production.need_balance  one family far above its need while another sits far below
  construction.capacity    the factory targets need more slots than the listed states have, no fallback
  economy.unbacked         (warning) targets above what the plan's own levers give (facts.economy.forecast)
  economy.below_forecast   (warning) targets below what the plan's own levers give
  economy.resource_source  a resource the lines need beyond the own output with no named source (conquest by a
                           date, synthetic refineries, a trade partner with its route) or temporary deficit
                           (lint_resources.py; an error when the plan keeps resource_sources, else a warning)
  construction.switch      (warning) military factories queued from the first day while the switch is later
  force.required           a dated war and no force_design, or a war it does not name
  force.breakthrough       an offensive war against a defended line without the armoured and mobile divisions
                           its strike axes need on its first day
  force.single_template    one template carries nearly the whole army (error with an offensive war planned)
  force.air                fighters below the front's start fighters x 1.5, as far as 35% of the military output
                           pays; air rows and air_plan counts the start wings and lines do not give by their dates
  force.air_support        close air support over the breakthrough axes not made by the war's first day
  force.air_none           a war with no air arm the plan can pay and no force_design.air_why
  force.air_use            no air_plan superiority (or CAS) entry by a war's first day
  force.air_lost           the air superiority rule off while the plan fights for the air
  force.air_deploy         more planes of a kind than the start wings and no deploy entry founds new wings
  force.air_losses         a kind the war flies with no line of it running
  force.air_bases          a base in another country's land; fighters and CAS above the border air bases' capacity
  force.air_research       an airframe flown before the research plan unlocks it
  force.air_design         a designer airframe produced or flown with no variant and no design
  force.air_design_blind   a plane design on a designer airframe naming no module (a blind design)
  force.air_doctrine       no air doctrine while the plan fights for the air
  force.air_fuel           wings with no fuel plan
  force.invasion           a landing without the fighters, or with a weaker fleet and no naval strike planes
  force.unused_line        a tank or plane line nothing uses; a force row whose equipment no line makes
  force.template_late      a force row's template cannot exist and train by its war or ready date
  force.readiness          a force row the army forecast or the line output does not field by its date
  force.budget             no factory budget by date (error), a budget row off the lines (warning)
  force.bombers            a long war without the tactical bombers its logistics strike needs, or no bomber_why
  force.design_cost        a tank, plane or ship design a line builds with no modules (costed on the bare chassis)
  force.decisive           an offensive war not planned to be won fast (duration and reasons, breakthrough, air,
                           divisions above the AI's and at least half the enemy's estimate, label = timetable)
  force.sea_required       land across the sea the checkpoints take and no landing; sea operations, no `sea`
  force.sea_control        an operation whose chosen means do not hold its sea regions by its date
  force.sea_screens        screens short of the patrol groups and the screening ratio
  force.sea_lift           convoys, landing techs or escorts short for a landing or overseas front
  force.sea_port           a landing on a state without a naval base or a floating harbour
  force.sea_patrol         a control or deny operation whose regions no patrol or strike force covers
  force.sea_air_cover      a sea won from the air with no naval strike or patrol wings over a route region
  force.sea_raid           a raid with fewer submarines than its regions need
  force.carrier_air        carriers and no carrier-capable planes to fly from them
  force.navy_unused        a ship line no sea operation uses, or done after the last one
  force.navy_readiness     a force_design.navy row the fleet and dockyard lines do not reach by its date
  force.navy_design        a designer hull line with no variant and no design
  force.navy_tools         an operation resting on a lever no tool carries, with no fallback
  force.anti_tank, force.anti_air, force.air_command, force.air_defence, force.air_resources  (warnings)

Each war's shape on its first day (lint_war_shape.py):
  war.axes_missing         an offensive war whose phase names no war.axes and no operations (posture attack with
                           axes [] included): every army picks its own target
  war.objective_not_at_war a vp row dated before its owner's war, an army's first open row on the first day of a
                           war it fights in, or a phase axis state, in a country not at war then
  war.hold_sector          a border state facing a joiner, a likely joiner or a carried enemy with fewer than 2
                           divisions of a named formation outside war.reserve
  war.mobile_axis          an armour or motorised strike formation with no axis, or another formation's axis
  war.recovery_phase       a contingency phase of an offensive war entered on single provinces, or attacking nothing
  war.guarantor            a declaration on a country guaranteed at the start whose guarantor no war of that day has
  war.declaration_gate     a focus gating a declaration that completes less than 14 days plus 25 a year from the start
                           before its date (or the war's start), or never
  war.attack_force         on a war day: the layout places under 80% of the forecast army, the formations on the
                           axes carry under attack_ratio (1.0) x the enemy front, or armour is off the axes
  force.template_floor     the main line template without line artillery (or under the AI's on that date), the armour
                           without medium tanks or smaller than the AI's (lint_quality.py)
  force.staff              no officer corps spirits, or a theorist, army chief or high-command seat unnamed or late
  force.exercise           no army exercise 80 days before the first offensive war
  force.firepower          a war day's main line or armour template with no more soft attack or breakthrough than
                           the AI's for our country (same techs and equipment) or the enemy's main start template
                           (divstats.py from the game files; lint_firepower.py)
  force.piercing           rifles against tanks on a war day: our armour (error) or line (warning) template's piercing
                           below full damage against the largest armour the enemy fields at start, or our armour
                           pierced at full by the enemy's main start template (error); tiers from the defines
                           (lint_firepower.py)
  force.regular            no exercise from 80 days before an operation's prepare_from (attackers stay Trained)
  force.idle_xp            army experience idle on a war day above 100 after the plan's own spends
  force.idle_pp            political power idle on a war day above 250 by the plan's PP budget
  force.staff_domain       a navy or air officer in the army chief or a high-command seat before the land wars
  force.cas_generation     the CAS line builds an older airframe than the one researched by the war day
  force.air_range          a wing over an operation based in a state touching neither its front nor the enemy
  war.operation_required   a land war against more than 30 enemy divisions with no operation (lint_operations.py)
  war.operation_refs       an operation names a war, group, army, template or next operation the plan lacks; a line
                           army with own orders; a hold on the operation's own group; over the game's command caps
  war.operation_timing     execute_on is not the war day; prepare_from under 30 days before it; a group formed later
  war.operation_line       a front, axis or target-line state in the wrong land; a line that is no chain, can be
                           walked around, or (with its phase lines) leaves an enemy above its surrender threshold
  war.operation_support    air.regions miss a region of the target line, or no air_plan row flies over them
  war.armour_terrain       a mobile formation's axis crosses a state at least 85% forest, marsh, mountain or jungle
                           before its last state (error), or averages under 50% open ground (warning)

Hand plans: with _meta.source "hand" (or --hand) every coverage-build and tactics error above is reported as
a warning, so the two hand plans keep 0 errors while their gaps stay visible; the older rules are
unchanged.

Stdlib only, Python 3.9+. Exit status 1 when there are errors, 2 on usage problems.
"""
import argparse
import json
import math
import os
import re
import sys
from collections import Counter, defaultdict, deque

if __package__ in (None, ""):
    sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    from hoi4facts import calc as calcmod  # noqa: E402
    from hoi4facts import content, derive, mapgraph, plan_gates, plan_keys, schema_check, script  # noqa: E402
    from hoi4facts import economy as econmod  # noqa: E402
    from hoi4facts import force as forcemod  # noqa: E402
    from hoi4facts import tech as techrule  # noqa: E402
    from hoi4facts.game import Game  # noqa: E402
    from hoi4facts import research as researchmod  # noqa: E402
    from hoi4facts.validate import (Report, ctx_of, load_schema, parse_predicate, parse_when,  # noqa: E402
                                    predicate_dates, predicate_table, resolve_meta, start_of, start_oobs,
                                    start_tech_set, template_columns,
                                    predicate_can_hold, parse_atom, oob_of, division_state)
    from hoi4facts.validate import _world as world_of  # noqa: E402
    from hoi4facts import start_snapshot  # noqa: E402
    from hoi4facts import lint_cut  # noqa: E402
else:
    from . import lint_cut
    from . import calc as calcmod
    from . import content, derive, mapgraph, plan_gates, plan_keys, schema_check, script
    from . import economy as econmod
    from . import force as forcemod
    from . import tech as techrule
    from .game import Game
    from . import research as researchmod
    from .validate import (Report, ctx_of, load_schema, parse_predicate, parse_when, predicate_dates,
                           predicate_table, resolve_meta, start_of, start_oobs, start_tech_set, template_columns,
                           predicate_can_hold, parse_atom, oob_of, division_state)
    from .validate import _world as world_of
    from . import start_snapshot

DEFAULT_GAME_DIR = os.path.expanduser("~/Library/Application Support/Steam/steamapps/common/Hearts of Iron IV")
FRONT_K = 2
IDLE_JOIN_DAYS = 90  # idle military factories fed to the priority lines join over about this many days [H]
MAX_STRIKE = 24
LOW_INFRA = 2
MAX_RIVERS = 2
POSTURE_POINTS = 15        # posture.shares: percentage points a production share may differ
FOCUS_IDLE_DAYS = 7        # focus.idle: days the focus slot may stand empty between two focuses
FOCUS_END_SLACK = 30       # focus.idle: days before the horizon the focus lists may run out
HUB_COST = 15000           # construction.hub_cost: base_cost from which a building counts as a hub-sized job
HUB_DAYS = 120             # construction.hub_cost: warning above this many days
HUB_STEPS = 3              # construction.hub_cost: steps to a hub or coastal province that could serve instead
NODE_STEPS = 6             # construction.railway_node: steps searched for the nearest node to name
REACH_STEPS = 14           # supply.axis_reach: steps searched for supply nodes around an axis state
REACH_SOURCES = 4          # supply.axis_reach: nearest nodes routed per axis state
VP_GARRISON_COST = 2.0     # conquest.vp_selection: cost per enemy division in the target's state at the start
VP_SUPPLY_COST = 4.0       # conquest.vp_selection: cost per point of estimated supply flow below REACH_OK there
VP_DOMINANCE = 0.75        # conquest.vp_selection: an option worth as much at this share of the cost or less wins
# A lever the plan needs but no tool carries: the lint names the gap (conquest.tool_gap) instead of the plan
# dropping the lever. Remove a row when its tool is live-verified.
# The register's not-executable rows with a lever_kind are the source (gap_register.lever_tool_gaps); a row
# leaves when its tool carries the lever.
try:
    from . import gap_register as _gap_register
except ImportError:
    from hoi4facts import gap_register as _gap_register  # noqa: E402
LEVER_TOOL_GAPS = _gap_register.lever_tool_gaps()
REACH_OK = 1.0             # supply.axis_reach: estimated flow below which the axis state is short of supply
MATURE_DAYS = 30          # production.mature_switch: a line this old (or a start line) is mature
SWITCH_MATCH_DAYS = 14    # production.mature_switch: a remove and an add this close are one switch
MAX_FORMATIONS = 3        # army.formations: formations per theatre (one field marshal)
MIN_FORMATION = 3         # army.formations: smallest formation without a named general
WIDTH_WARN = 0.05         # army.width_terrain: theatre fill this far below the best width warns
WIDTH_ERROR = 0.10        # ... and this far is an error
ATTACK_SUPPLY = 0.5       # war.supply_floor: no new offensive below this supply (the game's low-supply alert)
POCKET_SHARE = 0.5        # war.pocket_threshold: fall back at this hostile share around an army
EXECUTOR_POCKET_SHARE = 0.5  # the encirclement_risk read of hoi4_armies the executor falls back on
AHEAD_YEARS = 0.5         # research.ahead: warning from half a year ahead, error from one year
PP_LATE_DAYS = 30         # politics.pp_budget: a purchase this late against its date warns
PP_IDLE = 50              # politics.pp_budget: a military staff seat's cost, the cheapest buy when the plan names none
MONTHLY_LOSS_SHARE = 0.15  # politics.unneeded_conscription: assumed share of the fielded manpower lost a month at war
WAR_CIV_DAYS = 365        # construction.war_civs: a civilian factory queued at war needs this long to the goal
# production.balance: share of the theatre divisions' equipment lost a month at war (combat and attrition; an
# assumption, stated in facts.equipment_balance), days a new line or new factories take to climb from the start
# efficiency to the cap, and days into the war after which a family still short warns
EQUIPMENT_LOSS_SHARE = 0.05
BALANCE_DAYS = 90
BALANCE_ERROR_DAYS = 120
NEW_RULES = {"coverage.checklist", "posture.shares", "navy.required", "navy.overseas", "navy.shape", "supply.port_convoys",
             "supply.convoy_size",
             "construction.hub_cost", "air.base_capacity", "templates.equipment", "templates.xp", "templates.xp_cost",
             "templates.locked",
             "templates.cleanup", "projects.keys",
             "politics.law_gates", "diplomacy.incoming", "occupation.required", "occupation.law_shown", "peace.enemies",
             "manage.thresholds", "production.replace",
             "designs.decommission", "air.deploy", "supply.overdrawn", "manage.convoys", "manage.fuel",
             "predicates.unreadable", "conquest.neutral_land", "alarms.silenced",
             # tactics research rules
             "production.mature_switch", "production.cull", "production.day0", "production.in_progress",
             "production.naval_cap", "army.width_terrain", "army.width_stack", "war.supply_floor", "war.planning_wait",
             "war.pocket_threshold", "war.encircle", "politics.unneeded_conscription", "politics.pp_budget", "intelligence.operations", "politics.available", "research.ahead",
             "navy.invasion_prep", "navy.sea_control", "construction.war_civs", "navy.strike_without_patrol",
             "peace.order", "construction.railway_node", "supply.axis_reach", "production.balance",
             "conquest.vp_selection", "conquest.levers", "conquest.tool_gap"}
NEW_RULES |= {"focus.available", "focus.idle", "focus.unconfirmed"}  # the focus slot walk (plan_gates)
NEW_RULES |= {"playbook.refs", "decisions.coverage"}  # every decision names its source (lint_refs.py)
NEW_RULES |= {"construction.requires_tech", "projects.facility", "formations.keep",
             "supply.trains", "supply.hubs"}  # lint_support.py
NEW_RULES |= {"force.home_divisions"}  # every start division outside the theatre has a stated use
# the plan against the game's own conditions, the management inventory, production over all lines
NEW_RULES |= {"politics.held_at_start"}  # a pick the start already holds holds power for nothing
NEW_RULES |= {"focus.condition", "focus.condition_unchecked", "decision.condition", "politics.visible",
              "diplomacy.borders_unheld", "plan.stop_date", "manage.owner", "production.start_lines",
              "production.duplicate_line", "production.priority_all", "production.missing_line",
              "production.need_balance", "construction.capacity"}
# the force against the plan's wars (lint_force.py): a hand plan reports these as warnings
NEW_RULES |= {"force.required", "force.breakthrough", "force.single_template", "force.air", "force.invasion",
              "force.unused_line", "force.template_late", "force.readiness", "force.budget", "force.air_support",
              "force.air_none", "force.air_use", "force.air_lost", "force.air_deploy", "force.air_losses",
              "force.air_bases", "force.air_research", "force.air_design", "force.air_doctrine", "force.air_fuel",
              "force.air_design_blind"}
# the navy as an arm (lint_force_navy.py)
NEW_RULES |= {"force.sea_required", "force.sea_control", "force.sea_screens", "force.sea_lift", "force.sea_port",
              "force.sea_patrol", "force.sea_raid", "force.carrier_air", "force.navy_unused", "force.navy_readiness",
              "force.navy_design", "force.navy_tools"}
NEW_RULES |= {"force.bombers", "force.design_cost", "force.decisive", "force.sea_air_cover"}
NEW_RULES |= {"war.axes_missing", "war.objective_not_at_war", "war.hold_sector", "war.mobile_axis",
              "war.recovery_phase", "war.guarantor", "war.declaration_gate", "war.attack_force",
              "war.operation_required", "war.operation_refs", "war.operation_timing", "war.operation_line",
              "war.operation_support", "war.armour_terrain", "force.template_floor", "force.staff", "force.exercise", "force.firepower", "force.piercing", "force.regular",
              "force.idle_xp", "force.idle_pp", "force.staff_domain", "force.cas_generation", "force.air_range"}  # lint_war_shape.py  # bombers, designed cost, decisive wars
SEVERITIES = ("error", "warning", "info")
_PRED_TAG = re.compile(r"^(capitulated|at_war|at_war_with|exists|not_exists|not_at_war):([A-Z][A-Z0-9]{2})$")
_PRED_STATE = re.compile(r"^(state_controller|owner|controller):(\d+)\s*==?\s*([A-Z][A-Z0-9]{2})$"
                         r"|^(state_fully_controlled|controls_state):(\d+)$")


# Sea trade: neither number is in the defines (the trade window shows both).
TRADE_UNITS_PER_FACTORY = 8
TRADE_CONVOYS_PER_UNIT = 0.1
RESEARCH_IDLE_SLACK = 0.02  # research.idle: unplanned share of the slot time allowed while in-time techs remain
# The planned techs are counted in base research days; the game researches faster (research-speed
# bonuses from ideas, focuses and technologies) and the run goes on past the horizon (the war's last
# weeks, the peace). A list that fills the slots on paper ran out five weeks early in a live year, so
# the slots' time is taken this much larger than the calendar gives.
RESEARCH_SPEED_MARGIN = 0.15


def cleanup_findings(plan, start_templates):
    """templates.cleanup: [(severity, where, message)] for the plan's template_cleanup entries against the
    template names the plan uses and the start order of battle's templates (None: unknown)."""
    entries = [e for e in plan.get("template_cleanup") or [] if isinstance(e, dict)]
    if not entries:
        return []
    training = plan.get("training")
    lines = [training] if isinstance(training, dict) else [t for t in training or [] if isinstance(t, dict)]
    users = defaultdict(list)
    for i, t in enumerate(lines):
        users[t.get("template")].append("training" if isinstance(training, dict) else f"training[{i}]")
    made = set()
    for i, t in enumerate(plan.get("templates") or []):
        if isinstance(t, dict):
            users[t.get("name")].append(f"templates[{i}]")
            users[t.get("base")].append(f"templates[{i}] base")
            made.add(t.get("name"))
    for i, e in enumerate(plan.get("army_layout") or []):
        if isinstance(e, dict):
            for t in e.get("templates") or []:
                users[t].append(f"army_layout[{i}]")
    known = set(start_templates or ()) | made
    out = []
    for i, e in enumerate(entries):
        name, new = e.get("template"), e.get("rename_to")
        where = f"template_cleanup[{i}] {name!r}"
        what = f"renames it to {new!r}" if new else "deletes it"
        if users.get(name):
            out.append(("error", where, f"{what} but the plan still uses it ({', '.join(users[name])}): the executor "
                                        "never touches a template the plan uses; drop the entry or the use"))
        if new and new != name and new in known:
            out.append(("error", where, f"{new!r} is already a template name; the game refuses a taken name"))
        if start_templates is not None and name not in known:
            out.append(("warning", where, "no start OOB or plan template has this name: nothing to clean"))
    return out


def special_project_findings(plan, project_keys):
    """projects.keys: [(severity, where, message)] for the special_projects priority and stop projects
    against the project keys of the game files (None: unknown, only the overlap is checked)."""
    sp = plan.get("special_projects")
    if not isinstance(sp, dict):
        return []
    out = []
    priority = [p for p in sp.get("priority") or [] if isinstance(p, str)]
    stops = [(i, e.get("project")) for i, e in enumerate(sp.get("stop") or [])
             if isinstance(e, dict) and isinstance(e.get("project"), str)]
    if project_keys:
        for i, key in enumerate(priority):
            if key not in project_keys:
                out.append(("error", f"special_projects.priority[{i}]", f"{key!r} is no special project of the game files"))
        for i, key in stops:
            if key not in project_keys:
                out.append(("error", f"special_projects.stop[{i}]", f"{key!r} is no special project of the game files"))
    for i, key in stops:
        if key in priority:
            out.append(("warning", f"special_projects.stop[{i}]",
                        f"{key!r} is also in priority: once stopped the executor never starts it again"))
    return out


def folder_family(folder):
    """"naval" or "air" for a technology folder of that arm (naval_folder, mtgnavalfolder,
    mtgnavalsupportfolder; air_techs_folder, bba_air_techs_folder), else None."""
    f = (folder or "").lower()
    if "naval" in f:
        return "naval"
    if re.search(r"(^|_)air(_|$)", f):
        return "air"
    return None


def _atoms(pred):
    """Atom strings of a predicate (composites flattened; NOT branches left out; a list is all)."""
    if isinstance(pred, list):
        pred = {"all": pred}
    if isinstance(pred, str):
        return [pred]
    out = []
    if isinstance(pred, dict):
        for k in ("all", "any"):
            for p in pred.get(k) or []:
                out += _atoms(p)
    return out


def _ints(v):
    return [x for x in v if isinstance(x, int) and not isinstance(x, bool)] if isinstance(v, list) else []


def template_create_cost(cols, companies):
    """Army XP hoi4_template_create spends on this build: 5 per battalion, 10 per company, 25 per column after the
    first (native/src/plan_manage.rs create_cost)."""
    return sum(len(c) for c in cols) * 5 + companies * 10 + max(0, len(cols) - 1) * 25


def template_edit_floor(before, after):
    """The tool's pre-check floor for an edit: 5 per battalion slot added, replaced or removed, column by column."""
    n = 0
    for k in range(max(len(before), len(after))):
        a = before[k] if k < len(before) else []
        b = after[k] if k < len(after) else []
        for r in range(max(len(a), len(b))):
            if (a[r] if r < len(a) else None) != (b[r] if r < len(b) else None):
                n += 1
    return n * 5


def template_layouts(lint):
    """{template name: (columns, support)} of the start OOB templates. The history's slot positions are not read
    (world.oob counts battalions by type), so each type fills columns of 3 in its order: exact for the usual 3 x 3
    start templates, an estimate otherwise."""
    out = {}
    try:
        oob = lint.world.oob(lint.tag) if lint.world is not None and lint.tag else {}
    except Exception:  # noqa: BLE001 - no history: every row is priced as a create
        return out
    rows = oob.get("templates") or {}
    for t in (rows.values() if isinstance(rows, dict) else rows):
        if not isinstance(t, dict) or not t.get("name"):
            continue
        cols = []
        for unit, n in (t.get("regiments") or {}).items():
            n = int(n)
            while n > 0:
                cols.append([unit] * min(3, n))
                n -= 3
        out[t["name"]] = (cols, list(t.get("support") or []))
    return out


class Lint:
    def __init__(self, plan, game, k=FRONT_K, schema=None, hand=None, decisions=None, snapshot=None):
        self.plan = plan
        self.decisions = decisions  # the run's decision table text (decisions.md) or None
        self.k = k
        self.schema = schema if schema is not None else load_schema()
        meta = plan.get("_meta") if isinstance(plan.get("_meta"), dict) else {}
        self.hand = bool(hand) if hand is not None else meta.get("source") == "hand"
        self.findings = []
        self.facts = {}
        snapshot, snap_error = self._snapshot_of(plan, snapshot)
        self.snapshot = snapshot
        self.game = start_snapshot.SnapshotGame(game, snapshot) if snapshot else game
        self.meta = resolve_meta(plan, game, Report())
        if snap_error:
            self.add("error", "plan.start_snapshot", "_validator.start_snapshot", snap_error)
        if snapshot:
            if snapshot["tag"] != self.meta.get("tag"):
                self.add("error", "plan.start_snapshot", "_validator.start_snapshot",
                         f"the snapshot is of {snapshot['tag']}, the plan of {self.meta.get('tag')}")
            if self.meta.get("start_date") and derive.day(self.meta["start_date"]) != \
                    derive.day(start_snapshot.date_of(snapshot)):
                self.add("info", "plan.start_snapshot", "_validator.start_date",
                         f"start_date {self.meta['start_date']} differs from the snapshot's day "
                         f"{start_snapshot.date_of(snapshot)}: the lint starts on the snapshot's day")
            start_snapshot.merge_meta(self.meta, snapshot)
            self.facts["start_snapshot"] = start_snapshot.summary(snapshot)
        self.tag = self.meta.get("tag", "")
        self.ctx = ctx_of(self.meta, game)
        self.start = start_of(self.meta)
        self.stop = self.meta.get("stop_date") or plan.get("stop_on_date")
        self.war = plan.get("war") if isinstance(plan.get("war"), dict) else {}
        self.goal = plan.get("goal") if isinstance(plan.get("goal"), dict) else {}

    @staticmethod
    def _snapshot_of(plan, snapshot):
        """(snapshot dict or None, error text or None): the given snapshot, else the file
        _validator.start_snapshot names (absolute, or relative to the working folder; main() resolves it
        against the plan file)."""
        if snapshot is not None:
            bad = start_snapshot.problems(snapshot)
            return (None, "not a usable start snapshot: " + "; ".join(bad)) if bad else (snapshot, None)
        v = plan.get("_validator") if isinstance(plan.get("_validator"), dict) else {}
        path = v.get("start_snapshot")
        if not path:
            return None, None
        try:
            return start_snapshot.load(path), None
        except (OSError, ValueError) as exc:
            return None, f"cannot read the start snapshot {path}: {exc}"

    # ------------------------------------------------------------------ helpers
    def add(self, severity, rule, where, message):
        if self.hand and severity == "error" and rule in NEW_RULES:
            severity, message = "warning", message + " (hand plan: reported as a warning)"
        self.findings.append({"severity": severity, "rule": rule, "where": where, "message": message})

    def list_of(self, key, plan=None):
        v = (plan or self.plan).get(key)
        return [x for x in v if isinstance(x, dict)] if isinstance(v, list) else []

    def states(self):
        return self.game.states()

    def enemies(self):
        out = set()
        for t in self.war.get("enemies") or []:
            if isinstance(t, str):
                out.add(t)
        phases = self.plan.get("war_by_phase")
        if isinstance(phases, dict):
            for p in phases.values():
                if isinstance(p, dict):
                    out.update(t for t in p.get("enemies") or [] if isinstance(t, str))
        for p in self.goal.get("predicates") or []:
            for a in _atoms(p):
                m = _PRED_TAG.match(a)
                if m and m.group(1) in ("capitulated", "at_war", "at_war_with"):
                    out.add(m.group(2))
        out.discard(self.tag)
        return sorted(out)

    def passable_tags(self):
        """Tags whose land the plan's units may enter: own, friends, access givers and enemies (the start
        wars plus the plan's); None without a tag."""
        if not self.tag:
            return None
        if getattr(self, "_passable", None) is None:
            self._passable = set(self.world.land_access(self.tag, self.enemies())["tags"])
        return self._passable

    def predicate_tags(self):
        """Tags a predicate anywhere in the plan names as gone, beaten or at war (not_exists, capitulated,
        at_war_with): land that opens later in the campaign."""
        out = set()

        def walk(node):
            if isinstance(node, dict):
                for v in node.values():
                    walk(v)
            elif isinstance(node, list):
                for v in node:
                    walk(v)
            elif isinstance(node, str):
                m = _PRED_TAG.match(node)
                if m and m.group(1) in ("capitulated", "not_exists", "at_war_with"):
                    out.add(m.group(2))

        walk(self.plan)
        out.discard(self.tag)
        return out

    def start_control(self):
        return self.game.cached(f"lint:startctl:{self.tag}:{self.start}",
                                lambda: derive.tag_provinces(self.game, self.ctx, [self.tag], self.start))

    def start_owners(self):
        """{state id: owner tag} at the plan's start."""
        return self.game.state_owners(self.ctx, self.start)

    def capitulation_days(self):
        """{tag: earliest day the plan has it capitulated}: a checkpoint's `by` or a goal's `by` whose `must` /
        `done` names capitulated:<tag>."""
        out = {}
        for c in self.list_of("checkpoints") + self.list_of("goals"):
            d = derive.day(c.get("by")) if c.get("by") else None
            if d is None:
                continue
            for tag in re.findall(r"capitulated:([A-Z][A-Z0-9]{2})", json.dumps([c.get("must"), c.get("done")])):
                out[tag] = min(out.get(tag, d), d)
        if self.snapshot:
            start_snapshot.capitulation_days(self.snapshot, derive.day(self.start), out)
        return out

    def targets(self):
        """vp_targets in plan order ("order" when every entry has one)."""
        t = self.list_of("vp_targets")
        if t and all(isinstance(e.get("order"), int) for e in t):
            t = sorted(t, key=lambda e: e["order"])
        return [e for e in t if isinstance(e.get("province"), int)]

    def captures(self, e):
        return _ints(e.get("path")) + [e["province"]]

    def control_at(self, when):
        """Provinces the plan expects to control when a trigger fires: the start control plus the
        vp targets (and their paths) taken by then."""
        w = parse_when(when) if isinstance(when, str) or when is None else ("text", str(when))
        ctl = set(self.start_control())
        targets = self.targets()
        kind = w[0]
        if kind in ("date", "date_prefix"):
            d = derive.day(w[1])
            for e in targets:
                if e.get("by") and derive.day(e["by"]) is not None and derive.day(e["by"]) <= d:
                    ctl.update(self.captures(e))
        elif kind == "province":
            ctl.add(w[1])
            for i, e in enumerate(targets):
                if w[1] in self.captures(e):
                    for x in targets[:i + 1]:
                        ctl.update(self.captures(x))
                    break
        elif kind == "state":
            ctl.update(self.states().get(w[1], {}).get("provinces", []))
            last = max((i for i, e in enumerate(targets) if e.get("state") == w[1]), default=-1)
            for x in targets[:last + 1]:
                ctl.update(self.captures(x))
            # a country that capitulates hands each of its states to whoever holds ground in it: once the plan
            # has it capitulated (its checkpoint or goal date) by the day the trigger state's targets fall, every
            # state of it where the plan has taken a target by then is controlled whole (a capitulated country's
            # land in our zone is never captured target by target; the partner's zone has no target of ours)
            days = [derive.day(e["by"]) for e in targets[:last + 1] if e.get("by") and derive.day(e["by"]) is not None]
            if days:
                fire = max(days)
                owner = self.start_owners()
                for tag, cap in self.capitulation_days().items():
                    if cap > fire:
                        continue
                    for e in targets:
                        sid = e.get("state")
                        by = derive.day(e["by"]) if e.get("by") else None
                        if isinstance(sid, int) and by is not None and by <= fire and owner.get(sid) == tag:
                            ctl.update(self.states().get(sid, {}).get("provinces", []))
        elif kind == "owner" and w[2] == self.tag:
            ctl.update(self.states().get(w[1], {}).get("provinces", []))
        return ctl

    def adjacency(self, straits=True):
        if straits:
            return derive.land_adjacency(self.game) or {}
        return self.game.neighbours(straits=False) or {}

    # ------------------------------------------------------------------ research
    def research(self):
        game, plan = self.game, self.plan
        techs = game.techs()
        meta = derive.tech_meta(game)
        have = start_tech_set(game, self.meta)
        done = set(have)
        path = [(i, e) for i, e in enumerate(plan.get("research_path") or []) if isinstance(e, dict)]
        blocks = []
        for i, e in path:
            year = e.get("year")
            if not isinstance(year, int):
                year = derive.as_tuple(e.get("not_before"))[0] if derive.as_tuple(e.get("not_before")) else None
            ts = [t for t in e.get("techs") or [] if isinstance(t, str)]
            blocks.append((i, year, e.get("not_before"), ts))
            for t in ts:
                info = techs.get(t)
                if info is None:
                    continue  # validate_plan reports unknown keys
                where = f"research_path[{i}]"
                if year and info["year"] > year:
                    # `ahead`: started ahead of its year on purpose (a one-shot bonus or a computed value in the why)
                    msg = f"{t}: start_year {info['year']} is after the block year {year} (ahead-of-time penalty)"
                    if e.get("ahead") is True:
                        self.add("info", "research.start_year", where, msg + " - planned ahead (`ahead`)")
                    else:
                        self.add("error", "research.start_year", where, msg)
                any_miss = techrule.missing(info, done, "any")
                all_miss = techrule.missing(info, done, "all")
                if any_miss:
                    self.add("error", "research.prerequisites", where,
                             f"{t}: needs {' / '.join(any_miss)} at the start or earlier in research_path")
                elif all_miss:
                    self.add("warning", "research.prerequisites", where,
                             f"{t}: startable only under the any-parent reading; all-parent reading still "
                             f"needs {', '.join(all_miss)}")
                done.add(t)
        # research_priority has no year: flag what lies past the plan window (one finding)
        last_year = derive.as_tuple(self.stop)[0] if self.stop else derive.as_tuple(self.start)[0] + 1
        late = [f"{t} ({techs[t]['year']})" for t in plan.get("research_priority") or []
                if isinstance(t, str) and t in techs and techs[t]["year"] > last_year
                and not any(t in b[3] for b in blocks)]
        if late:
            self.add("warning", "research.start_year", "research_priority",
                     f"{len(late)} tech(s) start after the plan window ({last_year}): {', '.join(late[:12])}"
                     + (" ..." if len(late) > 12 else ""))
        # throughput: cumulative base days against the slot-days before the next block
        slots = derive.research_slots(game, self.tag, self.ctx, self.start, self.meta.get("history_file"))
        begin = derive.day(self.start)
        total = 0.0
        cap_rows = []
        for n, (i, year, nb, ts) in enumerate(blocks):
            total += sum(derive.tech_days(game, t) for t in ts if t in techs and t not in have)
            if n + 1 < len(blocks):
                nxt = blocks[n + 1]
                end = derive.day(nxt[2]) if nxt[2] else (derive.day((nxt[1], 1, 1)) if nxt[1] else None)
                end_label = derive.fmt(derive.date_of(end)) if end else None
            elif self.stop:
                end, end_label = derive.day(self.stop), derive.fmt(self.stop)
            else:
                end = end_label = None
            own = derive.day(nb) if nb else (derive.day((year, 1, 1)) if year else begin)
            if end is None or end <= max(begin, own or begin):
                continue  # the plan stops before this block starts: nothing to fit
            capacity = slots * (end - begin)
            cap_rows.append({"block": i, "cumulative_days": round(total), "slot_days": capacity, "until": end_label})
            if total > capacity:
                self.add("warning", "research.throughput", f"research_path[{i}]",
                         f"blocks up to year {year} need {total:.0f} base research days, {slots} slots give "
                         f"{capacity} by {end_label} (before research-speed bonuses)")
        self.facts["research"] = {"slots": slots, "base_tech_cost": derive.define(game, "BASE_TECH_COST"),
                                  "capacity": cap_rows}
        # idle slots: planned base days against the slot-days to the horizon. A slot with nothing to
        # research is wasted time (user rule: research proper techs, never idle); with the fallback off
        # nothing fills it.
        horizon = self.stop or (self.goal.get("deadline") if isinstance(self.goal, dict) else None)
        end_day = derive.day(horizon) if horizon else begin + 365
        if end_day > begin and slots:
            # the capacity row of the last block window that ends by the horizon (its cumulative days
            # are the techs planned to start before then); else everything against the horizon
            rows_in = [r for r in cap_rows if r["until"] and derive.day(r["until"]) <= end_day]
            if rows_in:
                last = max(rows_in, key=lambda r: derive.day(r["until"]))
                total, capacity = last["cumulative_days"], last["slot_days"]
                end_day = derive.day(last["until"])
            else:
                capacity = slots * (end_day - begin)
            capacity = round(capacity * (1.0 + RESEARCH_SPEED_MARGIN))
            idle = max(0.0, 1.0 - total / capacity)
            fallback = plan.get("research_fallback", True)
            self.facts["research"]["idle_share"] = round(idle, 3)
            spare = self.unlisted_in_time_techs(derive.date_of(end_day - 1)[0]) if idle > RESEARCH_IDLE_SLACK else []
            self.facts["research"]["unlisted_in_time"] = len(spare)
            # An empty slot is right while a named technology or date is waited for (a bonus to land, a tech that
            # opens on a date, a re-order): research_waits names it with its reason. Without a named wait, slot time
            # left unplanned while in-time techs remain is lost research; the share is reported, never the verdict.
            waits = [x for x in plan.get("research_waits") or [] if isinstance(x, dict)]
            named = [x for x in waits if (x.get("tech") or x.get("date")) and str(x.get("why") or "").strip()]
            bank = derive.define(game, "BASE_RESEARCH_POINTS_SAVED", 30)
            planned_techs = {t for b in blocks for t in b[3]} | {x for x in plan.get("research_priority") or []
                                                                 if isinstance(x, str)}
            for i, x in enumerate(waits):
                where = f"research_waits[{i}]"
                if not (x.get("tech") or x.get("date")) or not str(x.get("why") or "").strip():
                    self.add("error", "research.idle", where,
                             "a research wait names neither the technology or date it waits for, or gives no reason")
                elif x.get("tech") and x["tech"] not in planned_techs:
                    self.add("error", "research.idle", where,
                             f"the slot waits for {x['tech']}, which no research_path block or research_priority lists")
                if x.get("fill") and x["fill"] not in planned_techs:
                    self.add("error", "research.idle", where,
                             f"the slot runs {x['fill']} while it waits, which no research_path block or "
                             f"research_priority lists (the filler resumes through them after the switch)")
                # a filled slot (the juggle) is busy while it waits: nothing is banked or lost
                if (not x.get("fill") and isinstance(x.get("days"), (int, float)) and bank
                        and x["days"] > bank):
                    self.add("warning", "research.idle", where,
                             f"a slot left empty {x['days']:g} days banks only {bank:g} of them "
                             f"(BASE_RESEARCH_POINTS_SAVED): the rest is lost research")
            # a named wait excuses the slot-days it waits (its `days`, else the banked days), not any amount
            excused = sum(float(x["days"]) if isinstance(x.get("days"), (int, float)) else float(bank or 30)
                          for x in named)
            unplanned = max(0.0, capacity - total)
            covered = unplanned <= excused + RESEARCH_IDLE_SLACK * capacity
            if idle > RESEARCH_IDLE_SLACK and spare and not covered:
                how = ("research_fallback is off" if fallback in (False, "priority_only") else
                       "the fallback (%s) fills slots with whatever it finds, which is no plan"
                       % ", ".join(plan.get("research_fallback_prefixes") or ["the whole catalogue"]))
                self.add("error", "research.idle", "research_path",
                         f"about {idle:.0%} of the {slots} slots' time to {derive.fmt(derive.date_of(end_day))} has "
                         f"nothing planned ({total:.0f} of {capacity} slot-days, research-speed margin included) while "
                         f"{len(spare)} in-time techs are not listed (e.g. {', '.join(spare[:8])}) and "
                         + (f"the named waits cover only {excused:.0f} slot-days of the {unplanned:.0f} unplanned"
                            if named else "no research_waits entry names the technology or date a slot is held for")
                         + f"; {how}: list the techs that pay most for the campaign, or name the wait and its reason")
            elif idle > RESEARCH_IDLE_SLACK and not covered:
                self.add("warning", "research.idle", "research_path",
                         f"about {idle:.0%} of the slot time to {derive.fmt(derive.date_of(end_day))} has nothing planned "
                         f"and no in-time tech is left unlisted: pull the next tier forward where the ahead-of-time cost "
                         f"pays, or name the wait in research_waits")
        # naval / air folders
        planned = [t for b in blocks for t in b[3]] + [x for x in plan.get("research_priority") or [] if isinstance(x, str)]
        fams = defaultdict(list)
        for t in planned:
            f = (meta.get(t) or {}).get("folder") or ""
            for fam in ("naval", "air"):
                if folder_family(f) == fam:
                    fams[fam].append(t)
        goals = self.domain_goals()
        for fam, ts in sorted(fams.items()):
            if not goals[fam]:
                self.add("warning", "research.folders", "research_path",
                         f"{fam} folder techs {', '.join(sorted(set(ts)))} but the plan has no {fam} goal")
        # fallback
        fb = plan.get("research_fallback")
        if fb not in (None, False):
            restricted = any(plan.get(k) for k in ("research_fallback_prefixes", "research_fallback_categories"))
            if not restricted:
                self.add("error", "research.fallback", "research_fallback",
                         "fallback research is on and unrestricted (no research_fallback_prefixes or "
                         "research_fallback_categories): it picks far-future techs")

    def domain_goals(self):
        plan = self.plan
        text = " ".join(str(self.goal.get(k, "")) for k in ("summary", "reading")).lower()
        folders = {str(d.get("folder", "")) for d in self.list_of("doctrines")}
        prod = " ".join(str(x.get("equipment", "")) for x in self.list_of("production"))
        prod += " " + " ".join(x for x in plan.get("production_priority") or [] if isinstance(x, str))
        air = bool(self.list_of("air_plan")) or "air" in folders or bool(re.search(r"plane|airframe", prod)) \
            or bool(re.search(r"\bair\b", text))
        naval = bool(folders & {"navy", "naval"}) or bool(re.search(r"ship|hull|convoy|submarine", prod)) \
            or bool(re.search(r"naval|navy|\bsea\b", text))
        return {"air": air, "naval": naval}

    # ------------------------------------------------------------------ focus
    def focus(self):
        game, plan = self.game, self.plan
        path = [x for x in plan.get("focus_path") or [] if isinstance(x, str)]
        fallback = [x for x in plan.get("focus_fallback") or [] if isinstance(x, str)]
        if not path and not fallback:
            return
        trees = game.focus_trees()
        tid = game.loaded_tree(self.ctx) if self.ctx else None
        if not tid:
            tid = max(trees, key=lambda t: sum(1 for k in path + fallback if k in trees[t]), default=None)
        tree = trees.get(tid, {})
        fmeta = derive.focus_meta(game)
        days_per = float(derive.define(game, "FOCUS_POINT_DAYS", 7))
        listed = path + fallback
        reported = set()
        for k in listed:
            info = tree.get(k)
            if not info:
                continue
            for other in sorted(info["exclusive"] & set(listed)):
                pair = tuple(sorted((k, other)))
                if pair not in reported:
                    reported.add(pair)
                    self.add("error", "focus.exclusive", "focus_path",
                             f"{pair[0]} and {pair[1]} are mutually exclusive; the second can never start")
        done = set(self.meta.get("completed_focuses", []))
        t = derive.day(self.start)
        timeline = []
        for i, k in enumerate(path):
            info = tree.get(k)
            if info is None:
                continue
            for block in info["prereq"]:
                if not block & done:
                    self.add("error", "focus.order", f"focus_path[{i}]",
                             f"{k} starts {derive.fmt(derive.date_of(t))} before its prerequisite "
                             f"{' or '.join(sorted(block))} is completed")
            dur = fmeta.get(k, {}).get("cost", 1.0) * days_per
            timeline.append({"focus": k, "start": derive.fmt(derive.date_of(t)), "end": derive.fmt(derive.date_of(t + dur))})
            gate = fmeta.get(k, {}).get("available")
            if gate:
                self.add("info", "focus.gates", f"focus_path[{i}]",
                         f"{k} (planned {derive.fmt(derive.date_of(t))}) is available only when: {derive.render(gate)[:240]}")
            t += dur
            done.add(k)
        self.facts["focus"] = {"tree": tid, "timeline": timeline}
        self.focus_slot(path, fallback, tree, fmeta, days_per)

    def war_window(self):
        """(first day at war or None, day the plan expects the war over or None, enemy tags) from the plan:
        at war from the start when the history starts a war, until the last vp target date (else the goal
        deadline); a country at peace at the start gives no dates (when its wars begin is not in the plan,
        so war-dependent gates stay undecided)."""
        start = derive.day(self.start)
        at_start = set(self.world.at_war_with(self.tag)) if self.tag else set()
        enemies = at_start | set(self.enemies())
        if not at_start:
            return None, None, enemies
        ends = [derive.day(e["by"]) for e in self.targets() if e.get("by") and derive.day(e["by"]) is not None]
        end = max(ends) if ends else (derive.day(self.goal["deadline"]) if self.goal.get("deadline") else None)
        return start, end, enemies

    def declared_wars(self):
        """[(day, {tags})] of the plan's own declarations, for a plan that starts at peace: each declare row's day
        is the latest date its `when` names, else its `expect` (the planner's computed date, a prior); the tags
        are the target and the countries that guarantee it at the start (the guarantee calls them in). Sorted by
        day; [] when the plan declares nothing datable."""
        if not self.tag or self.world is None:
            return []
        guard = defaultdict(set)
        for t in self.game.country_tags():
            try:
                for g in self.world.country(t).get("guarantees") or []:
                    if g.get("v"):
                        guard[g["v"]].add(t)
            except Exception:  # noqa: BLE001 - a tag without history has no guarantees
                continue
        out = []
        for e in self.list_of("diplomacy"):
            if e.get("action") not in ("declare", "declare_war") or not isinstance(e.get("target"), str):
                continue
            ds = [derive.day(d) for d in predicate_dates(e.get("when"), self.table)] if e.get("when") is not None else []
            ds = [d for d in ds if d is not None]
            day = max(ds) if ds else (derive.day(e["expect"]) if isinstance(e.get("expect"), str) else None)
            if day is not None:
                out.append((day, {e["target"]} | guard.get(e["target"], set())))
        return sorted(out, key=lambda x: x[0])

    def focus_holds(self, listed):
        """{focus: held(day, done) -> bool} from the plan's focus_when, read the way the executor's focus lane
        reads it (plan_run.rs focus_windows): a listed focus waits on a day its predicate is not true. all/any/not
        are evaluated; `date` atoms against the day; focus_completed/focus_done against the walk's done set;
        `divisions:<template> >= N` against the first day the army forecast (conditions.Timeline, the plan's
        training) fields N of that template; an atom the walk cannot read counts as holding (the lane would ask
        the game). Before (LINT-NOISE 29 Nov), the latest date atom held the key until that day, so a guard
        `any(focus done, date <= T)` read as "held until T" and 20 b8 keys never started."""
        fw = self.plan.get("focus_when") if isinstance(self.plan.get("focus_when"), dict) else {}
        out = {}
        fc = [None]

        def divisions_day(t, need):
            if fc[0] is None:
                conditions = __import__((__package__ or "hoi4facts") + ".conditions", fromlist=["Timeline"])
                fc[0] = conditions.Timeline(self).forecast()
            hit = next((fc[0]["rows"][i][0] for i, bt in enumerate(fc[0]["by_template"])
                        if bt.get(t.strip(), 0) >= need), None)
            return hit if hit is not None else derive.day(self.start) + 100 * 365

        def true_on(pred, day, done):
            if isinstance(pred, list):
                return all(true_on(p, day, done) for p in pred)
            if isinstance(pred, dict) and len(pred) == 1:
                key, val = next(iter(pred.items()))
                parts = val if isinstance(val, list) else [val]
                if key == "not":
                    return not true_on(val, day, done)
                if key == "all":
                    return all(true_on(p, day, done) for p in parts)
                if key == "any":
                    return any(true_on(p, day, done) for p in parts)
                return True
            atom, _ = parse_atom(pred, self.table)
            if not atom:
                return True
            if atom["name"] == "const":
                return bool(atom["value"])
            if atom["name"] == "date":
                d = derive.day(atom["value"])
                return {">=": day >= d, ">": day > d, "<=": day <= d, "<": day < d,
                        "==": day == d, "!=": day != d}.get(atom["op"], True)
            if atom["name"] in ("focus_completed", "focus_done"):
                return atom["arg"] in done
            if atom["name"] == "divisions" and atom["op"] in (">=", ">") and atom["arg"]:
                need = int(atom["value"]) + (1 if atom["op"] == ">" else 0)
                return day >= divisions_day(atom["arg"], need)
            return True

        for k, pred in fw.items():
            if k not in listed or pred is None:
                continue
            out[k] = (lambda pred: lambda day, done: not true_on(pred, day, done))(pred)
        return out

    def focus_hold_days(self, listed):
        """The days on which a focus_when predicate can change (its date atoms, a day after a `<=` bound), so
        the walk tries a waiting slot again then."""
        fw = self.plan.get("focus_when") if isinstance(self.plan.get("focus_when"), dict) else {}
        out = set()

        def walk(pred):
            if isinstance(pred, list):
                for p in pred:
                    walk(p)
            elif isinstance(pred, dict):
                for v in pred.values():
                    walk(v)
            else:
                atom, _ = parse_atom(pred, self.table)
                if atom and atom["name"] == "date" and derive.day(atom["value"]) is not None:
                    d = derive.day(atom["value"])
                    out.add(d + (1 if atom["op"] in (">", "<=") else 0))

        for k, pred in fw.items():
            if k in listed and pred is not None:
                walk(pred)
        return out

    def focus_slot(self, path, fallback, tree, fmeta, days_per):
        """focus.available, focus.idle, focus.unconfirmed: the focus slot walked through the plan's own
        conditions (plan_gates.focus_schedule)."""
        if not self.tag or not tree:
            return
        start = derive.day(self.start)
        ends = [d for d, _ in self.horizon()]
        horizon = max(ends) if ends else start + 365
        war_start, war_end, enemies = self.war_window()
        flags = self.world.start_global_flags() | {f["v"] for f in self.world.country(self.tag)["flags"] if f.get("v")}
        dlcs = self.ctx.dlcs if self.ctx else ()
        own = set(derive.tag_states(self.game, self.ctx, self.tag, self.start))

        declared = self.declared_wars() if war_start is None else []

        def facts_at(day, done):
            if war_start is None and declared and day >= declared[0][0]:
                # a plan that starts at peace is at war from its first dated declaration, with the targets
                # declared by then and their guarantors (no war end: peace is not in the plan)
                foes = set().union(*(t for d, t in declared if d <= day))
                return plan_gates.Facts(self.tag, dlcs, derive.fmt(derive.date_of(day)), True, tuple(sorted(foes)),
                                        done, set(), own)
            if war_start is not None:
                war = war_end is None or day < war_end
                # what the history sets at the start is taken to last while the starting war lasts
                held = flags if war else set()
            else:
                # a country at peace at the start can be drawn into a war the plan does not date
                war, held = None, (flags if day == start else set())
            return plan_gates.Facts(self.tag, dlcs, derive.fmt(derive.date_of(day)), war,
                                    enemies if war else (), done, held, own)

        self._gate_facts = facts_at  # politics.available reads advisor and law gates the same way
        changes = sorted({d for d in (war_start, war_end) if d is not None} | {d for d, _ in declared})
        sched = plan_gates.focus_schedule(path, fallback, tree, fmeta, days_per, start, horizon, facts_at,
                                          self.meta.get("completed_focuses", []), changes)
        # focus_when: the army forecast that dates a hold reads the focus timeline (factories from focuses), so
        # the slot is walked once without holds, the holds are dated on that timeline, and the slot walked again
        self._focus_done = [(int(r["end"]), r["focus"]) for r in sched["rows"]]
        holds = self.focus_holds(path + fallback)
        if holds:
            hold_days = self.focus_hold_days(path + fallback)
            sched = plan_gates.focus_schedule(path, fallback, tree, fmeta, days_per, start, horizon, facts_at,
                                              self.meta.get("completed_focuses", []),
                                              sorted(set(changes) | hold_days), holds=holds)
            fw = self.plan["focus_when"]
            self.facts["focus"]["holds"] = {k: fw[k] if isinstance(fw[k], str)
                                            else json.dumps(fw[k], ensure_ascii=False)[:200] for k in holds}
        day = lambda d: derive.fmt(derive.date_of(int(d)))  # noqa: E731
        self._focus_done = [(int(r["end"]), r["focus"]) for r in sched["rows"]]
        self.facts["focus"]["schedule"] = [dict(r, start=day(r["start"]), end=day(r["end"])) for r in sched["rows"]]
        self.facts["focus"]["idle"] = [dict(g, **{"from": day(g["from"]), "to": day(g["to"])}) for g in sched["idle"]]
        for n in sched["never"]:
            where = f"focus_{n['list']}"
            self.add("error", "focus.available", where,
                     f"{n['focus']} cannot start before the plan horizon {day(horizon)} under the plan's own "
                     f"conditions ({n['why']}): take it out or list it where its gate holds")
        for n in sched["waiting"]:
            self.add("warning", "focus.unconfirmed", f"focus_{n['list']}",
                     f"{n['focus']} waits for {' or '.join(n['on'])}, which only the game completes (by script, "
                     f"e.g. when a war is won): the plan cannot tell when, so it is no cover for the focus slot "
                     f"until then")
        for g in sched["idle"]:
            days = int(g["to"] - g["from"])
            if g["exhausted"]:
                if days > FOCUS_END_SLACK:
                    self.add("error", "focus.idle", "focus_path",
                             f"the focus lists run out on {day(g['from'])}, {days} days before the plan horizon "
                             f"{day(horizon)}: list focuses to keep the slot busy until then")
                continue
            if days <= FOCUS_IDLE_DAYS:
                continue
            at_war = war_start is not None and (war_end is None or g["from"] < war_end)
            why = "; ".join(f"{b['focus']}: {b['why']}" for b in g["blocked"][:6])
            self.add("error", "focus.idle", "focus_fallback" if fallback else "focus_path",
                     f"the focus slot is idle from {day(g['from'])} to {day(g['to'])} ({days} days"
                     f"{', while at war' if at_war else ''}): no listed focus can start then ({why}); list focuses "
                     f"whose prerequisites and `available` gate hold in that time")
        certain = {r["focus"] for r in sched["rows"] if r["gate"] is True}
        for r in sched["rows"]:
            if r["gate"] is None and not self.certain_alternative(r, path, fallback, tree, fmeta, certain):
                gate = derive.render(fmeta[r["focus"]]["available"])[:200]
                self.add("warning", "focus.unconfirmed", f"focus_{r['from']}",
                         f"from {day(r['start'])} the focus slot rests on {r['focus']}, whose gate the plan cannot "
                         f"confirm ({gate}), and no focus without a gate is listed after it: when the gate is "
                         f"closed in the game the slot idles; list one that is certainly available as a fallback")

    @staticmethod
    def certain_alternative(row, path, fallback, tree, fmeta, certain):
        """A listed focus with no `available` gate that is scheduled after `row` starts (so the slot has
        something to fall to when the uncertain gate is closed)."""
        listed = path + fallback
        later = listed[listed.index(row["focus"]) + 1:] if row["focus"] in listed else []
        return any(k in tree and not (fmeta.get(k) or {}).get("available") for k in later)

    # ------------------------------------------------------------------ construction
    def construction_item_state(self, where, e, rail, w, pstate):
        """construction.item_state: the executor reads a province_controlled trigger in the item's own state
        (`state`, else `to_state`), and sends a railway's from_state / to_state (0 when absent, which the
        railway tool refuses as invalid arguments and the executor then gives the item up)."""
        sid = e.get("state", e.get("to_state"))
        if w[0] == "province":
            if not isinstance(sid, int):
                self.add("error", "construction.item_state", where,
                         f"trigger province_controlled:{w[1]} but the item has no state or to_state: the executor "
                         f"looks the province up in that state, so the item never comes due")
            elif pstate.get(w[1]) is not None and pstate.get(w[1]) != sid:
                self.add("error", "construction.item_state", where,
                         f"trigger province {w[1]} lies in state {pstate.get(w[1])}, not in the item's state {sid}: the "
                         f"executor looks for it there and the item never comes due")
        if rail:
            missing = [k for k in ("from_state", "to_state") if not isinstance(e.get(k), int)
                       and not isinstance(e.get("state"), int)]
            if missing:
                path = _ints(e.get("path") or [])
                hint = ""
                if path:
                    hint = (f" (path {path[0]} is in state {pstate.get(path[0])}, {path[-1]} in state "
                            f"{pstate.get(path[-1])})")
                self.add("error", "construction.item_state", where,
                         f"railway item without {' and '.join(missing)}: the executor sends 0 for it, the railway tool "
                         f"refuses that and the item is given up; give both end states{hint}")

    def construction_idle(self):
        """construction.idle: the executor `construction` list (built while civilian factories are idle) names states
        and construction_fallback_any_own_state is not true. When those states are full the factories stand idle for
        the rest of the run (Germany 1939: 48 of about 80 civilian factories idle by August)."""
        items = [e for e in self.list_of("construction") if isinstance(e.get("states"), list) and e["states"]]
        if not items or self.plan.get("construction_fallback_any_own_state") is True:
            return
        states = sorted({s for e in items for s in e["states"] if isinstance(s, int)})
        self.add("warning", "construction.idle", "construction",
                 f"construction builds only in states {', '.join(map(str, states))} and "
                 "construction_fallback_any_own_state is not true: once they are full, civilian factories stand idle; "
                 "set it, or list enough states for every factory the plan builds to the horizon")

    def politics_open_seat(self):
        """politics.open_seat: every politics_auto.order entry names its ideas. The game can disable all of them
        (another advisor of the same character holds a seat, a focus closed them), and then political power piles up
        (Germany 1937-1939: 570 PP idle while every named idea read disabled)."""
        auto = self.plan.get("politics_auto")
        if not isinstance(auto, dict) or auto.get("enabled") is False or not isinstance(auto.get("order"), list):
            return
        order = [e for e in auto["order"] if isinstance(e, dict)]
        if order and all(e.get("ideas") for e in order):
            self.add("warning", "politics.open_seat", "politics_auto.order",
                     "every entry names its ideas: when the game disables them all the power piles up; add entries "
                     "without `ideas` (a vacant seat takes the first enabled idea) for the seats worth filling, such "
                     "as the designers and the political advisors")

    def politics_known_ideas(self):
        """politics.unknown_idea (error): every idea a politics pick or a politics_auto.order entry names is a
        law or idea in common/ideas or an advisor of the tag (character id or idea_token) in common/characters.
        A name the game does not know is never offered, and the entry stands there all campaign (gr3 16 Nov 2026:
        'raeder', 'manstein', 'werner_von_fritsch_high_command' and 'ferdinand_schorner' kept four seats empty)."""
        if self.world is None or not self.tag:
            return
        advisors = set()
        for ch in self.world.characters(self.tag, "advisor"):
            for r in ch["roles"]:
                if r["role"] == "advisor":
                    advisors.add(ch["id"])
                    if r.get("idea_token"):
                        advisors.add(r["idea_token"])
        known = set(self.world.ideas()) | advisors

        def check(where, idea):
            if isinstance(idea, str) and idea and idea not in known:
                self.add("error", "politics.unknown_idea", where,
                         f"{idea!r} is neither an idea in common/ideas nor an advisor of {self.tag} in common/characters "
                         f"(advisors are named by their idea_token or character id, e.g. TAG_first_last)")

        for i, p in enumerate(self.plan.get("politics") or []):
            if isinstance(p, dict):
                check(f"politics[{i}]", p.get("idea"))
        auto = self.plan.get("politics_auto")
        if isinstance(auto, dict):
            for j, e in enumerate(auto.get("order") or []):
                for idea in (e.get("ideas") or []) if isinstance(e, dict) else []:
                    check(f"politics_auto.order[{j}]", idea)

    def construction_lists(self):
        """(label prefix, construction_plan list) for the base plan and each override."""
        out = [("construction_plan", self.list_of("construction_plan"))]
        for key in ("phases", "contingencies"):
            for j, p in enumerate(self.list_of(key)):
                ov = p.get("overrides")
                if isinstance(ov, dict) and isinstance(ov.get("construction_plan"), list):
                    out.append((f"{key}[{j}].overrides.construction_plan",
                                [x for x in ov["construction_plan"] if isinstance(x, dict)]))
        return out

    def construction(self):
        game = self.game
        kinds = derive.building_kinds(game)
        enemies = self.enemies()
        # construction risk, not adjacency: a state is barred only when an enemy side the plan fights within its
        # horizon is strong enough to take it (economy.construction_risk)
        risk = econmod.risk_states(self) if (enemies and self.tag and self.world is not None) else \
            {"enemies": {}, "states": {}}
        front = {sid: r["steps"] for sid, r in risk["states"].items() if r["risk"]}
        risk_why = {sid: r["why"] for sid, r in risk["states"].items() if r["risk"]}
        infra = derive.state_buildings(game, self.ctx, self.start)
        states = self.states()
        self.facts["front_states"] = {str(s): d for s, d in sorted(front.items())}
        self.facts["construction_risk"] = {
            "enemies": risk["enemies"],
            "border_states": {str(s): {"steps": r["steps"], "enemy": r["enemy"], "risk": r["risk"]}
                              for s, r in sorted(risk["states"].items())},
            "rule": f"barred: own states within {self.k} province steps of an enemy side at least "
                    f"{econmod.ATTACK_RISK_RATIO} x our start factories when the plan attacks it, "
                    f"{econmod.DEFEND_RISK_RATIO} x when it defends; other border states are open"}

        def infra_of(sid):
            return sum(v for b, v in infra.get(sid, {}).items() if b in kinds["infrastructure"])

        def factory_checks(where, b, sid, infra_first):
            if sid in front:
                self.add("error", "construction.front", where,
                         f"{b} in state {sid}: {front[sid]} province step(s) from land of an enemy that can take it "
                         f"({risk_why[sid]}; K={self.k}): build behind it, or in border states no such enemy "
                         f"threatens (facts.construction_risk)")
            lvl = infra_of(sid)
            if lvl <= LOW_INFRA and not infra_first:
                self.add("error", "construction.infrastructure", where,
                         f"{b} in state {sid} with infrastructure {lvl} and no infrastructure queued before it there")

        route = self.route_provinces()
        pstate = game.province_state()
        for prefix, items in self.construction_lists():
            infra_done = set()
            for i, e in enumerate(items):
                b = e.get("building")
                where = f"{prefix}[{i}] {e.get('id', e.get('order', ''))}".strip()
                sid = e.get("state", e.get("to_state"))
                when = e.get("when", "")
                w = parse_when(when) if isinstance(when, str) else ("text", when)
                if b in kinds["infrastructure"] and isinstance(sid, int):
                    infra_done.add(sid)
                if b in kinds["factory"] and isinstance(sid, int) and sid in states:
                    factory_checks(where, b, sid, sid in infra_done)
                if w[0] == "province" and route is not None and w[1] not in route:
                    self.add("error", "construction.trigger_route", where,
                             f"trigger province {w[1]} is on no vp target route")
                if prefix == "construction_plan":
                    self.construction_item_state(where, e, b in kinds["railway"] or b in ("rail_way", "railway"),
                                                 w, pstate)
                if b in kinds["railway"] and isinstance(e.get("path"), list):
                    path = _ints(e["path"])
                    nodes = self.rail_nodes()
                    if path and nodes and path[0] not in nodes:
                        near = derive.distances(game, [path[0]], NODE_STEPS)
                        alt = sorted((d, q) for q, d in near.items() if q in nodes and q != path[0])
                        self.add("error", "construction.railway_node", where,
                                 f"railway start {path[0]} (state {pstate.get(path[0])}) is no supply hub, port or "
                                 f"capital, nor a hub or port the plan builds: a railway runs from a node, so the "
                                 f"executor would start it elsewhere"
                                 + (f"; the nearest node is {alt[0][1]} (state {pstate.get(alt[0][1])}, "
                                    f"{alt[0][0]} step(s))" if alt else f"; no node within {NODE_STEPS} steps"))
                    adj = self.adjacency(straits=False)
                    for a, c in zip(path, path[1:]):
                        if adj and c not in adj.get(a, ()):
                            self.add("error", "construction.railway", where, f"path provinces {a} and {c} do not touch")
                    if w[0] != "text":
                        ctl = self.control_at(when)
                        miss = [p for p in path if p not in ctl]
                        if miss:
                            self.add("error", "construction.railway", where,
                                     f"path provinces {', '.join(f'{p} (state {pstate.get(p)})' for p in miss)} are not "
                                     f"controlled when '{when}' fires (start control plus the vp targets taken by then)")
                if b in kinds["supply"] and isinstance(sid, int) and w[0] != "text":
                    ctl = self.control_at(when)
                    prov = e.get("province")
                    held = [p for p in states.get(sid, {}).get("provinces", []) if p not in ctl]
                    if isinstance(prov, int) and prov not in ctl:
                        self.add("error", "construction.hub", where,
                                 f"hub province {prov} is not controlled when '{when}' fires")
                    elif held:
                        self.add("error", "construction.hub", where,
                                 f"state {sid} still has provinces held by others when '{when}' fires "
                                 f"({', '.join(map(str, held[:6]))}); the game refuses the hub until the state is clear")
        # legacy `construction` lists (filler by state)
        planned_infra = {e.get("state") for _, items in self.construction_lists() for e in items
                         if e.get("building") in kinds["infrastructure"]}
        legacy_infra = set()
        by_name = {}
        for sid, s in states.items():
            for n in s["names"]:
                by_name.setdefault(n, set()).add(sid)
        for i, e in enumerate(self.list_of("construction")):
            b = e.get("building")
            ids = []
            for s in e.get("states") or []:
                if isinstance(s, int) or (isinstance(s, str) and s.isdigit()):
                    ids.append(int(s))
                elif isinstance(s, str) and len(by_name.get(s, ())) == 1:
                    ids.append(next(iter(by_name[s])))
            for sid in ids:
                if b in kinds["infrastructure"]:
                    legacy_infra.add(sid)
                elif b in kinds["factory"] and sid in states:
                    factory_checks(f"construction[{i}]", b, sid, sid in legacy_infra or sid in planned_infra)

    def landing_heads(self):
        """Provinces a planned landing puts troops on: each invasion's target_province, or every province of its
        target_state when no province is named. A vp target path may start there."""
        out = set()
        states = self.game.states()
        for inv in self.list_of("invasions"):
            if not isinstance(inv, dict):
                continue
            tp = inv.get("target_province")
            if isinstance(tp, int) or (isinstance(tp, str) and tp.isdigit()):
                out.add(int(tp))
                continue
            ts = inv.get("target_state")
            if isinstance(ts, int) or (isinstance(ts, str) and str(ts).isdigit()):
                out.update(states.get(int(ts), {}).get("provinces", []))
        return out

    def legs(self):
        """[(target index, entry, leg province list or None, problems)] for vp_targets in order."""
        if getattr(self, "_legs", None) is not None:
            return self._legs
        adj = self.adjacency()
        ctl = set(self.start_control())
        landed = self.landing_heads()
        out = []
        for i, e in enumerate(self.targets()):
            problems = []
            path = _ints(e.get("path"))
            head = path[0] if path else e["province"]
            for a, c in zip(path + [e["province"]], (path + [e["province"]])[1:]):
                if c not in adj.get(a, ()) and a != c:
                    problems.append(f"path provinces {a} and {c} do not touch")
            anchors = [n for n in adj.get(head, ()) if n in ctl]
            leg = None
            if head in ctl or head in landed:  # own land, an earlier target, or a beach a planned landing takes
                leg = path + [e["province"]]
            elif anchors:
                graph = self.game.map_graph()
                best = None
                for a in sorted(anchors):
                    cand = [a] + path + [e["province"]]
                    try:
                        n = len(derive_crossings(graph, cand))
                    except KeyError:
                        n = 0
                    if best is None or n < best[0]:
                        best = (n, cand)
                leg = best[1]
            else:
                bfs = self.bfs_route(ctl, head, adj)
                problems.append(f"{'path start ' if path else ''}{head} is not next to own land or an earlier target"
                                + (f" ({len(bfs) - 1} steps from it: {' '.join(map(str, bfs))})" if bfs else " (unreachable by land)"))
            out.append((i, e, leg, problems))
            ctl.update(self.captures(e))
        self._legs = out
        return out

    @staticmethod
    def bfs_route(sources, dst, adj):
        prev = {s: None for s in sources}
        q = deque(sources)
        while q:
            a = q.popleft()
            if a == dst:
                path = [a]
                while prev[path[-1]] is not None:
                    path.append(prev[path[-1]])
                return list(reversed(path))
            for b in adj.get(a, ()):
                if b not in prev:
                    prev[b] = a
                    q.append(b)
        return None

    def route_provinces(self):
        """Provinces on the vp target routes (targets, paths, from, legs), or None without targets."""
        targets = self.targets()
        if not targets:
            return None
        out = set()
        for e in targets:
            out.update(self.captures(e))
            out.update(_ints(e.get("from")))
        for _, _, leg, problems in self.legs():
            if leg:
                out.update(leg)
        # a non-adjacent target's BFS route counts as its route too
        ctl = set(self.start_control())
        adj = self.adjacency()
        for e in targets:
            r = self.bfs_route(ctl, e["province"], adj)
            if r:
                out.update(r)
            ctl.update(self.captures(e))
        return out

    # ------------------------------------------------------------------ production
    def production(self):
        game, plan = self.game, self.plan
        kinds = derive.building_kinds(game)
        sb = derive.state_buildings(game, self.ctx, self.start)
        own = derive.tag_states(game, self.ctx, self.tag, self.start)
        # two pools the game never mixes: military factories build land and air equipment, dockyards build
        # naval equipment (ships and convoys)
        pools = {"military": ("military factories", kinds["military"]), "dockyards": ("dockyards", kinds["naval"])}
        have, planned = {}, {}
        for pool, (_, buildings) in pools.items():
            have[pool] = sum(v for s in own for b, v in sb.get(s, {}).items() if b in buildings)
            planned[pool] = 0
            for _, items in self.construction_lists()[:1]:
                planned[pool] += sum(1 for e in items if e.get("building") in buildings)
            for e in self.list_of("construction"):
                if e.get("building") in buildings:
                    planned[pool] += int(e.get("count", 1) or 1) * max(1, len(e.get("states") or []))
        if self.snapshot:
            have["military"] = start_snapshot.factory_total(self.snapshot, "military", have["military"])
            have["dockyards"] = start_snapshot.factory_total(self.snapshot, "naval", have["dockyards"])
        mils = have["military"]
        lines = self.list_of("production")
        start = derive.day(self.start)
        dates = sorted({start} | {derive.day(x["from"]) for x in lines if derive.day(x.get("from")) is not None})
        for d in dates:
            used = self.pool_lines(d)
            for pool, (label, _) in pools.items():
                n = sum(used[pool].values())
                cap = have[pool] if d == start else have[pool] + planned[pool]
                forecast = self.military_on(d) if pool == "military" and d != start and self.tag else None
                if forecast is not None:
                    cap = int(forecast)
                if n > cap:
                    what = ", ".join(f"{k} {v}" for k, v in sorted(used[pool].items()))
                    if forecast is not None:
                        cut = self.cut_by_priority(used[pool], n - cap)
                        self.add("error", "production.factories", "production",
                                 f"{n} {label} allocated from {derive.fmt(derive.date_of(d))} ({what}), but the "
                                 f"economy forecast gives {self.tag} {cap} {label} that day: the executor fills the "
                                 f"lines by production_priority, so {cut} stand short. Size the floors of each date "
                                 "to the forecast factories (the priority order decides what waits) or date the "
                                 "step later")
                    else:
                        extra = "" if d == start else f" plus {planned[pool]} planned"
                        self.add("error", "production.factories", "production",
                                 f"{n} {label} allocated from {derive.fmt(derive.date_of(d))} ({what}), but "
                                 f"{self.tag} has {have[pool]} {label} at the start{extra}")
        self.facts["military_factories"] = {"start": mils, "planned": planned["military"]}
        self.facts["dockyards"] = {"start": have["dockyards"], "planned": planned["dockyards"]}
        equip = game.equipment()
        unlocks = derive.equipment_unlocks(game)
        have = start_tech_set(game, self.meta)
        by_year = {}
        for e in plan.get("research_path") or []:
            if isinstance(e, dict):
                y = e.get("year") if isinstance(e.get("year"), int) else 0
                for t in e.get("techs") or []:
                    by_year.setdefault(t, y)
        prio = {t for t in plan.get("research_priority") or [] if isinstance(t, str)}
        for i, x in enumerate(lines):
            k = x.get("equipment")
            if k not in equip:
                self.add("error", "production.equipment", f"production[{i}]", f"unknown equipment {k}")
                continue
            need = unlocks.get(k)
            if not need or need & have:
                continue
            planned_t = [(by_year.get(t, 0), t) for t in need if t in by_year or t in prio]
            if not planned_t:
                self.add("error", "production.equipment", f"production[{i}]",
                         f"{k} is unlocked by {', '.join(sorted(need))}, none at the start or in the research plan")
                continue
            year = derive.as_tuple(x.get("from") or self.start)[0]
            first = min(planned_t)
            if first[0] and first[0] > year:
                self.add("warning", "production.equipment", f"production[{i}]",
                         f"{k} from {year} but its tech {first[1]} is planned for {first[0]}")
        mot = self.war.get("motorization")
        if isinstance(mot, (int, float)) and mot > 0:
            types = derive.equipment_types(game)
            if not any("motorized" in types.get(x.get("equipment"), set()) for x in lines):
                self.add("error", "production.trucks", "production",
                         f"war.motorization is {mot} but no production line builds motorized equipment (trucks)")

    # ------------------------------------------------------------------ army
    def army(self):
        game = self.game
        layout = self.list_of("army_layout")
        enemies = self.enemies()
        borders = derive.border_states(game, self.ctx, self.start, self.tag, enemies) if enemies else set()
        guarded = set(_ints(self.war.get("guard_states")))
        g = self.war.get("guards")
        if isinstance(g, dict):
            guarded.update(v for v in g.values() if isinstance(v, int))
        for e in layout:
            guarded.update(_ints(e.get("covers")))
            if e.get("role") == "guard" or e.get("task_of"):
                guarded.update(_ints(e.get("guard_states_in_order")))
                if isinstance(e.get("state"), int) and (e.get("task_of") or not e.get("guard_states_in_order")):
                    guarded.add(e["state"])
        for sid in sorted(borders - guarded):
            self.add("error", "army.guards", "army_layout",
                     f"state {sid} borders {'/'.join(enemies)} and has no guard (a guard role in army_layout, "
                     f"war.guard_states or war.guards)")
        self.facts["border_states"] = sorted(borders)
        # a hold post replaces the layout guard post of its army
        posts = {}
        for e in layout:
            if e.get("role") == "guard" and isinstance(e.get("name_hint"), str):
                home = {e["state"]} if isinstance(e.get("state"), int) else set()
                posts[e["name_hint"]] = set(_ints(e.get("guard_states_in_order"))) or home
        pstate = game.province_state()
        for i, h in enumerate(self.list_of("hold_targets")):
            post = posts.get(h.get("army"))
            held = {pstate.get(p) for p in _ints(h.get("provinces"))} - {None}
            if post and held and not held & post:
                left = sorted(post & borders)
                if left:
                    self.add("warning", "army.guards", f"hold_targets[{i}] {h.get('id')}",
                             f"{h.get('army')!r} guards state(s) {', '.join(map(str, sorted(post)))} but its hold post "
                             f"is in state(s) {', '.join(map(str, sorted(held)))}; border state(s) "
                             f"{', '.join(map(str, left))} lose that guard while the hold runs")
        # templates and counts against the start OOB
        oobs = start_oobs(game, self.meta)
        pstate = game.province_state()
        templates = set()
        per_state = defaultdict(Counter)
        for o in oobs:
            ob = oob_of(game, o, self.ctx, self.meta)
            templates |= ob["templates"]
            for d in ob["divisions"]:
                sid = division_state(d, pstate)
                if sid is not None and d["template"]:
                    per_state[sid][d["template"]] += 1
        shared = defaultdict(list)  # state -> [(where, templates, count)] of the start entries
        for i, e in enumerate(layout):
            where = f"army_layout[{i}] {e.get('name_hint', '')!r}"
            ts = [t for t in e.get("templates") or [] if isinstance(t, str)]
            count = e.get("count", 1) if isinstance(e.get("count"), int) else 1
            if e.get("role") == "strike" and count > MAX_STRIKE:
                self.add("error", "army.strike_size", where, f"strike entry of {count} divisions; keep it at {MAX_STRIKE} or fewer")
            if "when" in e or not oobs:
                continue
            for t in ts:
                if t not in templates:
                    self.add("error", "army.templates", where, f"template {t!r} is not in the start OOB {', '.join(oobs)}")
            here = per_state.get(e.get("state"), Counter())
            n = sum(here.get(t, 0) for t in ts)
            if count > n:
                self.add("error", "army.counts", where,
                         f"count {count} but only {n} division(s) of {', '.join(ts)} start in state {e.get('state')}")
            shared[e.get("state")].append((where, ts, min(count, n)))
        for sid, rows in sorted(shared.items(), key=lambda kv: str(kv[0])):
            need = sum(c for _, _, c in rows)
            got = assignable(rows, per_state.get(sid, Counter()))
            if len(rows) > 1 and got < need:
                self.add("warning", "army.counts", ", ".join(w for w, _, _ in rows),
                         f"the entries of state {sid} need {need} divisions together, but only {got} can be "
                         f"assigned from the start divisions of their templates")
        armies = self.plan.get("armies") if isinstance(self.plan.get("armies"), dict) else {}
        if isinstance(armies.get("max"), int) and armies["max"] > MAX_STRIKE:
            self.add("error", "army.strike_size", "armies.max", f"armies.max {armies['max']} is above {MAX_STRIKE}")
        self.formations(layout, armies)
        self.generals(layout, armies)

    def formations(self, layout, armies):
        """army.formations and army.marshal: command concentrated in a few formations per theatre, each under
        a general, all under one field marshal; small roles are tasks inside a formation."""
        if armies.get("concentrate") is False:
            return
        cap = armies.get("max_per_group", MAX_FORMATIONS)
        least = armies.get("min_divisions", MIN_FORMATION)
        groups = self.list_of("army_group")
        def theatre(hint):
            if len(groups) < 2:
                return "the theatre"
            for g in groups:
                if hint in (g.get("armies") or []):
                    return f"army group {g.get('id')}"
            return None
        per = defaultdict(list)
        for i, e in enumerate(layout):
            if e.get("task_of") or not isinstance(e.get("name_hint"), str):
                continue
            where = f"army_layout[{i}] {e['name_hint']!r}"
            count = e.get("count", 1) if isinstance(e.get("count"), int) else 1
            if count < least and not e.get("general"):
                self.add("warning", "army.formations", where,
                         f"{count} division(s) without a general is a task, not an army: give it task_of (the formation "
                         f"whose front covers its state) so its divisions fight under a general who gains experience")
                continue
            t = theatre(e["name_hint"])
            if t is not None:
                per[t].append(e["name_hint"])
        for t, hints in per.items():
            if isinstance(cap, int) and cap > 0 and len(hints) > cap:
                self.add("warning", "army.formations", "army_layout",
                         f"{len(hints)} formations in {t} ({', '.join(hints)}); concentrate command in at most {cap} "
                         f"(armies.max_per_group) so each general leads enough divisions to learn and none sits idle")
        formations = [h for hints in per.values() for h in hints]
        if len(formations) >= 2 and not groups:
            self.add("warning", "army.marshal", "army_group",
                     f"{len(formations)} formations ({', '.join(formations)}) and no army group: one field marshal "
                     f"over the theatre gains experience from all of them and lends them his traits")
        for i, g in enumerate(groups):
            if not g.get("marshal"):
                self.add("info", "army.marshal", f"army_group[{i}]",
                         "no marshal named: the executor takes the best free field marshal")

    def commander_uses(self, layout, armies):
        """[(where, name, post, kind)]: post general | marshal | admiral; kind command (one post per person),
        fallback (a later marshal candidate) or pool (armies.generals)."""
        uses = []
        for i, n in enumerate(armies.get("generals") or []):
            uses.append((f"armies.generals[{i}]", n, "general", "pool"))
        for i, e in enumerate(layout):
            if isinstance(e.get("general"), str):
                uses.append((f"army_layout[{i}]", e["general"], "general", "command"))
        for i, e in enumerate(self.list_of("army_group")):
            m = e.get("marshal")
            names = [m] if isinstance(m, str) else [x for x in m if isinstance(x, str)] if isinstance(m, list) else []
            for j, name in enumerate(names):
                where = f"army_group[{i}].marshal" + (f"[{j}]" if isinstance(m, list) else "")
                uses.append((where, name, "marshal", "command" if j == 0 else "fallback"))
        nv = self.plan.get("navy") if isinstance(self.plan.get("navy"), dict) else {}
        for j, f in enumerate(nv.get("fleets") or []):
            if isinstance(f, dict) and isinstance(f.get("admiral"), str):
                uses.append((f"navy.fleets[{j}].admiral", f["admiral"], "admiral", "command"))
        ad = nv.get("admirals")
        rows = list(ad.items()) if isinstance(ad, dict) else [(r.get("fleet"), r.get("admiral")) for r in ad or []
                                                              if isinstance(r, dict)] if isinstance(ad, list) else []
        for fleet, name in rows:
            uses.append((f"navy.admirals[{fleet}]", name, "admiral", "command"))
        return uses

    def start_leader(self, table):
        """The character id of the country leader on the start date when the history makes it plain: the one
        recruited character with a country_leader role of the ruling party's ideology group; else None."""
        if self.world is None or not self.tag:
            return None
        try:
            ruling = (self.world.country(self.tag).get("politics") or {}).get("ruling_party")
            ruling = ruling.get("v") if isinstance(ruling, dict) else ruling
            types = set((self.world.ideologies().get(ruling) or {}).get("types") or [])
        except Exception:
            return None
        if not types:
            return None
        found = [cid for cid, c in table.items()
                 if c["recruited"] and (c.get("visible") or {}).get("_leader_ideology") in types]
        return found[0] if len(found) == 1 else None

    def start_trigger(self, block, table):
        """A character role's visible trigger on the start date: True, False or None (cannot tell). Knows
        has_country_leader (character), has_completed_focus, has_government, ROOT/THIS scopes, AND/OR/NOT, and
        what script.trigger evaluates (tags, DLC, dates)."""
        country = self.world.country(self.tag) if self.world is not None and self.tag else {}
        done = {(f.get("v") if isinstance(f, dict) else f) for f in country.get("completed_focuses") or []}
        ruling = (country.get("politics") or {}).get("ruling_party")
        ruling = ruling.get("v") if isinstance(ruling, dict) else ruling
        leader = self.start_leader(table)

        def one(k, v):
            kl = (k or "").lower()
            if kl in ("and", "root", "this"):
                return block_of(v)
            if kl == "or":
                rs = [one(a, b) for a, b in v] if isinstance(v, list) else [None]
                return True if True in rs else (None if None in rs else False)
            if kl == "not":
                rs = [one(a, b) for a, b in v] if isinstance(v, list) else [None]
                return False if True in rs else (None if None in rs else True)
            if kl == "has_completed_focus" and isinstance(v, str):
                return v in done
            if kl == "has_government" and isinstance(v, str) and ruling:
                return v == ruling
            if kl == "has_country_leader" and isinstance(v, list):
                ch = derive.get1(v, "character")
                if isinstance(ch, str) and leader:
                    return ch == leader
                return None
            if kl == "has_country_leader_with_trait":
                return None
            if kl == "has_character_flag" and isinstance(v, str):
                # set by events in play (Balcho Safo's safo_active_flag); at the start only what history sets
                return v in history_flags()
            return derive.trigger([(k, v)], self.ctx) if self.ctx else None

        def history_flags():
            if not hasattr(self, "_history_flags"):
                flags = set()
                try:
                    for f in self.game.files("history/countries"):
                        with open(f, encoding="utf-8-sig", errors="replace") as fh:
                            flags.update(re.findall(r"set_character_flag\s*=\s*([A-Za-z0-9_.]+)", fh.read()))
                except Exception:
                    pass
                self._history_flags = flags
            return self._history_flags

        def block_of(items):
            if not isinstance(items, list):
                return None
            rs = [one(a, b) for a, b in items]
            return False if False in rs else (None if None in rs else True)

        try:
            return block_of(block)
        except Exception:
            return None

    def generals(self, layout, armies):
        table = derive.commanders(self.game, self.tag, self.ctx, self.start, self.meta.get("history_file"))
        commands = defaultdict(list)
        pool = Counter()
        for where, name, post, kind in self.commander_uses(layout, armies):
            if not isinstance(name, str):
                continue
            cid = match_or_none(name, table)
            if cid is None:
                self.add("error", "army.generals", where, f"{name!r} is not a commander of {self.tag} in common/characters")
                continue
            c = table[cid]
            if not c["recruited"]:
                self.add("warning", "army.generals", where, f"{name!r} ({cid}) is not recruited by the history at the start")
            if post == "marshal" and "field_marshal" not in c["roles"]:
                if "corps_commander" in c["roles"]:
                    self.add("info", "army.generals", where,
                             f"{name!r} ({cid}) is a general, not a field marshal: hoi4_army_commander promotes him "
                             f"(command power; the executor waits 7 game days while it is short)")
                else:
                    self.add("error", "army.generals", where, f"{name!r} ({cid}) has no field_marshal or "
                                                              f"corps_commander role")
            role = {"marshal": "field_marshal", "general": "corps_commander"}.get(post)
            if role in c["roles"] and role in c.get("visible", {}):
                vis = c["visible"][role]
                if self.start_trigger(vis, table) is False:
                    # a pool name is only skipped while hidden; a command or fallback goes unfilled
                    self.add("info" if kind == "pool" else "warning", "army.generals", where,
                             f"{name!r} ({cid}) is a {role} only while his role's visible trigger holds: "
                             f"{derive.render(vis)[:200]}; before that hoi4_army_commander does not know him (Ethiopia "
                             "1936: no marshal all war); name a commander shown from the start")
            if post == "admiral" and "navy_leader" not in c["roles"]:
                self.add("error", "army.generals", where, f"{name!r} ({cid}) has no navy_leader role")
            if kind == "command":
                commands[(cid, post == "admiral")].append(where)
            elif kind == "pool":
                pool[cid] += 1
        for (cid, navy), wheres in commands.items():
            if len(wheres) > 1:
                what = "more than one fleet" if navy else "more than one army"
                self.add("error", "army.generals", ", ".join(wheres), f"{table[cid]['display']} commands {what}")
        for cid, n in pool.items():
            if n > 1:
                self.add("error", "army.generals", "armies.generals", f"{table[cid]['display']} is listed {n} times")

    # ------------------------------------------------------------------ conquest and goal
    def goal_states(self):
        """{state: kind} the goal must control (goal predicates, then the deprecated
        surrender_goal.must_control_state_at_end and win_condition.decision)."""
        out = {}
        for p in self.goal.get("predicates") or []:
            for a in _atoms(p):
                m = _PRED_STATE.match(a)
                if not m:
                    continue
                if m.group(4):
                    out[int(m.group(5))] = "full" if m.group(4) == "state_fully_controlled" else "control"
                elif m.group(3) == self.tag:
                    out[int(m.group(2))] = {"state_controller": "full", "owner": "owner"}.get(m.group(1), "control")
        sg = self.plan.get("surrender_goal")
        if isinstance(sg, dict) and isinstance(sg.get("must_control_state_at_end"), int):
            out.setdefault(sg["must_control_state_at_end"], "control")
        wc = self.plan.get("win_condition")
        if isinstance(wc, dict) and isinstance(wc.get("decision"), str):
            body = derive.decision_index(self.game).get(wc["decision"])
            if body is not None:
                for sid, key in derive.control_states(dict((k, v) for k, v in body if k).get("available")).items():
                    out.setdefault(sid, "full" if key == "has_full_control_of_state" else "control")
        return out

    def capitulation_targets(self):
        out = set()
        for p in self.goal.get("predicates") or []:
            for a in _atoms(p):
                m = _PRED_TAG.match(a)
                if m and m.group(1) == "capitulated":
                    out.add(m.group(2))
        if not out and isinstance(self.plan.get("surrender_goal"), dict):
            out.update(self.war.get("enemies") or [])
        return sorted(out)

    def conquest(self):
        game = self.game
        targets = self.targets()
        facts = game.state_facts(self.ctx, self.start)
        vps = {p: v for r in facts.values() for p, v in r["vps"].items()}
        owners = {sid: r["owner"] for sid, r in facts.items()}
        pstate = game.province_state()
        surr = {}
        for enemy in self.capitulation_targets():
            s = derive.surrender(game, enemy, self.ctx, self.start)
            surr[enemy] = s
            taken = set()
            for e in targets:
                taken.update(self.captures(e))
            got = sum(vps.get(p, 0) for p in taken if owners.get(pstate.get(p)) == enemy)
            s["planned_vp"] = got
            if got < s["vp_needed"]:
                mods = ", ".join(f"{n} {v:+g}" for n, v in s["modifiers"]) or "no starting modifier"
                ws, low = s["war_support"], ""
                if ws["at_zero"]["vp_needed"] < s["vp_needed"]:
                    low = (f"; low war support lowers it (to {ws['at_start']['vp_needed']} at the start value "
                           f"{ws['start'] * 100:g}%, {ws['at_zero']['vp_needed']} at 0%), but war support can rise "
                           f"to {ws['split'] * 100:g}% during the war, so the plan must reach {s['vp_needed']}")
                self.add("error", "conquest.threshold", "vp_targets",
                         f"targets hold {got:g} of {enemy}'s {s['total_vp']:g} VP; capitulation needs {s['vp_needed']} "
                         f"(limit {s['limit']:g}: base {s['base']:g}, {mods}){low}")
        # vp_share:TAG <= x in the goal: the targets take at least 1 - x of TAG's own victory points
        shares = {}
        for pr in self.goal.get("predicates") or []:
            for a in _atoms(pr):
                m = re.match(r"^vp_share:([A-Z][A-Z0-9]{2})\s*<=?\s*([0-9.]+)$", str(a).replace(" ", ""))
                if m and m.group(1) != self.tag:
                    x = float(m.group(2))
                    x = x / 100.0 if x > 1 else x
                    shares[m.group(1)] = min(shares.get(m.group(1), 1.0), x)
        if shares:
            taken = set()
            for e in targets:
                taken.update(self.captures(e))
            for enemy, x in sorted(shares.items()):
                total = sum(v for p, v in vps.items() if owners.get(pstate.get(p)) == enemy)
                got = sum(vps.get(p, 0) for p in taken if owners.get(pstate.get(p)) == enemy)
                need = (1.0 - x) * total
                if total and got + 1e-6 < need:
                    self.add("error", "conquest.threshold", "vp_targets",
                             f"the goal holds {enemy} to vp_share <= {x:g}: the targets must take {need:g} of its "
                             f"{total:g} victory points and hold {got:g}. Give it a dated target set (routes, the "
                             "landings that reach it, the force per front), even when a later horizon fights it")
        self.facts["surrender"] = surr
        if surr:
            # rows on another country's state count nothing towards the surrender (owner at the start)
            for i, e in enumerate(targets):
                owner = owners.get(pstate.get(e.get("province")))
                if owner and owner not in surr and vps.get(e.get("province"), 0) > 0:
                    self.add("info", "conquest.threshold", f"vp_targets[{i}] {e['province']}",
                             f"state {pstate.get(e['province'])} is {owner}'s at the start: its "
                             f"{vps[e['province']]:g} VP do not count towards {', '.join(sorted(surr))}")
        self.conquest_skipped_near(targets, vps, owners, pstate)
        must = self.goal_states()
        self.facts["goal_states"] = {str(k): v for k, v in sorted(must.items())}
        start_ctl = self.start_control()
        for sid, kind in sorted(must.items()):
            provs = game.states().get(sid, {}).get("provinces", [])
            mine = [p for p in provs if p in start_ctl]
            tp = [e for e in targets if e.get("state") == sid or e["province"] in provs]
            if not tp and len(mine) < len(provs):
                owner = owners.get(sid)
                declared = {str(d.get("target")) for d in self.list_of("diplomacy")
                            if isinstance(d, dict) and d.get("action") == "declare"}
                at_war = set(self.war.get("enemies") or []) | set(self.capitulation_targets()) | declared
                if owner in at_war:
                    self.add("error", "conquest.mandatory", "vp_targets",
                             f"the goal needs state {sid} ({kind} control) but no vp target is in it")
                else:
                    # A state of a country the plan does not fight (annexed by decision, demand or
                    # puppet): no vp target is needed, but the route must be named somewhere.
                    self.add("warning", "conquest.mandatory", "vp_targets",
                             f"the goal needs state {sid} ({kind} control) of {owner}, which the plan does not "
                             f"fight: name the decision or diplomacy item that acquires it")
            elif kind == "full":
                covered = set(mine)
                for e in targets:
                    covered.update(self.captures(e))
                left = [p for p in provs if p not in covered]
                if left:
                    self.add("warning", "conquest.mandatory", "vp_targets",
                             f"state {sid} must be fully controlled; provinces {', '.join(map(str, left))} are on no target or path")
        graph = game.map_graph()
        last_by = {}
        open_tags = self.passable_tags()
        later = self.predicate_tags()
        for i, e, leg, problems in self.legs():
            where = f"vp_targets[{i}] {e['province']}"
            for msg in problems:
                self.add("error", "conquest.adjacency", where, msg)
            neutral = defaultdict(list)
            for p in dict.fromkeys((leg or []) + self.captures(e)):
                o = owners.get(pstate.get(p))
                if open_tags is not None and o and o not in open_tags:
                    neutral[o].append(p)
            for o, ps in sorted(neutral.items()):
                self.add("warning" if o in later else "error", "conquest.neutral_land", where,
                         f"the leg crosses {o}'s land ({' '.join(map(str, ps))}), which {self.tag} neither fights "
                         f"nor is allied to at the start: no unit crosses a neutral border"
                         + (f"; a plan predicate names {o}, so the leg must wait for it" if o in later else
                            f"; route around it (facts route keeps to open land), or name {o} in war.enemies or in "
                            f"the predicate (not_exists:{o}, capitulated:{o}, at_war_with:{o}) that opens its land"))
            if leg and graph is not None:
                try:
                    n = len(derive_crossings(graph, leg))
                except KeyError:
                    n = 0
                if n > MAX_RIVERS:
                    self.add("warning", "conquest.rivers", where, f"{n} river crossings on the leg {' '.join(map(str, leg))}")
            army = e.get("army", "")
            d = derive.day(e.get("by")) if e.get("by") else None
            if d is not None:
                if army in last_by and d < last_by[army][0]:
                    self.add("warning", "conquest.by_order", where,
                             f"by {e['by']} is before the previous target of {army or 'any army'} ({last_by[army][1]})")
                last_by[army] = (d, e["by"])

    # ------------------------------------------------------------------ capitulation aim, levers, vp selection
    def vp_supply(self, prov):
        """Estimated supply flow at a province from the best node held at the start or planned (as
        supply.axis_reach; nodes taken in the war are left out)."""
        cache = self.__dict__.setdefault("_vp_supply", {})
        if prov in cache:
            return cache[prov]
        game, graph = self.game, self.game.map_graph()
        start_ctl = set(self.start_control())
        held = {p: k for p, k in self.rail_nodes().items() if p in start_ctl or k == "planned"}
        mot = self.war.get("motorization", 0)
        mot = mot if isinstance(mot, int) else 0
        best = 9.9 if prov in held else None
        if best is None and graph is not None:
            near = derive.distances(game, [prov], REACH_STEPS)
            for _, q in sorted((d, q) for q, d in near.items() if q in held)[:REACH_SOURCES]:
                r = mapgraph.route(graph, q, prov, allowed=self.can_enter())
                if r:
                    v = derive.supply_reach(game, r["path"], "hub" if held[q] == "planned" else held[q], mot)
                    best = v if best is None else max(best, v)
        cache[prov] = best
        return best

    def mode(self):
        """"fair" or "meta", read as the FAIR checks read it (no mode, or anything but meta, is fair)."""
        for key in ("_validator", "_meta", "run_spec", "_run_spec"):
            v = self.plan.get(key)
            if isinstance(v, dict) and isinstance(v.get("mode"), str) and v["mode"].strip():
                return "meta" if v["mode"].strip().lower() == "meta" else "fair"
        return "fair"

    def can_enter(self):
        open_tags, own = self.passable_tags(), self.world.owner_of_province
        if open_tags is None:
            return None
        memo = self.__dict__.setdefault("_can_enter", {})

        def enter(p):
            try:
                return memo[p]
            except KeyError:
                o = own(p)
                memo[p] = ok = o is None or o in open_tags
                return ok
        return enter

    def vp_options(self, ctl, enemy, vps, owners, pstate):
        """{province: option} for each VP province `enemy` owns at the start and `ctl` does not hold: the
        cheapest route from ctl (mapgraph step cost: terrain, infrastructure, rivers), the enemy VP taken on
        it, and cost = route cost + VP_GARRISON_COST x the enemy's start divisions in the target state (META
        only: per-division positions are private in FAIR) + VP_SUPPLY_COST x the estimated supply short of
        REACH_OK there."""
        graph = self.game.map_graph()
        if graph is None:
            return {}
        adj = self.adjacency()
        front = [p for p in ctl if any(n not in ctl for n in adj.get(p, ()))]
        dist, prev = mapgraph.costs_from(graph, front, allowed=self.can_enter())
        garrison = self.__dict__.get("_garrison", {}).get(enemy)
        if garrison is None:
            garrison = Counter()
            if self.mode() == "meta":
                garrison = Counter(d.get("state") for d in self.world.oob(enemy).get("divisions") or [])
            self.__dict__.setdefault("_garrison", {})[enemy] = garrison
        out = {}
        for prov, v in vps.items():
            if v <= 0 or prov in ctl or owners.get(pstate.get(prov)) != enemy or prov not in dist:
                continue
            path = [prov]
            while path[-1] in prev:
                path.append(prev[path[-1]])
            path.reverse()
            taken = [p for p in path if p not in ctl]
            got = sum(vps.get(p, 0) for p in taken if owners.get(pstate.get(p)) == enemy)
            sup = self.vp_supply(prov)
            g = garrison.get(pstate.get(prov), 0)
            short = max(0.0, REACH_OK - sup) if sup is not None else REACH_OK
            cost = dist[prov] + VP_GARRISON_COST * g + VP_SUPPLY_COST * short
            out[prov] = {"province": prov, "state": pstate.get(prov), "vp": got, "own_vp": v,
                         "route_cost": round(dist[prov], 2), "steps": len(taken),
                         "rivers": len(mapgraph.path_crossings(graph, path)), "garrison": g,
                         "supply": None if sup is None else round(sup, 2), "cost": round(cost, 2),
                         "value": round(got / max(cost, 0.5), 3), "path": taken}
        return out

    def capitulation_levers(self, enemy, surr, cap, last_day):
        """The catalogue of ways to lower `enemy`'s surrender threshold the game files give, with cost, the
        earliest date each pays and its effect in VP; then each checked against goal.capitulation.levers."""
        game = self.game
        start_day = derive.day(self.start)
        ws = surr["war_support"]
        rows = []
        if ws.get("full_malus"):
            rows.append({"lever": "war_support", "kind": "war_support", "pays_off": ws["at_zero"]["vp_needed"] < surr["vp_needed"],
                         "means": ["casualties", "strategic_bombing", "propaganda"],
                         "effect": f"{surr['vp_needed']} VP at {ws['split'] * 100:g}% war support or more, "
                                   f"{ws['at_start']['vp_needed']} at the start value {ws['start'] * 100:g}%, "
                                   f"{ws['at_zero']['vp_needed']} at 0%",
                         "effect_vp": surr["vp_needed"] - ws["at_zero"]["vp_needed"]})
        ag = self.world.agency(self.tag) if self.tag else {}
        dfn = {k: (v or {}).get("v") for k, v in (ag.get("defines") or {}).items()}
        gain = dfn.get("OPERATIVE_BASE_INTEL_NETWORK_GAIN") or 0.4
        for op in (ag.get("operations") or []) if ag.get("dlc_la_resistance", True) else []:
            if not op.get("collaboration"):
                continue
            t = 0 if ag.get("agency_at_start") else (dfn.get("AGENCY_CREATION_DAYS") or 30)
            t += dfn.get("AGENCY_OPERATIVE_RECRUITMENT_TIME") or 30
            network = math.ceil((op.get("network_strength") or 0) / gain)
            ready = start_day + t + network + (op.get("days") or 0)
            runs = 0 if ready > last_day else 1 + int((last_day - ready) // max(1, op.get("days") or 1))
            collab = min(1.0, runs * op["collaboration"])
            wsv = (cap or {}).get("war_support")
            def need(c):
                r = derive.surrender(game, enemy, self.ctx, self.start, war_support=wsv, collaboration=c)
                return r["war_support"]["at"]["vp_needed"] if wsv is not None else r["vp_needed"]
            eff = need(0) - need(collab)
            rows.append({"lever": op["id"], "kind": "operation", "pays_off": runs > 0 and eff >= 1,
                         "earliest_ready": derive.fmt(derive.date_of(ready)),
                         "runs_by_last_target": runs, "collaboration": round(collab, 3), "effect_vp": eff,
                         "timeline_days": {"agency": 0 if ag.get("agency_at_start") else dfn.get("AGENCY_CREATION_DAYS") or 30,
                                           "recruit": dfn.get("AGENCY_OPERATIVE_RECRUITMENT_TIME") or 30,
                                           "network": network, "operation": op.get("days")},
                         "cost": {"operatives": op.get("operatives"), "network_strength": op.get("network_strength"),
                                  "equipment": op.get("equipment")},
                         "tool_gap": LEVER_TOOL_GAPS.get("operation")})
        if cap is None:
            return rows
        plan_levers = {}
        for i, e in enumerate(cap.get("levers") or []):
            if isinstance(e, dict) and isinstance(e.get("lever"), str):
                plan_levers[e["lever"]] = (i, e)
        for r in rows:
            names = [r["lever"], r["lever"].replace("operation_", "", 1)]
            hit = next((plan_levers[n] for n in names if n in plan_levers), None)
            if hit is None:
                self.add("error", "conquest.levers", "goal.capitulation.levers",
                         f"{r['lever']} lowers {enemy}'s threshold by up to {r['effect_vp']} VP"
                         + (f" (earliest {r['earliest_ready']}, {r['runs_by_last_target']} run(s) before the last "
                            f"target)" if r["kind"] == "operation" else f" ({r['effect']})")
                         + ": list it with use, start, cost and effect, or use false with why")
                continue
            i, e = hit
            where = f"goal.capitulation.levers[{i}] {r['lever']}"
            if not e.get("use"):
                if r["pays_off"] and not e.get("why"):
                    self.add("error", "conquest.levers", where,
                             f"pays {r['effect_vp']} VP within the run but is not used and gives no why")
                continue
            missing = [k for k in ("start", "cost", "effect_vp") if e.get(k) in (None, "")]
            if missing:
                self.add("error", "conquest.levers", where, f"a used lever needs {', '.join(missing)}")
            if r.get("tool_gap"):
                if not e.get("tool_gap"):
                    self.add("error", "conquest.levers", where,
                             f"no tool carries it yet ({r['tool_gap']}): set tool_gap and report it in RUN/tool-gaps.md")
                else:
                    self.add("warning", "conquest.tool_gap", where, f"the plan needs it but {r['tool_gap']}")
            if r["kind"] == "operation":
                rd = derive.day(e.get("ready_by")) if e.get("ready_by") else None
                if rd is not None and rd < derive.day(r["earliest_ready"]):
                    self.add("warning", "conquest.levers", where,
                             f"ready_by {e['ready_by']} is before the earliest the agency timeline allows "
                             f"({r['earliest_ready']}: {r['timeline_days']})")
                intel = self.plan.get("intelligence") if isinstance(self.plan.get("intelligence"), dict) else {}
                ops = intel.get("operatives")
                n_ops = ops if isinstance(ops, int) else len(ops or [])
                st_owner = {sid: r["owner"] for sid, r in game.state_facts(self.ctx, self.start).items()}
                nets = [o for o in (ops if isinstance(ops, list) else []) if isinstance(o, dict)
                        and o.get("mission") in ("build_intel_network", "quiet_intel_network")
                        and enemy in (o.get("target"), o.get("country"), st_owner.get(o.get("state_id")))]
                nets += [n for n in intel.get("networks") or [] if isinstance(n, dict)
                         and enemy in (n.get("target"), st_owner.get(n.get("state_id")))]
                if not (intel.get("agency") or ag.get("agency_at_start")) or n_ops < (r["cost"]["operatives"] or 0) or not nets:
                    self.add("error", "conquest.levers", where,
                             f"needs intelligence.agency, {r['cost']['operatives']:g} operatives and a network on {enemy} "
                             f"(intelligence.networks, or build_intel_network on a state it holds) in the plan's "
                             f"intelligence key")
                runs = [o for o in intel.get("operations") or [] if isinstance(o, dict)
                        and o.get("operation") in names and o.get("target") == enemy]
                if not r.get("tool_gap") and not runs:
                    self.add("error", "conquest.levers", where,
                             f"no intelligence.operations entry runs {r['lever']} on {enemy}: the executor starts "
                             f"operations only from that key")
        return rows

    def capitulation_plan(self):
        """conquest.vp_selection: the aim (goal.capitulation), the running totals and the cheapest set."""
        surr_all = self.facts.get("surrender") or {}
        if not surr_all:
            return
        cap = self.goal.get("capitulation") if isinstance(self.goal.get("capitulation"), dict) else None
        enemy = (cap or {}).get("enemy") if (cap or {}).get("enemy") in surr_all else sorted(surr_all)[0]
        surr = surr_all[enemy]
        game = self.game
        facts = game.state_facts(self.ctx, self.start)
        vps = {p: v for r in facts.values() for p, v in r["vps"].items()}
        owners = {sid: r["owner"] for sid, r in facts.items()}
        pstate = game.province_state()
        start = set(self.start_control())
        targets = self.targets()
        main = [e for e in targets if not e.get("reserve")]
        days = [derive.day(e["by"]) for e in main if e.get("by") and derive.day(e["by"]) is not None]
        last_day = max(days) if days else max((d for d, _ in self.horizon()), default=derive.day(self.start) + 365)
        levers = self.capitulation_levers(enemy, surr, cap, last_day)
        ws = (cap or {}).get("war_support")
        collab = (cap or {}).get("collaboration") or 0
        est = derive.surrender(game, enemy, self.ctx, self.start, war_support=ws, collaboration=collab)
        floor_need = est["war_support"]["at"]["vp_needed"] if ws is not None else est["vp_needed"]
        aim = (cap or {}).get("vp_needed") if isinstance((cap or {}).get("vp_needed"), int) else surr["vp_needed"]
        ev = lambda p: vps.get(p, 0) if owners.get(pstate.get(p)) == enemy else 0  # noqa: E731
        if cap is None:
            self.add("error", "conquest.vp_selection", "goal.capitulation",
                     f"the goal capitulates {enemy} but the plan states no aim: set goal.capitulation {{enemy, vp_needed, "
                     f"war_support, collaboration, levers}} (facts.capitulation_levers lists the levers, "
                     f"facts.vp_selection.reference the cheapest set) and running_vp on each vp target")
        else:
            if aim < floor_need:
                self.add("error", "conquest.vp_selection", "goal.capitulation.vp_needed",
                         f"aims at {aim} VP but at war support {ws if ws is not None else 'unlowered'} and collaboration "
                         f"{collab:g} {enemy} asks {floor_need} of {surr['total_vp']:g}")
            used = {e.get("lever", "").replace("operation_", "", 1) for e in cap.get("levers") or []
                    if isinstance(e, dict) and e.get("use")}
            if ws is not None and ws < surr["war_support"]["split"] and "war_support" not in used:
                self.add("error", "conquest.vp_selection", "goal.capitulation.war_support",
                         f"assumes {enemy} war support {ws:g} (under {surr['war_support']['split']:g}, where the "
                         f"threshold drops) with no used war_support lever saying what holds it there")
            if collab and not any(u for u in used if "collaboration" in u):
                self.add("error", "conquest.vp_selection", "goal.capitulation.collaboration",
                         f"assumes collaboration {collab:g} with no used collaboration lever")
        # running totals, main total, what each main target alone adds
        counted, run, rows = set(start), 0, []
        for i, e in enumerate(targets):
            add = [p for p in dict.fromkeys(self.captures(e)) if p not in counted]
            counted.update(add)
            run += sum(ev(p) for p in add)
            rows.append({"province": e["province"], "name": e.get("name"), "vp": sum(ev(p) for p in add),
                         "running_vp": run, "reserve": bool(e.get("reserve"))})
            if cap is not None and e.get("running_vp") != run:
                self.add("error", "conquest.vp_selection", f"vp_targets[{i}] {e['province']}",
                         f"running_vp {e.get('running_vp')} but {enemy} VP held after this target is {run} "
                         f"(of the {aim} the plan aims at)")
        main_caps = {}
        for e in main:
            for p in self.captures(e):
                main_caps.setdefault(p, []).append(e["province"])
        main_total = sum(ev(p) for p in main_caps if p not in start)
        if cap is not None and main_total < aim:
            self.add("error", "conquest.vp_selection", "vp_targets",
                     f"the main targets (reserve false) hold {main_total} of the {aim} VP the plan aims at")
        must = set(self.goal_states())
        legs = {e["province"]: set(leg or []) | set(self.captures(e)) for _, e, leg, _ in self.legs()}
        ctl = set(start)
        for k, e in enumerate(main):
            later = main[k + 1:]
            pocket = str(e.get("closes_pocket") or "").strip()
            anchor = (pstate.get(e["province"]) in must or bool(pocket)
                      or any(e["province"] in legs.get(u["province"], ()) for u in later))
            own = sum(ev(p) for p in dict.fromkeys(self.captures(e)) if p not in start
                      and set(main_caps.get(p, ())) == {e["province"]})
            where = f"vp_targets {e['province']}" + (f" ({e['name']})" if e.get("name") else "")
            if cap is not None and not anchor and own and main_total - own >= aim:
                self.add("error", "conquest.vp_selection", where,
                         f"not needed: the other main targets hold {main_total - own} of the {aim} aimed at; drop it "
                         f"or mark it reserve")
            if e["province"] not in ctl:
                opts = self.vp_options(ctl, enemy, vps, owners, pstate)
                me = opts.get(e["province"])
                if me and not anchor and cap is not None:
                    skipped = [o for p, o in opts.items() if p not in main_caps and o["vp"] >= me["vp"]
                               and o["cost"] <= VP_DOMINANCE * me["cost"]]
                    if skipped:
                        o = min(skipped, key=lambda o: o["cost"])
                        self.add("error", "conquest.vp_selection", where,
                                 f"{me['vp']} VP at cost {me['cost']:g}, while {o['province']} (state {o['state']}, "
                                 f"{o['vp']} VP at cost {o['cost']:g}) is skipped: take the cheaper one")
                    army = e.get("army", "")
                    first = [opts[u["province"]] for u in later if u.get("army", "") == army
                             and u["province"] in opts and e["province"] not in legs.get(u["province"], ())
                             and opts[u["province"]]["vp"] >= me["vp"] and opts[u["province"]]["cost"] <= VP_DOMINANCE * me["cost"]]
                    if first:
                        o = min(first, key=lambda o: o["cost"])
                        self.add("error", "conquest.vp_selection", where,
                                 f"order: {o['province']} later in the list holds {o['vp']} VP at cost {o['cost']:g} "
                                 f"from here, against {me['vp']} at {me['cost']:g} for this one: take it first")
                if me and pocket and cap is not None:
                    # a pocket's value (the armies cut off) is not in the price, which counts route and supply
                    self.add("info", "conquest.vp_selection", where,
                             f"{me['vp']} VP at cost {me['cost']:g}, kept for the pocket it closes ({pocket}): the "
                             f"price counts the route and supply, not the armies a closed pocket destroys")
                if me:
                    rows[targets.index(e)].update({"cost": me["cost"], "value": me["value"]})
            ctl.update(self.captures(e))
        # the reference: greedy by value for difficulty from the start until the aim is reached
        ref, ctl, total = [], set(start), 0
        while total < aim and len(ref) < 60:
            opts = self.vp_options(ctl, enemy, vps, owners, pstate)
            if not opts:
                break
            o = max(opts.values(), key=lambda o: (o["value"], -o["cost"], -o["province"]))
            total += o["vp"]
            ref.append({k: o[k] for k in ("province", "state", "vp", "cost", "value", "route_cost", "rivers", "garrison",
                                          "supply", "path")} | {"running_vp": total})
            ctl.update(o["path"])
        self.facts["vp_selection"] = {
            "enemy": enemy, "aim": aim, "vp_needed_base": surr["vp_needed"], "total_vp": surr["total_vp"],
            "aim_rests_on": {"war_support": ws, "collaboration": collab, "vp_needed": floor_need},
            "main_total": main_total, "plan": rows, "reference": ref, "reference_total": total,
            "method": "cost = route cost (terrain, infrastructure, rivers) + %s + %g x supply short of %g; value = VP "
                      "on the route / cost; reference = greedy by value from the start control" % (
                          "%g x enemy start divisions in the state" % VP_GARRISON_COST if self.mode() == "meta" else
                          "no garrison term (FAIR: enemy division positions are private)", VP_SUPPLY_COST, REACH_OK)}
        self.facts["capitulation_levers"] = levers

    def conquest_skipped_near(self, targets, vps, owners, pstate):
        """(warning) an enemy VP province next to own land or to a planned target is never taken,
        while the plan takes targets farther from its start front (the w-run critic finding: Gondar,
        2 VP one step from Eritrea, skipped while the threshold rested on far-western targets)."""
        enemies = set(self.capitulation_targets())
        if not enemies or not targets:
            return
        adj = self.adjacency()
        start = set(self.start_control())
        taken = set()
        for e in targets:
            taken.update(self.captures(e))
        near_of = {}
        for p in start | taken:
            for n in adj.get(p, ()):
                near_of.setdefault(n, p)
        dist = {}
        frontier, seen, step = list(start), set(start), 0
        while frontier and step < 40:
            step += 1
            nxt = []
            for a in frontier:
                for b in adj.get(a, ()):
                    if b not in seen:
                        seen.add(b)
                        dist[b] = step
                        nxt.append(b)
            frontier = nxt
        far = max((dist.get(e["province"], 0) for e in targets), default=0)
        for prov, vp in sorted(vps.items()):
            if vp < 1 or prov in taken or prov in start or owners.get(pstate.get(prov)) not in enemies:
                continue
            if prov in near_of and far > dist.get(prov, 0) + 1:
                self.add("warning", "conquest.skipped_near", f"province {prov}",
                         f"{vp:g} VP province {prov} (state {pstate.get(prov)}) touches {near_of[prov]} (own or a target) "
                         f"but is never targeted, while targets reach {far} steps from the start front; take it on the "
                         f"way or say why not (cost, river, mission)")

    def win(self):
        preds = self.goal.get("predicates")
        if not preds:
            old = [k for k in ("surrender_goal", "win_condition") if k in self.plan]
            self.add("error", "win.goal", "goal",
                     "no goal.predicates" + (f" (only the deprecated {', '.join(old)}, which nothing evaluates)" if old else ""))
        horizon = derive.day(self.stop) if self.stop else derive.day(self.start) + 730
        timers = [t for t in derive.scenario_timers(self.game, self.tag, self.ctx, self.start, self.meta.get("history_file"))
                  if derive.day(t["earliest"]) <= horizon]
        self.facts["timers"] = timers
        if not timers:
            return
        dl = self.goal.get("deadline")
        names = "; ".join(f"{t['mission']} {t['earliest']}..{t['latest']}" for t in timers)
        if dl:
            d = derive.day(dl)
            if not any(derive.day(t["earliest"]) - 3 <= d <= derive.day(t["latest"]) + 3 for t in timers):
                self.add("error", "win.deadline", "goal.deadline", f"deadline {dl} matches no scenario timer ({names})")
        else:
            self.add("info", "win.deadline", "goal", f"scenario timers in the plan window: {names}")

    # ------------------------------------------------------------------ events and schema
    def events(self):
        for i, e in enumerate(self.list_of("event_rules")):
            ev = self.game.event(e.get("event", ""))
            if ev is None:
                self.add("error", "events.options", f"event_rules[{i}]", f"no event {e.get('event')} in events/")
                continue
            names = [n for n in ev["options"] if n]
            for key in ("option_name", "fallback_option_name", "else_option_name"):
                if key in e and e[key] not in names:
                    self.add("error", "events.options", f"event_rules[{i}]",
                             f"{key} {e[key]} is not an option of {e['event']} ({', '.join(names)})")
        eo = self.plan.get("event_options")
        if isinstance(eo, dict):
            for eid, idx in eo.items():
                ev = self.game.event(eid)
                if ev is None:
                    self.add("error", "events.options", f"event_options.{eid}", "no such event")
                elif isinstance(idx, int) and idx >= len(ev["options"]):
                    self.add("error", "events.options", f"event_options.{eid}",
                             f"index {idx} but the event has {len(ev['options'])} options")

    def schema_rules(self):
        if self.schema is None:
            self.add("warning", "schema.keys", "", "plan.schema.json not found; schema rules skipped")
            return
        for path, msg in schema_check.validate(self.plan, self.schema):
            self.add("error", "schema.keys", path or "(plan)", msg)
        for key, spec in (self.schema.get("properties") or {}).items():
            if spec.get("x-owner") != "player" or not isinstance(self.plan.get(key), list):
                continue
            props = ((spec.get("items") or {}).get("properties") or {})
            if "call" not in props:
                continue
            items = [x for x in self.plan[key] if isinstance(x, dict)]
            missing = [j for j, x in enumerate(items) if "call" not in x]
            if missing:
                self.add("error", "schema.player_call", key,
                         f"{len(missing)} of {len(items)} player items have no call (the tool call they stand for): "
                         f"indexes {', '.join(map(str, missing))}")

        # Keys the plan sets that the executor does not act on: the plan must not read as if it did.
        unread = plan_keys.unread_in(self.plan, self.schema)
        for kind, paths in sorted(unread.items()):
            what = ("only the planning tools read them (they shape the estimates above; the executor does not "
                    "act on them)" if kind == "lint" else
                    "no executor step reads them yet: the player acts on them from the brief, or they do nothing")
            self.add("info", "schema.lint_keys", kind, f"{len(paths)} key(s) the executor does not act on: "
                     f"{', '.join(paths)}: {what}")
        t = self.list_of("vp_targets")
        if t and all(isinstance(e.get("order"), int) for e in t):
            listed = [e["order"] for e in t]
            if listed != sorted(listed):
                self.add("warning", "schema.lint_keys", "vp_targets",
                         "`order` differs from the list order: the executor takes the targets in list order, the "
                         "estimates here follow `order`; write the list in the planned order")

    # ------------------------------------------------------------------ coverage-build helpers
    @property
    def table(self):
        return predicate_table(self.schema)

    def active_lines(self, d):
        """{equipment: factories} of the production lines in force on day d (remove and replace
        entries applied in date order). With `production_floors: true` a dated add entry is the floor of its
        equipment from its date: the latest reached one replaces the earlier size (plan_manage.rs
        production_floors), it is not a second line."""
        memo = self.__dict__.setdefault("_active_lines", {})
        if d in memo:
            return dict(memo[d])
        floors = self.plan.get("production_floors") is True
        rows = self.__dict__.get("_active_rows")
        if rows is None:  # the plan does not change during a run: sort its lines by date once
            start = derive.day(self.start)
            rows = sorted(((derive.day(x.get("from")) or start, i, x) for i, x in enumerate(self.list_of("production"))),
                          key=lambda r: (r[0], r[1]))
            self._active_rows = rows
        out = {}
        for fd, _, x in rows:
            if fd > d:
                continue
            k = x.get("equipment")
            if x.get("remove"):
                out.pop(k, None)
            elif "replace" in x:
                if k in out:
                    out[x["replace"]] = out.get(x["replace"], 0) + out.pop(k)
            elif isinstance(x.get("factories"), int):
                if floors and x.get("from") is not None:
                    out[k] = x["factories"]
                else:
                    out[k] = out.get(k, 0) + x["factories"]
        memo[d] = out
        return dict(out)

    def factory_pool(self, eq):
        """Which factories build an equipment: "dockyards" for naval equipment (ships, convoys), else
        "military"."""
        return "dockyards" if derive.equipment_domain(self.game, eq) == "navy" else "military"

    def pool_lines(self, d):
        """{"military": {equipment: factories}, "dockyards": {...}} of the plan lines in force on day d."""
        out = {"military": {}, "dockyards": {}}
        for eq, n in self.active_lines(d).items():
            out[self.factory_pool(eq)][eq] = n
        return out

    def unlisted_in_time_techs(self, last_year):
        """Techs the country could research by `last_year` without an ahead-of-time penalty that the plan does
        not list: not owned at the start, start_year up to last_year, not excluded by a listed or owned
        either-or tech, outside the naval and air folders unless the plan lists a tech of that folder.
        Industry, production and construction folders first."""
        if not self.tag:
            return []
        first = derive.as_tuple(self.start)[0]
        planned = {t for e in self.plan.get("research_path") or [] if isinstance(e, dict) for t in e.get("techs") or []}
        planned |= {t for t in self.plan.get("research_priority") or [] if isinstance(t, str)}
        have = start_tech_set(self.game, self.meta)
        rows = [r for block in researchmod.calendar(self.world, self.tag, self.start, (min(first, last_year), last_year))
                for r in block["techs"]]
        # techs of earlier years the country does not have yet count too
        early = researchmod.calendar(self.world, self.tag, self.start, (1900, first - 1)) if first > 1900 else []
        rows = [r for block in early for r in block["techs"]] + rows
        known = researchmod.techs(self.world)
        fams = {folder_family(((known.get(t) or {}).get("folders") or [""])[0]) for t in planned} - {None}
        # an either-or tech whose rival is listed or owned is closed, and so is everything behind it
        closed = {r["id"] for r in rows if any(x in planned or x in have for x in r.get("xor") or [])}
        closed |= {x for t in planned | have for x in (known.get(t) or {}).get("xor") or []} - planned - have
        out = []
        for r in rows:
            tid, folder = r["id"], r.get("folder") or ""
            if tid in planned or tid in have or tid in closed:
                continue
            if closed & set(r.get("chain_any") or r.get("chain_all") or []):
                continue
            fam = folder_family(folder)
            if fam and fam not in fams:
                continue
            out.append((0 if re.search(r"industry|production|construction", folder) else 1, folder, tid))
        return [tid for _, _, tid in sorted(out)]

    def has_path(self, dotted):
        node = self.plan
        for part in dotted.split("."):
            if not isinstance(node, dict) or part not in node:
                return False
            node = node[part]
        return True

    def horizon(self):
        """[(day, label)] the plan must finish by: goal.deadline and the plan horizon. A plan horizon
        (_validator.stop_date / stop_on_date) before the plan's own last war is stale (LINT-NOISE 29 Nov: b8 and
        West kept 1939.9.1 from the build-up era and run to 1941, so rows dated 1940 read as "closed from 1940
        to the horizon 1939"): the last war's end stands in for it, the latest of the operations'
        success.capitulated_by and the diplomacy declare rows' dates."""
        out = []
        if self.goal.get("deadline") and derive.day(self.goal["deadline"]) is not None:
            out.append((derive.day(self.goal["deadline"]), "goal deadline"))
        if self.stop and derive.day(self.stop) is not None:
            stop = derive.day(self.stop)
            last = self.last_war_day()
            if last is not None and last > stop:
                out.append((last, "plan horizon (the last war's end; the stated %s is before it)" % self.stop))
            else:
                out.append((stop, "plan horizon"))
        return out

    def last_war_day(self):
        """The latest day the plan's own wars name: operations' success.capitulated_by and the date atoms of
        the diplomacy declare rows' `when`; None when it names none."""
        days = []
        for op in self.list_of("operations"):
            by = (op.get("success") or {}).get("capitulated_by") if isinstance(op.get("success"), dict) else None
            for d in (by.values() if isinstance(by, dict) else [by]):
                if derive.day(d) is not None:
                    days.append(derive.day(d))
        for row in self.list_of("diplomacy"):
            if row.get("action") == "declare":
                days += [derive.day(d) for d in predicate_dates(row.get("when"), self.table)
                         if derive.day(d) is not None]
        return max(days) if days else None

    def trigger_day(self, when):
        """Day a construction trigger fires: its date, the `by` of the vp target that takes the
        province (or the last one in the state), else the start."""
        w = parse_when(when) if isinstance(when, str) or when is None else ("text", str(when))
        start = derive.day(self.start)
        if w[0] in ("date", "date_prefix"):
            return max(start, derive.day(w[1]))
        by = [(e, derive.day(e["by"])) for e in self.targets() if e.get("by") and derive.day(e["by"]) is not None]
        if w[0] == "province":
            hit = [d for e, d in by if w[1] in self.captures(e)]
            if hit:
                return max(start, hit[0])
        elif w[0] == "state":
            hit = [d for e, d in by if e.get("state") == w[1]]
            if hit:
                return max(start, max(hit))
        return start

    def rail_nodes(self):
        """{province: kind} a railway can start from: the map's hubs and naval bases, the capital, and the
        hubs and ports the construction plans build at a province."""
        if getattr(self, "_rail_nodes", None) is not None:
            return self._rail_nodes
        kinds = derive.building_kinds(self.game)
        costs = derive.building_costs(self.game)
        out = dict(derive.railway_nodes(self.game, self.tag, self.ctx, self.start, self.meta.get("history_file")))
        for _, items in self.construction_lists():
            for e in items:
                b, prov = e.get("building"), e.get("province")
                if isinstance(prov, int) and (b in kinds["supply"] or (costs.get(b) or {}).get("port")):
                    out.setdefault(prov, "planned")
        self._rail_nodes = out
        return out

    def supply_axis_reach(self):
        """supply.axis_reach: estimated supply at each axis state's main province from the best node held by
        then (start nodes under start control, planned hubs and ports, nodes of earlier axis states)."""
        game = self.game
        graph = game.map_graph()
        nodes = self.rail_nodes()
        if graph is None or not nodes:
            return
        gstates = graph.get("states", {})
        start_ctl = set(self.start_control())
        # supply runs over land the country may enter, never across a neutral border
        open_tags, own = self.passable_tags(), self.world.owner_of_province
        can_enter = (lambda p: own(p) is None or own(p) in open_tags) if open_tags is not None else None
        wars = [("war", self.war)] + [(f"war_by_phase.{k}", p) for k, p in
                                      sorted((self.plan.get("war_by_phase") or {}).items()) if isinstance(p, dict)]
        # a phase can carry its own axes in overrides.war; those advances need supply as much as the base ones
        for i, phase in enumerate(self.plan.get("phases") or []):
            war = ((phase or {}).get("overrides") or {}).get("war") if isinstance(phase, dict) else None
            if isinstance(war, dict) and war.get("axes"):
                wars.append((f"phases[{i}].overrides.war", war))
        rows, seen = [], set()
        for label, war in wars:
            mot = war.get("motorization", self.war.get("motorization", 0))
            mot = mot if isinstance(mot, int) else 0
            for j, axis in enumerate(war.get("axes") or []):
                held = {p: k for p, k in nodes.items() if p in start_ctl or k == "planned"}
                for sid in _ints(axis):
                    st = gstates.get(sid) or {}
                    vps = st.get("victory_points") or {}
                    provs = st.get("provinces") or []
                    target = max(vps, key=lambda p: (vps[p], -p)) if vps else (provs[0] if provs else None)
                    if target is None or sid in seen:
                        continue
                    seen.add(sid)
                    best = None
                    if target in held:
                        best = (9.9, target, held[target], 0)
                    else:
                        near = derive.distances(game, [target], REACH_STEPS)
                        for d, q in sorted((d, q) for q, d in near.items() if q in held)[:REACH_SOURCES]:
                            r = mapgraph.route(graph, q, target, allowed=can_enter)
                            if not r:
                                continue
                            kind = "hub" if held[q] == "planned" else held[q]
                            v = derive.supply_reach(game, r["path"], kind, mot)
                            if best is None or v > best[0]:
                                best = (v, q, held[q], r["steps"])
                    where = f"{label}.axes[{j}] state {sid}"
                    if best is None:
                        self.add("error", "supply.axis_reach", where,
                                 f"no supply node held or planned within {REACH_STEPS} steps of province {target}: "
                                 f"armies there starve; build a port, a railway to a node or a hub first, or "
                                 f"stop the axis short")
                        rows.append({"where": where, "province": target, "reach": None})
                    else:
                        v, q, kind, steps = best
                        rows.append({"where": where, "province": target, "reach": v, "from": q, "node": kind,
                                     "steps": steps, "motorization": mot})
                        if v < REACH_OK:
                            self.add("warning", "supply.axis_reach", where,
                                     f"estimated supply flow {v:g} at province {target} from the {kind} at {q} "
                                     f"({steps} step(s), motorization {mot}); below {REACH_OK:g} the armies there "
                                     f"run short: pace the axis to the supply, add a port or railway to a node "
                                     f"nearer, or raise motorization")
                    for p in list(st.get("naval_bases") or {}) + [q for q in provs if nodes.get(q) == "hub"]:
                        held.setdefault(p, nodes.get(p, "port"))
        if rows:
            self.facts["supply_reach"] = rows

    def axis_states(self):
        out = set()
        for war in [self.war] + [p for p in (self.plan.get("war_by_phase") or {}).values() if isinstance(p, dict)]:
            for axis in war.get("axes") or []:
                out.update(_ints(axis))
        return out

    def capturable(self):
        """Provinces of the states the plan attacks (vp target states and war axes)."""
        states = self.states()
        out = set()
        for sid in {e.get("state") for e in self.targets()} | self.axis_states():
            out.update(states.get(sid, {}).get("provinces", []))
        return out

    def army_states(self):
        """States the plan keeps armies in: army_layout, armies.states, war.theatre, training
        deploy states, sea_transfer destinations."""
        out = {e["state"] for e in self.list_of("army_layout") if isinstance(e.get("state"), int)}
        armies = self.plan.get("armies") if isinstance(self.plan.get("armies"), dict) else {}
        out.update(_ints(armies.get("states")))
        out.update(_ints(self.war.get("theatre")))
        tr = self.plan.get("training")
        for line in tr if isinstance(tr, list) else [tr]:
            if isinstance(line, dict) and isinstance(line.get("deploy_state"), int):
                out.add(line["deploy_state"])
        st = self.plan.get("sea_transfer") if isinstance(self.plan.get("sea_transfer"), dict) else {}
        out.update(r["to_state"] for r in st.get("routes") or [] if isinstance(r, dict) and isinstance(r.get("to_state"), int))
        return out

    def overseas(self):
        if getattr(self, "_overseas", None) is None:
            self._overseas = derive.overseas_states(self.game, self.ctx, self.tag, self.army_states(), self.start,
                                                    self.meta.get("history_file")) or set()
        return self._overseas

    def queued(self):
        """[(where, building, state)] of construction_plan (base and overrides) and construction."""
        out = []
        for prefix, items in self.construction_lists():
            for i, e in enumerate(items):
                if isinstance(e.get("state"), int):
                    out.append((f"{prefix}[{i}]", e.get("building"), e["state"]))
        for i, e in enumerate(self.list_of("construction")):
            for s in self.state_ids(e.get("states")):
                out.extend([(f"construction[{i}]", e.get("building"), s)] * max(1, int(e.get("count", 1) or 1)))
        return out

    def state_ids(self, items):
        by_name = {}
        for sid, s in self.states().items():
            for n in s["names"]:
                by_name.setdefault(n, set()).add(sid)
        out = []
        for s in items or []:
            if isinstance(s, int) or (isinstance(s, str) and s.isdigit()):
                out.append(int(s))
            elif isinstance(s, str) and len(by_name.get(s, ())) == 1:
                out.append(next(iter(by_name[s])))
        return out

    def convoy_item(self, manage_counts=False):
        """True when a production line builds convoys (or, with manage_counts, manage.convoys_free is set)."""
        types = derive.equipment_types(self.game)
        if any("convoy" in types.get(x.get("equipment"), set()) and not x.get("remove")
               for x in self.list_of("production")):
            return True
        if manage_counts:
            m = self.plan.get("manage") if isinstance(self.plan.get("manage"), dict) else {}
            v = m.get("convoys_free")
            return v is not None and v is not False and not (isinstance(v, dict) and v.get("on") is False)
        return False

    def planned_techs(self):
        """{tech: year} planned in research_path (its year) and research_priority (0: at once)."""
        out = {}
        for e in self.list_of("research_path"):
            y = e.get("year") if isinstance(e.get("year"), int) else 0
            for t in e.get("techs") or []:
                out.setdefault(t, y)
        for t in self.plan.get("research_priority") or []:
            if isinstance(t, str):
                out.setdefault(t, 0)
        return out

    # ------------------------------------------------------------------ coverage-build rules
    def coverage(self):
        spec = ((self.schema or {}).get("properties") or {}).get("_coverage") or {}
        names = {c: s.get("description", c) for c, s in (spec.get("properties") or {}).items()}
        if not names:
            return
        cov = self.plan.get("_coverage")
        ids = list(names)
        if not isinstance(cov, dict):
            self.add("error", "coverage.checklist", "_coverage",
                     f"no _coverage object: map each checklist id {ids[0]}..{ids[-1]} to key:<plan key>, call, "
                     f"md:<plan.md section> or na:<reason>")
            return
        missing = [c for c in ids if c not in cov]
        if missing:
            self.add("error", "coverage.checklist", "_coverage",
                     f"checklist items without an entry: {', '.join(f'{c} ({names[c]})' for c in missing)}")
        for cid in ids:
            v = cov.get(cid)
            if not isinstance(v, str):
                continue
            where, label = f"_coverage.{cid}", f"{cid} ({names[cid]})"
            if v.startswith("key:"):
                for k in (x.strip() for x in v[4:].split(",")):
                    if not self.has_path(k):
                        self.add("error", "coverage.checklist", where, f"{label}: key {k} is not in the plan")
            elif v == "call" or v.startswith("call:"):
                key = v[5:] or None
                pool = self.plan.get(key) if key else self.plan
                if not _has_call(pool):
                    self.add("error", "coverage.checklist", where,
                             f"{label}: {v} but {'plan.' + key if key else 'the plan'} has no item with a call")
            elif v.startswith("na:"):
                reason = v[3:].strip()
                if not reason:
                    self.add("error", "coverage.checklist", where, f"{label}: na needs a reason")
                elif reason.lower().startswith("missing"):
                    self.add("error", "coverage.checklist", where, f"{label} is a gap, not a reason: {v}")
            elif not v.startswith("md:"):
                self.add("error", "coverage.checklist", where, f"{label}: {v!r} is not key:, call, md: or na:")

    def posture(self):
        fp = self.plan.get("force_posture")
        if not isinstance(fp, dict):
            return
        start = derive.day(self.start)
        dates = {}
        for p in self.list_of("phases"):
            ds = predicate_dates(p["enter"], self.table) if p.get("enter") is not None else []
            if ds:
                dates[str(p.get("id"))] = derive.day(max(ds))
        domain = lambda k: derive.equipment_domain(self.game, k) or "land"  # noqa: E731
        rows = []
        for j, ph in enumerate(fp.get("phases") or []):
            if not isinstance(ph, dict):
                continue
            where, name = f"force_posture.phases[{j}]", ph.get("phase")
            want = {k: ph.get(k) for k in ("land", "air", "navy") if isinstance(ph.get(k), (int, float))}
            if len(want) < 3:
                continue
            if abs(sum(want.values()) - 100) > 1:
                self.add("error", "posture.shares", where, f"land + air + navy is {sum(want.values()):g}, not 100")
                continue
            d = start if name == "base" else dates.get(name)
            if d is None:
                self.add("info", "posture.shares", where, f"phase {name} has no enter date; shares not compared")
                continue
            finishing = self.finishing_lines(d)
            lines = {eq: n for eq, n in self.active_lines(d).items() if eq not in finishing}
            total = sum(lines.values())
            if not total:
                continue
            got = {k: 0.0 for k in want}
            for eq, n in lines.items():
                got[domain(eq)] += 100.0 * n / total
            rows.append({"phase": name, "date": derive.fmt(derive.date_of(d)), "plan": want,
                         "production": {k: round(v, 1) for k, v in got.items()},
                         "finishing": {eq: derive.fmt(derive.date_of(f)) for eq, f in finishing.items()}})
            off = [f"{k} {got[k]:.0f}% vs {want[k]:g}%" for k in want if abs(got[k] - want[k]) > POSTURE_POINTS]
            if off:
                self.add("warning", "posture.shares", where,
                         f"production on {derive.fmt(derive.date_of(d))} ({total} factories) differs from the posture "
                         f"by more than {POSTURE_POINTS} points: {', '.join(off)}")
        self.facts["posture"] = rows

    def navy(self):
        coastal = derive.coastal_states(self.game, self.ctx, self.tag, self.start) or set()
        has_navy = isinstance(self.plan.get("navy"), dict)
        if coastal and not has_navy:
            self.add("error", "navy.required", "navy",
                     f"{self.tag} owns {len(coastal)} coastal state(s) ({', '.join(map(str, sorted(coastal)[:8]))}"
                     f"{' ...' if len(coastal) > 8 else ''}) and the plan has no navy key; give a naval plan or "
                     f"{{\"posture\": \"none\", \"reason\": ...}}")
        over = self.overseas()
        self.facts["overseas_states"] = sorted(over)
        if not over:
            return
        st = self.plan.get("sea_transfer") if isinstance(self.plan.get("sea_transfer"), dict) else {}
        ports = {b for b, r in derive.building_costs(self.game).items() if r["port"]}
        port_plan = (set(_ints(st.get("ports"))) & over) or {s for _, b, s in self.queued() if b in ports and s in over}
        convoys = self.convoy_item() or (isinstance(st.get("convoys"), int) and st["convoys"] > 0)
        missing = [m for m, ok in (("a navy key", has_navy),
                                   ("a convoy plan (a convoy production line or sea_transfer.convoys)", convoys),
                                   ("a port plan (sea_transfer.ports or a port building queued there)", port_plan))
                   if not ok]
        if missing:
            self.add("error", "navy.overseas", "navy",
                     f"armies stand in states {', '.join(map(str, sorted(over)))}, which {self.tag}'s capital cannot "
                     f"reach over its own land (supply and reinforcements go by sea); missing: {'; '.join(missing)}")

    def navy_shape(self):
        """navy.shape: task-force shaping orders that would undo each other."""
        nv = self.plan.get("navy") if isinstance(self.plan.get("navy"), dict) else {}
        home = {}
        for i, f in enumerate(nv.get("fleets") or []):
            if not isinstance(f, dict):
                continue
            where = f"navy.fleets[{i}]"
            if f.get("merge") is True and f.get("task_force_max") is not None:
                self.add("error", "navy.shape", where,
                         "merge and task_force_max together: the merged task force is split again and merged the next "
                         "week; keep one of them")
            for tf in f.get("task_forces") or []:
                if not isinstance(tf, str):
                    continue
                key = tf.strip().lower()
                if key in home and home[key][1] != f.get("fleet"):
                    self.add("error", "navy.shape", f"{where}.task_forces",
                             f"task force {tf!r} is planned into {home[key][1]!r} ({home[key][0]}) too: the executor "
                             f"would move it between the two fleets")
                home.setdefault(key, (where, f.get("fleet")))
        for tf in nv.get("reserve") or []:
            if isinstance(tf, str) and tf.strip().lower() in home:
                where, fleet = home[tf.strip().lower()]
                self.add("error", "navy.shape", "navy.reserve",
                         f"task force {tf!r} is planned into the reserve and into fleet {fleet!r} ({where})")

    def port_convoys(self):
        ports = {b for b, r in derive.building_costs(self.game).items() if r["port"]}
        built = sorted({s for _, b, s in self.queued() if b in ports})
        st = self.plan.get("sea_transfer") if isinstance(self.plan.get("sea_transfer"), dict) else {}
        relied = sorted(set(_ints(st.get("ports"))) | self.overseas())
        if not built and not relied:
            return
        if self.convoy_item(manage_counts=True):
            return
        factor = derive.define(self.game, "SUPPLY_CONVOY_FACTOR", 0.25)
        why = []
        if built:
            why.append(f"builds a port in state(s) {', '.join(map(str, built))}")
        if relied:
            why.append(f"supplies state(s) {', '.join(map(str, relied))} by sea")
        self.add("error", "supply.port_convoys", "production",
                 f"the plan {' and '.join(why)} but has no convoy item (a convoy production line or a "
                 f"manage.convoys_free threshold); sea supply needs {factor:g} convoys per supply "
                 f"(SUPPLY_CONVOY_FACTOR)")

    def full_define(self, key, default):
        """A define by its full key ("NCountry.SUPPLY_CONVOY_FACTOR"), mods included; default when the
        files do not hold a number for it."""
        v, _ = self.world.define(key)
        return float(v) if isinstance(v, (int, float)) and not isinstance(v, bool) else default

    def division_supply(self, template):
        """Daily supply use of one division of a start template (the sum of its sub-units'
        supply_consumption, at least MIN_SUPPLY_CONSUMPTION), None when the template is unknown."""
        t = self.start_templates().get(template)
        if not t:
            return None
        units = self.world.sub_units()

        def use(u):
            return (units.get(u, {}).get("stats") or {}).get("supply_consumption") or 0.0

        total = sum(n * use(u) for u, n in t["regiments"].items())
        total += sum(use(u) for u in list(t["support"]) + list(t.get("regimental_support") or []))
        return max(total, self.full_define("NMilitary.MIN_SUPPLY_CONSUMPTION", 0.0))

    def sea_supply(self):
        """[{"state", "divisions", "supply"}] of the states supplied by sea: the start divisions standing
        there, raised to the army_layout count of the state (extra divisions at the mean use of the
        entry's templates), and the divisions sea_transfer.routes bring."""
        if not self.tag:
            return []
        start = defaultdict(list)
        for d in self.world.oob(self.tag)["divisions"]:
            if d.get("state") is not None:
                start[d["state"]].append(self.division_supply(d["template"]) or 0.0)
        over = derive.overseas_states(self.game, self.ctx, self.tag, set(start) | self.army_states(), self.start,
                                      self.meta.get("history_file")) or set()
        every = [x for uses in start.values() for x in uses if x]
        mean_all = sum(every) / len(every) if every else 0.0

        def mean(templates):
            uses = [u for u in (self.division_supply(t) for t in templates or [] if isinstance(t, str)) if u]
            return sum(uses) / len(uses) if uses else mean_all

        extra = defaultdict(list)  # state: [(count, mean use)]
        for e in self.list_of("army_layout"):
            if isinstance(e.get("state"), int) and isinstance(e.get("count"), int):
                extra[e["state"]].append((e["count"], mean(e.get("templates"))))
        st = self.plan.get("sea_transfer") if isinstance(self.plan.get("sea_transfer"), dict) else {}
        moved = defaultdict(float)
        for r in st.get("routes") or []:
            if isinstance(r, dict) and isinstance(r.get("to_state"), int) and isinstance(r.get("count"), int):
                moved[r["to_state"]] += r["count"] * mean(r.get("templates"))
        out = []
        for sid in sorted(over | (set(moved) & over)):
            uses = list(start.get(sid, []))
            planned = sum(n for n, _ in extra.get(sid, []))
            supply = sum(uses)
            divisions = len(uses)
            if planned > divisions:
                layout_mean = sum(n * u for n, u in extra[sid]) / planned
                supply += (planned - divisions) * layout_mean
                divisions = planned
            if moved.get(sid):
                supply += moved[sid]
            if divisions or moved.get(sid):
                out.append({"state": sid, "divisions": divisions, "supply": round(supply, 2)})
        return out

    def sea_trade_units(self):
        """(units the plan imports, [what was counted], [what could not be counted])."""
        units, counted, unknown = 0.0, [], []
        ai = self.plan.get("auto_import")
        budget = ai.get("budget") if isinstance(ai, dict) else ai
        on = ai.get("enabled", True) if isinstance(ai, dict) else ai not in (None, False)
        if on and isinstance(budget, int) and not isinstance(budget, bool):
            units += budget * TRADE_UNITS_PER_FACTORY
            counted.append(f"auto_import budget {budget} factories x {TRADE_UNITS_PER_FACTORY} units")
        elif on and ai is not None:
            unknown.append("auto_import without a budget")
        tr = self.plan.get("trade")
        deals = tr.get("deals") if isinstance(tr, dict) else tr
        for i, deal in enumerate(deals if isinstance(deals, list) else []):
            if not isinstance(deal, dict):
                continue
            amount = deal.get("amount")
            if isinstance(amount, (int, float)) and not isinstance(amount, bool):
                units += amount
                counted.append(f"trade deal {deal.get('id', i)} {amount:g} {deal.get('resource', 'units')}")
            else:
                unknown.append(f"trade deal {deal.get('id', i)} amount {amount or 'needed'}")
        return units, counted, unknown

    def convoy_size(self):
        if not self.tag:
            return
        rows = self.sea_supply()
        units, counted, unknown = self.sea_trade_units()
        if not rows and not units:
            return
        factor = self.full_define("NCountry.SUPPLY_CONVOY_FACTOR", None)
        if factor is None:
            return  # no such define in these game files: nothing to size with
        range_factor = self.full_define("NCountry.CONVOY_RANGE_FACTOR", 1.0)
        supply = sum(r["supply"] for r in rows)
        for_supply, for_trade = supply * factor, units * TRADE_CONVOYS_PER_UNIT
        need = math.ceil(for_supply + for_trade - 1e-9)
        f = self.world.country(self.tag)["convoys"]
        have = int(f["v"]) if f and isinstance(f["v"], (int, float)) else 0
        st = self.plan.get("sea_transfer") if isinstance(self.plan.get("sea_transfer"), dict) else {}
        stated = st.get("convoys") if isinstance(st.get("convoys"), int) and not isinstance(st.get("convoys"), bool) else None
        self.facts["convoys"] = {
            "start": have, "start_src": f["src"] if f else None, "need": need,
            "sea_supply": {"states": rows, "supply": round(supply, 2), "convoys_per_supply": factor,
                           "convoys": round(for_supply, 2)},
            "sea_trade": {"units": round(units, 2), "convoys_per_unit": TRADE_CONVOYS_PER_UNIT,
                          "convoys": round(for_trade, 2), "counted": counted, "not_counted": unknown},
            "range_factor": range_factor, "free": have - need,
            "d": "need = sea supply (divisions in states the capital cannot reach over own land x the supply use "
                 "of their templates x SUPPLY_CONVOY_FACTOR) + sea trade (imported units x "
                 f"{TRADE_CONVOYS_PER_UNIT:g}, not in the defines; every import counted as sea trade: an upper "
                 "bound); before range: the game raises both with the route length (CONVOY_RANGE_FACTOR), which "
                 "is not modelled, so keep a wide margin on long lanes"}
        parts = []
        if rows:
            parts.append(f"sea supply {for_supply:.1f} ({supply:.1f} supply for "
                         f"{sum(r['divisions'] for r in rows)} divisions in state(s) "
                         f"{', '.join(str(r['state']) for r in rows)} x {factor:g} SUPPLY_CONVOY_FACTOR)")
        if units:
            parts.append(f"sea trade {for_trade:.1f} ({units:g} imported units x {TRADE_CONVOYS_PER_UNIT:g})")
        text = " + ".join(parts)
        if need > have:
            self.add("error", "supply.convoy_size", "production",
                     f"the plan needs about {need} convoys before range ({text}) and {self.tag} starts with {have}"
                     f"{' [' + f['src'] + ']' if f else ' (no set_convoys in its history)'}: build convoys first "
                     f"(a convoy production line sized to the gap), cut the imports, or move fewer divisions overseas")
        if stated is not None and stated < need:
            self.add("error", "supply.convoy_size", "sea_transfer.convoys",
                     f"sea_transfer.convoys is {stated}, the plan's sea supply and trade need about {need} before "
                     f"range ({text})")

    def xp_unspent(self):
        """A war banks army experience in the country pool; a plan that lists no army XP spend leaves it idle."""
        if not self.tag:
            return
        first, last, _ = self.war_window()
        ends = [d for d, _ in self.horizon()]
        if first is None:
            return
        last = last if last is not None else (min(ends) if ends else None)
        if last is None or last <= first:
            return
        w = self.world
        xp = w.experience(self.tag)
        gain = xp["gain"].get("army") or {}
        if "combat_max_per_day" not in gain:
            return
        per_day = float(gain["combat_max_per_day"]["v"])
        pool = float(xp["max"]["army"]["v"]) if "army" in xp["max"] else math.inf
        path = {k for k in self.plan.get("focus_path") or [] if isinstance(k, str)}
        focusmod = __import__((__package__ or "hoi4facts") + ".focus", fromlist=["xp_rewards"])
        rewards = [(r["focus"], r["army"]) for r in focusmod.xp_rewards(w, self.tag)
                   if r["focus"] in path and (r.get("army") or 0) > 0]
        floor = min(pool, float(xp["start"]["army"]["v"]) + sum(n for _, n in rewards))
        ceiling = min(pool, floor + per_day * (last - first))
        d = self.game.doctrines(self.ctx) if self.ctx else {"grand": {}, "sub": {}}
        costs = [g["xp_cost"] for g in d["grand"].values() if g.get("folder") == "land" and g.get("xp_cost")]
        costs += [x["xp_cost"] for x in d["sub"].values() if x.get("xp_type") == "army" and x.get("xp_cost")]
        cheapest = min(costs) if costs else None
        self.facts["xp"] = {"army": {"floor": round(floor, 1), "ceiling": round(ceiling, 1), "war_days": last - first,
                                     "combat_max_per_day": per_day, "combat_scale": gain.get("combat_scale", {}).get("v"),
                                     "define": gain["combat_max_per_day"]["key"], "src": gain["combat_max_per_day"]["src"],
                                     "focus_rewards": rewards, "cheapest_land_doctrine": cheapest}}
        xb = self.plan.get("xp_budget") if isinstance(self.plan.get("xp_budget"), dict) else {}
        spends = bool(xb.get("army"))
        spends |= any(e.get("folder") == "land" for e in self.list_of("doctrines"))
        spends |= any(isinstance(t.get("xp"), (int, float)) and t["xp"] > 0 for t in self.list_of("templates"))
        spends |= any(e.get("kind") == "tank" for e in self.list_of("designs"))
        if spends or cheapest is None or ceiling < cheapest:
            return
        self.add("warning", "xp.unspent", "doctrines",
                 f"the plan spends no army experience, and the war can bank up to {ceiling:.0f} by "
                 f"{'.'.join(map(str, derive.date_of(last)))} (floor {floor:.0f} from the start and the focus_path "
                 f"rewards, plus at most {per_day:g} a day in combat over {last - first} days: "
                 f"{gain['combat_max_per_day']['key']} [{gain['combat_max_per_day']['src']}], the country pool; "
                 f"UNIT_EXPERIENCE_* is a division's veterancy); the cheapest land doctrine costs {cheapest:g}: add a "
                 f"doctrines entry with its xp (the executor adopts it when the pool has it) or another army XP "
                 f"spend; `calc xp` dates the pool")

    def hub_cost(self):
        game = self.game
        costs = derive.building_costs(game)
        kinds = derive.building_kinds(game)
        big = {b for b, r in costs.items() if b in kinds["supply"] or r["cost"] >= HUB_COST}
        jobs = []
        for prefix, items in self.construction_lists():
            for i, e in enumerate(items):
                if e.get("building") in big and isinstance(e.get("state"), int):
                    jobs.append((f"{prefix}[{i}] {e.get('id', e.get('order', ''))}".strip(), e["building"], e["state"],
                                 e.get("province"), e.get("when", "")))
        for i, e in enumerate(self.list_of("construction")):
            if e.get("building") in big:
                jobs += [(f"construction[{i}]", e["building"], s, None, "") for s in self.state_ids(e.get("states"))]
        if not jobs:
            return
        civ = derive.free_civilian_factories(game, self.ctx, self.tag, self.start, self.meta.get("history_file"))
        k = derive.construction_constants(game)
        sb = derive.state_buildings(game, self.ctx, self.start)
        states = self.states()
        hubs = derive.supply_hubs(game)
        coast = derive.coastal_provinces(game)
        capt = self.capturable()
        rail = next((b for b in sorted(kinds["railway"]) if b in costs), None)
        port = next((b for b, r in sorted(costs.items()) if r["port"]), None)
        horizon = self.horizon()
        rows = []
        for where, b, sid, prov, when in jobs:
            if not isinstance(when, str) or parse_when(when)[0] in ("text", "bad"):
                continue
            t0 = self.trigger_day(when)
            lvl = sum(v for x, v in sb.get(sid, {}).items() if x in kinds["infrastructure"])
            days = derive.construction_days(game, b, civ["free"], lvl)
            if days is None:
                self.add("error", "construction.hub_cost", where,
                         f"{b} in state {sid}: no free civilian factory builds it ({civ['civs']} civs, consumer goods "
                         f"{civ['consumer_goods']:g})")
                continue
            n = min(k["project_cap"], civ["free"])
            mult = 1 + k["infra_step"] * lvl if costs[b]["infra_effect"] else 1.0
            finish = t0 + days
            msg = (f"{b} in state {sid}: about {days} days ({costs[b]['cost']:g} points / ({n} civs x "
                   f"{k['cp_per_civ']:g} x {mult:g} at infrastructure {lvl})), {derive.fmt(derive.date_of(t0))} to "
                   f"{derive.fmt(derive.date_of(finish))}")
            severity = None
            late = [(d, label) for d, label in horizon if finish > d]
            if late:
                severity = "error"
                msg += "; finishes after the " + " and the ".join(f"{label} {derive.fmt(derive.date_of(d))}"
                                                               for d, label in late)
            elif days > HUB_DAYS:
                severity = "warning"
                msg += f"; more than {HUB_DAYS} days"
            src = [prov] if isinstance(prov, int) else list(states.get(sid, {}).get("provinces", []))
            near = derive.distances(game, src, HUB_STEPS)
            ctl = self.control_at(when)
            if b in kinds["supply"]:
                alt = sorted((d, p) for p, d in near.items() if p in hubs and p not in src and (p in ctl or p in capt))
                if alt:
                    d, p = alt[0]
                    severity = severity or "warning"
                    extra = (f"rail_way {costs[rail]['cost']:g} + {costs[rail]['per_level']:g} per extra level a "
                             f"province" if rail else "a railway")
                    msg += (f"; a railway level from the {'existing' if p in ctl else 'capturable'} hub at {p} "
                            f"(state {game.province_state().get(p)}, {d} step(s)) could serve the same provinces "
                            f"({extra})")
                shore = sorted((d, p) for p, d in near.items() if p in coast and p in ctl)
                if shore and port:
                    d, p = shore[0]
                    severity = severity or "warning"
                    df = lambda n: derive.define(game, n)  # noqa: E731
                    msg += (f"; port alternative: {port} at coastal province {p} ({d} step(s)) costs "
                            f"{costs[port]['cost']:g} + {costs[port]['per_level']:g} per extra level vs "
                            f"{costs[b]['cost']:g}, supply flow {df('NAVAL_BASE_INITIAL_SUPPLY_FLOW')} vs "
                            f"{df('NODE_INITIAL_SUPPLY_FLOW')} but penalties {df('NAVAL_BASE_STARTING_PENALTY_PER_PROVINCE')}"
                            f"/{df('NAVAL_BASE_ADDED_PENALTY_PER_PROVINCE')} vs {df('NODE_STARTING_PENALTY_PER_PROVINCE')}"
                            f"/{df('NODE_ADDED_PENALTY_PER_PROVINCE')} per province, and sea supply needs convoys")
            rows.append({"where": where, "building": b, "state": sid, "days": days,
                         "finish": derive.fmt(derive.date_of(finish)), "free_civs": civ["free"], "infrastructure": lvl})
            if severity:
                self.add(severity, "construction.hub_cost", where, msg)
        self.facts["hub_cost"] = {"free_civs": civ, "jobs": rows}

    def air_bases(self):
        per = Counter()
        for e in self.list_of("air_plan"):
            if isinstance(e.get("base_state"), int) and isinstance(e.get("count"), int):
                per[e["base_state"]] += e["count"]
        if not per:
            return
        levels = derive.air_base_levels(self.game, self.ctx, self.start)
        kinds = derive.air_base_buildings(self.game)
        queued = Counter(s for _, b, s in self.queued() if b in kinds)
        mult = float(derive.define(self.game, "AIRBASE_CAPACITY_MULT", 200))
        for sid, n in sorted(per.items()):
            lvl = levels.get(sid, 0) + queued[sid]
            if n > lvl * mult:
                self.add("warning", "air.base_capacity", f"air_plan (base_state {sid})",
                         f"{n} planes based in state {sid}, whose air bases (level {levels.get(sid, 0)} at the start plus "
                         f"{queued[sid]} queued) hold {lvl * mult:g} (AIRBASE_CAPACITY_MULT {mult:g} per level)")

    def air_deploy(self):
        """air.deploy: what the executor needs to turn reserve planes into wings and to follow a region."""
        levels = None
        for i, e in enumerate(self.list_of("air_plan")):
            if not isinstance(e, dict):
                continue
            where = f"air_plan[{i}]"
            if e.get("follow_region") is True and e.get("region") in (None, "") and e.get("then_region") in (None, ""):
                self.add("error", "air.deploy", where, "follow_region with no region: the wing has no region to be based in")
            deploy = e.get("deploy")
            if not (deploy is True or isinstance(deploy, dict)):
                continue
            if not isinstance(e.get("airframe"), str) or not e["airframe"]:
                self.add("error", "air.deploy", where,
                         "deploy needs `airframe`: the reserve planes are matched by their equipment type (a `wing` name "
                         "names one wing, not planes in reserve)")
            sid = e.get("base_state")
            if sid is None and e.get("base_region") in (None, "") and e.get("follow_region") is not True:
                self.add("error", "air.deploy", where,
                         "deploy with no base: give base_state, base_region or follow_region (where the new wing is founded)")
            if isinstance(sid, int):
                if levels is None:
                    levels = derive.air_base_levels(self.game, self.ctx, self.start)
                    kinds = derive.air_base_buildings(self.game)
                    queued = {s for _, b, s in self.queued() if b in kinds}
                if not levels.get(sid) and sid not in queued:
                    self.add("warning", "air.deploy", where,
                             f"deploy base_state {sid} has no air base at the start and none is queued: the planes wait in "
                             f"reserve until one exists")

    def templates(self):
        temps = self.list_of("templates")
        if not temps:
            return
        game = self.game
        units = derive.unit_types(game)
        have = start_tech_set(game, self.meta)
        planned = self.planned_techs()
        subs = derive.subunit_unlocks(game)
        arche = derive.equipment_archetypes(game)
        by_arch = defaultdict(set)
        for eq, ts in derive.equipment_unlocks(game).items():
            by_arch[arche.get(eq, eq)] |= ts
        xb = self.plan.get("xp_budget") if isinstance(self.plan.get("xp_budget"), dict) else None
        spends = {s.get("ref"): s for s in (xb or {}).get("army") or [] if isinstance(s, dict)}
        start_year = derive.as_tuple(self.start)[0]
        locked = game.locked_templates() if hasattr(game, "locked_templates") else {}
        layouts = template_layouts(self)
        for i, t in enumerate(temps):
            where = f"templates[{i}] {t.get('id', t.get('name'))}"
            self.template_price(t, where, layouts, spends)
            base = t.get("base")
            if isinstance(base, str) and base in locked:
                self.add("error", "templates.locked", where,
                         f"base {base!r} is {locked[base]}: the game offers no Edit for it; create a new template")
            cols = template_columns(t.get("regiments")) or []
            # templates.column_height: the designer opens MIN_DIVISION_BRIGADE_HEIGHT rows per column; the rows up
            # to MAX_DIVISION_BRIGADE_HEIGHT open only with a modifier (additional_brigade_column_size, given by
            # grand-doctrine milestones reached through mastery). A taller column is refused slot_locked on every
            # try (gr1-gr6: Panzer-Division 36 with five tanks in one column, 0 of 9 creates).
            rows = int(self.define("MIN_DIVISION_BRIGADE_HEIGHT", 4))
            tall = [k for k, c in enumerate(cols) if len(c) > rows]
            if tall:
                self.add("error", "templates.column_height", where,
                         f"column {tall[0] + 1} holds {len(cols[tall[0]])} battalions; the designer opens {rows} rows "
                         f"(MIN_DIVISION_BRIGADE_HEIGHT) until a doctrine milestone with additional_brigade_column_size is "
                         f"reached, so the template cannot be saved: use at most {rows} per column (spread the battalions "
                         f"over more columns)")
            dates = predicate_dates(t["when"], self.table) if t.get("when") is not None else []
            year = max(dates)[0] if dates else start_year
            flat = [u for c in cols for u in c] + list(t.get("support") or []) + list(t.get("regimental_support") or [])
            for u in sorted(set(flat)):
                info = units.get(u)
                if info is None:
                    continue  # validate_plan reports unknown units
                self.unlocked(where, f"unit {u}", info["active"], subs.get(u), have, planned, year)
                for eq in sorted(info["need"]):
                    self.unlocked(where, f"{u} equipment {eq}", False, by_arch.get(eq), have, planned, year)
            xp = t.get("xp")
            if isinstance(xp, (int, float)) and not isinstance(xp, bool) and xp > 0:
                ref = f"template:{t.get('id')}"
                if xb is None:
                    self.add("error", "templates.xp", where, f"costs {xp:g} army XP but the plan has no xp_budget")
                elif ref not in spends:
                    self.add("error", "templates.xp", where, f"costs {xp:g} army XP; xp_budget.army has no spend ref {ref}")
                elif isinstance(spends[ref].get("cost"), (int, float)) and spends[ref]["cost"] < xp:
                    self.add("warning", "templates.xp", where,
                             f"xp_budget.army spend {spends[ref].get('id')} budgets {spends[ref]['cost']:g} XP, the "
                             f"template costs {xp:g}")

    def template_price(self, t, where, layouts, spends):
        """templates.xp_cost: the row's price against the game's charge (create) or the tool's floor (edit); then
        records the layout the row leaves, so a later edit of it is priced against it."""
        cols = template_columns(t.get("regiments"))
        if not cols:
            return
        name, base = t.get("name"), t.get("base")
        ref = spends.get(f"template:{t.get('id')}") or {}
        priced = [x for x in (t.get("xp"), ref.get("cost")) if isinstance(x, (int, float)) and not isinstance(x, bool)]
        price = max(priced) if priced else None
        support = [u for u in t.get("support") or [] if isinstance(u, str)]
        held = layouts.get(name) if isinstance(name, str) else None
        if held is not None and Counter(u for c in held[0] for u in c) == Counter(u for c in cols for u in c) \
                and set(held[1]) == set(support):
            return  # the template already stands with these battalions and companies (the start's or an earlier row's)
        before = layouts.get(base) if isinstance(base, str) else None
        if before is None:
            charge = template_create_cost(cols, len(support))
            if price is None or price < charge:
                self.add("error", "templates.xp_cost", where,
                         f"creates {name!r} ({sum(len(c) for c in cols)} battalions, {len(support)} companies, "
                         f"{len(cols)} columns) priced {'no XP' if price is None else f'{price:g} XP'}, but the game "
                         f"charges {charge} army XP for a new template (5 a battalion, 10 a company, 25 a column after "
                         "the first): the row waits for experience the plan never budgets. Price it at the charge, or "
                         "EDIT an existing template (a column added or the last column changed costs far less)")
        else:
            floor = template_edit_floor(before[0], cols)
            if floor and (price is None or price < floor):
                self.add("error", "templates.xp_cost", where,
                         f"edits {base!r} with {floor // 5} battalion(s) added, replaced or removed, priced "
                         f"{'no XP' if price is None else f'{price:g} XP'}: hoi4_template_edit refuses below {floor} "
                         "army XP held (5 per changed battalion, checked before any click, even when a spirit makes "
                         "the battalions free). Price the row at least at the floor")
        layouts[name] = (cols, support)

    def unlocked(self, where, what, active, techs, have, planned, year):
        if active or not techs or techs & have:
            return
        hits = sorted((planned[t], t) for t in techs if t in planned)
        if not hits:
            self.add("error", "templates.equipment", where,
                     f"{what} is unlocked by {', '.join(sorted(techs)[:4])}{' ...' if len(techs) > 4 else ''}, none at "
                     f"the start or in the research plan")
        elif hits[0][0] and hits[0][0] > year:
            self.add("warning", "templates.equipment", where,
                     f"{what} needs {hits[0][1]}, planned for {hits[0][0]}, after the template's year {year}")

    def template_cleanup(self):
        if not self.plan.get("template_cleanup"):
            return
        oobs = start_oobs(self.game, self.meta)
        start = set()
        for o in oobs:
            start |= oob_of(self.game, o, self.ctx, self.meta)["templates"]
        for sev, where, msg in cleanup_findings(self.plan, start if oobs else None):
            self.add(sev, "templates.cleanup", where, msg)

    def special_projects(self):
        if not isinstance(self.plan.get("special_projects"), dict):
            return
        keys = set(self.world.special_projects())
        for sev, where, msg in special_project_findings(self.plan, keys):
            self.add(sev, "projects.keys", where, msg)

    def laws(self):
        laws = derive.law_ideas(self.game)
        for i, p in enumerate(self.list_of("politics")):
            info = laws.get(p.get("idea"))
            if not info or not info["available"]:
                continue
            where = f"politics[{i}] {p.get('idea')}"
            core = re.search(r"econom|mobili[sz]|conscript|manpower", info["category"] or "")
            gate = " and ".join(f"{k} {op} {x:g}" for k, (op, x) in sorted(info["gates"].items()))
            if "when" not in p:
                text = (f"{gate}{' plus other conditions' if len(info['available']) > len(info['gates']) else ''}"
                        if gate else derive.render(info["available"])[:160])
                self.add("error" if core else "warning", "politics.law_gates", where,
                         f"{p['idea']} ({info['category']} law) has an `available` gate ({text}); give `when` as a "
                         f"predicate" + (f", e.g. \"{gate}\"" if gate else ""))
                continue
            atoms, _ = parse_predicate(p["when"], self.table)
            for key, (op, x) in sorted(info["gates"].items()):
                if not any(a["name"] == key and a["op"] in (">", ">=") and a["value"] >= x - 1e-9 for _, a in atoms):
                    self.add("warning", "politics.law_gates", where,
                             f"`when` does not test {key} {op} {x:g}, the gate of {p['idea']}")
            # The gate's enemy-industry / surrender branches (often the only way in for a democracy or a
            # defender): a `when` that tests neither waits on the other branches alone.
            ways = info.get("ways") or {}
            if ways and not any(a["name"] in ways for _, a in atoms):
                hint = " or ".join(
                    (f"industry_ratio:<enemy> > {x:g}" if k == "industry_ratio" else f"own_surrender_progress > {x:g}")
                    for k, x in sorted(ways.items()))
                self.add("info", "politics.law_gates", where,
                         f"the gate of {p['idea']} also opens on {hint}; `when` can wait on that branch")

    def doctrine_defaults(self):
        """doctrines.defaults: the doctrine fill's choices for the tracks the doctrines entries leave out."""
        d = self.game.doctrines(self.ctx) if self.ctx else None
        if not d or not d.get("grand"):
            return
        track_folder = {tr: g["folder"] for g in d["grand"].values() for tr in g.get("tracks") or []}
        folders = set(track_folder.values())
        sub = d["sub"]
        defaults = self.plan.get("doctrine_defaults")
        defaults = defaults if isinstance(defaults, dict) else {}
        for f, ids in defaults.items():
            where = f"doctrine_defaults.{f}"
            if f not in folders:
                self.add("error", "doctrines.defaults", where,
                         f"{f} is not a doctrine folder of the game ({', '.join(sorted(folders))})")
                continue
            for x in ids if isinstance(ids, list) else []:
                if x not in sub:
                    self.add("error", "doctrines.defaults", where, f"{x} is not a subdoctrine (common/doctrines)")
                elif track_folder.get(sub[x].get("track")) != f:
                    self.add("error", "doctrines.defaults", where,
                             f"{x} sits on track {sub[x].get('track')} of folder "
                             f"{track_folder.get(sub[x].get('track'))}, not {f}")
        manage = self.plan.get("manage") if isinstance(self.plan.get("manage"), dict) else {}
        if "doctrines" in (manage.get("off") or []):
            return
        dom = self.domain_goals()
        used = {"land"} | {str(e.get("folder")) for e in self.list_of("doctrines")}
        used |= {"air"} if dom["air"] else set()
        used |= {"naval"} if dom["naval"] else set()
        named = {str(e.get("track")) for e in self.list_of("doctrines") if e.get("track")}
        named |= {sub[str(e.get("subdoctrine"))]["track"] for e in self.list_of("doctrines")
                  if str(e.get("subdoctrine")) in sub}
        for f in sorted((used & folders) - set(defaults)):
            open_tracks = sorted(tr for tr, ff in track_folder.items() if ff == f and tr not in named)
            if not open_tracks:
                continue
            self.add("warning", "doctrines.defaults", "doctrine_defaults",
                     f"folder {f}: no doctrines entry and no doctrine_defaults.{f} for the tracks "
                     f"{', '.join(open_tracks)}, so the doctrine fill puts the first subdoctrine the game offers on "
                     f"each: list the subdoctrines in preference order (facts.py dossier show 6)")

    def gather(self):
        """armies.gather: the formation that takes divisions outside an army."""
        armies = self.plan.get("armies") if isinstance(self.plan.get("armies"), dict) else {}
        layout = self.list_of("army_layout")
        if not layout or armies.get("gather") is False:
            return
        hints = {e.get("name_hint") for e in layout if isinstance(e.get("name_hint"), str)}
        into = armies.get("gather_into")
        if isinstance(into, str) and into:
            if into not in hints:
                self.add("warning", "armies.gather", "armies.gather_into",
                         f"{into!r} is no army_layout name_hint ({', '.join(sorted(hints))}): the executor then "
                         f"looks for an army of that name and falls back to the fullest army with room")
            return
        trains = any(isinstance(e, dict) for e in self.list_of("training"))
        frees = isinstance(self.plan.get("disband"), dict) and bool(self.plan["disband"])
        if trains or frees:
            self.add("warning", "armies.gather", "armies",
                     "the plan trains or frees divisions and names no armies.gather_into: name the formation that "
                     "takes every division left outside an army (the default is the fullest army without "
                     "battle-plan orders, which may be a guard)")

    def call_allies(self):
        """faction.call_allies: which faction members the plan calls into its wars."""
        fac = self.plan.get("faction") if isinstance(self.plan.get("faction"), dict) else {}
        ca = fac.get("call_allies")
        enemies = self.enemies()
        tags = self.game.country_tags()
        if isinstance(ca, list):
            for x in ca:
                if tags and x not in tags:
                    self.add("error", "faction.call_allies", "faction.call_allies",
                             f"{x} is no country tag of the game (common/country_tags)")
                elif x in enemies:
                    self.add("error", "faction.call_allies", "faction.call_allies",
                             f"{x} is a planned enemy, not an ally to call")
            return
        if ca is not None or not enemies or not self.tag or self.world is None:
            return
        try:
            start_faction = self.world.country(self.tag).get("faction")
        except Exception:  # noqa: BLE001
            start_faction = None
        if start_faction or fac.get("join") or fac.get("create"):
            self.add("warning", "faction.call_allies", "faction",
                     "the plan is in a faction (at the start, or it joins or creates one) and fights "
                     f"{', '.join(sorted(enemies))}, but sets no faction.call_allies: nobody is called to arms. "
                     "Set \"all\", the tags the wars use, or \"none\" with the reason")

    def incoming(self):
        """diplomacy.incoming: the incoming_proposals rules. The first matching rule answers, so a rule an
        earlier unconditional rule already covers is never reached; a sender that is no country tag of
        the game matches nothing; refusing the faction invitation faction.join waits for contradicts the
        plan; accepting every lend-lease or manpower request gives equipment or men to anyone who asks."""
        rules = self.list_of("incoming_proposals")
        if not rules:
            return
        tags = self.game.country_tags()
        join = ((self.plan.get("faction") or {}).get("join") or "") if isinstance(self.plan.get("faction"), dict) \
            else ""
        seen = []  # (class, senders or None) of the rules before, unconditional only
        for i, r in enumerate(rules):
            if not isinstance(r, dict):
                continue
            cls, answer = r.get("class") or "any", r.get("answer")
            senders = [t for t in r.get("from") or [] if isinstance(t, str)]
            where = f"incoming_proposals[{i}]"
            for t in senders:
                if tags and t not in tags:
                    self.add("error", "diplomacy.incoming", where, f"{t} is no country tag of the game (common/country_tags)")
            for j, (c, frm) in enumerate(seen):
                if (c == "any" or c == cls) and (frm is None or (senders and set(senders) <= set(frm))):
                    self.add("warning", "diplomacy.incoming", where,
                             f"never reached: incoming_proposals[{j}] answers every {cls} proposal"
                             + (f" from {', '.join(senders)}" if senders else "") + " first")
                    break
            if (answer == "refuse" and cls in ("any", "faction_invitation") and join
                    and (join == "ANY" or not senders or join in senders)):
                self.add("error", "diplomacy.incoming", where,
                         f"refuses the faction invitation faction.join {join} waits for (the faction step accepts it "
                         f"first; drop one of the two)")
            if answer == "accept" and cls in ("any", "lend_lease_request", "manpower_request") and not senders:
                self.add("warning", "diplomacy.incoming", where,
                         f"accepts every {'lend-lease or manpower' if cls == 'any' else cls.replace('_', ' ')} request "
                         f"from anyone: name the senders in `from` (or a `when`) so no equipment or manpower goes by "
                         f"accident")
            if r.get("when") in (None, "", True):
                seen.append((cls, senders or None))

    def occupation(self):
        game = self.game
        res = derive.resisting_states(game, self.tag, self.ctx, self.start, self.meta.get("history_file"))
        owners = game.state_owners(self.ctx, self.start)
        enemies = set(self.enemies())
        conq = {e["state"] for e in self.targets() if isinstance(e.get("state"), int)
                and owners.get(e["state"]) not in (None, self.tag)}
        conq |= {s for s in self.axis_states() if owners.get(s) in enemies}
        self.facts["occupation"] = {"resisting": sorted(res), "conquered": sorted(conq)}
        self.occupation_laws_shown()
        if (res or conq) and not isinstance(self.plan.get("occupation"), dict):
            parts = []
            if res:
                parts.append(f"states {', '.join(map(str, sorted(res)))} resist from the start")
            if conq:
                parts.append(f"the plan conquers {', '.join(map(str, sorted(conq)))}")
            self.add("error", "occupation.required", "occupation",
                     f"{' and '.join(parts)}, but the plan has no occupation key (default_law, ladder, "
                     f"harsher_at_resistance, milder_at_compliance)")

    def occupation_laws_shown(self):
        """occupation.law_shown: a law the occupation key names whose `visible` trigger (common/occupation_laws)
        does not hold for the country at the start: the game does not offer it (hoi4_occupation_law refuses
        it with law_not_shown), so the executor's step on it never acts. A warning: the government or a
        focus can change before the law is wanted."""
        occ = self.plan.get("occupation")
        if not isinstance(occ, dict) or not self.tag:
            return
        named = [(f"occupation.{k}", occ.get(k)) for k in ("default_law", "law", "mildest", "harshest")]
        named += [(f"occupation.ladder[{j}]", x) for j, x in enumerate(occ.get("ladder") or [])]
        rows = {r["id"]: r for r in self.world.occupation_laws()}
        visible = {}
        for f in self.game.files("common/occupation_laws"):
            for k, v in derive.parse_file(f):
                if k and isinstance(v, list):
                    b = derive.get1(v, "visible")
                    visible[k] = b if isinstance(b, list) else None
        facts = plan_gates.Facts(self.tag, self.ctx.dlcs if self.ctx else (), self.start,
                                 government=self.world.ruling_party(self.tag),
                                 focuses=self.meta.get("completed_focuses", []) or [])
        for where, law in named:
            if not isinstance(law, str) or law not in rows or not visible.get(law):
                continue
            if plan_gates.evaluate(visible[law], facts) is False:
                why = "; ".join(plan_gates.blocking(visible[law], facts)[:2])
                self.add("warning", "occupation.law_shown", where,
                         f"the game does not show {law} to {self.tag} at the start ({why}): hoi4_occupation_law "
                         f"refuses it (law_not_shown) until that changes")

    def peace(self):
        enemies = self.enemies()
        if not enemies:
            return
        p = self.plan.get("peace") if isinstance(self.plan.get("peace"), dict) else {}
        owners = self.game.state_owners(self.ctx, self.start)
        covered = set()
        for key in ("take", "puppet", "liberate"):
            covered |= {owners.get(s) for s in _ints(p.get(key))}
            covered |= {t for t in p.get(key) or [] if isinstance(t, str)}
        for e in enemies:
            if e not in covered:
                self.add("error", "peace.enemies", "peace",
                         f"no peace item for {e}: list its states by rank in peace.take (or puppet / liberate); "
                         f"without peace the runner stops at the conference and wakes the player")

    def manage(self):
        """manage: the standing rules run only with the key; a threshold of a rule switched off in
        `off`, or a threshold the executor does not run yet (x-executor-planned), is flagged."""
        m = self.plan.get("manage")
        if not isinstance(m, dict):
            self.add("error", "manage.thresholds", "manage",
                     "no manage key: the manpower, stability, equipment-fill and stockpile rules run only when the "
                     "plan has it (write {} for every default, or the thresholds)")
            return
        spec = ((((self.schema or {}).get("properties") or {}).get("manage") or {}).get("properties") or {})
        off = set(m.get("off") or []) if isinstance(m.get("off"), list) else set()
        for name, v in m.items():
            node = spec.get(name) or {}
            if node.get("x-rule") in off:
                self.add("warning", "manage.thresholds", f"manage.{name}",
                         f"{name} is set but its rule {node['x-rule']} is in manage.off")
            if node.get("x-executor-planned"):
                self.add("warning", "manage.thresholds", f"manage.{name}",
                         f"{name} is not run by the executor yet ({node['x-executor-planned']}); the player watches it")
        self.facts["manage"] = {k: (m[k] if k in m else v.get("default")) for k, v in spec.items()
                                if "default" in v and k not in ("why", "note")}

    def supply_overdrawn(self):
        """supply.overdrawn: the rule that thins overdrawn stacks acts before attrition, and is not silenced."""
        m = self.plan.get("manage")
        if not isinstance(m, dict):
            return
        attrition = self.define("SUPPLY_THRESHOLD_FOR_ARMY_ATTRITION", 0.35)
        raw = m.get("overdrawn_floor")
        if isinstance(raw, (int, float)) and not isinstance(raw, bool) and self.share(raw) < attrition:
            self.add("warning", "supply.overdrawn", "manage.overdrawn_floor",
                     f"overdrawn_floor {raw:g}: an overdrawn stack is thinned only below {self.share(raw):.0%} supply, "
                     f"under the {attrition:.0%} where attrition starts (SUPPLY_THRESHOLD_FOR_ARMY_ATTRITION)")
        off = m.get("off") if isinstance(m.get("off"), list) else []
        why = m.get("why") if isinstance(m.get("why"), str) else ""
        if "overdrawn" in off and self.war and "overdrawn" not in why:
            self.add("warning", "supply.overdrawn", "manage.off",
                     "the overdrawn rule is off in a plan at war and manage.why does not say why: divisions stacked in "
                     "an overdrawn province all starve alike")

    def manage_convoys(self):
        """manage.convoys: sea supply with no convoy line rests on the convoy rule, which only puts idle dockyards on
        convoys: it must be on, with a share above 0, and the country must have a dockyard."""
        m = self.plan.get("manage")
        if not isinstance(m, dict) or self.convoy_item():
            return
        ports = {b for b, r in derive.building_costs(self.game).items() if r["port"]}
        st = self.plan.get("sea_transfer") if isinstance(self.plan.get("sea_transfer"), dict) else {}
        if not ({s for _, b, s in self.queued() if b in ports} or _ints(st.get("ports")) or self.overseas()):
            return
        off = m.get("off") if isinstance(m.get("off"), list) else []
        share = m.get("convoys_free", 0.1)
        if "convoys" in off or share == 0:
            why = "convoys is in manage.off" if "convoys" in off else "manage.convoys_free is 0"
            self.add("error", "manage.convoys", "manage",
                     f"the plan supplies by sea with no convoy production line and {why}: nothing builds convoys")
            return
        docks = self.facts.get("dockyards") or {}
        if docks and not docks.get("start") and not docks.get("planned"):
            self.add("error", "manage.convoys", "manage.convoys_free",
                     f"the plan supplies by sea with no convoy production line, and {self.tag} has no dockyard at the "
                     f"start and builds none: the convoy rule only puts idle dockyards on convoys, so it can only wake "
                     f"the player (trade for convoys, or build a dockyard)")

    def manage_fuel(self):
        """manage.fuel: the fuel floor against the game's penalty ratio, and a floor with no import allowed."""
        m = self.plan.get("manage")
        if not isinstance(m, dict) or "fuel" in (m.get("off") if isinstance(m.get("off"), list) else []):
            return
        floor = m.get("fuel_floor")
        if not isinstance(floor, (int, float)) or isinstance(floor, bool):
            return
        floor = floor / 100.0 if floor > 1 else floor
        penalty = derive.define(self.game, "FUEL_PENALTY_START_RATIO", None)
        if isinstance(penalty, (int, float)) and floor < penalty:
            self.add("warning", "manage.fuel", "manage.fuel_floor",
                     f"fuel_floor {floor:g} is below the game's FUEL_PENALTY_START_RATIO {penalty:g}: the armies fight "
                     f"with the out-of-fuel penalty before the rule imports oil")
        auto = self.plan.get("auto_import")
        allowed = auto is True or (isinstance(auto, int) and not isinstance(auto, bool)) or (
            isinstance(auto, dict) and auto.get("enabled") is not False)
        if not allowed:
            self.add("warning", "manage.fuel", "manage.fuel_floor",
                     "fuel_floor is set but auto_import allows no import: below the floor the rule can only wake the "
                     "player (set auto_import, or plan oil trade and refineries)")

    def alarm_blocks(self):
        """[(label, alarms object)]: the base alarms and those of phase and contingency overrides."""
        out = [("alarms", self.plan.get("alarms"))]
        for key in ("phases", "contingencies"):
            for j, p in enumerate(self.list_of(key)):
                then = p.get("then") if isinstance(p.get("then"), dict) else {}
                for label, ov in ((f"{key}[{j}].overrides", p.get("overrides")),
                                  (f"{key}[{j}].then.overrides", then.get("overrides"))):
                    if isinstance(ov, dict):
                        out.append((f"{label}.alarms", ov.get("alarms")))
        return [(label, a) for label, a in out if isinstance(a, dict)]

    def continuous_planning(self):
        """A campaign plan re-plans while it runs: `continuous.enabled` true. The campaign is read as the
        executor's session reads it (session_mode.rs plan_mode): the first nested mode of _validator, _meta,
        run_spec, _run_spec, else the top-level mode; only test or testing is no campaign."""
        mode = ""
        for key in ("_validator", "_meta", "run_spec", "_run_spec"):
            v = self.plan.get(key)
            if isinstance(v, dict) and isinstance(v.get("mode"), str) and v["mode"].strip():
                mode = v["mode"].strip().lower()
                break
        else:
            if isinstance(self.plan.get("mode"), str):
                mode = self.plan["mode"].strip().lower()
        if mode in ("test", "testing"):
            return
        c = self.plan.get("continuous")
        if isinstance(c, dict) and c.get("enabled") is True:
            return
        self.add("error", "plan.continuous", "continuous",
                 "a campaign plan without continuous planning on (continuous: {\"enabled\": true}): every revise "
                 "duty of the run then only wakes the player and the plan is never revised while the game runs; "
                 "turn it on (and run the stage writer, python -m hoi4_live.planner.stage RUN --watch), or mark "
                 "the plan as a test (_validator.mode \"test\")")

    def alarms_silenced(self):
        """An alarm switched off needs its reason next to it: `why` of the same alarms object names the code."""
        for label, block in self.alarm_blocks():
            why = block.get("why") if isinstance(block.get("why"), str) else ""
            words = set(re.findall(r"[A-Za-z0-9_]+", why))
            # a reason is more than the bare code: something has to be said about it
            said = len(words - set(block)) >= 3
            for code, v in block.items():
                if code in ("why", "note") or not (v is False or v is None):
                    continue
                if code in words and said:
                    continue
                extra = ""
                if code in ("research_slot_empty", "no_active_focus"):
                    extra = ("; this alarm already waits while the plan's lists own the slot (a slot the executor "
                             "fills next is not reported, a list that ran out raises the plan-exhausted alarm), so "
                             "an empty slot it reports is one nobody is filling")
                self.add("error", "alarms.silenced", f"{label}.{code}",
                         f"{code} is switched off and {label}.why "
                         f"{'does not name it' if why else 'is missing'}: keep the alarm (delete the key), or name "
                         f"{code} in {label}.why with the reason it must stay quiet{extra}")

    def unreadable(self):
        """Strategy predicates that can never hold while their atoms are unreadable (always unknown)."""
        table = self.table
        if not table:
            return
        spots = [(f"goal.predicates[{i}]", p) for i, p in enumerate(self.goal.get("predicates") or [])]
        spots += [(f"goal.fail_predicates[{i}]", p) for i, p in enumerate(self.goal.get("fail_predicates") or [])]
        for j, c in enumerate(self.list_of("checkpoints")):
            spots += [(f"checkpoints[{j}].must[{i}]", p) for i, p in enumerate(c.get("must") or [])]
        for j, p in enumerate(self.list_of("phases")):
            spots += [(f"phases[{j}].{k}", p[k]) for k in ("enter", "exit") if k in p]
        for j, c in enumerate(self.list_of("contingencies")):
            for k in ("when", "trigger"):
                if k in c:
                    spots.append((f"contingencies[{j}].{k}", c[k]))
        for where, pred in spots:
            if predicate_can_hold(pred, table)[0]:
                continue
            atoms, problems = parse_predicate(pred, table)
            if problems:
                continue  # validate_plan reports malformed predicates
            names = sorted({a["text"] for _, a in atoms if not a["readable"]})
            if names:
                self.add("warning", "predicates.unreadable", where,
                         f"can never hold: {', '.join(names)} cannot be read by the executor yet (always unknown); "
                         f"use a readable atom (x-atoms readable) or an any[] with one")

    def contingency_stall(self):
        """contingency.stall: a phase that only a contingency enters, overrides war.axes with nothing and
        has no exit. While its trigger holds no army attacks, so a trigger about ground lost is never
        undone (i18a, 1936: Italy held from January to November in 'recover Eritrea')."""
        entered = set()
        for c in self.list_of("contingencies"):
            then = c.get("then")
            entered.add(c.get("phase") or (then.get("phase") if isinstance(then, dict) else then))
        for j, ph in enumerate(self.list_of("phases")):
            axes = ((ph.get("overrides") or {}).get("war") or {}).get("axes", None)
            if ph.get("id") in entered and axes == [] and "exit" not in ph:
                self.add("error", "contingency.stall", f"phases[{j}]",
                         f"phase {ph.get('id')} (entered by a contingency) attacks nothing (war.axes []) and has "
                         f"no exit: while its trigger holds nothing retakes the ground; give it the lost states "
                         f"as axes or drop the axes override, and an exit")

    def production_changes(self):
        """production.replace and designs.decommission: line changes the executor cannot carry out."""
        g = self.game
        equip = g.equipment()
        unlocks = derive.equipment_unlocks(g)
        have = start_tech_set(g, self.meta)
        planned = {t for e in self.list_of("research_path") for t in e.get("techs") or [] if isinstance(t, str)}
        planned |= {t for t in self.plan.get("research_priority") or [] if isinstance(t, str)}
        start = derive.day(self.start)
        start_types = {r["type"] for r in self.start_lines()}
        lines = self.list_of("production")
        for i, x in enumerate(lines):
            new = x.get("replace")
            if new is None:
                continue
            eq, where = x.get("equipment"), f"production[{i}]"
            if not isinstance(new, str) or new not in equip:
                self.add("error", "production.replace", where, f"replace names unknown equipment {new}")
                continue
            if new == eq:
                self.add("error", "production.replace", where, f"replace names the line's own equipment {eq}")
                continue
            if x.get("remove"):
                self.add("error", "production.replace", where,
                         f"an entry both removes {eq} and replaces it with {new}: write one of the two")
                continue
            need = unlocks.get(new)
            if need and not need & have and not need & planned:
                self.add("error", "production.replace", where,
                         f"{new} is unlocked by {', '.join(sorted(need))}, none at the start or in the research plan: "
                         f"the executor finds no design of it and waits")
            d = derive.day(x.get("from")) or start
            earlier = any(y.get("equipment") == eq and not y.get("remove") and "replace" not in y
                          and (derive.day(y.get("from")) or start) <= d for y in lines)
            if isinstance(eq, str) and eq not in start_types and not earlier:
                self.add("warning", "production.replace", where,
                         f"no {eq} line runs on {derive.fmt(derive.date_of(d))} (start lines and earlier entries): "
                         f"the replace waits until one exists")
            link = derive.equipment_tier_link(g, eq, new) if isinstance(eq, str) else None
            if link in ("parent", "family") and x.get("switch_at_cover_days") is False and not x.get("switch_mature"):
                self.add("warning", "production.replace", where,
                         f"switch_at_cover_days false: if the {eq} line is mature the executor starts {new} on a "
                         f"separate line and the old line keeps building for good, so its factories never move")
        built = {str(x["design"]) for x in lines if x.get("design") is not None and not x.get("remove")}
        designs = self.list_of("designs")
        for i, e in enumerate(designs):
            old = e.get("decommission")
            if not old:
                continue
            where, name = f"designs[{i}]", e.get("name")
            if not isinstance(name, str) or not name.strip():
                self.add("error", "designs.decommission", where,
                         "decommission needs the item's `name`: the executor finds the new design by name and waits "
                         "for a line building it")
                continue
            keys = {str(e.get("id")), name}
            for ref in old:
                ref = str(ref)
                if ref in keys:
                    self.add("error", "designs.decommission", where, f"decommission names the item's own design {ref}")
                    continue
                users = [f"production[{j}]" for j, x in enumerate(lines)
                         if x.get("design") is not None and str(x["design"]) == ref and not x.get("remove")]
                users += [f"designs[{j}]" for j, y in enumerate(designs)
                          if j != i and y.get("production") and ref in {str(y.get("id")), str(y.get("name"))}]
                if users:
                    self.add("error", "designs.decommission", where,
                             f"decommission names {ref}, which {', '.join(users)} still puts on a line")
            if not e.get("production") and not keys & built:
                self.add("warning", "designs.decommission", where,
                         f"no line builds {name} (no `production` on the item, no production[].design naming it): "
                         f"the decommission waits for such a line for good")

    # ------------------------------------------------------------------ tactics research rules: helpers
    @property
    def world(self):
        if getattr(self, "_world_obj", None) is None:
            self._world_obj = world_of(self.game, self.meta)
        return self._world_obj

    def start_lines(self):
        """Production lines at the start (derive.start_production), [] without a tag."""
        return derive.start_production(self.world, self.tag) if self.tag else []

    def define(self, name, default):
        v = derive.define(self.game, name, default)
        return float(v) if isinstance(v, (int, float)) else default

    def phase_days(self):
        """{phase id: day its `enter` date fires} for the phases with a date in `enter`."""
        out = {}
        for p in self.list_of("phases"):
            ds = predicate_dates(p["enter"], self.table) if p.get("enter") is not None else []
            if ds:
                out[str(p.get("id"))] = derive.day(max(ds))
        return out

    def removal_days(self):
        """{equipment: [(production index, from day or None)]} of the remove entries."""
        out = defaultdict(list)
        for i, x in enumerate(self.list_of("production")):
            if x.get("remove") and isinstance(x.get("equipment"), str):
                out[x["equipment"]].append((i, derive.day(x.get("from")) if x.get("from") else None))
        return out

    def start_templates(self):
        """{name: {"regiments": {unit: n}, "support": [...], "regimental_support": [...]}} of the start OOBs."""
        return self.world.oob(self.tag)["templates"] if self.tag else {}

    def kept_start_templates(self):
        """Start templates the plan keeps fielding: army_layout and training templates, and the
        templates of start divisions the disband list does not name."""
        names = {t for e in self.list_of("army_layout") for t in e.get("templates") or [] if isinstance(t, str)}
        tr = self.plan.get("training")
        for line in tr if isinstance(tr, list) else [tr]:
            if isinstance(line, dict) and isinstance(line.get("template"), str):
                names.add(line["template"])
        db = self.plan.get("disband") if isinstance(self.plan.get("disband"), dict) else {}
        gone = {t for t in db.get("templates") or [] if isinstance(t, str)}
        if self.tag:
            names |= {d["template"] for d in self.world.oob(self.tag)["divisions"] if d["template"] not in gone}
        return names - {None}

    def used_families(self):
        """(equipment families the plan uses, reasons): template and kept start-template battalions,
        air_plan airframes, designs, stockpile targets, training guards and the plan's own lines."""
        g = self.game
        units = derive.unit_types(g)
        used = set()

        def need(names):
            for u in names:
                for eq in (units.get(u) or {}).get("need", {}):
                    used.add(derive.equipment_family(g, eq))

        for t in self.list_of("templates"):
            cols = template_columns(t.get("regiments")) or []
            need([u for c in cols for u in c] + list(t.get("support") or []) + list(t.get("regimental_support") or []))
        start = self.start_templates()
        for name in self.kept_start_templates():
            t = start.get(name)
            if t:
                need(list(t["regiments"]) + list(t["support"]) + list(t.get("regimental_support") or []))
        for e in self.list_of("air_plan"):
            if isinstance(e.get("airframe"), str):
                used.add(derive.equipment_family(g, e["airframe"]))
        for d in self.list_of("designs"):
            if isinstance(d.get("base"), str):
                used.add(derive.equipment_family(g, d["base"]))
        st = self.plan.get("stockpile_targets")
        for k in st if isinstance(st, dict) else {}:
            if k not in ("why", "note"):
                used.add(derive.equipment_family(g, k))
        tr = self.plan.get("training")
        for line in tr if isinstance(tr, list) else [tr]:
            guard = (line or {}).get("only_if_stockpile") if isinstance(line, dict) else None
            used.update(derive.equipment_family(g, k) for k in guard or {})
        rules = self.plan.get("training_rules")
        if isinstance(rules, dict) and isinstance(rules.get("only_if_stockpile"), dict):
            used.update(derive.equipment_family(g, k) for k in rules["only_if_stockpile"])
        for x in self.list_of("production"):
            if not x.get("remove"):
                for k in (x.get("equipment"), x.get("replace")):
                    if isinstance(k, str):
                        used.add(derive.equipment_family(g, k))
        return used

    # ------------------------------------------------------------------ production (tactics)
    def production_mature_switch(self):
        """A plan entry that moves an existing, mature line to another tier of its family (replace, a
        design on another tier, or a remove plus an add) instead of starting the new tier on new factories."""
        g = self.game
        start = derive.day(self.start)
        lines = self.list_of("production")
        since = {r["type"]: start - MATURE_DAYS for r in self.start_lines()}
        for x in lines:
            eq = x.get("equipment")
            if isinstance(eq, str) and not x.get("remove") and "replace" not in x and isinstance(x.get("factories"), int):
                d = derive.day(x.get("from")) or start
                since[eq] = min(since.get(eq, d), d)
        designs = {}
        for d in self.list_of("designs"):
            for k in ("id", "name"):
                if d.get(k) is not None:
                    designs[str(d[k])] = d
        keep = {"parent": ("PARENT", 30), "family": ("ARCHETYPE", 20)}
        base_eff = self.define("BASE_FACTORY_START_EFFICIENCY_FACTOR", 10)

        def kept(link):
            name, dflt = keep[link]
            key = f"BASE_FACTORY_EFFICIENCY_{name}_CHANGE_FACTOR"
            return self.define(key, dflt), key

        def mature(eq, d):
            return eq in since and d - since[eq] >= MATURE_DAYS

        for i, x in enumerate(lines):
            eq = x.get("equipment")
            if not isinstance(eq, str):
                continue
            d = derive.day(x.get("from")) or start
            when = derive.fmt(derive.date_of(d))
            new, how, item = None, None, {}
            if isinstance(x.get("replace"), str):
                new, how = x["replace"], "replace"
            elif x.get("design") is not None and isinstance((designs.get(str(x["design"])) or {}).get("base"), str):
                item = designs[str(x["design"])]
                new, how = item["base"], f"design {x['design']}"
            if new:
                link = derive.equipment_tier_link(g, eq, new)
                if link in keep and mature(eq, d):
                    pct, key = kept(link)
                    if x.get("switch_mature") or item.get("switch_mature"):
                        self.add("error", "production.mature_switch", f"production[{i}]",
                                 f"{how} with switch_mature switches the mature {eq} line to {new} on {when}, another "
                                 f"tier of {derive.equipment_family(g, eq)}: the line keeps {pct:g}% of its efficiency "
                                 f"({key}) and loses the unit in progress; drop switch_mature so {new} starts on new "
                                 f"or idle factories (3-5) and the {eq} line switches whole once its gear covers "
                                 f"switch_at_cover_days")
                    else:
                        cover = x.get("switch_at_cover_days", item.get("switch_at_cover_days", 30))
                        then = ("keeps building" if cover is False
                                else f"switches whole at {30 if cover is True else cover} days of old-gear cover")
                        self.add("info", "production.mature_switch", f"production[{i}]",
                                 f"{how} on the mature {eq} line on {when}: the executor starts {new} on a separate "
                                 f"line (3-5 factories) and the {eq} line {then}")
                continue
            if not x.get("remove") or not mature(eq, d):
                continue
            for j, y in enumerate(lines):
                ny = y.get("equipment")
                if j == i or y.get("remove") or not isinstance(ny, str) or not isinstance(y.get("factories"), int):
                    continue
                dy = derive.day(y.get("from")) or start
                link = derive.equipment_tier_link(g, eq, ny)
                if link in keep and abs(dy - d) <= SWITCH_MATCH_DAYS and not mature(ny, dy):
                    pct, key = kept(link)
                    self.add("error", "production.mature_switch", f"production[{i}]",
                             f"production[{i}] removes the mature {eq} line on {when} and production[{j}] adds {ny} "
                             f"({y['factories']} factories) on {derive.fmt(derive.date_of(dy))}: the factories restart "
                             f"at {base_eff:g}% (BASE_FACTORY_START_EFFICIENCY_FACTOR), worse than the {pct:g}% a "
                             f"switched line keeps ({key}); start {ny} on new factories and keep {eq} until its gear "
                             f"covers the need")

    def production_mods(self, d):
        """(output factor, efficiency cap %, efficiency gain factor, start efficiency %) on day d. Output: 1 +
        industrial_capacity_factory of the start ideas and laws, the dated politics picks, the focus path's ideas
        and the research path's techs on completion (economy.plan_events), plus the stability static modifier
        (stability_good_modifier / stability_bad_modifier scaled by the start stability's distance from 50%).
        Cap: BASE_FACTORY_MAX_EFFICIENCY_FACTOR + production_factory_max_efficiency_factor x 100; start:
        BASE_FACTORY_START_EFFICIENCY_FACTOR + production_factory_start_efficiency_factor x 100."""
        keys = ("industrial_capacity_factory", "production_factory_max_efficiency_factor",
                "production_factory_efficiency_gain_factor", "production_factory_start_efficiency_factor")
        if getattr(self, "_prod_mods", None) is None:
            steps = []
            try:
                # by name: run as a script (lint_plan.py PLAN, the strategist's gates) this module has no package,
                # and a relative import here failed into the except below, dropping every modifier
                conditions = __import__((__package__ or "hoi4facts") + ".conditions", fromlist=["Timeline"])
                economy = econmod
                tl = getattr(self, "_timeline", None) or conditions.Timeline(self)
                e = economy._Econ(self, tl)
                e.today, e.timed = tl.start, []
                steps.append((tl.start, tuple(e.total(k) for k in keys)))
                for day, kind, payload, _src in economy.plan_events(self, tl):
                    for end, name in [x for x in e.timed if x[0] <= day]:
                        e.ideas[name] = max(0, e.ideas[name] - 1)
                        e.timed.remove((end, name))
                    e.today = day
                    if kind in ("law", "idea+", "idea-", "idea_timed", "tech"):
                        e.apply(kind, payload)
                        steps.append((day, tuple(e.total(k) for k in keys)))
            except Exception:  # noqa: BLE001 - advisory: no modifiers then
                steps = []
            stab = ((self.world.country(self.tag).get("stability") or {}).get("v") if self.tag else None)
            stat = derive.static_modifiers(self.game)
            bonus = 0.0
            if isinstance(stab, (int, float)):
                good = (stat.get("stability_good_modifier") or {}).get(keys[0]) or 0.0
                bad = (stat.get("stability_bad_modifier") or {}).get(keys[0]) or 0.0
                bonus = good * (stab - 0.5) / 0.5 if stab > 0.5 else bad * (0.5 - stab) / 0.5
            self._prod_mods = (steps, bonus)
        steps, bonus = self._prod_mods
        m = (0.0, 0.0, 0.0, 0.0)
        for day, v in steps:
            if day > d:
                break
            m = v
        return (1.0 + m[0] + bonus, self.define("BASE_FACTORY_MAX_EFFICIENCY_FACTOR", 50) + 100.0 * m[1], m[2],
                self.define("BASE_FACTORY_START_EFFICIENCY_FACTOR", 10) + 100.0 * m[3])

    def efficiency(self, e0, begin, d):
        """Efficiency % on day d of factories at e0 % on day begin: each day it gains BASE_FACTORY_EFFICIENCY_GAIN
        x BASE_FACTORY_EFFICIENCY_BALANCE_FACTOR x (1 + production_factory_efficiency_gain_factor) x cap^2 / e
        / 100 up to the cap of that day (fitted to the pr3b run, 17 Nov 2026: lines at 40-65% grew 1.5-2.5
        points a month under caps of 50-75%)."""
        cache = self.__dict__.setdefault("_eff_paths", {})
        path = cache.setdefault((round(e0, 3), begin), [e0])
        if d - begin >= len(path):
            k = self.define("BASE_FACTORY_EFFICIENCY_GAIN", 1) * self.define("BASE_FACTORY_EFFICIENCY_BALANCE_FACTOR",
                                                                              0.1)
            e = path[-1]
            for day in range(begin + len(path), d + 1):
                _, cap, gain, _ = self.production_mods(day)
                e = min(cap, max(e, e + k * (1 + gain) * cap * cap / max(e, 1.0) / 100.0)) if e < cap else cap
                path.append(e)
        return path[max(0, d - begin)]

    def factory_speed(self, d):
        """IC a military factory makes a day at 100% efficiency on day d: POWERED_FACTORY_SPEED_MIL (the energy
        mechanic's speed; BASE_FACTORY_SPEED_MIL where a game has no such define) x the output factor
        (production_mods). The country is taken as powered: pr3b's Germany ran 5.3 IC at the start (4.5 x
        1.13 here) against 3.5 x 1.13 unpowered."""
        return self.define("POWERED_FACTORY_SPEED_MIL", self.define("BASE_FACTORY_SPEED_MIL", 3.5)) * \
            self.production_mods(d)[0]

    def factories_on_lines(self, d):
        """Military factories the plan's lines (and the start lines it keeps) hold on day d."""
        if getattr(self, "_on_lines", (None,))[0] != d:
            self.line_output(d)
        return self._on_lines[1]

    def line_output(self, d):
        """{equipment: units a day} of the military lines in force on day d: factories x factory_speed x
        efficiency / the unit's cost (force.unit_cost: a plan design with modules, the start variant, else the
        chassis or airframe plus the start variants' mean module cost, else build_cost_ic). A start line runs from its history efficiency (capped), and
        factories the plan puts on it on day 0 join at that efficiency; a new line, or factories added later,
        start at the start efficiency; all grow by `efficiency` to the cap of each day (production_mods: the
        plan's techs, ideas and laws). Calibrated against the measured pr3b run (within about 10%); resource
        shortages are left out."""
        g = self.game
        start = derive.day(self.start)
        _, cap0, _, base = self.production_mods(start)
        rows = derive.equipment_rows(g)
        removed = self.removal_days()
        start_lines = defaultdict(lambda: [0, 0.0])
        for r in self.start_lines():
            if (derive.equipment_domain(g, r["type"]) or "land") == "navy":
                continue
            gone = any(f is None or f <= d for _, f in removed.get(r["type"], []))
            if gone:
                continue
            n = int(r.get("factories") or 0)
            e = min(cap0, float(r.get("efficiency") or base))
            row = start_lines[r["type"]]
            row[1] = (row[1] * row[0] + e * n) / (row[0] + n) if row[0] + n else e
            row[0] += n
        first_day = {}
        for x in self.list_of("production"):
            eq = x.get("equipment")
            if isinstance(eq, str) and isinstance(x.get("factories"), int) and not x.get("remove") \
                    and "replace" not in x:
                first_day[eq] = min(first_day.get(eq, d), derive.day(x.get("from")) or start)
        planned = self.active_lines(d)
        speed = self.factory_speed(d)
        out = {}
        self._on_lines = (d, 0)
        for eq in set(planned) | set(start_lines):
            if self.factory_pool(eq) != "military":
                continue
            have, eff0 = start_lines.get(eq, (0, base))
            n = planned.get(eq, have)
            self._on_lines = (d, self._on_lines[1] + n)
            cost = forcemod.unit_cost(self, eq)[0] or (rows.get(eq) or {}).get("cost")
            if not cost:
                continue
            begin = min(d, first_day.get(eq, start))
            old = min(n, have) if eq in start_lines else 0
            joined = n - old if eq in start_lines and begin <= start else 0
            fresh = n - old - joined
            ic = speed * ((old + joined) * self.efficiency(eff0, start, d)
                          + fresh * self.efficiency(base, begin, d)) / 100.0
            if ic > 0:
                out[eq] = ic / cost
        # the executor's idle-factory feed (plan_manage.rs feed_choice): military factories on no plan line go to
        # the production_priority lines a few at a time (the line the divisions lack most, else in turn). The
        # forecast gives them to the active priority lines in turn, as new factories that joined over the last
        # IDLE_JOIN_DAYS (they come a few at a time as the construction finishes them)
        idle = self.idle_military(d)
        if idle > 0:
            feed = self.priority_lines(planned)
            if feed:
                begin = max(start, d - IDLE_JOIN_DAYS)
                eff = self.efficiency(base, begin, d)
                fed = {}
                for i in range(idle):
                    eq = feed[i % len(feed)]
                    fed[eq] = fed.get(eq, 0) + 1
                for eq, n in fed.items():
                    cost = forcemod.unit_cost(self, eq)[0] or (rows.get(eq) or {}).get("cost")
                    if cost:
                        out[eq] = out.get(eq, 0.0) + speed * n * eff / 100.0 / cost
                self._fed = (d, fed)
        return out

    def cut_by_priority(self, lines, excess):
        """Text naming the lines that stand short when `excess` factories are missing: the lines last in
        production_priority (unlisted lines last of all) lose factories first."""
        order = self.priority_lines(lines)
        rank = {eq: i for i, eq in enumerate(order)}
        cuts = []
        for eq in sorted(lines, key=lambda e: (-rank.get(e, len(order)), e)):
            if excess <= 0:
                break
            take = min(lines[eq], excess)
            excess -= take
            cuts.append(f"{eq} {lines[eq] - take} of {lines[eq]}")
        return ", ".join(cuts) or "none"

    def priority_lines(self, planned):
        """The active military lines in production_priority order (an entry is an equipment key or a prefix)."""
        out = []
        for pref in self.plan.get("production_priority") or []:
            if not isinstance(pref, str) or not pref:
                continue
            eq = next((k for k in sorted(planned) if k.startswith(pref) and self.factory_pool(k) == "military"
                       and k not in out), None)
            if eq:
                out.append(eq)
        return out

    def military_on(self, d):
        """Military factories on day d by the economy forecast (linear between its sample rows); None while it is
        being computed or when there is none."""
        if getattr(self, "_mil_busy", False):
            return None
        rows = getattr(self, "_mil_rows", None)
        if rows is None:
            self._mil_busy = True
            try:
                econ = __import__((__package__ or "hoi4facts") + ".lint_economy", fromlist=["forecast_of"])
                fc = econ.forecast_of(self)
                rows = sorted((derive.day(r["date"]), r["mil"]) for r in fc.get("rows") or [])
            except Exception:  # noqa: BLE001 - no forecast: no idle feed
                rows = []
            finally:
                self._mil_busy = False
            self._mil_rows = rows
        if not rows or d < rows[0][0]:
            return None
        prev = rows[0]
        for r in rows:
            if r[0] >= d:
                if r[0] == prev[0]:
                    return r[1]
                return prev[1] + (r[1] - prev[1]) * (d - prev[0]) / (r[0] - prev[0])
            prev = r
        return rows[-1][1]

    def idle_military(self, d):
        """Military factories the forecast has on day d beyond the plan's lines (0 without a forecast)."""
        if not self.tag or self.world is None or getattr(self, "_no_idle_feed", False):
            return 0
        mil = self.military_on(d)
        if mil is None:
            return 0
        return max(0, int(mil) - int(self._on_lines[1]))

    def production_balance(self):
        """production.balance: for every equipment family the start divisions need, the planned output
        against the start shortfall (each division's start_equipment_factor, less the stockpile: the history's,
        or the start snapshot's; stock beyond the shortfall counts against the losses)
        and the losses of the theatre's divisions at war (EQUIPMENT_LOSS_SHARE of their equipment a month),
        day by day to the goal deadline or the horizon."""
        if not self.tag:
            return
        g, w = self.game, self.world
        oob = w.oob(self.tag)
        units = w.sub_units()

        def need_of(t):
            need = Counter()
            for u, n in t["regiments"].items():
                for eq, a in ((units.get(u) or {}).get("need") or {}).items():
                    need[eq] += a * n
            for u in list(t["support"]) + list(t.get("regimental_support") or []):
                for eq, a in ((units.get(u) or {}).get("need") or {}).items():
                    need[eq] += a
            return need

        needs = {name: need_of(t) for name, t in oob["templates"].items()}
        theatre = set(self.theatre_states()) | set(_ints((self.plan.get("armies") or {}).get("states")
                                                         if isinstance(self.plan.get("armies"), dict) else []))
        theatre |= {e["state"] for e in self.list_of("army_layout") if isinstance(e.get("state"), int)}
        full, short, front, divs = Counter(), Counter(), Counter(), Counter()
        for dv in oob["divisions"]:
            need = needs.get(dv["template"]) or {}
            fill = dv.get("start_equipment_factor", 1.0)
            at_front = dv.get("state") in theatre
            for eq, a in need.items():
                full[eq] += a
                short[eq] += a * max(0.0, 1.0 - fill)
                if at_front:
                    front[eq] += a
                    divs[eq] += 1
        for s in w.country(self.tag).get("stockpile") or []:
            fam = derive.equipment_family(g, s.get("v"))
            if fam in short:
                short[fam] -= s.get("amount") or 0
        start = derive.day(self.start)
        ends = [d for d, _ in self.horizon()]
        end = min(ends) if ends else start + 365
        first, last, _ = self.war_window()
        if first is None and self.enemies():
            dates = [derive.day(e["by"]) for e in self.targets() if e.get("by") and derive.day(e["by"]) is not None]
            first = max(start, min(dates) - 60) if dates else None
            last = max(dates) if dates else None
        war_to = min(end, last if last is not None else end)
        targets = self.plan.get("stockpile_targets") if isinstance(self.plan.get("stockpile_targets"), dict) else {}
        rows, cache = {}, {}
        for fam in sorted(f for f in full if full[f] > 0):
            loss = front[fam] * EQUIPMENT_LOSS_SHARE / 30.0
            # the stock beyond the start shortfall is equipment in hand: it covers losses before any line does
            # (it was discarded here, so a save with 76,977 rifles in store read as short of 107)
            balance = -short[fam]
            made = lost = 0.0
            covered = start if balance >= 0 else None
            worst = balance
            for d in range(start, end + 1):
                if d not in cache:
                    cache[d] = self.line_output(d)
                out = sum(v for eq, v in cache[d].items() if derive.equipment_family(g, eq) == fam)
                at_war = first is not None and first <= d <= war_to
                made += out
                lost += loss if at_war else 0.0
                balance += out - (loss if at_war else 0.0)
                worst = min(worst, balance)
                if covered is None and balance >= 0:
                    covered = d
                elif balance < 0:
                    covered = None
            row = {"divisions_need": round(full[fam]), "start_shortfall": round(max(0.0, short[fam])),
                   "start_stock_beyond_need": round(max(0.0, -short[fam])),
                   "front_need": round(front[fam]), "front_divisions": divs[fam],
                   "loss_per_month": round(loss * 30, 1), "made": round(made), "lost": round(lost),
                   "end_balance": round(balance), "covered": derive.fmt(derive.date_of(covered)) if covered else None}
            rows[fam] = row
            war_days = (war_to - first) if first is not None else 0
            if made <= 0 and (row["start_shortfall"] > 0 or (front[fam] and war_days > 0) or fam in targets):
                why = []
                if row["start_shortfall"]:
                    why.append(f"the start divisions are {row['start_shortfall']} short")
                if front[fam] and war_days > 0:
                    why.append(f"the {divs[fam]} theatre divisions that need it ({row['front_need']} in their "
                               f"templates) lose about {row['loss_per_month']:g} a month at war "
                               f"({EQUIPMENT_LOSS_SHARE:.0%} a month assumed)")
                if fam in targets:
                    why.append(f"stockpile_targets asks for {targets[fam]} days of it")
                self.add("error", "production.balance", "production",
                         f"no production line builds {fam}, yet " + "; ".join(why) + ": every loss is permanent "
                         f"and the divisions fight under-equipped; give it a line from day 0 sized to the losses "
                         f"(or change the templates that use it)")
            elif balance < 0 and self.beyond_industry(fam, cache, start, end, row):
                pass
            elif balance < 0:
                self.add("error", "production.balance", "production",
                         f"{fam}: the planned lines make about {row['made']} by "
                         f"{derive.fmt(derive.date_of(end))} (with {row['start_stock_beyond_need']} in stock beyond "
                         f"the divisions' need) against a start shortfall of {row['start_shortfall']} "
                         f"and about {row['lost']} lost at war ({EQUIPMENT_LOSS_SHARE:.0%} a month of the "
                         f"{divs[fam]} theatre divisions' {row['front_need']}): {-row['end_balance']} short at the "
                         f"end; add factories to its line or start it earlier")
            elif first is not None and covered is not None and covered - first > BALANCE_DAYS:
                self.add("error" if covered - first > BALANCE_ERROR_DAYS else "warning", "production.balance",
                         "production",
                         f"{fam}: the planned lines cover the start shortfall and the losses only from "
                         f"{row['covered']}, {covered - first} days into the war: the armies fight under-equipped "
                         f"until then; add factories to its line from day 0")
        self.facts["equipment_balance"] = {"loss_share_per_month": EQUIPMENT_LOSS_SHARE,
                                           "efficiency": "Lint.efficiency: + gain x balance x cap^2 / e a day "
                                                         "to the cap of the day", "families": rows}

    def beyond_industry(self, fam, cache, start, end, row):
        """True (and a warning) when every military factory the country has and plans, on the family's line at
        the maximum efficiency from day 0, still could not make the start shortfall and the losses: no line
        size closes that gap, so it is not a production error but a force the economy cannot equip (fewer or
        smaller divisions, purchases, imports, captured equipment)."""
        mils = self.facts.get("military_factories") or {}
        total = (mils.get("start") or 0) + (mils.get("planned") or 0)
        g = self.game
        rows = derive.equipment_rows(g)
        costs = [(rows.get(eq) or {}).get("cost") for out in cache.values() for eq in out
                 if derive.equipment_family(g, eq) == fam]
        costs = [c for c in costs if c]
        if not total or not costs:
            return False
        speed = self.factory_speed(end)
        cap = self.production_mods(end)[1]
        ceiling = total * speed * cap / 100.0 / min(costs) * (end - start + 1)
        need = row["start_shortfall"] + row["lost"]
        if ceiling >= need:
            return False
        row["industry_ceiling"] = round(ceiling)
        self.add("warning", "production.balance", "production",
                 f"{fam}: {row['start_shortfall']} short at the start and about {row['lost']} lost at war, more than "
                 f"all {total} military factories could make on it by {derive.fmt(derive.date_of(end))} "
                 f"(about {round(ceiling)} at full efficiency from day 0); the plan's lines make about {row['made']}. "
                 f"No line closes this: size the army to what the industry equips (disband or merge divisions, "
                 f"lighter templates) and use purchases, imports and captured equipment; say how in plan.md")
        return True

    def finishing_lines(self, d):
        """{equipment: finish day} of the start lines that on day d only complete a unit in progress: the
        game would finish the unit first (unit_finish) and the plan removes the line afterwards, as
        production.in_progress asks. Such a line is no choice of the posture: the cull rule leaves it
        alone until the unit is done and posture.shares does not count it."""
        removed = self.removal_days()
        out = {}
        for eq in sorted({r["type"] for r in self.start_lines()}):
            if eq not in removed or any(f is None or f <= d for _, f in removed[eq]):
                continue  # kept for good, or gone by d
            fin = self.unit_finish(eq)
            if fin and d < fin[0]:
                out[eq] = fin[0]
        return out

    def production_cull(self):
        """Start lines the plan never uses and does not remove; lines of a domain the force posture gives 0%."""
        g = self.game
        lines = self.start_lines()
        removed = self.removal_days()
        nv = self.plan.get("navy")
        naval_used = isinstance(nv, dict) and nv.get("posture") != "none"
        used = self.used_families()
        prefixes = [p for p in self.plan.get("production_priority") or [] if isinstance(p, str) and p]
        types = derive.equipment_types(g)
        mot = self.war.get("motorization")
        sea = bool(self.overseas()) or isinstance(self.plan.get("sea_transfer"), dict)
        air = self.plan.get("air") if isinstance(self.plan.get("air"), dict) else {}
        air_any = bool(air.get("war_missions")) and not self.list_of("air_plan")
        by_eq = defaultdict(list)
        for r in lines:
            by_eq[r["type"]].append(r)
        rows = []
        for eq, rs in sorted(by_eq.items()):
            dom = derive.equipment_domain(g, eq) or "land"
            if eq in removed:
                continue
            if dom == "navy" and nv is None:
                continue  # navy.required asks for the naval plan first
            t = types.get(eq, set())
            if derive.equipment_family(g, eq) in used or any(eq.startswith(p) for p in prefixes) \
                    or (dom == "navy" and naval_used and "convoy" not in t) or (dom == "air" and air_any) \
                    or ("motorized" in t and isinstance(mot, (int, float)) and mot > 0) or ("convoy" in t and sea):
                continue
            n = sum(int(r.get("factories") or 0) for r in rs)
            names = sorted({r["version"] for r in rs if r.get("version")})
            fin = self.unit_finish(eq)
            rows.append(eq)
            what = ("dockyards" if n != 1 else "dockyard") if dom == "navy" else \
                ("military factories" if n != 1 else "military factory")
            self.add("error", "production.cull", f"start line {eq}",
                     f"start line {eq}{' (' + ', '.join(names) + ')' if names else ''} keeps {n} {what} on {dom} "
                     f"equipment that no template, air wing, fleet or stockpile target of the plan uses; remove it at "
                     f"the start or a phase change (production[] {{equipment, remove: true}}"
                     + (f", from {derive.fmt(derive.date_of(fin[0]))} when its unit in progress is done" if fin else "")
                     + ") and give the factories to a kept start line")
        self.facts["unused_start_lines"] = rows
        fp = self.plan.get("force_posture")
        if not isinstance(fp, dict):
            return
        days = self.phase_days()
        start = derive.day(self.start)
        for j, ph in enumerate(fp.get("phases") or []):
            if not isinstance(ph, dict):
                continue
            zero = [k for k in ("land", "air", "navy") if ph.get(k) == 0]
            d = start if ph.get("phase") == "base" else days.get(str(ph.get("phase")))
            if not zero or d is None:
                continue
            finishing = self.finishing_lines(d)
            live = {eq: n for eq, n in self.active_lines(d).items() if eq not in finishing}
            for eq, rs in by_eq.items():
                if eq not in finishing and not any(f is None or f <= d for _, f in removed.get(eq, [])):
                    live[eq] = live.get(eq, 0) + sum(int(r.get("factories") or 0) for r in rs)
            for dom in zero:
                hit = sorted(eq for eq, n in live.items() if n and (derive.equipment_domain(g, eq) or "land") == dom)
                if hit:
                    self.add("error", "production.cull", f"force_posture.phases[{j}]",
                             f"phase {ph.get('phase')} gives {dom} 0% but lines {', '.join(hit)} build {dom} "
                             f"equipment on {derive.fmt(derive.date_of(d))}: remove them by then")

    def production_day0(self):
        """Free (and freed) military factories at the start not put on kept start lines before the
        first unpause (factories added to a start line on day 0 join at its efficiency)."""
        g = self.game
        mils = (self.facts.get("military_factories") or {}).get("start")
        lines = [r for r in self.start_lines() if (derive.equipment_domain(g, r["type"]) or "land") != "navy"]
        if mils is None or not self.tag:
            return
        start = derive.day(self.start)
        on_lines = defaultdict(int)
        for r in lines:
            on_lines[r["type"]] += int(r.get("factories") or 0)
        free = max(0, mils - sum(on_lines.values()))
        gone = {eq for eq, rows in self.removal_days().items() if any(f is None or f <= start for _, f in rows)}
        freed = sum(n for eq, n in on_lines.items() if eq in gone)
        kept = {eq: n for eq, n in on_lines.items() if eq not in gone}
        want = defaultdict(int)
        new = {}
        for x in self.list_of("production"):
            eq = x.get("equipment")
            d = derive.day(x.get("from")) if x.get("from") else start
            if not isinstance(eq, str) or x.get("remove") or "replace" in x or d is None or d > start \
                    or not isinstance(x.get("factories"), int):
                continue
            if eq in kept:
                want[eq] += x["factories"]
            else:
                new[eq] = new.get(eq, 0) + x["factories"]
        pool = free + freed
        added = sum(max(0, n - kept[eq]) for eq, n in want.items())
        left = pool - min(pool, added)
        self.facts["day0"] = {"military_factories": mils, "on_start_lines": sum(on_lines.values()), "free": free,
                              "freed": freed, "to_start_lines": min(pool, added), "new_lines": new}
        if left <= 0:
            return
        msg = (f"{left} of the {pool} free military factories at the start ({mils} military factories, "
               f"{sum(on_lines.values())} on start lines" + (f", {freed} freed by start removals" if freed else "")
               + f") {'is' if left == 1 else 'are'} not put on kept start lines before the first unpause; a factory "
               f"added to a start line on day 0 joins at the line's efficiency")
        if new:
            msg += (f", while the new line(s) {', '.join(f'{k} ({n})' for k, n in sorted(new.items()))} take day-0 "
                    f"factories at the base {self.define('BASE_FACTORY_START_EFFICIENCY_FACTOR', 10):g}%")
        useful = sorted(set(kept) - set(self.facts.get("unused_start_lines") or []))
        msg += f"; size up kept start lines ({', '.join(useful) or 'none kept'}) in production"
        self.add("error", "production.day0", "production", msg)

    def unit_finish(self, eq):
        """(finish day, progress, start line, threshold) of the latest unit in progress on the start
        lines of eq that the game itself would finish first (ships and expensive items past 10%, cheap
        ones past 75%: PRODUCTION_MAX_PROGRESS_TO_SWITCH_NAVAL, PRODUCTION_WAIT_TO_FINISH_IF_*), at the
        base factory speed; None when no such unit is known."""
        g = self.game
        cost = (derive.equipment_rows(g).get(eq) or {}).get("cost")
        naval = (derive.equipment_domain(g, eq) or "land") == "navy"
        start = derive.day(self.start)
        out = []
        for r in self.start_lines():
            p, n = r.get("progress"), r.get("factories") or 0
            if r["type"] != eq or p is None or not cost or not n:
                continue
            if naval:
                per_day = n * self.define("BASE_FACTORY_SPEED_NAV", 2.0)
                cut = self.define("PRODUCTION_MAX_PROGRESS_TO_SWITCH_NAVAL", 0.1)
            else:
                eff = r.get("efficiency") or self.define("BASE_FACTORY_START_EFFICIENCY_FACTOR", 10)
                per_day = n * self.factory_speed(start) * eff / 100.0
                # the game's line between expensive and cheap items: fewer than one a week
                cut = self.define("PRODUCTION_WAIT_TO_FINISH_IF_EXPENSIVE", 0.1) if cost / per_day > 7 else \
                    self.define("PRODUCTION_WAIT_TO_FINISH_IF_CHEAP", 0.75)
            if p > cut:
                out.append((start + int(math.ceil((1 - p) * cost / per_day)), p, r, cut))
        return max(out, key=lambda f: f[0]) if out else None

    def production_in_progress(self):
        """A removal that throws away a unit in progress: a naval or expensive start line whose unit is
        past the game's finish threshold, removed before it is done or without a `from`; a naval line
        removed without a `from`."""
        g = self.game
        for i, x in enumerate(self.list_of("production")):
            eq = x.get("equipment")
            if not x.get("remove") or not isinstance(eq, str):
                continue
            naval = (derive.equipment_domain(g, eq) or "land") == "navy"
            frm = derive.day(x.get("from")) if x.get("from") else None
            fin = self.unit_finish(eq)
            if fin:
                end, p, r, cut = fin
                if frm is None or frm < end:
                    what = f"{r.get('version') or eq} ({p:.0%} done on {int(r.get('factories') or 0)} " \
                           f"{'dockyards' if naval else 'factories'})"
                    self.add("error", "production.in_progress", f"production[{i}]",
                             f"removing {eq} {'at once' if frm is None else 'on ' + derive.fmt(derive.date_of(frm))} "
                             f"throws away {what}, which finishes about {derive.fmt(derive.date_of(end))}"
                             + (" (hull cost only: the full design takes longer)" if naval else "")
                             + f"; give `from` on or after that date (the game itself keeps an item past "
                               f"{cut * 100:g}% done)")
            elif naval and frm is None:
                self.add("warning", "production.in_progress", f"production[{i}]",
                         f"removing naval line {eq} needs a `from` date after its ship in progress finishes; the "
                         f"executor waits without one")

    def production_naval_cap(self):
        """A naval line asking for more dockyards than one line takes (capital ships 5, convoys 15, others 10)."""
        g = self.game
        types = derive.equipment_types(g)
        for i, x in enumerate(self.list_of("production")):
            eq = x.get("equipment")
            n = x.get("factories")
            if not isinstance(eq, str) or not isinstance(n, int) or derive.equipment_domain(g, eq) != "navy":
                continue
            t = types.get(eq, set())
            key, dflt = (("CAPITAL_SHIP_MAX_NAV_FACTORIES_PER_LINE", 5) if t & {"capital_ship", "carrier"} else
                         ("CONVOY_MAX_NAV_FACTORIES_PER_LINE", 15) if "convoy" in t else
                         ("FLOATING_HARBOR_MAX_NAV_FACTORIES_PER_LINE", 5) if "floating_harbor" in t else
                         ("DEFAULT_MAX_NAV_FACTORIES_PER_LINE", 10))
            cap = self.define(key, dflt)
            if n > cap:
                self.add("error", "production.naval_cap", f"production[{i}]",
                         f"{eq} asks for {n} dockyards but one line takes at most {cap:g} ({key}); split it into "
                         f"{int(math.ceil(n / cap))} lines")

    # ------------------------------------------------------------------ army (tactics)
    def theatre_states(self):
        out = set(_ints(self.war.get("theatre"))) | self.axis_states() | {e["state"] for e in self.targets()
                                                                           if isinstance(e.get("state"), int)}
        return sorted(out or {e["state"] for e in self.list_of("army_layout") if isinstance(e.get("state"), int)})

    def army_width_terrain(self):
        """Template widths far from the best fill of the theatre's terrain mix, or of its main terrain
        (over-width and stacking penalties included): the plan's templates, and the start templates
        its armies field."""
        g = self.game
        mix = derive.terrain_mix(g, self.theatre_states())
        if not mix:
            return
        scores = derive.width_scores(g, mix)
        best = max(scores.values())
        top = sorted(scores, key=lambda w: (-scores[w], w))[:3]
        main = max(mix, key=lambda t: (mix[t], t))
        main_best = max(derive.terrain_fill(g, w, main) for w in scores)
        units = derive.unit_types(g)
        mixtext = ", ".join(f"{t} {s:.0%}" for t, s in sorted(mix.items(), key=lambda kv: -kv[1]))
        tail = (f"width {top[0]} fills {scores[top[0]]:.2f} ({', '.join(f'{w} {scores[w]:.2f}' for w in top[1:])}), "
                f"the best on {main} {main_best:.2f}; terrain {mixtext}")
        self.facts["width_fill"] = {"mix": mix, "best": {str(w): scores[w] for w in top}, "main": main}

        def judge(width):
            """(severity or None, theatre fill, main-terrain fill)."""
            if not width:
                return None, None, None
            s, m = derive.width_score(g, width, mix), derive.terrain_fill(g, width, main)
            gap = max(best - s, main_best - m)
            if gap < WIDTH_WARN - 1e-9:
                return None, s, m
            return ("error" if gap >= WIDTH_ERROR - 1e-9 else "warning"), s, m

        edited = set()
        for i, t in enumerate(self.list_of("templates")):
            if isinstance(t.get("base"), str):
                edited.add(t["base"])
            if t.get("role") == "garrison":
                continue
            width = derive.template_width(g, template_columns(t.get("regiments")) or [])
            sev, s, m = judge(width)
            if sev:
                self.add(sev, "army.width_terrain", f"templates[{i}] {t.get('id', t.get('name'))}",
                         f"width {width:g} fills the theatre's battles at {s:.2f} ({main} {m:.2f}) after the over-width "
                         f"and stacking penalties; {tail}")
        start = self.start_templates()
        names = {n for e in self.list_of("army_layout") if e.get("role") != "garrison"
                 for n in e.get("templates") or [] if isinstance(n, str)} - edited
        bad, worst = [], None
        for name in sorted(names):
            t = start.get(name)
            if not t or any(u not in units for u in t["regiments"]):
                continue
            width = sum(units[u]["width"] * n for u, n in t["regiments"].items()) + \
                sum((units.get(x) or {}).get("width", 0) for x in list(t["support"]) + list(t.get("regimental_support") or []))
            sev, s, m = judge(width)
            if sev:
                bad.append(f"{name} width {width:g} (fill {s:.2f}, {main} {m:.2f})")
                worst = "error" if "error" in (sev, worst) else "warning"
        if bad:
            snap = getattr(self, "snapshot", None)
            pool = (snap or {}).get("experience") if isinstance(snap, dict) else None
            missing = (" The plan starts from a save whose army experience pool is not read (start snapshot field "
                       "experience.army: no read tool returns it, a bridge read): the edit's price against the pool "
                       "cannot be checked here, the error stands until the plan edits or says why not"
                       if snap and not (isinstance(pool, dict) and isinstance(pool.get("army"), (int, float))) else "")
            self.add(worst, "army.width_terrain", "army_layout",
                     f"start templates the armies field fill the theatre's battles poorly: {'; '.join(bad)}; {tail}: "
                     f"plan templates near the best width (templates[] with base) or merge the small divisions"
                     + missing)

    def army_width_stack(self):
        """Line and armour template widths against the battle width of the theatre's main terrain at 1 and 2
        attack directions (combat_width + combat_support_width per extra direction, common/terrain), at the stack
        the game builds: an army with more divisions than one battle holds keeps feeding divisions in while the
        over-width stays within COMBAT_OVER_WIDTH_PENALTY_MAX, and every division in it then attacks at the
        over-width penalty (COMBAT_OVER_WIDTH_PENALTY per 1% over). A width whose full stack passes the battle by
        half the over-width cap or more warns, unless every operation caps the stack per province at the divisions
        that fit."""
        g = self.game
        mix = derive.terrain_mix(g, self.theatre_states())
        if not mix:
            return
        main = max(mix, key=lambda t: (mix[t], t))
        tw = derive.terrain_widths(g).get(main)
        if not tw:
            return
        k = derive._width_defines(g)
        per = abs(k["COMBAT_OVER_WIDTH_PENALTY"]) or 1.0
        over_max = abs(k["COMBAT_OVER_WIDTH_PENALTY_MAX"]) / per   # the over-width share at the cap
        caps = []
        for o in self.list_of("operations"):
            st = o.get("stacking")
            on = st is not False and not (isinstance(st, dict) and st.get("enabled") is False)
            caps.append(st.get("max_per_province", 11) if on and isinstance(st, dict) else (11 if on else None))
        for i, t in enumerate(self.list_of("templates")):
            if t.get("role") not in ("line", "armour", "assault", "mobile", None):
                continue
            width = derive.template_width(g, template_columns(t.get("regiments")) or [])
            if not width:
                continue
            rows, worst, fits = [], 0.0, []
            for d in (1, 2):
                battle = tw["width"] + tw["support"] * (d - 1)
                fit = max(1, int(battle // width))
                full = max(fit, int((battle * (1 + over_max) + 0.5) // width))
                over = full * width / battle - 1
                worst = max(worst, over)
                fits.append(fit)
                rows.append(f"{d} direction{'s' if d > 1 else ''}: battle {battle:g}, {fit} fit "
                            f"({fit * width / battle:.0%}), the full stack {full} x {width:g} = {full * width:g} "
                            f"({over:+.0%})")
            if worst < over_max / 2 - 1e-9:
                continue
            if caps and all(c is not None and c <= min(fits) for c in caps):
                continue
            self.add("warning", "army.width_stack", f"templates[{i}] {t.get('id', t.get('name'))}",
                     f"width {width:g} on {main} (the theatre's main terrain, {mix[main]:.0%}; combat width "
                     f"{tw['width']:g} + {tw['support']:g} per extra direction): " + "; ".join(rows) + ": the game "
                     f"feeds divisions in up to {over_max:.0%} over width and each then attacks "
                     f"{per:g}% weaker per 1% over; cap the stack per battle at {min(fits)} (operations[].stacking "
                     f"max_per_province) or pick a width that divides the battle width")

    # ------------------------------------------------------------------ war (tactics)
    def war_blocks(self):
        """[(label, war object)]: war, war_by_phase entries and phases / contingencies overrides.war."""
        out = [("war", self.war)] if self.war else []
        wbp = self.plan.get("war_by_phase")
        if isinstance(wbp, dict):
            out += [(f"war_by_phase.{k}", v) for k, v in wbp.items() if isinstance(v, dict)]
        for key in ("phases", "contingencies"):
            for j, p in enumerate(self.list_of(key)):
                ov = p.get("overrides")
                if isinstance(ov, dict) and isinstance(ov.get("war"), dict):
                    out.append((f"{key}[{j}].overrides.war", ov["war"]))
        return out

    def war_schema(self):
        return ((((self.schema or {}).get("definitions") or {}).get("war") or {}).get("properties") or {})

    def war_key(self, pattern, numeric=True):
        """The war key of the schema whose name matches pattern (numeric ones only), else None."""
        for k, v in self.war_schema().items():
            if re.search(pattern, k) and (not numeric or v.get("type") in ("number", "integer")):
                return k
        return None

    def schema_default(self, key, fallback):
        prop = self.war_schema().get(key) or {}
        if isinstance(prop.get("default"), (int, float)) and not isinstance(prop.get("default"), bool):
            return float(prop["default"])
        desc = str(prop.get("description") or "")
        m = re.search(r"default\s+(-?\d+(?:\.\d+)?)", desc)
        return float(m.group(1)) if m else fallback

    @staticmethod
    def share(v):
        """A fraction from a fraction or a percent (values above 1 are percent)."""
        return v / 100.0 if v > 1 else float(v)

    def offensives(self):
        return bool(self.targets()) or bool(self.axis_states())

    def war_supply_floor(self):
        """war.supply_floor below the supply where attrition starts, or the attack threshold below 50%."""
        if not self.war:
            return
        attrition = self.define("SUPPLY_THRESHOLD_FOR_ARMY_ATTRITION", 0.35)
        attack_key = self.war_key(r"attack.*supply|supply.*attack")
        for label, w in self.war_blocks():
            base = label == "war"
            if "supply_floor" not in w and not base:
                continue
            raw = w.get("supply_floor", self.schema_default("supply_floor", 25))
            if not isinstance(raw, (int, float)):
                continue
            floor = self.share(raw)
            attack = floor
            if attack_key and isinstance(w.get(attack_key), (int, float)):
                attack = self.share(w[attack_key])
            src = f"war.supply_floor {raw:g}" + ("" if "supply_floor" in w else " (the executor default)")
            if floor < attrition:
                self.add("error", "war.supply_floor", f"{label}.supply_floor",
                         f"{src}: armies rest only below {floor:.0%} supply, so they keep fighting under the "
                         f"{attrition:.0%} where attrition starts (SUPPLY_THRESHOLD_FOR_ARMY_ATTRITION) and an "
                         f"attacker out of supply loses attack and defence; set it to 50 (no new offensive below "
                         f"50%, stop below 35%)")
            elif attack < ATTACK_SUPPLY:
                self.add("warning", "war.supply_floor", f"{label}.{attack_key or 'supply_floor'}",
                         f"{(attack_key or 'supply_floor')} {attack:.0%}: new offensives start below "
                         f"{ATTACK_SUPPLY:.0%} supply; set the attack threshold to 50")

    def war_planning_wait(self):
        """Offensives executed with no planning wait: direct moves, or no wait key / a wait of 0."""
        if not self.war or not self.offensives():
            return
        gain = self.define("PLANNING_GAIN", 0.02)
        cap = self.define("PLANNING_MAX", 0.3)
        full = int(math.ceil(cap / gain)) if gain else 15
        key = self.war_key(r"^plan(ning)?_(days|wait)")
        why = (f"a battle plan gains {gain:.0%} planning a day up to {cap:.0%} after {full} days (PLANNING_GAIN, "
               f"PLANNING_MAX); manual orders lose {self.define('PLAYER_ORDER_PLANNING_DECAY', 0.03):.0%} a day")
        if self.war.get("direct_moves") is True:
            self.add("warning", "war.planning_wait", "war.direct_moves",
                     f"offensives are direct moves, so no planning builds before an attack: {why}; use battle "
                     f"plans and wait 12-{full} days after drawing them")
            return
        if "planning_wait" in self.war_schema():
            if self.war.get("planning_wait") is False:
                self.add("error", "war.planning_wait", "war.planning_wait",
                         f"war.planning_wait false: offensives execute the tick after drawing them; {why}")
                return
            days = self.war.get("planning_max_days", self.schema_default("planning_max_days", full))
            if isinstance(days, (int, float)) and not isinstance(days, bool) and days < full * 2 / 3:
                self.add("warning", "war.planning_wait", "war.planning_max_days",
                         f"war.planning_max_days {days:g} builds {min(cap, days * gain):.0%} planning of "
                         f"{cap:.0%}: {why}")
            return
        if key:
            v = self.war.get(key)
            if not isinstance(v, (int, float)) or v <= 0:
                self.add("error", "war.planning_wait", f"war.{key}",
                         f"offensives execute with no planning wait (war.{key} {'missing' if v is None else v}): "
                         f"{why}; wait 12-{full} days")
            elif v < full * 2 / 3:
                self.add("warning", "war.planning_wait", f"war.{key}",
                         f"war.{key} {v:g} days builds {min(cap, v * gain):.0%} planning of {cap:.0%}: {why}")
            return
        self.add("info", "war.planning_wait", "war",
                 f"the executor executes an offensive the tick after drawing it (no planning-wait key yet): {why}; "
                 f"name the 12-{full} day wait in a brief line")

    def war_pocket_threshold(self):
        """Pocket fall-back above 50% hostile share (or switched off)."""
        if not self.war:
            return
        key = self.war_key(r"pocket")
        for label, w in self.war_blocks():
            if w.get("avoid_pockets") is False:
                self.add("error", "war.pocket_threshold", f"{label}.avoid_pockets",
                         "the pocket fall-back is off: an encircled army gets no manpower, equipment or fuel and "
                         f"loses its HQ general; keep it on and fall back at {POCKET_SHARE:.0%} hostile share")
            if key and isinstance(w.get(key), (int, float)) and self.share(w[key]) > POCKET_SHARE:
                self.add("error", "war.pocket_threshold", f"{label}.{key}",
                         f"pocket fall-back at {self.share(w[key]):.0%} hostile share fires after the neck closes; "
                         f"fall back at {POCKET_SHARE:.0%} or when the neck to the rear is 2 own provinces or fewer")
        if key and not isinstance(self.war.get(key), (int, float)):
            dflt = self.schema_default(key, EXECUTOR_POCKET_SHARE)
            if self.share(dflt) > POCKET_SHARE:
                self.add("warning", "war.pocket_threshold", f"war.{key}",
                         f"war.{key} unset: the default {self.share(dflt):.0%} hostile share is late; set "
                         f"{POCKET_SHARE:.0%}")
        elif not key and self.war.get("avoid_pockets") is not False and self.offensives():
            self.add("info", "war.pocket_threshold", "war",
                     f"the executor falls back at the {EXECUTOR_POCKET_SHARE:.0%} hostile share of the armies read "
                     f"(no threshold key yet); {POCKET_SHARE:.0%} or a neck of 2 own provinces belongs in a brief line")

    def war_encircle(self):
        """Encirclement operations off, or set so they can never start."""
        if not self.war or not self.offensives() or "encircle" not in self.war_schema():
            return
        why = ("a cut-off division loses supply and organisation and is destroyed when its last province falls; "
               "pockets end land wars faster and cheaper than frontal pushes")
        for label, w in self.war_blocks():
            enc = w.get("encircle")
            if enc is False or (isinstance(enc, dict) and enc.get("enabled") is False):
                self.add("warning", "war.encircle", f"{label}.encircle",
                         f"encirclement is off while the plan attacks: {why}; leave it on (boldness cautious if the "
                         f"front is thin)")
                continue
            if w.get("direct_moves") is True:
                self.add("warning", "war.encircle", f"{label}.direct_moves",
                         f"direct moves switch encirclement off (pincers need battle plans and the planning wait): {why}")
            if not isinstance(enc, dict):
                continue
            strike = [e for e in self.list_of("army_layout") if isinstance(e, dict) and e.get("role") != "guard"]
            hints = {e.get("name_hint") for e in self.list_of("army_layout") if isinstance(e, dict)}
            keep = enc.get("keep_free")
            if isinstance(keep, int) and strike and len(strike) - keep < 2:
                self.add("error", "war.encircle", f"{label}.encircle.keep_free",
                         f"keep_free {keep} leaves {max(0, len(strike) - keep)} of {len(strike)} strike roles to "
                         f"commit: a pocket needs two arms, so no operation can start")
            known = hints | set((w.get("guards") or {}).keys()) | set(w.get("reserve") or [])
            for a in enc.get("armies") or []:
                if strike and isinstance(a, str) and a not in known and not re.match(r"^\D+ \d+$", a):
                    self.add("error", "war.encircle", f"{label}.encircle.armies",
                             f"{a!r} is no army_layout name_hint and no army name: it commits nothing")
            reach = enc.get("reach")
            if isinstance(reach, (int, float)) and not isinstance(reach, bool) and reach < 60:
                self.add("error", "war.encircle", f"{label}.encircle.reach",
                         f"reach {reach:g} map units is less than one state's width: no army stands near an arm")
            if enc.get("boldness") == "bold":
                attrition = self.define("SUPPLY_THRESHOLD_FOR_ARMY_ATTRITION", 0.35) * 100
                floor = w.get("supply_floor", 50)
                abort = enc.get("abort_supply")
                if isinstance(floor, (int, float)) and self.share(floor) * 100 < attrition or (
                        isinstance(abort, (int, float)) and not isinstance(abort, bool)
                        and (abort if abort > 1 else abort * 100) < attrition):
                    self.add("warning", "war.encircle", f"{label}.encircle.boldness",
                             f"bold pincers commit down to the supply floor and keep going below {attrition:.0f}% "
                             f"supply, where attrition starts: the arms may starve before the neck closes")
        if self.war.get("encircle") is None:
            self.add("info", "war.encircle", "war",
                     f"the executor looks for pockets at the measured boldness (gap 2, armies within 160 map units "
                     f"at supply_resume): {why}; name war.encircle.boldness when the front calls for another")

    # ------------------------------------------------------------------ politics (tactics)
    def pp_cost(self, p):
        if isinstance(p.get("cost"), (int, float)) and not isinstance(p.get("cost"), bool):
            return float(p["cost"])
        idea = p.get("idea")
        c = self.world.idea_cost(idea) if isinstance(idea, str) else None
        if c is not None:
            return float(c)
        for ch in self.advisor_characters() if isinstance(idea, str) else []:
            for r in ch["roles"]:
                if r["role"] == "advisor" and idea in (ch["id"], r.get("idea_token")) and r.get("cost") is not None:
                    return float(r["cost"])
        return None

    def advisor_characters(self):
        """world.characters(tag, "advisor"), read once per lint (the world and tag do not change during one lint;
        idea_gate and the cost lookup asked for it once per idea, 118 times a lint)."""
        key = (id(self.world), self.tag)
        memo = getattr(self, "_advisor_memo", None)
        if memo is None or memo[0] != key:
            memo = (key, self.world.characters(self.tag, "advisor"))
            self._advisor_memo = memo
        return memo[1]

    def idea_gate(self, idea):
        """The `available` trigger block of an advisor (by character id or idea token) or a law idea, or None."""
        if not isinstance(idea, str):
            return None
        for ch in self.advisor_characters():
            for r in ch["roles"]:
                if r["role"] == "advisor" and idea in (ch["id"], r.get("idea_token")):
                    return r.get("available_block")
        info = derive.law_ideas(self.game).get(idea)
        return info["available"] if info else None

    def idea_open(self, idea, day):
        """(True / False / None, blocking lines) of an idea's `available` gate on day under the plan's facts:
        the date, the war, the focuses the focus slot walk has completed by then, the start flags."""
        block = self.idea_gate(idea)
        facts_at = getattr(self, "_gate_facts", None)
        if not block or facts_at is None:
            return True, []
        done = set(self.meta.get("completed_focuses", []) or []) | \
            {f for end, f in getattr(self, "_focus_done", []) if end <= day}
        facts = facts_at(day, done)
        return plan_gates.evaluate(block, facts), plan_gates.blocking(block, facts)

    def idea_ever_open(self, idea, first, last):
        """(False, blocking lines) when an idea's gate is closed on every day from first to last (weekly
        samples and the last day: focuses, the war and the date change over the run); else (True or None, [])."""
        why = []
        for day in list(range(first, last, 7)) + [last]:
            ok, why = self.idea_open(idea, day)
            if ok is not False:
                return ok, []
        return False, why

    def politics_pp_budget(self):
        """Planned PP spending against the net income over the whole run, the way the executor spends it:
        dated picks (politics, decisions, decision_rules) in order once affordable and open, every pick that
        could be taken now (date due, gate open) keeping its cost in reserve, and politics_auto.order buying
        only from the power above that reserve (and above its threshold). A pick whose `available` gate never
        opens under the plan (politics.available) is never bought and holds nothing back. Power above the cheapest
        pick still to buy, with nothing bought for as long as the income alone would pay that pick, is idle."""
        if not self.tag:
            return
        start = derive.day(self.start)
        end = derive.day(self.stop) if self.stop else (derive.day(self.goal["deadline"]) if self.goal.get("deadline")
                                                       else start + 365)
        buys = []
        for i, p in enumerate(self.list_of("politics")):
            c = self.pp_cost(p)
            if c:
                ds = predicate_dates(p["when"], self.table) if p.get("when") is not None else []
                due = derive.day(max(ds)) if ds else None
                label = f"politics[{i}] {p.get('idea')}"
                ok, why = self.idea_ever_open(p.get("idea"), max(start, due or start), end)
                if ok is False:
                    self.add("error", "politics.available", f"politics[{i}]",
                             f"{p.get('idea')} cannot be taken by {derive.fmt(derive.date_of(end))} under the plan: "
                             f"its `available` gate stays closed ({'; '.join(why[:3])}); the executor tries it "
                             f"again and again (each try opens the politics screen) and never buys it: drop it, or "
                             f"plan what opens the gate (a focus in focus_path) before its date")
                buys.append({"label": label, "cost": c, "due": due, "idea": p.get("idea"), "never": ok is False})
        w = self.world
        for i, d in enumerate(self.plan.get("decisions") or []):
            row = w.find_decision(d) if isinstance(d, str) else None
            c = w.decision_row(row).get("cost") if row else None
            if isinstance(c, (int, float)) and c > 0:
                buys.append({"label": f"decisions[{i}] {d}", "cost": float(c), "due": None, "idea": None,
                             "never": False})
        for i, r in enumerate(self.list_of("decision_rules")):
            row = w.find_decision(r.get("decision")) if isinstance(r.get("decision"), str) and not r.get("never") else None
            c = w.decision_row(row).get("cost") if row else None
            if isinstance(c, (int, float)) and c > 0:
                ds = predicate_dates(r["when"], self.table) if r.get("when") is not None else []
                for _ in range(max(1, r["max"]) if isinstance(r.get("max"), int) else 1):
                    buys.append({"label": f"decision_rules[{i}] {r.get('decision')}", "cost": float(c),
                                 "due": derive.day(max(ds)) if ds else None, "idea": None, "never": False})
        # a buy dated after the simulated span (the validator's stop date) is a later horizon's: the budget to the
        # stop date cannot judge it, and it never takes power from the buys before the stop
        later = [b for b in buys if b["due"] is not None and b["due"] > end]
        if later:
            buys = [b for b in buys if b not in later]
            self.add("info", "politics.pp_budget", "politics",
                     f"{len(later)} buys dated after {derive.fmt(derive.date_of(end))} (the simulated span) are left "
                     f"to the later horizons: {', '.join(b['label'] for b in later[:6])}")
        auto = self.plan.get("politics_auto")
        off = auto is False or (isinstance(auto, dict) and auto.get("enabled") is False)
        policy = isinstance(auto, dict) and isinstance(auto.get("order"), list)
        threshold = float(auto.get("threshold", 100)) if isinstance(auto, dict) and \
            isinstance(auto.get("threshold"), (int, float)) else 100.0
        orders = []
        for j, e in enumerate((auto.get("order") or []) if policy and not off else []):
            if not isinstance(e, dict):
                continue
            ideas = [x for x in (e.get("ideas") or []) if isinstance(x, str)]
            cost = e.get("cost") if isinstance(e.get("cost"), (int, float)) else \
                (50.0 if e.get("category") == "military_staff" else 150.0)
            gates = [(x, self.idea_ever_open(x, start, end)) for x in ideas]
            if ideas and all(g[0] is False for _, g in gates):
                self.add("error", "politics.available", f"politics_auto.order[{j}]",
                         f"none of {', '.join(ideas)} can be taken by {derive.fmt(derive.date_of(end))} under the plan "
                         f"({'; '.join(f'{x}: ' + '; '.join(g[1][:2]) for x, g in gates)}): the entry never buys")
                continue
            orders.append({"label": f"politics_auto.order[{j}] {'/'.join(ideas) or e.get('category')}",
                           "cost": float(cost), "ideas": ideas})
        gain, factor = calcmod.pp_modifiers(w, self.tag)
        rates = calcmod.pp_rates(w, gain, factor, calcmod.start_stability(w, self.tag), None,
                                 calcmod.pp_costs(w, self.tag))
        timeline = (self.facts.get("focus") or {}).get("timeline") or []
        focus_end = end if self.plan.get("focus_fallback") else (derive.day(timeline[-1]["end"]) if timeline else start)
        f = w.country(self.tag).get("political_power")
        balance = float(f["v"]) if f and isinstance(f.get("v"), (int, float)) else 0.0
        pending, auto_left = list(buys), list(orders)
        # power is idle when it could pay for something and nothing is bought: above the cheapest pick still to
        # buy (a named pick being saved for keeps its cost), or, with nothing left to buy, above the plan's own
        # cheapest pick (a military staff seat's cost when the plan names none)
        costs = [b["cost"] for b in buys if not b["never"]] + [e["cost"] for e in orders]
        cheapest = min(costs) if costs else PP_IDLE
        bought = {}
        income = 0.0
        day = start
        idle_run, idle_from, idle_worst = 0, start, (0, start, 0.0)
        series = self._pp_series = {}
        while day <= end:
            got = False
            for b in list(pending):
                if b["never"] or (b["due"] is not None and b["due"] > day) or balance < b["cost"]:
                    continue
                if b["idea"] is not None and self.idea_open(b["idea"], day)[0] is False:
                    continue
                balance -= b["cost"]
                bought[b["label"]] = (day, b["due"], b["cost"])
                pending.remove(b)
                got = True
            # the executor holds back only what a pending pick could take now: its date is due and its gate
            # is open (a gated or refused pick is paid for once it opens, from the power there is then)
            reserve = sum(b["cost"] for b in pending if not b["never"] and (b["due"] is None or b["due"] <= day)
                          and (b["idea"] is None or self.idea_open(b["idea"], day)[0] is not False))
            if auto_left and balance >= threshold:
                for e in list(auto_left):
                    if balance - reserve < e["cost"]:
                        continue
                    if e["ideas"] and not any(self.idea_open(x, day)[0] is not False for x in e["ideas"]):
                        continue
                    balance -= e["cost"]
                    bought[e["label"]] = (day, None, e["cost"])
                    auto_left.remove(e)
                    got = True
                    break
            # power above what the next buyable pick needs, with nothing bought: idle (a pick that can never
            # be bought saves nothing)
            # what is held for the named picks that are due (the reserve) is saving, not idle; idle is what lies
            # above it and could still pay for the cheapest other pick
            nxt = [b["cost"] for b in pending if not b["never"]] + [e["cost"] for e in auto_left]
            level = reserve + (min(nxt) if nxt else cheapest)
            if auto_left and not off:
                # below the politics_auto threshold the power is held by that threshold (its own warning above)
                level = max(level, threshold)
            if balance > level and not got:
                if not idle_run:
                    idle_from = day
                idle_run += 1
                if idle_run > idle_worst[0]:
                    idle_worst = (idle_run, idle_from, balance)
            else:
                idle_run = 0
            series[day] = balance
            day += 1
            gain_today = rates["per_day_focus"] if day <= focus_end else rates["per_day_idle"]
            balance += gain_today
            income += gain_today
        how = (f"{rates['per_day_focus']:g} PP a day with a focus running ((base {rates['base']['v']:g} + gain "
               f"{gain:g}) x (1 + {factor + rates['stability_factor']:g}) - {rates['focus_cost']:g} for the focus"
               + (f" - {rates['cost']:g} daily costs" if rates["cost"] else "") + ")")
        reserved = sum(b["cost"] for b in pending if not b["never"])
        self.facts["pp_budget"] = {"per_day_focus": rates["per_day_focus"], "per_day_idle": rates["per_day_idle"],
                                   "income": round(income), "end_balance": round(balance),
                                   "bought": {k: derive.fmt(derive.date_of(v[0])) for k, v in bought.items()},
                                   "spent": round(sum(v[2] for v in bought.values())),
                                   "not_bought": [b["label"] for b in pending] + [e["label"] for e in auto_left],
                                   "reserved_at_end": round(reserved)}
        if auto and isinstance(auto, dict) and orders and not off:
            held = float(auto.get("threshold", 100)) if isinstance(auto.get("threshold"), (int, float)) else 100.0
            low = min(e["cost"] for e in orders)
            if held > low and not str(auto.get("threshold_why") or "").strip():
                self.add("warning", "politics.pp_budget", "politics_auto.threshold",
                         f"politics_auto buys only from {held:g} PP above the reserve while its cheapest entry costs "
                         f"{low:g}: early in a campaign the best affordable pick is bought at once; a balance is right "
                         f"only while a named costlier pick is saved for (politics[] with its date, or threshold_why)")
        # idle long enough that its income alone would have paid for another pick: a forgone buy, not a number of days
        if idle_worst[0] and idle_worst[0] * max(rates["per_day_idle"], 0.01) >= cheapest:
            blocked = [b["label"] for b in pending if b["never"]]
            tail = (f"; the never-available {', '.join(blocked)} {'is' if len(blocked) == 1 else 'are'} never "
                    f"bought and nothing in politics_auto.order takes the power instead" if blocked else
                    "; politics_auto is off, so it piles up to the cap" if off else
                    "; politics_auto.order runs out" if policy and not auto_left and orders else
                    "; politics_auto.order cannot use it (empty, or nothing it names opens)" if policy else
                    "; set politics_auto.order (the executor's default order only fills vacant military staff "
                    "seats; laws and political advisors only when the plan names them)")
            self.add("error", "politics.pp_budget", "politics",
                     f"political power stays at about {idle_worst[2]:.0f} with nothing bought for {idle_worst[0]} days "
                     f"from {derive.fmt(derive.date_of(idle_worst[1]))} ({how}; {round(income)} PP come in to "
                     f"{derive.fmt(derive.date_of(end))}, the plan spends {self.facts['pp_budget']['spent']}){tail}: "
                     "every spendable resource needs an owner and a default use; budget advisors, laws and "
                     "decisions over the whole run, and give politics_auto.order enough entries to absorb the rest")
        for b in pending:
            if b["never"]:
                continue
            self.add("error", "politics.pp_budget", b["label"].split(" ")[0],
                     f"{b['label']} ({b['cost']:g} PP) is not affordable by {derive.fmt(derive.date_of(end))}: {how}; "
                     f"{sum(v[2] for k, v in bought.items() if k.startswith(('politics[', 'decision'))):g} PP go to "
                     f"earlier buys")
        for label, (d, due, _) in bought.items():
            if due is not None and d - due > PP_LATE_DAYS:
                self.add("warning", "politics.pp_budget", label.split(" ")[0],
                         f"{label} is affordable only on {derive.fmt(derive.date_of(d))}, {d - due} days after its "
                         f"date {derive.fmt(derive.date_of(due))}: {how}")

    def defend_posture(self):
        """war.defend_posture: a country attacked in a war that runs on the first day, whose war starts in a hold (axes: [] in the base
        war or the first phase) is a defender: without war.posture "defend" its hold phase still draws fronts and
        offensive lines on enemy land and retakes lost states, which are attacks (Ethiopia 1936 ordered ten retake
        fronts and two offensives in its hold and lost 3-5 men for each Italian)."""
        if self.world is None or not self.tag:
            return
        try:
            # the war's target is the defender (the attacker of a start war holds too, to prepare)
            at_war = {w["attacker"] for w in self.world.wars() if w.get("target") == self.tag and w.get("attacker")}
        except Exception:
            return
        if not at_war:
            return
        war = self.plan.get("war") if isinstance(self.plan.get("war"), dict) else {}
        phases = self.list_of("phases")
        first = ((phases[0].get("overrides") or {}).get("war") or {}) if phases else {}
        axes = first.get("axes", war.get("axes"))
        posture = first.get("posture", war.get("posture"))
        if axes == [] and posture != "defend":
            self.add("warning", "war.defend_posture", "war.posture",
                     f"{self.tag} is attacked by {', '.join(sorted(at_war))} on the first day and its war starts in a "
                     "hold (axes: []): set war.posture \"defend\" so the hold draws no line on enemy land and retakes "
                     "nothing (a retake is an attack) until the phase with axes")
        self.capital_open(war, first, at_war)
        self.open_paths(war, first, at_war)

    def disband_locked(self):
        """disband.locked: disband names a template whose divisions the game refuses to disband (is_locked in the
        history: "Units cannot be disbanded"), or disband.consolidate in a country whose start divisions all use
        locked templates (Ethiopia 1936 with By Blood Alone: every consolidation press refused, e11)."""
        d = self.plan.get("disband")
        if not isinstance(d, dict):
            return
        locked = {k for k, v in (self.game.locked_templates() or {}).items() if v == "locked"}
        for i, name in enumerate(d.get("templates") or []):
            if name in locked:
                self.add("error", "disband.locked", f"disband.templates[{i}]",
                         f"{name!r} is is_locked in the history: the game refuses to disband its divisions")
        if isinstance(d.get("consolidate"), dict):
            used = Counter()
            for o in start_oobs(self.game, self.meta):
                for div in oob_of(self.game, o, self.ctx, self.meta)["divisions"]:
                    if div.get("template"):
                        used[div["template"]] += 1
            free = sum(n for t, n in used.items() if t not in locked)
            held = sum(used.values()) - free
            if used and free and held:
                self.add("info", "disband.locked", "disband.consolidate",
                         f"{held} of {sum(used.values())} start divisions use locked templates "
                         f"({', '.join(sorted(t for t in used if t in locked))}): the game refuses to disband them, "
                         "so consolidation takes only the others")
            if used and free == 0:
                self.add("error", "disband.locked", "disband.consolidate",
                         f"every start division uses a locked template ({', '.join(sorted(used))}): the game refuses "
                         "to disband them (\"Units cannot be disbanded\"); consolidation can only take divisions trained "
                         "later from unlocked templates")

    def covered_states(self, war, first):
        """States the day-one layout holds: guard_states and guards (first phase over the base), guard and task
        army_layout entries and their guard_states_in_order, every other non-reserve layout army's own state, and
        the states of hold_targets provinces. A war.reserve army holds nothing (it leaves for the fronts)."""
        reserve = set(x for x in (first.get("reserve", war.get("reserve")) or []) if isinstance(x, str))
        held = set(_ints(first.get("guard_states", war.get("guard_states"))))
        g = first.get("guards", war.get("guards"))
        if isinstance(g, dict):
            held.update(v for v in g.values() if isinstance(v, int))
        for e in self.list_of("army_layout"):
            if e.get("name_hint") in reserve:
                continue
            held.update(_ints(e.get("guard_states_in_order")))
            if isinstance(e.get("state"), int):
                held.add(e["state"])
        pstate = self.game.province_state()
        for h in self.list_of("hold_targets"):
            held.update(pstate.get(p) for p in _ints(h.get("provinces")))
        held.discard(None)
        return held

    def open_paths(self, war, first, at_war):
        """war.open_path: a country attacked on the first day where enemy land reaches its capital or a
        hold_targets province over own land through no state the day-one layout holds (covered_states): the
        attacker walks that road (Ethiopia 1936, e10: Italy went Begemder -> Gojjam -> Shewa to Addis Ababa while
        the armies held two northern posts)."""
        try:
            cap = derive.capital_state(self.game, self.tag, self.ctx, self.start)
            ctl = derive.province_controllers(self.game, self.ctx, self.start)
            adj = derive.land_adjacency(self.game) or {}
        except Exception:
            return
        pstate = self.game.province_state()
        held = self.covered_states(war, first)
        targets = {}
        if isinstance(cap, int):
            for p in self.game.states().get(cap, {}).get("provinces", []):
                targets[p] = f"capital state {cap}"
        for h in self.list_of("hold_targets"):
            for p in _ints(h.get("provinces")):
                targets.setdefault(p, f"hold_targets {h.get('id') or h.get('army')} province {p}")
        if not targets:
            return
        enemies = set(at_war)
        start = [p for p, c in ctl.items() if c in enemies]
        prev = {p: None for p in start}
        queue = deque(start)
        hit = None
        while queue and hit is None:
            p = queue.popleft()
            for n in adj.get(p, ()):
                if n in prev or ctl.get(n) != self.tag:
                    continue
                prev[n] = p
                if pstate.get(n) in held:
                    continue
                if n in targets:
                    hit = n
                    break
                queue.append(n)
        if hit is None:
            return
        road, p = [], hit
        while p is not None:
            s = pstate.get(p)
            if not road or road[-1] != s:
                road.append(s)
            p = prev[p]
        road = [s for s in reversed(road) if s is not None]
        self.add("warning", "war.open_path", "war.guard_states",
                 f"enemy land reaches {targets[hit]} through states no day-one army holds: "
                 f"{' -> '.join(map(str, road))}; put a guard (or a hold) on that road")

    def capital_open(self, war, first, at_war):
        """war.capital_open: a country attacked on the first day whose capital state nothing holds. A reserve army
        standing there does not count (the executor sends reserves to the fronts): Ethiopia 1936 put its one
        division at Addis Ababa in war.reserve and fourteen more on two hold posts in the north; the reserve left,
        Italy walked in through Gojjam and took the capital on 7 March, four months before the AI loses it."""
        try:
            cap = derive.capital_state(self.game, self.tag, self.ctx, self.start)
        except Exception:
            return
        if not isinstance(cap, int):
            return
        reserve = set(x for x in (first.get("reserve", war.get("reserve")) or []) if isinstance(x, str))
        held = set(_ints(first.get("guard_states", war.get("guard_states"))))
        g = first.get("guards", war.get("guards"))
        if isinstance(g, dict):
            held.update(v for v in g.values() if isinstance(v, int))
        for e in self.list_of("army_layout"):
            if e.get("name_hint") in reserve or not (e.get("role") == "guard" or e.get("task_of")):
                continue
            held.update(_ints(e.get("guard_states_in_order")))
            if isinstance(e.get("state"), int):
                held.add(e["state"])
        pstate = self.game.province_state()
        for h in self.list_of("hold_targets"):
            held.update(pstate.get(p) for p in _ints(h.get("provinces")))
        if cap not in held:
            self.add("warning", "war.capital_open", "war.guard_states",
                     f"{self.tag} is attacked by {', '.join(sorted(at_war))} on the first day and nothing holds its "
                     f"capital state {cap}: no guard or task army there outside war.reserve (a reserve leaves for the "
                     "fronts), not in war.guard_states or war.guards, no hold_targets province in it; losing the "
                     "capital moves the surrender fast, so keep a guard there")

    FOCUS_ATOM = re.compile(r"\bfocus_(?:done|completed):([A-Za-z0-9_.\-]+)")

    @staticmethod
    def _atoms(pred):
        """Every string atom of a plan predicate (a string, a list or {"all"/"any"/"not": ..})."""
        if isinstance(pred, str):
            yield pred
        elif isinstance(pred, list):
            for p in pred:
                yield from Lint._atoms(p)
        elif isinstance(pred, dict):
            for p in pred.values():
                yield from Lint._atoms(p)

    def focus_reach(self):
        """focus.unreachable_gate: a phase, contingency or checkpoint that waits for focus_done:K while the plan's
        focus_path takes a focus that excludes K (directly, or by excluding every focus of one of K's prerequisite
        groups) can never fire (Ethiopia 1936: the counter-attack phase waited for the Northern Thrust, which needs
        Renewed Offensive, after the focus path had switched to Falling Back; the counter-attack never came).
        war.counter_attack: a defender (war.posture "defend") whose plan has no later phase with axes, or only ones
        whose entry is such an unreachable focus, never attacks again; give it a counter-attack phase entered by
        measurable conditions (a date, casualty_ratio:<enemy>, own_surrender_progress, a reachable focus)."""
        path = [x for x in self.plan.get("focus_path") or [] if isinstance(x, str)]
        trees = self.game.focus_trees()
        tid = self.game.loaded_tree(self.ctx) if self.ctx else None
        if not tid:
            tid = max(trees, key=lambda t: sum(1 for k in path if k in trees[t]), default=None)
        tree = trees.get(tid, {})
        excluded = {}
        for k in path:
            for other in (tree.get(k) or {}).get("exclusive", ()):
                if other not in path:
                    excluded.setdefault(other, k)
        memo = {}

        def blocked(k, seen=()):
            """None when k can still be taken, else the path focus that rules it out."""
            if k in memo:
                return memo[k]
            if k in excluded:
                memo[k] = excluded[k]
                return memo[k]
            info = tree.get(k)
            why = None
            if info and k not in seen:
                for group in info.get("prereq") or []:
                    reasons = [blocked(g, seen + (k,)) for g in group if g in tree]
                    if reasons and all(reasons):
                        why = reasons[0]
                        break
            memo[k] = why
            return why

        sources = []
        for i, ph in enumerate(self.list_of("phases")):
            for key in ("enter", "when", "exit"):
                if key in ph:
                    sources.append((f"phases[{i}].{key}", ph.get("id"), ph[key], key != "exit"))
        for i, c in enumerate(self.list_of("contingencies")):
            if "when" in c:
                sources.append((f"contingencies[{i}].when", c.get("id"), c["when"], True))
        unreachable_entry = set()
        for where, ident, pred, entry in sources:
            for atom in self._atoms(pred):
                for k in self.FOCUS_ATOM.findall(atom):
                    if not tree or k not in tree:
                        continue
                    by = blocked(k)
                    if by:
                        if entry and where.startswith("phases"):
                            unreachable_entry.add(where.split(".")[0])
                        self.add("error", "focus.unreachable_gate", where,
                                 f"{ident or where} waits for focus_done:{k}, but focus_path takes {by}, which rules "
                                 f"{k} out (mutually exclusive with it or with every focus of one of its prerequisite "
                                 "groups): it can never hold; choose one branch for the focus path and the gates")
        war = self.plan.get("war") if isinstance(self.plan.get("war"), dict) else {}
        phases = self.list_of("phases")
        posture = war.get("posture")
        if phases:
            posture = ((phases[0].get("overrides") or {}).get("war") or {}).get("posture", posture)
        if posture != "defend":
            return
        by_phase = self.plan.get("war_by_phase") if isinstance(self.plan.get("war_by_phase"), dict) else {}
        attacks = [f"phases[{i}]" for i, ph in enumerate(phases)
                   if (((ph.get("overrides") or {}).get("war") or {}).get("axes", war.get("axes")) or [])
                   or ((by_phase.get(ph.get("id")) or {}).get("axes") if isinstance(by_phase.get(ph.get("id")), dict)
                       else None)]
        reachable = [a for a in attacks if a not in unreachable_entry]
        if not reachable:
            self.add("warning", "war.counter_attack", "phases",
                     "a defender (war.posture \"defend\") with no reachable phase that has axes never counter-attacks: "
                     "add a phase with axes entered by measurable conditions (a date, casualty_ratio:<enemy>, "
                     "own_surrender_progress, a focus the focus path reaches)")

    @staticmethod
    def _needed_focuses(block):
        """Focus keys a trigger block requires outright: has_completed_focus at its top level or under AND
        (an OR, NOT, if or scope change is left out, so nothing found there is a requirement)."""
        out = []
        for k, v in block if isinstance(block, list) else []:
            kl = (k or "").lower()
            if kl == "has_completed_focus" and isinstance(v, str):
                out.append(v)
            elif kl == "and":
                out += Lint._needed_focuses(v)
        return out

    def decision_reach(self):
        """decision.unreachable: a decision in `decisions` or `decision_rules` (not "never") whose own visible,
        allowed or available trigger, or its category's, needs a focus that no focus list of the plan takes
        (focus_path, focus_fallback, a phase or contingency override) and the country has not completed at the
        start. The game never shows it, so the executor waits forever and the plan's sums count a gain that never
        comes (Germany 1937: six price-control decisions, 135 PP for -0.55 consumer goods, were planned while the
        category needs Institute Price Controls, which the path never took; consumer goods held 27 of 43
        civilian factories against the AI's 19 of 51)."""
        if self.world is None:
            return
        wanted = []
        for i, d in enumerate(self.plan.get("decisions") or []):
            key = d if isinstance(d, str) else (d.get("decision") or d.get("id") if isinstance(d, dict) else None)
            if key:
                wanted.append((f"decisions[{i}]", key))
        for i, r in enumerate(self.list_of("decision_rules")):
            if r.get("decision") and not r.get("never"):
                wanted.append((f"decision_rules[{i}]", r["decision"]))
        if not wanted:
            return
        planned = set()
        for key in ("focus_path", "focus_fallback"):
            planned.update(x for x in self.plan.get(key) or [] if isinstance(x, str))
        for src in list(self.list_of("phases")) + list(self.list_of("contingencies")):
            over = src.get("overrides") if isinstance(src.get("overrides"), dict) else {}
            for key in ("focus_path", "focus_fallback"):
                planned.update(x for x in over.get(key) or [] if isinstance(x, str))
        country = self.world.country(self.tag) if self.tag else {}
        planned.update((f.get("v") if isinstance(f, dict) else f) for f in country.get("completed_focuses") or [])
        planned.update(self.meta.get("completed_focuses", []))
        known = set()
        for tree in self.game.focus_trees().values():
            known.update(tree)
        index = {}
        for d in self.world.decision_index():
            index.setdefault(d["id"], d)
        cats = self.world.decision_categories()
        for where, key in wanted:
            d = index.get(key)
            if d is None:
                continue
            cat = cats.get(d["category"]) or {}
            needs = []
            for block, whose in ((cat.get("visible"), f"category {d['category']} visible"),
                                 (cat.get("allowed"), f"category {d['category']} allowed"),
                                 (derive.get1(d["block"], "visible"), "visible"),
                                 (derive.get1(d["block"], "allowed"), "allowed"),
                                 (derive.get1(d["block"], "available"), "available")):
                needs += [(f, whose) for f in self._needed_focuses(block) if f in known and f not in planned]
            if needs:
                text = "; ".join(f"{f} ({whose})" for f, whose in needs)
                self.add("error", "decision.unreachable", where,
                         f"{key} needs {text}, which no focus list of the plan takes: the game never offers it. "
                         "Put the focus on the path before the decision's date (with what that branch costs: "
                         "exclusive focuses, laws it sets), or drop the decision and the gain the plan counts on")

    START_CMP = re.compile(r"^\s*stability\s*(<=|>=|<|>)\s*([0-9]*\.?[0-9]+)\s*$")

    def contingency_at_start(self):
        """contingency.at_start: a contingency whose `when` already holds on the first day is active from the first
        tick, so its overrides apply from day one (a stability contingency at 0.4 for a country starting at 0.29
        replaced the war focus and the whole army branch for the entire war, before contingency focus paths were
        put in front of the main path). Judged on the start stability the history sets."""
        # only a start the history sets: the 0.5 default is not what a country without set_stability shows
        f = self.world.country(self.tag).get("stability") if self.world is not None and self.tag else None
        start = f.get("v") if isinstance(f, dict) else None
        if not isinstance(start, (int, float)):
            return
        ops = {"<": lambda a, b: a < b, "<=": lambda a, b: a <= b, ">": lambda a, b: a > b,
               ">=": lambda a, b: a >= b}

        def holds(when):
            if isinstance(when, str):
                m = self.START_CMP.match(when)
                return bool(m) and ops[m.group(1)](start, float(m.group(2)))
            if isinstance(when, dict) and isinstance(when.get("all"), list) and when["all"]:
                return all(holds(w) for w in when["all"])
            if isinstance(when, dict) and isinstance(when.get("any"), list):
                return any(holds(w) for w in when["any"])
            return False
        for i, c in enumerate(self.list_of("contingencies")):
            over = c.get("overrides") if isinstance(c.get("overrides"), dict) else {}
            if not over or not holds(c.get("when")):
                continue
            keys = sorted(over)
            self.add("warning", "contingency.at_start", f"contingencies[{c.get('id') or i}].when",
                     f"`{c.get('when')}` already holds at the start ({self.tag} starts at stability {start:g}), so "
                     f"this contingency is active from the first tick and its overrides {keys} apply from day one "
                     f"for as long as it holds"
                     + (" (its focus_path goes in front of the main path, delaying every focus of it)"
                        if "focus_path" in over else "")
                     + ". Put the lever in the main plan (a politics pick, a focus in focus_path) or give `when` a "
                       "condition that is false at the start")

    def stability_owner(self):
        """A country that starts under the plan's stability floor needs something that raises it: a politics,
        politics_auto.order or decision_rules entry whose `when` reads stability.
        Without one the executor's stability rule can only wake the player, who buys nothing."""
        manage = self.plan.get("manage")
        if not isinstance(manage, dict) or "stability" in (manage.get("off") or []):
            return
        floor = manage.get("stability_floor", 0.5)
        if not isinstance(floor, (int, float)):
            return
        start = calcmod.start_stability(self.world, self.tag) if self.world is not None else None
        if not isinstance(start, (int, float)) or start >= floor:
            return
        auto = self.plan.get("politics_auto")
        entries = list(self.list_of("politics")) + list(self.list_of("decision_rules")) + \
            [e for e in ((auto.get("order") or []) if isinstance(auto, dict) else []) if isinstance(e, dict)]

        def owns(e):
            return (e.get("when") is not None and "stability" in json.dumps(e["when"])) or \
                e.get("purpose") == "stability"
        if any(owns(e) for e in entries if isinstance(e, dict)):
            # politics_auto spends only what the dated picks leave: an owner there alone waits
            # behind every priced dated pick (a run sat at 0.42-0.46 all war that way)
            dated = self.list_of("politics")
            first = next((i for i, e in enumerate(dated) if owns(e)), None)
            ahead = [e.get("idea") for e in (dated if first is None else dated[:first])
                     if isinstance(e.get("cost"), (int, float)) and e.get("cost") > 0 and not owns(e)]
            in_rules = any(owns(e) for e in self.list_of("decision_rules"))
            if (first is None and ahead and not in_rules) or (first is not None and len(ahead) > 1):
                self.add("warning", "manage.stability_first", "politics",
                         f"{self.tag} starts at stability {start:g}, under the floor {floor:g}, and the dated politics "
                         f"picks {ahead} spend power before anything that raises it: put the stability pick in "
                         f"`politics` (purpose \"stability\") at most one priced pick behind the start")
            return
        self.add("warning", "manage.stability_owner", "manage.stability_floor",
                 f"{self.tag} starts at stability {start:g}, under the floor {floor:g}, and nothing in politics, "
                 f"politics_auto.order or decision_rules raises it (an entry whose `when` reads stability): an advisor, "
                 f"law or decision with a stability modifier, so power is spent on it")

    # The game's alerts and the plan keys the executor serves each one from (native
    # plan_manage.rs `route`); an alert with none of them only wakes the player, who in live
    # runs left eight of them open for the whole year.
    ALERT_OWNERS = {
        "missing_equipment_production": ("production", "production_priority"),
        "air_wings_without_mission": ("air", "air_plan"),
        "no_divisions_in_training": ("training",),
        "unassigned_divisions": ("armies", "army_layout"),
        "decisions_available": ("decisions", "decision_rules"),
        "doctrines_available": ("doctrines",),
        "free_dockyards": ("manage.convoys",),
        "admiral_assignable": ("navy.admirals", "navy.fleets.admiral"),
        "modify_officer_corps": ("politics", "politics_auto"),
        "not_enough_garrison": ("occupation",),
    }

    def alert_owners(self):
        """Every game alert has an owner: a plan key the executor serves it from, or an entry in
        `manage.alerts_ignore` with `manage.alerts_ignore_why` saying why it may stay open."""
        manage = self.plan.get("manage") if isinstance(self.plan.get("manage"), dict) else {}
        ignored = set(manage.get("alerts_ignore") or [])
        why = manage.get("alerts_ignore_why") if isinstance(manage.get("alerts_ignore_why"), dict) else {}

        def has(path):
            head, _, rest = path.partition(".")
            v = self.plan.get(head)
            if not rest:
                return v not in (None, [], {}, False)
            if path == "manage.convoys":
                # the convoy rule puts dockyards no line uses on convoys unless switched off or kept
                return isinstance(v, dict) and "convoys" not in (v.get("off") or []) and \
                    v.get("idle_dockyards") != "keep"
            if rest == "fleets.admiral":
                return any(isinstance(f, dict) and f.get("admiral") for f in (v or {}).get("fleets") or []) \
                    if isinstance(v, dict) else False
            return isinstance(v, dict) and v.get(rest) not in (None, [], {}, False)
        for alert, keys in self.ALERT_OWNERS.items():
            if alert in ignored:
                if not why.get(alert):
                    self.add("warning", "alerts.owner", "manage.alerts_ignore",
                             f"{alert} is ignored without a reason in manage.alerts_ignore_why")
                continue
            if alert == "modify_officer_corps":
                auto = self.plan.get("politics_auto")
                cats = {e.get("category") for e in self.list_of("politics")} | \
                    {e.get("category") for e in ((auto or {}).get("order") or []) if isinstance(e, dict)}
                if cats & {"military_staff", "high_command", "army_chief", "navy_chief", "air_chief", "theorist"}:
                    continue
            elif any(has(k) for k in keys):
                continue
            self.add("warning", "alerts.owner", "manage.alerts_ignore",
                     f"the game alert {alert} has no owner: give the plan one of {list(keys)} or list it in "
                     f"manage.alerts_ignore with a reason in manage.alerts_ignore_why (otherwise it stays open all "
                     f"campaign and only wakes the player)")
    def idle_wings(self):
        """air.idle_wings: start air wings outside the war's theatre that no air_plan entry names fly no mission
        all war (the default war missions only reach wings based in the theatre or the guard states)."""
        oob = self.world.oob(self.tag) if self.world is not None and self.tag else {}
        if not self.enemies() or not oob.get("air"):
            return
        air = self.plan.get("air") if isinstance(self.plan.get("air"), dict) else {}
        if isinstance(air.get("why"), str) and air["why"].strip():
            return  # the plan says why its wings stay idle
        near = set(_ints(self.war.get("theatre"))) | set(_ints(self.war.get("guard_states"))) | self.axis_states()
        named = set()
        frames = []
        for e in self.list_of("air_plan"):
            m = re.search(r" at (\d+)$", e.get("wing") or "")
            if m:
                named.add(int(m.group(1)))
            elif isinstance(e.get("airframe"), str) and e["airframe"] and not e.get("wing"):
                frames.append(e["airframe"])
        idle = Counter()
        for w in oob["air"]:
            sid = w.get("state")
            if sid in near or sid in named or any(str(w.get("type") or "").startswith(f) for f in frames):
                continue
            idle[sid] += int(w.get("amount") or 0)
        if idle:
            rows = ", ".join(f"state {sid} ({n} planes)" for sid, n in sorted(idle.items()))
            self.add("warning", "air.idle_wings", "air_plan",
                     f"start air wings outside the war's theatre fly no mission all war ({rows}): the default war "
                     f"missions only reach wings based in the theatre or guard states. Give each an air_plan entry "
                     f"(\"<variant> at <state>\": a rebase to the theatre within the escalation limits, a home "
                     f"mission, or training) or say in air.why why it stays idle")

    def strike_choice(self):
        """war.strike_choice: a plan at war with army rows in vp_targets decides the war step, battle plans or
        objective strikes (war-operating-loop.md 5c); the executor's default is battle plans."""
        if not self.enemies() or not any(isinstance(e.get("army"), str) for e in self.list_of("vp_targets")):
            return
        wars = [self.war] + [((p.get("overrides") or {}).get("war") or {}) for p in self.list_of("phases")] + \
               [((c.get("overrides") or {}).get("war") or {}) for c in self.list_of("contingencies")]
        if any(isinstance(w, dict) and "strike" in w for w in wars):
            return
        self.add("warning", "war.strike_choice", "war",
                 "vp_targets name armies but no war.strike is set (here or in a phase or contingency override): the "
                 "war step runs battle plans. Against a defender with few divisions, no continuous line and victory "
                 "points far apart set war.strike {after_vp, stack, widen, cover} (objective strikes); against a "
                 "continuous line set war.strike false and say why in war.why")

    def strike_posts(self):
        """war.strike_posts: with objective strikes on, each strike formation keeps posts on the states it covers
        while they touch enemy land (plan_strike.rs covers, plan_formations.rs cover_counts): `strike.cover` per own
        covered state (guard_states_in_order and covers), and on a task's states (state, guard_states_in_order,
        covers) the task's count. What is left strikes. Reported per formation as a fact, and as a warning when
        the divisions left are fewer than `strike.stack` (the plan counts a stack it cannot field)."""
        layout = self.list_of("army_layout")
        if not layout:
            return
        wars = [("war", self.war)]
        wars += [("phases[%s].overrides.war" % (p.get("id") or i), (p.get("overrides") or {}).get("war") or {})
                 for i, p in enumerate(self.list_of("phases"))]
        wars += [("contingencies[%s].overrides.war" % (c.get("id") or i), (c.get("overrides") or {}).get("war") or {})
                 for i, c in enumerate(self.list_of("contingencies"))]
        names = {e.get("name_hint") for e in layout if isinstance(e.get("name_hint"), str)}
        heads = [e for e in layout if e.get("role") == "strike" and e.get("task_of") not in names]
        rows = []
        for where, w in wars:
            strike = w.get("strike") if isinstance(w, dict) else None
            if not strike:
                continue
            knob = strike.get("cover", 1) if isinstance(strike, dict) else 1
            knob = knob if isinstance(knob, int) and knob >= 0 else 1
            stack = strike.get("stack") if isinstance(strike, dict) else None
            for head in heads:
                name = head.get("name_hint")
                size = head.get("count") if isinstance(head.get("count"), int) else 0
                states = [x for k in ("guard_states_in_order", "covers") for x in _ints(head.get(k))]
                counts = {}
                for task in layout:
                    if task is head or task.get("task_of") != name:
                        continue
                    n = task.get("count") if isinstance(task.get("count"), int) else 0
                    size += n
                    for x in _ints([task.get("state")]) + _ints(task.get("guard_states_in_order")) + \
                            _ints(task.get("covers")):
                        states.append(x)
                        if n > 0:
                            counts[x] = max(counts.get(x, 0), n)
                posts = {x: counts.get(x, knob) for x in states}
                kept = sum(v for v in posts.values() if v > 0)
                left = max(0, size - kept)
                rows.append({"where": where, "formation": name, "divisions": size, "posts": kept,
                             "posts_by_state": {str(k): v for k, v in posts.items() if v > 0}, "strike": left})
                if isinstance(stack, int) and left < stack:
                    self.add("warning", "war.strike_posts", where + ".strike",
                             "%s strikes with %d of its %d divisions while every state it covers touches enemy land: "
                             "it keeps %s (strike.cover %d on its own covered states, a task's count on the task's "
                             "states), under strike.stack %d. Give the strike more divisions, lower the task counts "
                             "or the cover, take states out of covers/guard_states_in_order, or plan on %d"
                             % (name, left, size, ", ".join("%s: %d" % kv for kv in sorted(
                                 rows[-1]["posts_by_state"].items())), knob, stack, left))
        if rows:
            self.facts["strike_posts"] = rows

    def politics_conscription(self):
        """A conscription law above what the plan's divisions need, or a manpower rule free to climb the
        whole ladder (manage.conscription_laws unset) into laws that cost factory output."""
        if not self.tag:
            return
        w = self.world
        laws = w.laws(self.tag)
        cat, ladder = None, []
        for c, row in laws.items():
            opts = [(w.modifier_value(o["id"], "conscription"), o["id"]) for o in row["options"]]
            opts = sorted((v, k) for v, k in opts if isinstance(v, (int, float)))
            if len(opts) > len(ladder):
                cat, ladder = c, opts
        if not ladder:
            return
        share = {k: v for v, k in ladder}
        current = laws[cat]["current"]
        mods = derive.idea_modifiers(self.game)
        ideas = [f["v"] for f in w.country(self.tag)["ideas"]]
        other = sum(mods.get(i, {}).get("conscription", 0.0) for i in ideas if i != current)
        factor = sum(mods.get(i, {}).get("conscription_factor", 0.0) for i in ideas)
        noncore = self.define("LOCAL_MANPOWER_ACCESSIBLE_NON_CORE_FACTOR", 0.02)
        pop = 0.0
        for r in w.states().values():
            if r["owner"] == self.tag:
                pop += r["manpower"] * (1.0 if self.tag in r["cores"] else noncore)
        recruit = {k: pop * (other + v) * (1 + factor) for k, v in share.items()}
        # manpower the plan fields: start divisions not disbanded, training up to its caps, two months of losses
        subs = w.sub_units()
        start_t = self.start_templates()

        def mp(name):
            t = start_t.get(name)
            if t:
                return sum((subs.get(u) or {}).get("manpower", 0) * n for u, n in t["regiments"].items()) + \
                    sum((subs.get(s) or {}).get("manpower", 0) for s in t["support"])
            for x in self.list_of("templates"):
                if name in (x.get("name"), x.get("id")):
                    flat = [u for c in template_columns(x.get("regiments")) or [] for u in c] + list(x.get("support") or [])
                    return sum((subs.get(u) or {}).get("manpower", 0) for u in flat)
            return 0

        divs = Counter(d["template"] for d in w.oob(self.tag)["divisions"])
        db = self.plan.get("disband") if isinstance(self.plan.get("disband"), dict) else {}
        left = db.get("max") if isinstance(db.get("max"), int) else sum(divs[t] for t in db.get("templates") or [])
        for t in db.get("templates") or []:
            k = min(divs.get(t, 0), left)
            divs[t] -= k
            left -= k
        tr = self.plan.get("training")
        rules = self.plan.get("training_rules") if isinstance(self.plan.get("training_rules"), dict) else {}
        for line in tr if isinstance(tr, list) else [tr]:
            if isinstance(line, dict) and isinstance(line.get("template"), str):
                cap = line.get("cap") if isinstance(line.get("cap"), int) else (
                    rules.get("cap") if rules.get("cap_template") in (None, line["template"]) else None)
                if isinstance(cap, int):
                    divs[line["template"]] = max(divs[line["template"]], cap)
        fielded = sum(mp(t) * n for t, n in divs.items())
        m = self.plan.get("manage") if isinstance(self.plan.get("manage"), dict) else None
        months = m["manpower_months"] if m and isinstance(m.get("manpower_months"), (int, float)) else 2
        need = fielded * (1 + months * MONTHLY_LOSS_SHARE)
        enough = next((k for v, k in ladder if recruit[k] >= need), ladder[-1][1])
        self.facts["manpower"] = {"population": round(pop), "fielded": fielded, "need": round(need),
                                  "law_needed": enough, "current": current}
        basis = (f"the plan fields {sum(divs.values())} divisions, {fielded:,.0f} manpower, plus {months:g} months of "
                 f"losses at {MONTHLY_LOSS_SHARE:.0%} a month = {need:,.0f}; {enough} recruits "
                 f"{recruit[enough]:,.0f} ({pop:,.0f} population x {other + share[enough]:.3g})")

        def cost(law):
            v = w.modifier_value(law, "industrial_capacity_factory")
            return f" ({v:+.0%} factory output)" if isinstance(v, (int, float)) and v < 0 else ""

        for i, p in enumerate(self.list_of("politics")):
            law = p.get("idea")
            if law in share and share[law] > share[enough] and share[law] > share.get(current, -1):
                self.add("error", "politics.unneeded_conscription", f"politics[{i}] {law}",
                         f"{law}{cost(law)} is above what the plan needs: {basis}")
        if m is None or "manpower" in (m.get("off") or []):
            return
        allowed = [x for x in m.get("conscription_laws") or [] if isinstance(x, str)]
        ladder_used = allowed or [k for _, k in ladder]
        dear = [k for k in ladder_used if k in share and share[k] > share[enough] and cost(k)]
        if dear:
            src = "manage.conscription_laws" if allowed else "manage.conscription_laws is unset: the default ladder"
            self.add("warning", "politics.unneeded_conscription", "manage.conscription_laws",
                     f"{src} lets the manpower rule take {', '.join(k + cost(k) for k in dear)}, above what the plan "
                     f"needs: {basis}; list only the laws the plan allows")

    # ------------------------------------------------------------------ research (tactics)
    def research_schedule(self, end=None):
        """The plan's research on a slot timeline (base research days, the ahead-of-time penalty), from the start
        to `end` (default: the plan horizon, else two years): {"finish": {tech: day}, "started": {tech: (day,
        where, dated, years ahead)}, "planned", "bonus", "have", "techs"}. Cached per end."""
        g = self.game
        techs = g.techs()
        have = start_tech_set(g, self.meta)
        start = derive.day(self.start)
        if end is None:
            end = derive.day(self.stop) if self.stop else start + 730
        cache = self.__dict__.setdefault("_research_sched", {})
        if end in cache:
            return cache[end]
        slots = derive.research_slots(g, self.tag, self.ctx, self.start, self.meta.get("history_file")) or 1
        penalty = self.define("BASE_YEAR_AHEAD_PENALTY_FACTOR", 2)
        blocks = []
        for i, e in enumerate(self.plan.get("research_path") or []):
            if not isinstance(e, dict):
                continue
            dated = bool(e.get("not_before")) or isinstance(e.get("year"), int)
            due = derive.day(e["not_before"]) if e.get("not_before") and derive.day(e["not_before"]) else (
                derive.day((e["year"], 1, 1)) if isinstance(e.get("year"), int) else start)
            blocks.append((max(start, due), f"research_path[{i}]", dated,
                           [t for t in e.get("techs") or [] if t in techs]))
        prio = [t for t in self.plan.get("research_priority") or [] if t in techs]
        planned = {t for b in blocks for t in b[3]} | set(prio)
        rb = self.plan.get("research_bonuses")
        bonus = {t for k, v in rb.items() if k not in ("why", "note") and isinstance(v, list) for t in v} \
            if isinstance(rb, dict) else set()
        year_day = lambda t: derive.day((techs[t]["year"], 1, 1))  # noqa: E731
        finish, started = {}, {}
        free = [start] * slots
        while True:
            k = min(range(slots), key=lambda s: free[s])
            now = free[k]
            if now > end:
                break
            done = have | {t for t, f in finish.items() if f <= now}
            pick = None
            for _, where, dated, ts in [b for b in blocks if b[0] <= now] + [(start, "research_priority", False, prio)]:
                for t in ts:
                    if t in have or t in started or techrule.missing(techs[t], done, "any"):
                        continue
                    pick = (t, where, dated)
                    break
                if pick:
                    break
            if pick is None:
                later = [x for x in list(finish.values()) + [b[0] for b in blocks] + free if x > now]
                if not later:
                    break
                free[k] = min(later)
                continue
            t, where, dated = pick
            ahead = max(0.0, (year_day(t) - now) / 365.0) if techs[t]["year"] else 0.0
            started[t] = (now, where, dated, ahead)
            finish[t] = free[k] = now + derive.tech_days(g, t) * (1 + penalty * ahead)
        cache[end] = {"finish": finish, "started": started, "planned": planned, "bonus": bonus, "have": have,
                      "techs": techs}
        return cache[end]

    def research_ahead(self):
        """Techs researched more than half a year before their start year (each year ahead adds
        BASE_YEAR_AHEAD_PENALTY_FACTOR times the cost) while in-year techs of the plan's fields stay
        unplanned. Start days come from a slot timeline of the plan (base research days)."""
        g = self.game
        meta = derive.tech_meta(g)
        penalty = self.define("BASE_YEAR_AHEAD_PENALTY_FACTOR", 2)
        sched = self.research_schedule()
        techs, have, planned, bonus, started = (sched[k] for k in ("techs", "have", "planned", "bonus", "started"))
        goals = self.domain_goals()
        folders = {(meta.get(t) or {}).get("folder") for t in planned} - {None}
        last_year = derive.as_tuple(self.stop)[0] if self.stop else derive.as_tuple(self.start)[0] + 1
        out = defaultdict(list)
        for t, (now, where, dated, ahead) in started.items():
            if ahead <= AHEAD_YEARS or t in bonus or dated or (where == "research_priority" and techs[t]["year"] > last_year):
                continue  # dated blocks: research.start_year; far-future priority techs: its window warning
            year = derive.date_of(now)[0]
            known = have | planned
            idle = []
            for c, info in techs.items():
                m = meta.get(c) or {}
                f = m.get("folder") or ""
                if c in known or not info["year"] or info["year"] > year or m.get("gated") or (m.get("xor") or set()) & known \
                        or f not in folders or techrule.missing(info, known, "any"):
                    continue
                if any(folder_family(f) == d and not goals[d] for d in ("naval", "air")):
                    continue
                idle.append(c)
            if idle:
                out[where].append((ahead, t, now, sorted(idle)))
        for where, rows in sorted(out.items()):
            rows.sort(key=lambda r: -r[0])
            idle = sorted({c for r in rows for c in r[3]})
            sev = "error" if rows[0][0] >= 2 * AHEAD_YEARS else "warning"
            self.add(sev, "research.ahead", where,
                     "researched ahead of time: " + "; ".join(
                         f"{t} ({techs[t]['year']}) from about {derive.fmt(derive.date_of(now))}, {a:.1f} year(s) "
                         f"ahead, x{1 + penalty * a:.1f} the time" for a, t, now, _ in rows[:6])
                     + f" (BASE_YEAR_AHEAD_PENALTY_FACTOR {penalty:g} a year), while in-year techs of the same fields "
                       f"stay unplanned: {', '.join(idle[:8])}{' ...' if len(idle) > 8 else ''}; research those first "
                       f"or pair the pull-forward with an ahead-of-time bonus (research_bonuses)")

    # ------------------------------------------------------------------ navy (tactics)
    def navy_invasions(self):
        """navy.invasion_prep (preparation and division cap from the start techs) and navy.sea_control
        (patrol or strike force on every sea region the invasion crosses)."""
        invs = self.list_of("invasions")
        if not invs:
            return
        g = self.game
        have = start_tech_set(g, self.meta)
        tmods = derive.tech_modifiers(g)
        imods = derive.idea_modifiers(g)
        ideas = {f["v"] for f in self.world.country(self.tag)["ideas"] if f.get("v")} if self.snapshot else \
            derive.start_ideas(g, self.tag, self.ctx, self.start, self.meta.get("history_file"))

        def total(key):
            parts = [(t, tmods.get(t, {}).get(key, 0.0)) for t in sorted(have)] + \
                [(i, imods.get(i, {}).get(key, 0.0)) for i in sorted(ideas)]
            return sum(v for _, v in parts), [n for n, v in parts if v]

        prep_mod, prep_by = total("naval_invasion_prep_days")
        cap_mod, cap_by = total("naval_invasion_division_cap")
        prep = self.define("NAVAL_INVASION_PREPARE_DAYS", 60) + prep_mod
        cap = self.define("BASE_NAVAL_INVASION_DIVISION_CAP", 4) + cap_mod
        later = sorted(t for t in self.planned_techs() if tmods.get(t, {}).get("naval_invasion_division_cap"))
        spec = ((((self.schema or {}).get("properties") or {}).get("invasions") or {}).get("items") or {}).get(
            "properties") or {}
        dflt = (spec.get("prepare_days") or {}).get("default", 14)
        # a formation listed again with a `when` is the same army on a later day (a war-day placement), not more
        # divisions: its size here is what its undated entries hold, else its largest dated entry
        layout, dated = Counter(), Counter()
        for e in self.list_of("army_layout"):
            if isinstance(e.get("name_hint"), str):
                n = e.get("count", 1) if isinstance(e.get("count"), int) else 1
                if e.get("when") is None:
                    layout[e["name_hint"]] += n
                else:
                    dated[e["name_hint"]] = max(dated[e["name_hint"]], n)
        for name, n in dated.items():
            if name not in layout:
                layout[name] = n
        self.facts["invasion"] = {"prepare_days": prep, "division_cap": cap}
        for i, inv in enumerate(invs):
            where = f"invasions[{i}] {inv.get('id', '')}".strip()
            days = inv.get("prepare_days", dflt)
            if isinstance(days, (int, float)) and days < prep:
                self.add("error", "navy.invasion_prep", where,
                         f"prepare_days {days:g}{'' if 'prepare_days' in inv else ' (the default)'} but an invasion "
                         f"needs {prep:g} days of preparation (NAVAL_INVASION_PREPARE_DAYS"
                         + (f" with {', '.join(prep_by)}" if prep_by else "") + "); the plan cannot execute before then")
            armies = [a for a in inv.get("armies") or [] if isinstance(a, str)]
            n = sum(layout.get(a, 0) for a in armies)
            if n > cap:
                self.add("error", "navy.invasion_prep", where,
                         f"{n} divisions in {', '.join(armies)} but an invasion takes at most {cap:g} with the start "
                         f"techs (BASE_NAVAL_INVASION_DIVISION_CAP" + (f" with {', '.join(cap_by)}" if cap_by else "")
                         + ")" + (f"; the planned {', '.join(later)} raise it" if later else "")
                         + f": split it into invasions of {cap:g} or research the transport techs first")
            self.sea_control(where, inv)

    def sea_regions(self, inv):
        """[(region id, name)] of the sea regions on the shortest sea route from from_state to the target."""
        graph = self.game.map_graph()
        if graph is None:
            return []
        states = self.states()

        def seas(provs):
            return {s for p in provs for s in mapgraph.sea_neighbours(graph, p)}

        src = seas(states.get(inv.get("from_state"), {}).get("provinces", []))
        tp = inv.get("target_province")
        dst = seas([tp] if isinstance(tp, int) else states.get(inv.get("target_state"), {}).get("provinces", []))
        if not src or not dst:
            return []
        route = mapgraph.sea_route(graph, sorted(src), sorted(dst))
        if not route:
            return []
        regions = self.world.strategic_regions()
        out = []
        for p in route["path"]:
            rid = (graph["provinces"].get(p) or {}).get("region")
            if rid is not None and rid not in [r for r, _ in out]:
                out.append((rid, (regions.get(rid) or {}).get("name") or str(rid)))
        return out

    def sea_control(self, where, inv):
        route = self.sea_regions(inv)
        if not route:
            return
        nv = self.plan.get("navy") if isinstance(self.plan.get("navy"), dict) else {}
        covered = set()
        for fl in nv.get("fleets") or []:
            for msn in (fl or {}).get("missions") or [] if isinstance(fl, dict) else []:
                if isinstance(msn, dict) and msn.get("mission") in ("patrol", "strike_force"):
                    for r in msn.get("regions") or []:
                        name = r.get("region") if isinstance(r, dict) else r
                        if isinstance(name, (str, int)):
                            covered.add(str(name).strip().lower())
        miss = [(rid, name) for rid, name in route if name.lower() not in covered and str(rid) not in covered]
        if miss:
            ratio = self.define("DOMINANCE_CONTROLLED_THRESHOLD_RATIO", 0.6)
            self.add("error", "navy.sea_control", where,
                     f"the invasion crosses {', '.join(n for _, n in route)}; a region counts as controlled at "
                     f"{ratio:.0%} of the needed naval dominance (DOMINANCE_CONTROLLED_THRESHOLD_RATIO), which only "
                     f"patrol and strike force build, but no navy patrol or strike_force mission covers "
                     f"{', '.join(f'{n} ({r})' for r, n in miss)}")

    # ------------------------------------------------------------------ construction (tactics)
    def construction_war_civs(self):
        """A civilian factory queued after the war starts with less than a year left to the goal."""
        costs = derive.building_costs(self.game)
        civ = {b for b, r in costs.items() if r["civilian"]}
        start = derive.day(self.start)
        war_days = [start] if self.tag and self.world.country(self.tag)["wars"] else []
        for d in self.list_of("diplomacy"):
            if d.get("action") == "declare":
                ds = predicate_dates(d["when"], self.table) if d.get("when") is not None else []
                if ds:
                    war_days.append(derive.day(max(ds)))
        horizon = self.horizon()
        if not war_days or not horizon:
            return
        war = min(war_days)
        end, label = min(horizon)
        jobs = []
        for prefix, items in self.construction_lists():
            for i, e in enumerate(items):
                if e.get("building") in civ:
                    jobs.append((f"{prefix}[{i}] {e.get('id', '')}".strip(), e["building"],
                                 max(war, self.trigger_day(e.get("when", "")))))
        for i, e in enumerate(self.list_of("construction")):
            if e.get("building") in civ:
                jobs.append((f"construction[{i}]", e["building"], war))  # the filler runs whenever civs are idle
        for where, b, d in jobs:
            if end - d < WAR_CIV_DAYS:
                self.add("warning", "construction.war_civs", where,
                         f"{b} ({costs[b]['cost']:g} points) queued at war on {derive.fmt(derive.date_of(d))}, "
                         f"{end - d} days before the {label} {derive.fmt(derive.date_of(end))}: a civilian factory "
                         f"cannot pay back by then; queue military factories, railways or supply instead")

    # ------------------------------------------------------------------ navy and peace (tactics)
    def navy_strike_without_patrol(self):
        """navy.strike_without_patrol: a strike force reacts only to what the patrols spot, so each of its
        regions needs an own patrol mission."""
        nv = self.plan.get("navy") if isinstance(self.plan.get("navy"), dict) else {}

        def regions(msn):
            out = []
            for r in msn.get("regions") or []:
                name = r.get("region") if isinstance(r, dict) else r
                if isinstance(name, (str, int)) and not isinstance(name, bool):
                    out.append(str(name).strip())
            return out

        patrolled, strikes = set(), []
        for fi, fl in enumerate(nv.get("fleets") or []):
            if not isinstance(fl, dict):
                continue
            for mi, msn in enumerate(fl.get("missions") or []):
                if not isinstance(msn, dict):
                    continue
                if msn.get("mission") == "patrol":
                    patrolled |= {r.lower() for r in regions(msn)}
                elif msn.get("mission") == "strike_force":
                    strikes.append((f"navy.fleets[{fi}].missions[{mi}]", regions(msn)))
        for where, regs in strikes:
            miss = [r for r in regs if r.lower() not in patrolled]
            if miss:
                self.add("warning", "navy.strike_without_patrol", where,
                         f"strike force in {', '.join(miss)} with no own patrol mission there: a strike force only "
                         f"engages what patrols spot; add a patrol entry (submarines or light cruisers) for "
                         f"{'that region' if len(miss) == 1 else 'those regions'}")

    def peace_order(self):
        """peace.order (info): peace.take ranks a state the plan does not hold at the conference ahead of one
        it holds (an occupied state is cheaper and the first picks decide what is left)."""
        p = self.plan.get("peace") if isinstance(self.plan.get("peace"), dict) else {}
        take = _ints(p.get("take"))
        if len(take) < 2 or not self.tag:
            return
        owners = self.game.state_owners(self.ctx, self.start)
        held = {s for s, t in owners.items() if t == self.tag}
        held |= {e["state"] for e in self.targets() if isinstance(e.get("state"), int)}
        held |= set(self.axis_states())
        first_held = next((i for i, s in enumerate(take) if s in held), None)
        early = [s for s in take[:first_held] if s not in held] if first_held is not None else []
        if early:
            self.add("info", "peace.order", "peace.take",
                     (f"state {early[0]} is" if len(early) == 1 else f"states {', '.join(map(str, early))} are")
                     + f" ranked ahead of state {take[first_held]}, but the plan "
                     f"does not take them before the conference (no vp target or axis there); rank the states the "
                     f"armies hold first, they cost fewer points")

    def defense_lines(self):
        """orders.defense_reserve: a defensive order's army the war step may still drive; settings on a fallback."""
        war = self.plan.get("war") if isinstance(self.plan.get("war"), dict) else {}
        kept = {a for a in war.get("reserve") or [] if isinstance(a, str)}
        guards = war.get("guards")
        if isinstance(guards, dict):
            kept |= set(guards)
        driven = bool(war) and war.get("enabled") is not False
        for i, e in enumerate(self.list_of("defense_lines")):
            where = f"defense_lines[{i}] {e.get('id')}"
            army = e.get("army")
            if driven and isinstance(army, str) and army not in kept:
                self.add("warning", "orders.defense_reserve", where,
                         f"{army!r} holds a {e.get('kind')} order but is not in war.reserve (or war.guards): the war "
                         f"step can drive it off the line; list it in war.reserve")
            if e.get("kind") == "fallback" and e.get("settings"):
                self.add("warning", "orders.defense_reserve", where,
                         "settings belong to the area defence order's window; a fallback line ignores them")

    # ------------------------------------------------------------------
    def intelligence_operations(self):
        """intelligence.operations entries the game would never let the plan prepare, and more planned
        operatives than the agency's slots."""
        intel = self.plan.get("intelligence") if isinstance(self.plan.get("intelligence"), dict) else {}
        ops = [o for o in intel.get("operations") or [] if isinstance(o, dict)]
        if intel.get("agency") is True and isinstance(intel.get("operatives"), list):
            per_slot = self.define("AGENCY_UPGRADE_PER_OPERATIVE_SLOT", 5) or 5
            cap = self.define("MAX_OPERATIVE_SLOT_FROM_AGENCY_UPGRADES", 1)
            upgrades = len(intel.get("upgrades") or [])
            slots = 1 + int(min(upgrades // per_slot, cap))
            if len(intel["operatives"]) > slots:
                self.add("warning", "intelligence.operations", "intelligence.operatives",
                         f"{len(intel['operatives'])} operatives planned but {upgrades} planned agency upgrades give "
                         f"{slots} slot(s) (one more per {int(per_slot)} upgrades; upgrade_training_centers offers "
                         f"one more candidate, not a slot): the rest wait for a slot from advisors or spirits")
        if not ops:
            return
        defs = _operation_defs(self.game)
        if intel.get("agency") is not True:
            self.add("error", "intelligence.operations", "intelligence.agency",
                     "intelligence.operations needs the agency: set intelligence.agency true")
        party = None
        if self.tag:
            try:
                party = self.world.ruling_party(self.tag)
            except Exception:  # history without politics: the rule is left unjudged
                party = None
        rules = _ideology_rules(self.game).get(party, {}) if party else {}
        per_slot = self.define("AGENCY_UPGRADE_PER_OPERATIVE_SLOT", 5) or 5
        cap = self.define("MAX_OPERATIVE_SLOT_FROM_AGENCY_UPGRADES", 1)
        upgrades = len(intel.get("upgrades") or [])
        # the agency's own slot plus the slots upgrades add (MAX_... caps the added ones)
        slots = 1 + int(min(upgrades // per_slot, cap))
        planned = intel.get("operatives")
        recruited = planned if isinstance(planned, int) else len(planned) if isinstance(planned, list) else 0
        for n, o in enumerate(ops):
            key, where = o.get("operation", ""), f"intelligence.operations[{n}]"
            d = defs.get(key)
            if d is None:
                self.add("error", "intelligence.operations", where,
                         f"{key}: no such operation in common/operations")
                continue
            if d.get("picks_location"):
                self.add("error", "intelligence.operations", where,
                         f"{key} also picks a state or region in its window, which hoi4_operation_start does not "
                         f"choose yet (it refuses with operation_picks_location): a tool gap, see the gap register")
            barred = [r for r in d["rules"] if rules.get(r) == "no"]
            if barred:
                self.add("error", "intelligence.operations", where,
                         f"{key}: its allowed block needs {', '.join(barred)}, which the starting ideology "
                         f"{party} sets to no (change the government first or drop it)")
            need = d["operatives"]
            if need > slots:
                self.add("warning", "intelligence.operations", where,
                         f"{key} needs {need} operatives; {upgrades} planned agency upgrades give {slots} slot(s) "
                         f"(one more per {int(per_slot)} upgrades) unless advisors or spirits add more")
            if need > recruited:
                self.add("warning", "intelligence.operations", where,
                         f"{key} needs {need} operatives; intelligence.operatives recruits {recruited}")

    def theatre_states(self):
        """States the plan's land campaign stands in: war.theatre, war.guard_states, armies.states and the
        states of its army_layout entries."""
        out = set()
        armies = self.plan.get("armies") if isinstance(self.plan.get("armies"), dict) else {}
        for src in (self.war.get("theatre"), self.war.get("guard_states"), armies.get("states")):
            out.update(s for s in src or [] if isinstance(s, int))
        out.update(e["state"] for e in self.list_of("army_layout") if isinstance(e.get("state"), int))
        return out

    def force_home_divisions(self):
        """force.home_divisions: what the plan does with each start division outside its theatre. Which
        divisions a campaign needs is the plan's decision; the lint only asks that it is made and said
        for every one of them, for the kept as for the disbanded."""
        if not self.tag or not self.war.get("enemies"):
            return
        theatre = self.theatre_states()
        if not theatre:
            return
        home = Counter()
        for d in self.world.oob(self.tag)["divisions"]:
            if d.get("template") and d.get("state") is not None and d["state"] not in theatre:
                home[(d["state"], d["template"])] += 1
        raw = self.plan.get("disband")
        db = raw if isinstance(raw, dict) else {}
        gone = {t for t in db.get("templates") or [] if isinstance(t, str)}
        keep_states = {x for x in db.get("keep_states") or [] if isinstance(x, int)}
        why = lambda x: isinstance(x.get("why"), str) and x["why"].strip()
        if gone and not why(db):
            self.add("error", "force.home_divisions", "disband",
                     "disband names templates without a why: say what the campaign gains from the divisions it "
                     "gives up (equipment and manpower freed, against their use at home or at the front)")
        keeps = []
        for i, k in enumerate(db.get("keep") if isinstance(db.get("keep"), list) else []):
            if not isinstance(k, dict):
                continue
            where = f"disband.keep[{i}]"
            if not why(k):
                self.add("error", "force.home_divisions", where,
                         "a kept group needs a why: the threat, garrison need or later use that is worth more "
                         "than the equipment and manpower of these divisions")
            if k.get("role") == "ship":
                st = self.plan.get("sea_transfer")
                if not (isinstance(st, dict) and st.get("ports")):
                    self.add("error", "force.home_divisions", where,
                             "role ship without sea_transfer.ports: name the ports these divisions land at")
            keeps.append({"where": where, "states": {x for x in k.get("states") or [] if isinstance(x, int)},
                          "templates": {t for t in k.get("templates") or [] if isinstance(t, str)},
                          "left": k["count"] if isinstance(k.get("count"), int) else None, "used": 0})
        left = db["max"] if isinstance(db.get("max"), int) else None
        loose = Counter()
        for (sid, t), n in sorted(home.items()):
            if t in gone and sid not in keep_states:
                d = n if left is None else min(n, left)
                left = None if left is None else left - d
                n -= d
            for k in keeps:
                if not n:
                    break
                if (k["states"] and sid not in k["states"]) or (k["templates"] and t not in k["templates"]):
                    continue
                take = n if k["left"] is None else min(n, k["left"])
                k["left"] = None if k["left"] is None else k["left"] - take
                k["used"] += take
                n -= take
            if n:
                loose[(sid, t)] += n
        for k in keeps:
            if not k["used"]:
                self.add("error", "force.home_divisions", k["where"],
                         "matches no start division outside the theatre that the disband list leaves standing")
        if loose:
            per_state = defaultdict(list)
            for (sid, t), n in sorted(loose.items()):
                per_state[sid].append(f"{n} {t}")
            rows = "; ".join(f"state {sid}: {', '.join(v)}" for sid, v in sorted(per_state.items()))
            self.add("error", "force.home_divisions", "disband" if raw is not None else "plan",
                     f"{sum(loose.values())} start division(s) outside the theatre are neither disbanded nor kept "
                     f"with a reason ({rows}): disband them (disband.templates, keep_states, max) or name them in "
                     f"disband.keep with a role and a why")

    def run(self):
        steps = [self.schema_rules, self.contingency_stall, self.research, self.focus, self.construction, self.production, self.army,
                 self.conquest, self.capitulation_plan, self.win, self.events, self.coverage, self.posture, self.navy, self.navy_shape, self.port_convoys,
                 self.convoy_size, self.xp_unspent, self.hub_cost, self.supply_axis_reach, self.air_bases, self.air_deploy, self.templates, self.laws, self.incoming, self.doctrine_defaults, self.gather, self.call_allies, self.occupation, self.peace, self.manage, self.supply_overdrawn,
                 self.manage_convoys, self.manage_fuel,
                 self.template_cleanup, self.special_projects,
                 self.alarms_silenced, self.continuous_planning,
                 self.production_changes, self.unreadable,
                 # tactics research rules (production.day0 reads production's factory count, pp_budget the focus
                 # timeline)
                 self.production_mature_switch, self.production_cull, self.production_day0,
                 self.production_in_progress, self.production_naval_cap, self.production_balance,
                 self.army_width_terrain, self.army_width_stack,
                 self.war_supply_floor, self.war_planning_wait, self.war_pocket_threshold, self.war_encircle,
                 self.politics_pp_budget, self.stability_owner, self.contingency_at_start, self.defend_posture, self.disband_locked, self.focus_reach, self.decision_reach, self.construction_idle, self.politics_open_seat, self.politics_known_ideas, self.alert_owners,
                 self.idle_wings,
                 self.strike_choice, self.strike_posts,
                 self.politics_conscription, self.research_ahead, self.navy_invasions, self.construction_war_civs,
                 self.navy_strike_without_patrol, self.peace_order, self.defense_lines,
                 self.intelligence_operations, self.force_home_divisions]
        for step in steps:
            step()
        __import__((__package__ or "hoi4facts") + ".lint_fair", fromlist=["check"]).check(self)  # fair.* (FAIR mode)
        __import__((__package__ or "hoi4facts") + ".lint_horizons", fromlist=["check"]).check(self)  # plan.horizons
        __import__((__package__ or "hoi4facts") + ".lint_gaps", fromlist=["check"]).check(self)  # gap.blocked
        __import__((__package__ or "hoi4facts") + ".lint_refs", fromlist=["check"]).check(self)  # playbook.refs
        # focus/decision/politics conditions, declaration borders, stop date
        __import__((__package__ or "hoi4facts") + ".lint_conditions", fromlist=["check"]).check(self)
        __import__((__package__ or "hoi4facts") + ".lint_manage", fromlist=["check"]).check(self)  # manage.owner
        # production over all lines sized to the need, construction capacity, the AI baseline
        __import__((__package__ or "hoi4facts") + ".lint_economy", fromlist=["check"]).check(self)
        # every resource the lines need covered by a named source (economy.resource_source)
        __import__((__package__ or "hoi4facts") + ".lint_resources", fromlist=["check"]).check(self)
        # the force against what the plan's wars need (force.py): breakthrough, air, landings, the force table
        __import__((__package__ or "hoi4facts") + ".lint_force", fromlist=["check"]).check(self)
        # supply, trains, radar, special projects, formations (lint_support.py)
        __import__((__package__ or "hoi4facts") + ".lint_support", fromlist=["check"]).check(self)
        # every entry carries a sourced why; switches agree with sections (lint_trace.py)
        __import__((__package__ or "hoi4facts") + ".lint_trace", fromlist=["check"]).check(self)
        if self.snapshot:  # another country's strength in a plan from a save: what the player sees (force.enemy_unread)
            __import__((__package__ or "hoi4facts") + ".start_snapshot", fromlist=["enemy_unread"]).enemy_unread(self)
        order = {s: i for i, s in enumerate(SEVERITIES)}
        self.findings.sort(key=lambda f: (order[f["severity"]], f["rule"]))
        return self


def _operation_defs(game):
    """{operation key: {"operatives": n, "rules": [has_rule names in allowed], "picks_location": bool}} from
    common/operations (picks_location: the window also asks for a state or region)."""

    def load():
        out = {}
        for f in game.files("common/operations"):
            for k, v in script.parse_file(f):
                if not (isinstance(k, str) and k.startswith("operation_") and isinstance(v, list)):
                    continue
                rules = []

                def walk(items):
                    for kk, vv in items:
                        if kk == "has_rule" and isinstance(vv, str):
                            rules.append(vv)
                        elif isinstance(vv, list) and kk not in ("NOT",):
                            walk(vv)

                allowed = script.get1(v, "allowed")
                if isinstance(allowed, list):
                    walk(allowed)
                try:
                    ops = int(float(script.get1(v, "operatives", "1")))
                except (TypeError, ValueError):
                    ops = 1
                picks = any(script.get1(v, key) is not None
                            for key in ("selection_target", "selection_target_state", "target_type"))
                out[k] = {"operatives": ops, "rules": rules, "picks_location": picks}
        return out

    return game.cached("operation_defs", load)


def _ideology_rules(game):
    """{ideology group: {rule: "yes"|"no"}} from common/ideologies."""

    def load():
        out = {}
        for f in game.files("common/ideologies"):
            groups = []
            for k, v in script.parse_file(f):
                if k == "ideologies" and isinstance(v, list):
                    groups.extend(v)
            for k, v in groups:
                if isinstance(k, str) and isinstance(v, list):
                    rules = script.get1(v, "rules")
                    out[k] = {rk: rv for rk, rv in rules if isinstance(rk, str) and isinstance(rv, str)} \
                        if isinstance(rules, list) else {}
        return out

    return game.cached("ideology_rules", load)


def _has_call(node, depth=0):
    """True when a dict or list holds an item with a {"tool": ...} call."""
    if depth > 6:
        return False
    if isinstance(node, dict):
        if isinstance(node.get("call"), dict) and node["call"].get("tool"):
            return True
        return any(_has_call(v, depth + 1) for v in node.values())
    if isinstance(node, list):
        return any(_has_call(v, depth + 1) for v in node)
    return False


def derive_crossings(graph, path):
    return [[a, b] for a, b in zip(path, path[1:]) if graph["adj"][a][b].get("river_crossing")]


def assignable(rows, supply):
    """Most divisions that can be given to rows [(label, templates, count)] from supply
    {template: divisions} at once (max flow, entries x templates)."""
    temps = sorted(supply)
    n = len(rows)
    src, sink = 0, n + len(temps) + 1
    cap = defaultdict(int)
    nbr = defaultdict(set)

    def edge(a, b, c):
        cap[(a, b)] += c
        nbr[a].add(b)
        nbr[b].add(a)

    for i, (_, ts, c) in enumerate(rows):
        edge(src, 1 + i, c)
        for t in ts:
            if t in supply:
                edge(1 + i, 1 + n + temps.index(t), c)
    for j, t in enumerate(temps):
        edge(1 + n + j, sink, supply[t])
    flow = 0
    while True:
        prev = {src: None}
        q = deque([src])
        while q and sink not in prev:
            a = q.popleft()
            for b in nbr[a]:
                if b not in prev and cap[(a, b)] > 0:
                    prev[b] = a
                    q.append(b)
        if sink not in prev:
            return flow
        path, b = [], sink
        while prev[b] is not None:
            path.append((prev[b], b))
            b = prev[b]
        push = min(cap[e] for e in path)
        for a, b in path:
            cap[(a, b)] -= push
            cap[(b, a)] += push
        flow += push


def match_or_none(name, table):
    return derive.match_commander(name, table)


def lint(plan, game, k=FRONT_K, schema=None, hand=None, decisions=None, snapshot=None):
    """{"errors": n, "warnings": n, "infos": n, "findings": [...], "facts": {...}}. hand: True reports
    the coverage-build rules as warnings (default: when _meta.source is "hand"). decisions: the text of the run's
    decision table (decisions.md), which [D row] sources and decisions.coverage check against. snapshot: a start
    snapshot (start_snapshot.py) the world starts from instead of the scenario start (default: the file
    _validator.start_snapshot names, if any)."""
    lt = Lint(plan, game, k, schema, hand, decisions, snapshot).run()
    count = Counter(f["severity"] for f in lt.findings)
    return {"errors": count["error"], "warnings": count["warning"], "infos": count["info"],
            "findings": lt.findings, "facts": lt.facts}


def add_lessons(out, plan, store):
    """The lessons a plan row contradicts, as warnings (hoi4_live/observe/lessons.py)."""
    sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))))
    from hoi4_live.observe.lessons import LessonStore
    meta = plan.get("_meta") if isinstance(plan.get("_meta"), dict) else {}
    for w in LessonStore(store).lint_plan(plan, meta.get("country") or meta.get("tag")):
        out["findings"].append({"severity": "warning", "rule": f"lesson:{w['lesson']}", "where": w["where"],
                                "message": f"{w['text']} (lesson confidence {w['confidence']})"})
        out["warnings"] += 1
    return out


def load_game(game_dir, userdir=None, mod_args=()):
    mods = content.mods_from_userdir(userdir) if userdir else []
    for arg in mod_args:
        m = content.mod_from_arg(arg, userdir)
        if m is None:
            raise SystemExit(f"--mod {arg}: not a .mod descriptor or a mod folder")
        mods.append(m)
    return Game(game_dir, mods)


def missing_sources():
    """The files the lint reads besides the plan and the game that this tree lacks: the plan schema (the
    predicate atoms, so every focus_when, decision and operation gate is dated) and the executor sources
    (plan_keys.EXECUTOR_SOURCES: the keys the executor reads). Without them the lint still ran and silently
    gave 49 errors on b8 instead of 134 (H164-1, 29 Nov); it now refuses."""
    out = []
    if load_schema() is None:
        out.append(getattr(plan_keys, "SCHEMA_PATH", "skills/hoi4-campaign-playbook/plan.schema.json"))
    out += [p for p in plan_keys.EXECUTOR_SOURCES if not os.path.exists(p)]
    return out


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("plan")
    ap.add_argument("--game", default=os.environ.get("HOI4_DIR", DEFAULT_GAME_DIR))
    ap.add_argument("--userdir", default=None, help="user folder whose enabled mods are layered over the install")
    ap.add_argument("--mod", action="append", default=[], help="a .mod descriptor or mod folder (repeatable)")
    ap.add_argument("--front-distance", type=int, default=FRONT_K, help="K: province steps that count as a front")
    ap.add_argument("--json", action="store_true", help="print the findings and facts as JSON")
    ap.add_argument("--full", default=None,
                    help="the full researched plan this plan is cut from (default: _validator.full_plan): the cut's "
                         "coverage of it inside the cut's dates is checked (plan.coverage)")
    ap.add_argument("--hand", action="store_true",
                    help="hand-written plan: report the coverage-build rules as warnings (as _meta.source hand)")
    ap.add_argument("--decisions", default=None,
                    help="the run's decision table (default: decisions.md beside the plan, when it exists)")
    ap.add_argument("--start-snapshot", default=None,
                    help="a start snapshot (scripts/hoi4facts/start_snapshot.py; written by "
                         "scripts/collect_start_snapshot.py from a loaded save): the lint's world starts from it "
                         "instead of the scenario start (default: _validator.start_snapshot, relative to the plan)")
    ap.add_argument("--skeleton", action="store_true",
                    help="plan as prior: an error on an absent prior section is info 'owner decides' where the "
                         "runtime acts without rows, an error where it cannot (lint_skeleton.py; also "
                         "_validator.priors = owner_decides)")
    ap.add_argument("--lessons", default=os.environ.get("HOI4_LIVE_LEARNED"),
                    help="a learned store (learned/): lessons of scope plan/country/any that a plan row contradicts "
                         "are warnings (rule lesson:<id>)")
    args = ap.parse_args(argv)
    missing = missing_sources()
    if missing:
        print("lint_plan: this tree lacks files the lint reads (run it from a full checkout of the repo):\n  "
              + "\n  ".join(missing), file=sys.stderr)
        return 2
    try:
        with open(args.plan, encoding="utf-8") as fh:
            plan = json.load(fh)
    except (OSError, ValueError) as exc:
        print(f"cannot read plan: {exc}", file=sys.stderr)
        return 2
    if not isinstance(plan, dict):
        print("plan must be a JSON object", file=sys.stderr)
        return 2
    if not os.path.isdir(args.game):
        print(f"game directory not found: {args.game}", file=sys.stderr)
        return 2
    table_path = args.decisions or os.path.join(os.path.dirname(os.path.abspath(args.plan)), "decisions.md")
    decisions = None
    if os.path.exists(table_path):
        with open(table_path, encoding="utf-8") as fh:
            decisions = fh.read()
    elif args.decisions:
        print(f"decision table not found: {args.decisions}", file=sys.stderr)
        return 2
    snap_path = args.start_snapshot or start_snapshot.resolve_path(
        args.plan, (plan.get("_validator") or {}).get("start_snapshot") if isinstance(plan.get("_validator"), dict)
        else None)
    snapshot = None
    if snap_path:
        try:
            snapshot = start_snapshot.load(snap_path)
        except (OSError, ValueError) as exc:
            print(f"cannot read the start snapshot: {exc}", file=sys.stderr)
            return 2
    out = lint(plan, load_game(args.game, args.userdir, args.mod), args.front_distance, hand=args.hand or None,
               decisions=decisions, snapshot=snapshot)
    if args.lessons:
        out = add_lessons(out, plan, args.lessons)
    # the plan's origin (a pipeline manifest beside it) and a cut's coverage of the full plan (lint_cut.py)
    extra = lint_cut.findings(plan, args.plan, args.full)
    out["findings"] += extra
    out["errors"] += sum(1 for f in extra if f["severity"] == "error")
    out["warnings"] += sum(1 for f in extra if f["severity"] == "warning")
    from hoi4facts import lint_skeleton
    if lint_skeleton.enabled(plan, args.skeleton):
        out = lint_skeleton.reclassify(out, plan)
    if args.json:
        print(json.dumps(out, indent=2, default=sorted))
    else:
        for f in out["findings"]:
            print(f"{f['severity']}: [{f['rule']}] {f['where']}: {f['message']}")
        if out.get("skeleton"):
            print("skeleton: " + json.dumps(out["skeleton"], ensure_ascii=False))
        print(f"lint: {out['errors']} error(s), {out['warnings']} warning(s), {out['infos']} info")
    return 1 if out["errors"] else 0


if __name__ == "__main__":
    sys.exit(main())
