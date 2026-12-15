# War operating loop (tool by tool)

How to fight a land war with the macOS tools. The why behind each rule is in
`war-air-naval-peace.md` sections 1-4; this file is the procedure. Read it before any war
and follow it every war tick.

## 0. Principles

- **Concentrate.** Win by attacking with many divisions on a few axes, not by spreading every
  army along the whole border. One strong axis beats five weak ones.
- **Encircle, don't push.** Taking a pocket of enemy divisions destroys them; pushing them back
  only moves them. Every offensive should aim *behind* enemy troops (a neck state), not at them.
- **Never leave a border empty.** Every border with an enemy has a front line held by an army.
  Attacking armies come from a separate pool, not from the defensive line.
- **Plan, then execute.** Draw lines, let planning build (10-15 game days), execute all
  attacking armies on the same day. Against a weak defender with no continuous line, strike
  its victory points instead (section 5c): one march order per army, no planning wait.
- **Few orders, long-lived.** At speed 3 a decision and its call cost days of game time; give
  each army one order that holds for weeks and let rules carry the rest (section 5c).
- **Watch supply and organisation.** An attack that outruns supply stops and gets encircled.
- **Large wars are operations.** Above about 30 divisions a side, orders army by army cost more
  input than the game clock gives and leave armies idle or wandering. The war is then drawn once
  and executed by the game (next section); the steps of sections 1 to 5c are for small theatres.

## Large wars: operations

The plan writes each large land war as one entry of `operations` (plan.schema.json). Its shape is
the one the game's own AI uses and the one that held every own state when drawn through the tools:

- **One army-group front** on the enemy border. The line armies of the group have no orders of
  their own: an army with its own front ignores the group's.
- **One group offensive whose target line spans the enemy country**: enemy states in order from
  one edge of its land to the other, drawn as one bending stroke. A line one state deep, or a
  stroke at one city's depth, leaves most of the group standing.
- **The armour in an army of its own** (armour and motorised only) with a narrow front and its own
  arrow on the main axis. Draw it before the group front, or the group keeps its divisions.
- **A hold on every other hostile border**: a second army group with one front, 2 or more
  divisions a border province (3 or more facing a major), never executed.
- **The war-day placement**: which army holds how many divisions of which template that day.

Order of work:

1. From `prepare_from` (at least 30 days before the war day, in peace): bring each army to its
   divisions by template; delete old orders (`hoi4_army_plan` with `clear_orders`) on every army
   of the operation and of its holds.
2. Mobile and wing armies: own front (`hoi4_army_front`), own offensive (`hoi4_army_offensive`).
3. The group: front with the group selected, then the offensive through the target-line states.
4. Each hold: the group front on its border. Then execution mode, air wings staged for the
   operation's regions, motorisation.
5. Read the orders back (`hoi4_armies` with plans): front provinces, divisions on each order, the
   target line's states. Redraw once on a mismatch; report what still differs.
6. On the declaration: execute the group, and each mobile and wing army by its own card. Read back
   that every order of the operation executes and no hold does. Air superiority, then close air
   support, over the operation's regions only.
7. Weekly: a phase line whose condition holds replaces the group offensive once; head supply under
   the floor switches to careful; a lost hold state releases the reserve.
8. On capitulation: stop and delete the orders; the next operation's preparation starts at once
   (assigning the new front is the rail move).

Never: execute a hold; execute a group whose front faces a country the operation does not attack
(execute its armies one by one); give an army of a running operation a march, strike or retake
order; redraw a front or line that reads back correctly; regroup armies or change commanders
between preparation and capitulation.

**The executor's operation step does all of this** (`native/src/plan_operation.rs`): from
`prepare_from` it owns every formation and hold army and their army groups, and no other executor
step can order them (marches, layout, exercises, strikes, guards, retakes, merges out, regrouping
are refused with `owned_by_operation`). It first assembles each `mobile` formation from
its `divisions` ({template: count}): those templates' divisions are moved out of every other army
(a wing keeps its own; a source army is never emptied) and a new army is named after the
formation; a hold army with `from` (a holding part of an attacking wing that has its own land
behind it, such as East Prussia behind Armee Nord) is assembled out of that one army and holds
the hold's states. A mobile formation with `drive: "strike"` gets no front or line of its own (the
game draws a front clicked on a shared border along the whole border and the armour stands one
division a province): at war the strike engine moves it as one column, at most `strike.stack`
(4) divisions a province, on the largest victory point of each state of its `offensive.target_line`
in order, the way from the column when no path is given, resting by organisation; it posts no
covers. From the prepare on the air goes too: wings rebase to free bases facing the operation and
take their missions over its regions in peace. A declaration against an operation's enemy waits
while that operation's prepare still has a refused front or assembly (at most ten game days,
counted from the day the declaration itself is due).
An operation whose enemy is already at war with the player (Italy against Ethiopia) prepares by
the war rules below from its first tick. In peace it reconciles the wanted orders with the
read-back on every pass and sends only the difference: exercises stopped, line armies and the
armies of a hold group cleared of their own orders, mobile and wing fronts and lines, the group
front and its line, each hold's front; a group line that misses its states is cleared and drawn
again at most twice (a mobile or wing line counts as drawn when one of its states is in the
target: the game lands the stroke where it lands). The declaration and the execute go out in the
same tick; an attacker that reads not executing is executed again. Every two game days it counts
the line: all its states held, the next phase line's `when` true, or no state gained for
`stall_days` (7; progress is counted in provinces) draws the next line (the plan's phase lines, then the one enemy state with the
most victory points for its distance) and executes it. At war nothing is cleared: a line that
does not draw is taken one state at a time, and a front is clicked at the enemy state across the
contact line nearest the line. An attacker whose offensive never reads back executes its front
alone (its divisions attack along the line) instead of standing, and the operation counts as
executed only when no attacker is still drawing. When every enemy is out of the war it
clears the attack orders and `on_capitulation.next` starts preparing. The player never orders an
army of a running operation; a stalled operation is a revision request.

## 1. Before the war (or on day one)

**The shape that wins a large land war (the game's own AI, read from its battle plans on
1 September 1939, Germany against Poland: capitulation in 49 days at 1:3.1, no state lost).** One
army group of two armies (47 divisions) holds ONE group front along the whole border (26
provinces, under 2 divisions a province) and ONE group offensive whose target line runs across
the whole enemy country (22 provinces through eight states, the river line far behind the
border), every division of the group on it; the armies themselves hold no orders of their own.
A second army holds its own short front on a second border with its own deep line. A second
army group (30 divisions) holds the other enemy's border, not executed. The plans execute on the
declaration and nothing else is ordered. Read your own plan the same way: `hoi4_armies` `plan`
per army and group (kind, executing, the line's provinces and states, each offensive's target
line). An offensive whose target line is one to three provinces in one state is the wrong shape;
draw it with `hoi4_army_offensive` `states` (the target states side by side, in order along the
line). An army inside a group keeps any order of its own and then ignores the group's: delete its
own orders first (`hoi4_army_plan {"clear_orders": true}`, verified by the read-back).

1. `hoi4_wars` : list every border with each enemy; `uncovered_own_border_states` must be empty.
2. `hoi4_armies` : armies, sizes, generals, where they stand. Every army 12-24 divisions with a
   general (`hoi4_army_commander`; take names from the error list, never guess).
3. Split roles:
   - **Line armies** (infantry): one per border sector, `hoi4_army_front` toward the enemy.
   - **Strike armies** (best divisions: armour, motorised, highest attack): 1-3 armies kept
     for offensives. They also get a front line on the sector they will attack from.
4. `hoi4_front_plan {"enemy":"TAG"}` : ranked attack axes (target, entry state, divisions
   needed, jump-off states). Pick the top 1-2 axes.
5. `hoi4_encirclement_candidates {"enemy":"TAG"}` : pockets, their neck states and pincer arms.
   A pocket with `pincer_ready:true` and high score is the first operation.
6. Air: fighters `air_superiority`, CAS `cas` over the region of the main axis
   (`hoi4_air_mission`, state_id of the target).
7. Overseas war: the home army is part of the force. Ship the divisions that fight well in the
   theatre in the first weeks (plan `sea_transfer.routes`; one `hoi4_army_move {army, state_id}`
   per army, three to four weeks through one canal) and let each landed army join a strike
   formation; disband the rest so their equipment refills the front. A war fought with the
   colonial garrison alone is slower than the game's own AI, which ships its home army at once.

## 2. Encirclement procedure

The executor runs this procedure itself when the plan lets it (`war.encircle`, on by default; the
run result's `war.encircle` line says which pocket it is closing and why another was passed over).
The player does it by hand only with the executor off, or for a pocket the executor gave up.

For the chosen pocket (from step 5):

1. **Anvil:** the line army facing the pocket keeps its front line (it pins the enemy).
2. **Pincers:** two strike armies, one at each pincer arm (`pincer_arms`: own state -> neck
   state). Move them there first if needed (`hoi4_army_move` to the own arm state).
3. Each pincer: `hoi4_army_front` toward the neck's owner, then
   `hoi4_army_offensive {"army":..., "state_id": <neck state>}`. Both pincers aim at the
   **neck**, never at the pocket itself.
4. Wait for planning (planning gains 2% a day to its 30% cap: about 14 game days, at most 15;
   `hoi4_wait_for`), then `hoi4_army_plan` execute on both pincers on the same day.
5. Every 3-5 game days: `hoi4_wars` (occupied/threatened states), `hoi4_supply` (under 50% =
   stop that pincer, `hoi4_army_plan execute:false`; under 35% pull part of it out),
   `hoi4_encirclement_candidates` (did the pocket close? `already_cut_off:true`).
6. Closed: pincers get a front facing outward (the rest of the enemy); the anvil gets an
   offensive into the pocket states to destroy it.
7. Next pocket.

No pocket available: attack the top `hoi4_front_plan` axis with the strike armies
(front + offensive toward the axis target, execute), and keep line armies holding. Against a
weak defender whose victory points lie far apart, use objective strikes instead (section 5c).

## 3. Defence procedure

1. Every border covered (`hoi4_wars`). Line armies on fronts; never move them all to attack.
2. Prefer rivers, mountains, forests and forts: a front drawn on good terrain holds with fewer
   divisions.
3. Keep one reserve army one state behind the most threatened sector; when an enemy breaks
   through (`occupied_own_states` grows), counter-attack the broken state with the reserve
   (`hoi4_army_move` into it, or an offensive line).
4. Losing a sector: pull back to the next defensible line instead of leaving divisions to be
   encircled; protect the capital and high-victory-point states first (capitulation comes at
   about 80% of victory points lost). Fall back when half the land around an army is hostile
   (`hoi4_armies` threat) or the neck behind it is 2 own provinces or fewer; the
   `encirclement_risk` flag (70%) comes too late. The runner falls back at the same half
   (`war.pocket_share`, default 50%). The HQ goes first.
5. Use what the enemy gives you: an enemy salient (an enemy-held state sticking into your
   line) is a pocket for you; check `hoi4_encirclement_candidates` every week even in defence.

## 4. Every war tick (every 3-5 game days, speed 2 while a war is managed, never paused)

0. `hoi4_alerts` : the game's own alert row; each alert names the tool that fixes it.
1. Answer events at once (`hoi4_events`, `hoi4_event_choose`): an open event blocks every action.
2. `hoi4_wars` : new occupied or threatened own states, uncovered borders -> fix first.
3. `hoi4_armies` : armies without plans, unassigned divisions (fold them, `hoi4_army_assign`).
4. `hoi4_supply` : under 50% -> no new attacks there; under 35% stop and pull 25-50% of the
   divisions out; resume at 70%.
5. `hoi4_encirclement_candidates` : new pockets -> start section 2.
6. Stalled offensive (no progress for 10+ days) -> stop it, re-plan on another axis. Under
   objective strikes the army turns to its next objective by itself; do not re-order it.
7. Production: replacement equipment for the losses (infantry equipment, artillery, support).

## 5. Tool notes

- `hoi4_army_front` fails in very flat desert where the game shows no highlight: use
  `hoi4_army_move` into the enemy state as a direct attack order instead.
- `hoi4_army_motorization {army, level}`: 0/1/2; level shown in `hoi4_armies` (motorization).
- `hoi4_army_plan {army, mode}`: how the army's battle plans are carried out, `careful`, `balanced`
  (the game's default) or `rush`; with `execute` the mode is set first. Rush suits a weak or
  broken enemy line (few divisions, no forts, low organisation). It attacks every province of the
  plan, lengthens the front and can gather an army in one unsupplied province, so it is a plan
  decision, set with `war.execution` or `war.stall_rush`, and no cure for a plan that stands
  still: an army executing on rush stood three weeks with a flat planning bonus. Go back to
  balanced against a line that holds. Careful suits an army short of supply. (Gap register
  `orders.spearhead_exec_mode`, unvalidated until its live run is recorded.)
- `hoi4_army_create` folds every unassigned division standing in the state into the new army.
- `hoi4_army_detach {army, divisions:[ids], into?}`: move chosen divisions (ids and their template, equipment
  fill and supply from `hoi4_supply`) into a new army or an existing one: weak units to the rear, fresh ones forward.
- Equipment: `macplay sitrep` lists divisions short of an equipment type; losses of artillery and support equipment
  need their own production lines, not only infantry equipment.
- `hoi4_research_start {..., replace:true}` switches a busy research slot.
- `hoi4_division_disband {army, divisions:[ids]}`: disband useless divisions (all of an army's ids
  disband the army); men and equipment return to the pool. See army-organisation.md.
- `hoi4_map_mode {mode}`: supply before an offensive, resistance/compliance for occupied land, air
  for superiority; back to `political` before army orders.
- `hoi4_occupation_law {law}`: default occupation law; `hoi4_occupation` reads it.
- At the end of a war, `hoi4_war_stats`: own losses must be far below the enemy's.
- `hoi4_army_move` replaces the army's battle plan with a manual order (planning is lost).
  With `province_id` the whole army marches on that one province and attacks what stands there: the
  way to mass an army on one objective. It is sent again while any division neither marches on the
  province nor stands in it. `{"army":..., "halt":true}` cancels every march and attack order of
  the army (the unit panel's halt button): worn divisions stop attacking and recover where they
  stand. `hoi4_supply` shows each division's `heading_province`.
- `hoi4_province_graph {"states":[ids]}`: the land provinces of those states and the provinces each
  touches: which provinces an objective can be attacked from, and the way to it over land.
- `hoi4_naval_invasion` needs convoys and naval superiority; its receipt does not confirm the
  landing, so check the map/army after it starts.
- Peace: `hoi4_peace_options`, `hoi4_peace_take {"states":[ids]}`, `hoi4_peace_submit`,
  `hoi4_peace_exit`.

## 5b. Let the plan runner carry routine fighting

At speed 3 a game month passes in under two wall minutes; a player making a few tool calls a
minute cannot re-issue every stalled attack. The plan's `war` object makes the runner do it, and
the player decides strategy:

- `"war": {"enemies": ["ETH"], "axes": [[835, 271], [843, 271, 840]], "theatre": [550, 559]}`:
  every army of `min_army`+ divisions standing in a `theatre` state (or in enemy land) follows the
  axis whose next enemy-held state is nearest: front line, offensive line, execute.
- Every army in the same tick. The runner calls its war step again and again within one tick
  until no army has an order left (`burst_orders` 16, `burst_seconds` 30): a war that opens
  draws every army's lines at once and executes them all in the next tick, and one army's failed
  order never holds the others. The air follows in the same tick (`air_plan` entries, then the
  default war missions), and while an operation runs it runs in every tick. A default war mission
  goes over the operation's regions, the contact line first. A wing that fails over the contact
  line is out of range and is rebased at once to a front base facing the operation; from there,
  and over deeper regions, a failed region is not tried again and the next one is. A wing that
  waits after a failure is asked again within hours. At war the other domains wait up to three game days for their turn
  (`scheduler.war_max_wait_days`).
- A failed war order (front, offensive, plan, move, air mission) rests in game time: 12 game
  hours after its second failure in a row, doubling to 4 days, never wall seconds. A slow
  failure rests in proportion to the seconds it held the input (16 game hours a second, at most
  20 days), so one stuck order never takes the input lane; the army's other orders still go.
- Lines first. An army without its lines gets its front and its offensive line in one step,
  before any rename, commander or disband: planning only grows once the lines stand. In a game
  still paused before the first unpause the executor draws them too, and the feed says
  `setup_complete` when nothing is left to order; unpause then. Trucks (`motorization`) follow
  the lines. Drawing lines is not an attack: an army short of organisation, supply or equipment
  still gets them and plans while it recovers; the limits hold back the execute order and moves.
- The offensive line is drawn across the target state, parallel to the army's front and as wide
  as the state, through the depth of the army's victory-point province (`hoi4_army_offensive`
  `province_id`; without one, through the middle of the state). The game keeps the target line
  where it is drawn (read back: one to three provinces in one state for a one-state stroke), so a
  deep, wide advance needs the line drawn across several states (`states`). An executing army advances to its line and
  stands there: when the row the line was drawn for is held and the plan's next row lies in the
  same state, the executor draws the line again at the new row's depth (the plan keeps
  executing, no new planning wait). By hand: `hoi4_army_offensive` with the next `province_id`.
- Encirclement takes an army only when it has no target of its own or its target lies in the
  pocket or its neck.
- A hold phase (`"axes": []`) prepares the attack that follows it (`hold_prepares`, default on):
  the armies draw their lines toward their next target and plan on them, the execute order waits
  for a phase with axes, and a plan still executing on enemy land is stopped. The planning wait
  therefore runs during the hold, not after it. A phase that writes `"posture": "attack"` is an
  attack phase even with `"axes": []`: each army takes its layout axis, its victory-point row or
  the nearest target. A phase with no axes and no posture stays a hold; a war phase that means to
  attack must say one or the other.
- Before the declaration, `prepare_against` (country tags) in the phase that leads to the war
  draws every army's front and offensive line on that country in peace and lets them plan; the
  war's first day then only executes. Without it nothing is drawn in peace and the first lines come
  days after the declaration, one order per tick.
- A victory-point row held by a country outside the war waits for its own war: it is passed over,
  and the army takes its next row or its layout axis.
- A defender sets `"posture": "defend"`: its hold phases draw no line on enemy land and retake
  nothing (a retake front is an attack). The armies stand on the ground the layout, the guards and
  the defence lines give them and entrench; the attack waits for the phase with axes. The game
  draws one front order along the border with one hostile-held state, so the contact line is shared
  out: every hostile-held state touching own-controlled land goes to the nearest theatre army
  (weighed by `defend_per_state`, 4 divisions per own state touching it), every army takes at least
  its nearest stretch, and each army holds one front toward each of its stretches (at most three).
  A front whose state the enemy has pushed past is drawn again toward the line as it runs, and an
  army that lost its orders draws its fronts again (live: a front toward Tigray covered Begemder and
  Wello, then only Wello's one province once Begemder fell, and the army stood stacked there). The counter-attack phase is entered by measurable conditions: a
  date, `casualty_ratio:<enemy>` (the attacker's losses over the defender's), the defender's own
  surrender progress, or a focus the chosen branch reaches.
- A stretch of the border cut off from the rest (an exclave) is held by one army outside the group, and that army attacks from the war's first hour when its best segment's attack odds against the enemy expected there reach `front.attack_confidence`; the enemy's concentrated reserve counts once over the stretch, never once per segment (live: a 24-division exclave army judged short against 81 "next to it" when about 11 stood there held its line for eight war days).
- Each army group goes for its own objective: the enemy state of most victory points still to take per hop of distance from the group's own border (a hop is the median distance between neighbouring enemy states), the largest group first, no two groups on one state; a group keeps its objective while the enemy holds points there, and a group's offensive carries one objective, never a list of states (the game refuses it). Live: every group went for the capital and the other victory-point states stood untaken when the war ran out.
- An operation forms from the forces present: when none of the armies it names exists (another save's names, or the lane's own merges), its axes are drawn again from the armies on its enemies' borders with its objectives kept. An aborted war is fought again only on a changed cause: planning regained to the operation's ready level, a different axis, or a broken enemy line; until then the other wars are ranked without it. A pocket being closed is finished before a failing verdict ends the operation. Live: a computed war restarted seven and eleven times after one-day prepares at planning near 0, and the second enemy was never attacked.
- `"stall_days": 8` (default): an ordered army that took no province of its target, or of any
  state its divisions stand in, for that long
  first has its plan stopped and planned again (`replans`, default 2 per target: it stands on its
  line, regains organisation, entrenches and rebuilds planning bonus, then executes through the
  planning wait), then gets a second direction (an offensive on another axis, `second_direction`,
  default on), then a direct `hoi4_army_move` into its target. The direct move burns planning
  (3% a day) and has no flank cover.
- `"stall_rush": true` (default off): before all of that, an executing plan that stalled is set
  to rush once per army; it keeps executing and keeps its planning bonus, and the stall clock
  starts again. A plan decision for a weak or broken enemy line, never automatic: rush lengthens
  the front and can gather an army in one unsupplied province.
- `"strike": {"after_vp": 5}` (default off): objective strikes instead of battle plans once the
  player holds `after_vp` of the enemies' victory points. How it chooses, ends and retakes, the
  knobs and how to write the rows: section 5c.
- `"execution": "rush"` (or `"careful"`, `"balanced"`): the execution mode of every driven
  army's battle plans, set once per army when its lines stand and before its first execute
  order. Without the key the game's default (balanced) stands and nothing is sent.
- Rest and resume (defaults): an army rests below 30% of the highest organisation it has shown
  (`rest_below_pct` 0.3) and resumes at 80% (`resume_above_pct` 0.8) with supply at 70%
  (`supply_resume`), after at most `rest_max_days` 20 unless supply is under `supply_hold`.
  `rest_below` / `resume_above` (absolute organisation) replace the shares when set.
- `"supply_floor": 50` (default): an army under 50% supply rests and gets no new attack order
  except a retake of an own state; under `supply_hold` 35 (default; attrition starts there)
  nothing attacks.
- Planning wait (default on): an offensive executes once planning reaches 90% of its 30% cap,
  at most `planning_max_days` 15; skipped `planning_skip_days` 20 before the goal deadline.
  An offensive planned again (a stopped plan) also executes once its bonus has stood still for
  `planning_flat_days` 3: divisions in contact or on the move build none, and the wait would
  only give the enemy the time.
- The stall's direct move goes to the army's victory-point province when it lies in the target
  state (else to the plan path's waypoint, else to the state): it gathers the army on the
  province the plan is after.
- Advance in bounds (`bound`, default on): after a captured hub, port or railway the next
  advance waits until it feeds the front (rail about 10 days, 5 on cores), at most 12 days.
- `"motorization": 2`: every driven army's supply hubs use trucks.
- `"reserve": ["Army 2"]`: armies the runner does not drive. A reserve is ready to move, never
  gone: it still holds the state it stands in with a front on the enemy-held land next to it (no
  move, no attack), so a second front is never left empty. Executing plans are never touched.
- `"guard_states": [559, 844]` (or `"guards": {"Army 3": 844}`): the army standing in that own
  state holds a front there and never attacks. Keep one on every own border state the offensive
  leaves behind: an empty border state is walked into. A guard faces only enemy-held land that
  borders its post or lies within `guard_reach` (70 map units, about two states); a guard with
  no enemy beside it stands ready and draws its line the day a neighbour is at war with it.
- An own state an enemy takes is answered at once by the own-soil step (section 5d), before
  any axis or operation order.
- The war step runs right after events (`"first": false` puts it back after construction): a
  game day passes in about 2.5 s at speed 3.
- `"armies": {"states": [550, 559], "generals": [...], "consolidate": false}`: armies are made
  from unassigned divisions only in those states; generals come from the `hoi4_army_commander`
  list (names outside it are refused).
- Construction works in occupied states you control: railway levels on the axis from the
  nearest port or hub first (top of the queue); a supply hub only when it finishes in time.
- `"disband": {"templates": [...], "max": N}`: divisions of weak templates standing in own states
  outside the theatre are disbanded so their equipment refills the front.

## 5c. Objective strikes: the method that won against a weak defender

Battle plans spread an army along the whole border, and the game extends every offensive line
to the edges of the enemy land, so a planned offensive takes the border states and then stands.
What took victory points at speed 3 was simpler: one direct march order of a whole army on one
victory-point province it stands beside, sent once, and the next objective ordered the day the
last one falls. The strike step of the executor (`war.strike`) does exactly this; a player can do
it by hand with `hoi4_army_move {"army":..., "province_id":...}`.

**When to prefer it.** A defender with few divisions and no continuous line, victory points far
apart, roads more than fronts (colonial and minor wars, a collapsing enemy, the mop-up after a
capitulation of the main army). Keep battle plans and encirclement (sections 2-3) against a
continuous line, a strong defender, or a pocket that can be closed: a march order has no planning
bonus, no flank cover and pushes rather than encircles. Let the opening plans take the border
first (`after_vp`), then switch.

**How a strike runs.**
- The army stands beside the objective, ideally in two or three provinces touching it (more
  directions, OP04). From afar it first marches to an assembly province on its road.
- One order, never repeated while the army moves or fights: a new order starts the march again.
  The tool resends only to divisions that neither march on the province nor stand in it.
- The province falls: the next objective is ordered the same day. Strikes that took their
  objective did so in days to a few weeks.

**Turn away from an objective that holds.** A strike ends when the divisions beside the
objective fall under about 35% of their best organisation, or after about 18 days. Do not feed
it: the objective is closed for that army (about 10 days after a worn strike, 25 after one that
stood its whole time) and the army's next march order goes to another objective. Whether the
same town falls in four days or holds for months varies from game to game; there is no read yet
of the enemy divisions beside an objective, so the step finds out by striking. Do not halt the
army: a halted division walks back to the front line its army still holds, which after an
advance is the border it started from (`halt` stays false unless a plan has a reason).

**Retake behind the advance first.** An advance leaves its victory points empty. A held
objective that is lost again comes before every new one, and so does own land an enemy holds
beside the army. Keep the guard armies as guards on the border the advance leaves behind
(`guards` false): when every army struck, the enemy retook towns and the home border behind
them and the advance starved. A taken victory point at the front keeps one division (`garrison`).

**Guards are posts, not front lines.** A front line follows the border as the advance takes land:
a guard army given a front on its colony's border walked with the advance into an unfed
province and starved there, and a strike army that covered two colonies left both empty when it
went north, and lost one of them. So a formation keeps divisions standing on each own state it
covers while that state touches enemy land (`cover`, one per state, or the size of the task the
plan named), and a guard formation holds its states with every division and stands still where
nothing faces it. The rest of the army strikes.

**Posts stand on fed land and fight for what they cover.** A post never holds where own divisions
starved when its state has a province that fed them: a guard with nothing to face leaves an unfed
province for the nearest fed province of a state it covers (a guard held a captured corridor at
12-19% supply for three months). A covered state the enemy is taking needs more than its watch
(two more divisions than the provinces it lost, within the formation's budget), and its posts go
at the lost land, one order, then they fight for two days before they are sent again: one post
that stood while the enemy took fifteen provinces around it lost the colony.

**A starving stack sends what the fed land can take.** Where a province feeds fewer divisions than
stand in it and their supply is low, the most worn leave for the roomiest fed province beside it
(two steps when nothing beside it has room), as many as that province feeds, at least one. Waiting
for a province with room for all of them kept ten divisions at a tenth of their supply for two
months while their equipment ran out and the stockpile behind them was full.

**Read why an army waits.** Each driven army's status (mode, objective, days, organisation,
supply, posts, garrisons, resting and widening divisions) is a line of the run's `war` block, written
once a game day when it changes. Count the step's orders, not slow-step lines: a run judged by
the slow-step log looked starved while the step had given ninety orders.

**Do not march into land that did not feed.** Land where own divisions once stood at a province
supply too small for two divisions is remembered: left-over divisions do not widen into it, an
assembly there takes two divisions, and the way to the nearest objective goes around it when it
can.

**Never stack more than the head province feeds; spread instead.** A whole army in one
province starves: eleven divisions in one unfed province stood for three months at 6-10% supply
and organisation about 10, while three divisions took a supply hub four days after their order.
The game's own AI fights the same colonial war with about two dozen divisions spread over eleven
to fifteen provinces, never more than four in one, and keeps 75-100% supply; its organisation and
equipment are no better than ours, its supply is. So a strike goes with at most `stack` (4)
divisions from one province (the freshest, those beside the objective first), and the divisions
it leaves over take the enemy provinces beside the army two at a time, those touching the
objective first (`widen`). Each taken province is more land to stand on, another road for
supply and another direction for the next strike; the left-over divisions rejoin their army when
their province is held or after `max_days`. Plan armies one per road and name a fed province as
each row's first path province. Outside a strike, a stack its province cannot feed still sends
its most worn divisions to held land beside it.

**More force does not cure starvation.** Shipping a dozen home divisions into a theatre that
starves at the head made the war slower, not faster: they joined the same corridor, and the
divisions kept for shipping were no longer disbanded, so the front's equipment fill fell from
about 0.8 to 0.3. Ship only what opens its own road (another port, another axis) and keep the
equipment of what is useless flowing to the front. In a war where the enemy's escalation counts
the attacker's divisions in the theatre (Ethiopia 1936: more than 24 regular Italian divisions is
one trigger towards a closed Suez canal), the AI keeps under it.

**Why orders must be few.** At speed 3 one decision and its call take 30-90 seconds of wall time,
5-15 game days. A war of about six months is about twenty decisions. Orders must be few, given
early and meant to last weeks; everything else is a rule the executor runs. A player who
re-orders an army every tick gives the enemy the days.

**Keep the regrouping rules off armies under orders.** The overdrawn rule detaches divisions
from a crowded province and the command step merges small armies: on an army someone is
ordering they undo the grouping. The strike step switches both off for the armies it drives.
An army the player orders by hand goes in `war.reserve` (by exact name, and so does any army
made by a detach); `manage.off: ["overdrawn"]` and `armies.consolidate: false` switch the rules
off for every army.

**In the plan.**

```json
"war": {"enemies": ["ENE"], "strike": {"after_vp": 5, "why": "weak defender, towns far apart"}},
"vp_targets": [
  {"order": 1, "province": 1001, "state": 10, "army": "North strike", "path": [2001, 2002], "vp": 5},
  {"order": 2, "province": 1002, "state": 11, "army": "North strike", "vp": 3},
  {"order": 3, "province": 1003, "state": 12, "army": "South strike", "path": [2010], "vp": 10}
]
```

- `vp_targets` rows per army, in the order its road opens: the step takes an army's rows in list
  order. `army` must be the army's exact name or its `army_layout` name hint; a row without an
  army is not used by the strike step.
- `path`: waypoint provinces from own land to the objective, each touching the next. The first
  is the assembly point (name a fed province); the first one not yet held is the next leg. A row
  is open only when its leg touches land already held; a path through a neutral's land waits
  until that land is the player's.
- With no open row an army takes an enemy victory point with `beside` (2) fresh divisions next to
  it, else the nearest enemy victory point no other army strikes.
- Knobs and defaults: `after_vp` 0, `rest` 0.35, `resume` 0.72, `rest_days` 10, `max_days` 18,
  `close_days` 25, `beside` 2, `stack` 4, `widen` true, `guards` false, `halt` false. `war.reserve` and
  `war.player_claim_seconds` (300) keep the step off armies the player orders.

**What is still unproven.** The game's own AI does not win this kind of war on a fixed date:
measured twice from another seat, it took Ethiopia's capitulation on 17 June once and in early
September once (2 of 32 victory points in mid-February, 7 in mid-April), so judge a run against a
spread of dates, not one mark, and do not end a run as lost only because it is behind the faster
one. With spreading (`stack`, `widen`) and capped assembly marches, four of five product runs in a
row won in 1936 (late June to early September); the one that lost stood with a whole army in a
province that fed nothing. Land with no supply at all (no hub or port in reach) still traps armies
that must cross it; strike across it quickly with few divisions and keep the rest on fed land.
Garrisons for taken victory points and guards for one's own colonies behind an advance are open.
Treat the numbers above as defaults to check, not tuned values.

## 5d. Own soil: what the runner does and what the player decides

Evidence for each line is named in brackets (W = the work folder of the macOS lane).

- **Answered at once, by default.** A lost own state gets an order in the first tick that sees
  it. The runner acts first and wakes the player with what it did; a duty never waits on a
  reader. [W/c9/live/RESULTS.md, windows 17 (w17b); F28]
- **One operation per lost group.** Adjacent lost states are one group and get one answer:
  a strike sized from the enemy the game counts there (and from what the battle can take, plus
  a reserve to rotate), not one army thrown in per tick. A group with no enemy counted gets
  named detachments, never a whole army. [F26, F34, F43; w18b, w20b1]
- **Force counts only if it can reach.** Divisions are counted for a strike only when the reach
  read (or the province graph) says they can get there; each army keeps on its own front what
  the enemy facing it needs (the holding rule), and gives the rest. [F36; w19b, w20b1]
- **Each army attacks from its own side.** A strike stages on the provinces its own divisions
  reach over our ground, never through the target. [F50; w24e1, w27e]
- **Contain while you strike.** Every own state beside the lost ground keeps divisions standing
  on its provinces that touch the enemy, as many as the enemy there can send. When the force is
  short, spread one a state before any state gets a second, the most valuable first. [D15a, F49,
  next 1b; w26e1, w28r1-r3: the empty neighbour was lost while the strike ran]
- **Standing orders take divisions back.** An area defence re-assigns its army's divisions once
  a game day, so a hold or a narrow front does not keep them. Strike and screen divisions come
  first from armies without one; those from an area-defence army are detached into a temporary
  army for that lost state and come home by a detach when it is ours again. [F55, F61, D17;
  w27b, w27e]
- **The operation owns its states.** While an own-soil operation runs, no other lane or plan
  operation draws a front, an offensive or an area defence onto its states, and no army-wide order
  reaches an army whose divisions strike. [F38, F40, F45, next 1a; w20b1, w24l1]
- **Strike on.** When the target is ours again the same divisions go on to the next lost state of
  the group in that tick. [F46, F51; w26l1]
- **Ask for air, say why when none can come.** A strike borrows lower-priority wings over its
  target and rebases a wing that is out of range. When no base reaches, that is one finding with
  the nearest base and its distance, not a repeated order. [F44, L1; w24l1, w24e1]
- **A position beyond restoring is one decision.** When everything the armies can give past what
  their fronts keep cannot retake all lost groups, or a whole attack window retook nothing, the
  force goes to the capital's group first, then the groups on the capital's land, and the rest
  are held without small attacks. The player gets one wake with the numbers: states lost, enemy
  counted, needed, can give, kept. The player decides then (more force, another front, peace),
  not the runner again. [Item 4; W/c9/live/w24c: many small detachments, nothing retaken in ten
  days]
- **The player's part.** An own-soil wake says what was done and why. Override it only with
  something the runner cannot see, such as a diplomatic way out, a new army from production or a
  naval landing. Never re-issue the same order by hand.

## 6. Principles (any war)

- **Take states, not only points.** A state is controlled by whoever holds its largest victory point, and
  some countries' surrender rules count states: Ethiopia in 1936 gets a 15% lower surrender limit once it has
  controlled half of its states or fewer for 90 days, which is why it capitulates at about half of its victory
  points. Read the enemy's decisions and national spirits in the game files for such rules before the war;
  order objectives so the states fall early (the cheapest largest point of each state), because the clock
  starts with the state count, not with the points. The strike step weighs such points (`state_weight`).
- **Supply caps a front.** Every front has a supply ceiling. More divisions than it carries starve all of them
  (18 divisions on one front sat at 14-27% supply and organisation about 12). Read `hoi4_supply` every war tick;
  when an army is below 50% supply, thin it (split and move part elsewhere) rather than adding more.
- **Quality at the front, quantity in the rear.** When supply is the limit, every division at the front eats the
  same supply and manpower whether it fights well or not. Attack with the best divisions only (highest attack,
  full equipment, good organisation); pull weak units (irregulars, cavalry, under-strength or low-equipment
  divisions) out of the strike armies (`hoi4_army_split`, `hoi4_army_merge`) into a rear army that holds quiet
  borders and captured states. Fewer, better divisions at full supply beat many starving ones.
- **Concentrate on victory points.** Strike armies go for the enemy's victory-point cities in order of value, not
  along the whole border; the line armies only hold.
- **Organisation decides attacks.** Attack with organisation above about 50% of the template's max; rest at about
  30%, resume at about 80%, then attack again all at once on the same axis. Continuous weak attacks lose. Under
  objective strikes a worn army turns to another objective instead of resting in front of the same one (5c).
- **Size an attack on the enemy expected there, hold against the worst case.** The enemy's unseen reserve
  can be in one place, not in every place: an attack on a stretch counts what is seen there plus that
  stretch's share of the reserve, counted once across the front; only a hold assumes the whole reserve
  could arrive. Charging the whole reserve against every stretch made every attack look hopeless and none
  was funded.
- **A battle is won over hours, not by the first line.** The divisions behind the battle width rotate in as
  the first line loses organisation, and planning is worth far more than its attack bonus: over 1,078 battles
  the beds read, the attacker's depth behind the width and its planning predicted who was winning much
  better than the ratio of the first lines alone. Attack with a second line behind the first, from plans
  near full planning; never judge an attack by the width-capped first line.
- **An unreachable threshold must never mean no attack.** When no stretch reaches the attack confidence,
  fund the best attack that is still worth more than it costs and record the shortfall (`no_attack_funded`
  with its odds): a silent nothing looks like caution and loses the war's tempo.
- **Exploit what the enemy lacks.** No air force: every fighter and CAS wing over the attack. No anti-tank: armour
  and fast divisions lead breakthroughs and pincers. Weak defence in open terrain: encircle there.
- **Aim at victory points.** Capitulation comes from lost victory points; the capital and big cities end wars, so
  operations point at them, and defence protects one's own.
- **Reinforcements take time.** Moving divisions by sea or across a continent takes weeks to months; decide in the
  first days of a war, not when the front stalls.
- **Motorize supply far from railways.** An army fighting beyond the railheads (colonies, deserts,
  mountains, deep advances) gets far more supply when its hubs use trucks:
  `hoi4_army_motorization {army, level:2}` (one army rose from 29% to 41% supply in nine game days).
  A fully motorised hub uses 60 trucks, so keep a truck production line running.
  Set it on day one of such a war, not after the attack stalls.
- **Read the scenario's own rules.** Missions, timers and war-ending conditions of the country's focus
  tree and decisions decide what "winning" means (a mission timer can end a war as a loss even while
  advancing); check them before planning and plan the operation around them.
- **Construction is slow.** Buildings finish long after a short war; in a war of months spend factories on the
  economy and production, not on front-line infrastructure or supply hubs.
- **Never idle, never busy.** Every army has a standing order (hold a border, reserve, an offensive or a strike);
  every stalled offensive is re-planned or turned to another objective, every idle army gets a task. An order that
  is working is left alone: re-issuing it costs days (5c).
- **Adapt.** When the situation changes (new enemy, counter-offensive, an ally collapsing, a pocket against you),
  stop, re-read `hoi4_wars`, `hoi4_front_plan` and `hoi4_encirclement_candidates`, and re-plan from section 1. No
  scenario plan survives contact; these principles do.

## 7. Tactics: continuous play at speed 3

| ID | Tactic | How it works | When | Mode |
|---|---|---|---|---|
| CP01 | War-readiness gate | Before a declaration: fronts on every border, plans drawn 15 days earlier, fighters up 7-14 days earlier, laws at their gates, stockpile cover 30+ days, generals and HQs placed, motorisation set; the declaration waits for them | Every planned war | FAIR |
| CP02 | Switch production when the tech lands | The tech completion is the trigger for the line rule (tier guard or parallel ramp), not a later review | Tier techs | FAIR |
| CP03 | Pockets from candidates | Close pockets with `hoi4_encirclement_candidates` and an offensive into the neck, planned ahead, not hour-by-hour micro | Every war | FAIR |
| CP04 | Cancel losing attacks | The casualty-ratio rest rule and careful execution stop attacks that lose badly | Every war | FAIR |
| CP05 | Events by option name | Answer events with `event_rules` by option name, never by index | Always | FAIR |
| CP06 | Peace conference | The game pauses itself; bid by the peace order | Each capitulation | FAIR |
| CP07 | Rebalance after a capitulation | A phase that enters on the capitulation frees the guards, re-axes the armies, switches occupation laws and moves factories land to air or navy | Each capitulation | FAIR |
| CP08 | Air missions at war start | Air plan entries with a `when` on the war predicate start every wing at once | War start | FAIR |
| CP09 | Posture per phase with a cull | Each phase sets the production posture and removes the lines it no longer needs | Phase changes | FAIR |
| CP10 | Objective strikes | One march order of a whole army on a victory-point province it stands beside, sent once; the next objective the day it falls (`war.strike`, 5c) | Weak defender, victory points far apart | FAIR |
| CP11 | Strike or battle plan | Strikes against a weak defender without a continuous line; battle plans and pockets against a line, a strong defender or a pocket that can close; the opening plans take the border first (`after_vp`) | Choosing the war method | FAIR |
| CP12 | Turn away from a town that holds | A strike ends at about 35% of best organisation or 18 days; the objective closes for the army and it marches on another; no halt order (halted divisions walk back to the old front) | Every strike | FAIR |
| CP13 | Retake behind the advance first | A lost objective and own land an enemy holds beside the army come before new objectives; guard armies stay guards (`guards` false) | Every advance | FAIR |
| CP14 | Stack only what the head feeds | The strike sends the whole army into one province: plan one small army per road, sized to the supply where the road ends, with a fed assembly province first in the path | Planning strike armies | FAIR |
| CP15 | Few, long-lived orders | A decision costs 5-15 game days at speed 3, so a six-month war has room for about twenty; rules carry the rest; never re-issue an order that is working | All war play at speed 3 | FAIR |
| CP16 | Regrouping rules off ordered armies | The overdrawn rule and command merges undo a grouping someone is ordering: the strike step switches them off for its armies; hand-ordered armies go in `war.reserve` by exact name | Hand orders beside the executor | FAIR |
| CP17 | Line the whole cut-off stretch | A holder of a border stretch with no land link fronts every state of it, short or not; a front over part of it is drawn again over all (a one-province front left the rest open and the holder idle) | Every exclave or cut-off border | FAIR |
| CP18 | React to the answer, not to "refused" | Not applied (nothing changed): post once more, then the next objective; diverged (something else stands): keep the army's own offensive if the read shows one, else draw again once; unknown: wait for the read, never re-post | Every offensive order | FAIR |
| CP19 | The bigger war comes back | A war aborted earlier whose cause changed displaces a running war worth far less (`units.war_displace_ratio` of its border gain); a war never fought starts beside the running one when its gain per enemy division facing it is that many times higher | Several wars at once | FAIR |
| CP20 | Prepare, then declare, then execute | A dated war is prepared from `units.prepare.horizon_days` before its date (default three planning leads): armies composed first, fronts and offensive lines drawn in peace; an army whose own plan stands is never merged, split or regrouped (moved divisions lose planning) unless it stands on a segment below `units.prepare.emergency_defend`; the declaration is never delayed for planning; an operation leaves Prepare as soon as its attack odds at the current planning clear `units.front.attack_confidence`, waits only while the odds projected to its latest date (`units.prepare_max_days`, default the whole planning lead) would clear it, and is released as not viable (a `prepare_not_viable` row naming both odds) when they would not | Every planned war and every army offensive | FAIR |
