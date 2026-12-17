//! Military domains besides the war step (coverage audit wave 2: W2-1 army groups, W2-4 navy,
//! W2-5 air superiority, W2-9 casualty ratio, W2-11 naval invasions; section 4 rules 27, 28, 31),
//! one verified action at a time through the same tools as every other plan step. A child
//! module of `plan_run` (declared there with `#[path]`) like plan_manage.rs: one-shot work is
//! kept in `State::done` keyed by the item's `id` (else its list position) and the timers in
//! `State::bad`, both persisted in plan_state.json; every order goes through `State::act` and
//! its failure ledger (an order refused 3 times in 10 game days is not sent again, and
//! plan_manage's rule 35 wakes the player). All cadences are game time.
//!
//! Hooks in plan_run.rs: [`step`] runs in the tick right after plan_manage's step; [`hold_step`]
//! runs right after the events, before the layout and the war step (in peace too); the war
//! step's guard loop gives an army [`holding`] a corridor no guard order, only its pocket
//! fall-back; `run` adds [`take_alarms`] to its `alarms` and [`digest`] as `military`. A wake is
//! the alarm {"code":"wake_player","rule","reason","message","evidence"}, once per reason per
//! `manage.wake_repeat_days` (7).
//!
//! Plan keys:
//!   army_group   [{"id","name"?,"armies":[..],"marshal"?,"when"?}] (W2-1, audit G4-G5): once
//!                `when` holds and every entry of `armies` exists (an army_layout name_hint means
//!                the army playing that role, anything else an army name, hoi4_armies), the armies
//!                are grouped once (hoi4_army_group_create; an army still missing after 30 game
//!                days no longer holds it: the two or more present are grouped and the player is
//!                woken once); then `marshal` (a general's name, or
//!                a list tried in order) leads the group once (hoi4_army_commander with the
//!                group's name; the tool promotes a general to field marshal itself, 40 command
//!                power: short of it the step waits 7 game days). Never churn: a group that
//!                already has a field marshal keeps him, `reassign` is never sent (a marshal who
//!                leads another army is refused and the next name is tried), and an army that
//!                already belongs to another group is never regrouped (the player is woken).
//!                `name` is the digest label (the game names the group). Done-memory
//!                `agrp:<id>` (grouped) and `agfm:<id>` (led); checked once a game day
//!   navy         {"posture":"none"|"coastal"|"blue_water","fleets":[{"fleet","state_id"?,
//!                "admiral"?,"missions":[{"id"?,"mission","regions":[..],"task_force"?,
//!                "state_id"?,"when"?}]}],"convoy_escort"?,"admirals"?,"repair_below"?,
//!                "repair_until"?} (W2-4, audit K2-K4, K10, rule 31), every 3 game days from
//!                hoi4_fleets, one action per tick. posture "none" switches the step off (the
//!                other postures are for people and the lint). In order:
//!                1. any own task force on a mission whose strength is below `repair_below`
//!                   (default 0.5; 50 means 50%) is sent to port with mission hold and left
//!                   there until it is back at `repair_until` (default 0.9);
//!                1b. task-force shape (hoi4_fleet_assign / merge / split / reserve, one order per
//!                   tick, re-read every time): a task force named in `fleets[].task_forces` that
//!                   sails in another fleet joins this one; `fleets[].merge` true joins all of the
//!                   fleet's task forces into one (again at most once a week: task forces in other
//!                   ports stay apart); a task force of the fleet with more ships than
//!                   `fleets[].task_force_max` is split in half (not with merge); a task force named
//!                   in `reserve` goes to the reserve fleet once. Repairing task forces and the
//!                   running invasion's fleet are left alone;
//!                2. admirals once: `fleets[].admiral` or `admirals` ({"<fleet>":"<admiral>"} or
//!                   [{"fleet","admiral"}]) through hoi4_fleet_admiral, only for a fleet without
//!                   one, and never an admiral who leads another fleet (the tool would move him);
//!                3. per task force of a listed fleet, the planned mission is the entry of
//!                   `missions` (task_force absent or this one) whose `when` holds and began to
//!                   hold last (a new war's mission over a standing one; plan order among those
//!                   that began to hold in the same game hour); its `regions`
//!                   (sea region display names, or {"region","state_id"}) are added to the
//!                   fleet's area first (hoi4_fleet_region; the coastal `state_id` is the
//!                   region's, the entry's, the fleet entry's, else the fleet's home port state),
//!                   then the mission is given (hoi4_fleet_mission): an idle task force (hold)
//!                   always gets it, one on another mission once per entry (a mission the player
//!                   sets afterwards stands), reserve task forces never.
//!                `convoy_escort` {"fleet","task_force"?,"regions":[..],"when"?,"on"?} is a
//!                convoy_escort entry put before that fleet's own missions. Done-memory
//!                `nrep:<task force>`, `nadm:<fleet>`, `nreg:<fleet>|<region>`,
//!                `nmis:<task force>:<entry>`
//!   invasions    [{"id","from_state","target_state","target_province"?,"armies":[..],"fleet"?,
//!                "when"?,"with_harbor"?,"source_offset"?,"landing_offset"?,"stage_days"?,
//!                "prepare_days"?,"execute_days"?,"land_days"?}] (W2-11, audit H16): one invasion
//!                at a time, the first not finished whose `when` holds, through
//!                hoi4_naval_invasion (state_id = `target_state`, the state of `target_province`:
//!                `facts.py province <id>` names it; the tool lands on a state). Its armies are
//!                driven one after another (the game's base cap is one invasion plan; an army over
//!                the division cap, base 4, is the game's refusal): `fleet` first gets
//!                patrol on every surface task force of the country over every route region
//!                (earlier missions given back after the landing or the final abort), the army moves to `from_state` (hoi4_army_move once),
//!                the invasion is ordered (source_state_id `from_state`), and after `prepare_days`
//!                its plan is executed (hoi4_army_plan execute:true, every 5 game days while the
//!                game answers plan_not_executable: preparation or naval dominance). Default
//!                `prepare_days`: the game's 60 days less the researched invasion techs (Man the
//!                Guns: transport 50, landing craft 40, tank landing craft 30; tech_done reads, an
//!                unreadable tech counts as not researched); the same techs give the division cap
//!                of one plan (4/6/10/15). Before its move an army with front or battle-plan orders
//!                (hoi4_armies battle_plan_orders; an order keeps the invasion from starting) or
//!                over the cap has its divisions (at most the cap; all but one when it only has
//!                orders) detached into their own army without orders (hoi4_army_detach), bound
//!                to the role name "<army> (<id>)" and driven instead (done once per army).
//!                `manage.invasion_base_days` (60), `manage.invasion_base_divisions` (4) and
//!                `manage.invasion_techs` {"<tech>":{"prep_days","divisions"}} override the table.
//!                Landed when `target_province` (else any province of `target_state`) is held by
//!                the player after the first army executed. Aborted, with a wake, on a typed
//!                refusal (not_coastal, source_not_coastal, own_state, no_such_army,
//!                invalid_target, ...), an order the ledger refuses, an army lost, and after
//!                `stage_days` (default 20) waiting for an army or transports, `execute_days`
//!                (default 60) not executable, or `land_days` (default 30) without a landing.
//!                The war step leaves the armies of the running invasion alone (its cooldown is
//!                held; list them in `war.reserve` too), the navy step its fleet, and the rests
//!                below its armies. Done-memory `inv:<id>:start`, `:move:<army>`,
//!                `:ordered:<army>`, `:exec:<army>`, `:tf:<task force>`, `:fleet`, `:landed`,
//!                `:aborted`.
//!                The sea landing as an operation (never run live: each key is off
//!                when absent, an entry without them runs exactly as above):
//!                `route_regions` [sea regions the transports cross, as navy missions write them]
//!                go into `fleet`'s area before its invasion support (hoi4_fleet_region, one a tick;
//!                `inv:<id>:reg:<region>`, `inv:<id>:route` when all are in); `execute_when` (a
//!                predicate, e.g. at_war_with:NOR) holds the order until it is true (1.20.1
//!                keeps no landing order drawn in peace, 297P3): the staged army waits, re-read
//!                every quarter day, and is ordered in the declaration's tick or the next;
//!                `prewar_order: true` first tries a pre-war order (hoi4_naval_invasion
//!                before_war); a game that takes none (before_war_not_taken) makes the staged
//!                army wait the same way (`inv:<id>:prewar_refused`);
//!                the clocks run from the declaration; `gates` {"convoys_per_division" (6, the game's
//!                ESTIMATED_CONVOYS_PER_DIVISION), "patrol_days" (50: dominance grows 2% of its
//!                target a day), "when" (e.g. naval_dominance:<region> >= 0.6 per route region,
//!                air superiority)} hold the execute while transports are short (the need is
//!                reserved for the convoy rule from the start, `manage.convoy_reserve`), while
//!                `gates.when` is false (dominance or cover lost: hold), and while it is unknown
//!                and the route has been patrolled less than patrol_days; `follow_up`
//!                {"reinforce":[armies],"watch_days" (30),"on_cut_off":"reinforce"|"withdraw"|
//!                "wake"} sends the reinforcements through the taken state once landed, and for
//!                watch_days a lost beachhead reinforces again, withdraws the landing armies to
//!                `from_state`, or wakes the player (always woken). The front on the beachhead
//!                is the plan's own: an operations[] entry whose `when` is
//!                controls_state:<target_state> takes the landed armies like any land operation
//!   hold_targets [{"id","army","provinces":[province ids along the corridor, rear first],"when"?,
//!                "until"?,"state"?}] (lesson L01: Somaliland, Jubaland, Afar and Wello were lost
//!                behind the strike armies): `army` (an army name, or an army_layout name_hint:
//!                the army playing that role) holds the supply corridor behind the advance. The
//!                hold starts once `when` holds and ends for good once `until` holds; an entry
//!                without `army` is the player's (never acted on). While it runs the army's post
//!                is the most forward listed province the player controls, unless a listed
//!                province behind it is lost: then the rearmost such province (retake the corridor
//!                first); with none held the player is woken and the army waits. Judged once a
//!                game day and at once when a listed province changes controller (its state's
//!                hoi4_states read, every tick through the tick's read cache): when the army is not
//!                known to be heading for or standing in its post, one hoi4_army_move {army,
//!                state_id (the province's state), province_id}; a receipt whose pre-check says
//!                "already heading or standing there: nothing was sent" is trusted and the move is
//!                not sent again until the post changes (a move that was sent is checked once more
//!                a day later through that pre-check). An executing battle plan is stopped first
//!                (hoi4_army_plan execute:false). Never for an army with encirclement_risk
//!                (hoi4_armies threat) or during the war step's pocket fall-back from one (the
//!                pocket timer): the fall-back owns it then, and the post is ordered again once it
//!                is over. Never for an army the player ordered (war.player_claim_seconds) or one
//!                in the running naval invasion. The order goes through the failure ledger: 3
//!                failures in 10 game days and it is not sent again, the player is woken. A
//!                province's state is learned from the own and the enemies' hoi4_states reads
//!                (victory points, provinces held by others), then by reading candidate states
//!                (`state` first, then the nearest to the corridor, at most 8 a tick); a province
//!                found in none wakes the player. Binding: while the hold runs the army is bound
//!                in `war_guard` to its post's state (its guard post before the hold is kept, and
//!                is the army_layout guard_states_in_order[0] after a restart); the war step
//!                neither drives it, nor draws it to retake a state, nor sends its guard order.
//!                When the hold ends (`until`, the entry removed, its army changed) the army is
//!                bound to its old guard post again with its guard stage reset, so the war step
//!                sends it back there and draws its front; an army that was no guard goes back
//!                to the war step. One army, one hold (the first entry in list order). Done-memory
//!                `hold:<id>:on`, `hold:<id>:released`; the post, the last order and the province
//!                index are this server life's
//!   manage      the standing rules here run only when the plan has `manage` (like plan_manage's):
//!                "casualty_ratio_max":2.0 own / enemy losses (hoi4_war_stats, per enemy over the
//!                war relations with the player) over "casualty_window_days":14 above which, with
//!                at least "casualty_min_losses":1000 own losses, every attacking army on that
//!                enemy's front (plan executing, or driven by the war step; guards and invasion
//!                armies never) rests "casualty_rest_days":7 (W2-9, rule 28): its plan is stopped
//!                (hoi4_army_plan execute:false), the war step leaves it alone, and when the rest
//!                is over a plan this rule stopped is executed again; the player is woken with
//!                the numbers. One enemy: every attacking army is on its front; several: the
//!                controller of the army's war target state decides, and an army without one is
//!                unknown and never rested. An army is judged again only a full window after it
//!                resumed. Sampled once a game day.
//!                "enemy_air_superiority":0.6 (W2-5, rule 27): every 3 game days, a front region
//!                (where own CAS wings fly, plus "air_front_regions":[ids or names]) whose enemy
//!                air superiority is above it gets one more fighter wing per action
//!                (hoi4_air_mission air_superiority; standing-by wings first, never a wing the
//!                air_plan names or one over another such region, a moved wing stays 14 days),
//!                and when that is the only front region its attacking armies hold
//!                "air_hold_days":10 (resumed earlier once no front region is above the limit).
//!                The superiority is read from hoi4_air_regions `regions[].enemy_air_superiority`
//!                (0..1 or a percent: the enemy's share of the region's air superiority, the
//!                region colour of the air map); the tool reports it null with
//!                `enemy_air_superiority_reason` until it is located in memory, so today the
//!                rule reports unknown (with that reason) and acts on nothing. A front region
//!                without a value is never judged troubled.
//!                "off":["casualties","air_superiority"] switches these rules off
//!   air_ops      not a key: air_plan (plan_manage.rs) sends its `mission` to hoi4_air_mission as
//!                written, so strategic_bombing, naval_strike, port_strike, logistics_strike,
//!                interception, air_supply, naval_mines, recon, ... are air_plan entries already.
//!
//! Rests (both rules): `mrest:<cas|air>:<army>` (the start) and `mstopped:<army>` (the plan was
//! stopped by the rule) in the done-memory, the end in the skip timer `mrest`, `mresumed:<army>`
//! when it ended; the war step's cooldown for the army is held to the end of the rest (again
//! after a server restart).
//!
//! `when` goes through `when_holds`: a `crate::plan_predicate` predicate judged with the tick's
//! reads; an atom that cannot be read is unknown and the item waits.
use super::{item_id, list, strings, text, GameHour, State, Tools, DAY};
use crate::error::Result;
use crate::plan_predicate::{Cache, Ctx, Truth};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Duration;

/// The launch rule of the invasion lane: whether a landing is advantageous now (pure).
#[path = "plan_invasion_assess.rs"]
pub(crate) mod assess;

/// Losses per enemy tag: (own, enemy), in men.
pub(super) type Losses = BTreeMap<String, (f64, f64)>;

/// What the runner keeps for these rules besides `done` and the skip timers.
#[derive(Default)]
pub(super) struct Memory {
    /// Enemy fighters active per strategic region as the region window last showed them, with the
    /// game hour of the read (plan_air: the air war by situation).
    pub(super) air_seen: HashMap<i64, (f64, GameHour)>,
    /// (wing, mission) pairs the game refused (plan_air mission entries leave them out a while) -> when.
    pub(super) air_refused: HashMap<(String, String), GameHour>,
    /// The enemy's share of the air per region as the region window estimated it, with the hour (plan_airborne).
    pub(super) air_share: HashMap<i64, (f64, GameHour)>,
    /// Wake alarms raised since the last run result.
    alarms: Vec<Value>,
    /// The last status line of each rule (the run result's `military`).
    notes: BTreeMap<String, String>,
    /// (game hour, enemy tag -> (own losses, enemy losses)) once a game day, for rule 28.
    losses: Vec<(GameHour, Losses)>,
    /// Armies whose war cooldown this server life holds for a rest (after a restart the
    /// persisted rest sets it again once).
    cooled: HashSet<String>,
    /// hold_targets: army -> (the hold's id, the army's `war_guard` post before the hold).
    held: HashMap<String, (String, Option<i32>)>,
    /// hold_targets: hold id -> the last move it sent.
    hold_orders: HashMap<String, HoldOrder>,
    /// hold_targets: hold id -> the controllers of its provinces last seen.
    hold_seen: HashMap<String, String>,
    /// Province -> state, learned from hoi4_states reads (map facts: they never change).
    province_state: HashMap<i64, i64>,
    /// States whose every province was read into `province_state`.
    scanned: HashSet<i64>,
}

/// The last move a hold sent.
struct HoldOrder {
    army: String,
    post: i64,
    at: GameHour,
    /// The receipt's pre-check said the army was already heading for or standing in the post.
    under_way: bool,
}

/// An army was renamed (army_layout gives it its role's name): its rests and holds follow it.
pub(super) fn army_renamed(memory: &mut Memory, old: &str, new: &str) {
    if memory.cooled.remove(old) {
        memory.cooled.insert(new.to_string());
    }
    if let Some(v) = memory.held.remove(old) {
        memory.held.insert(new.to_string(), v);
    }
    for order in memory.hold_orders.values_mut() {
        if order.army == old {
            order.army = new.to_string();
        }
    }
}

/// The wake alarms raised since the last call (the run result's `alarms`).
pub(super) fn take_alarms(state: &mut State) -> Vec<Value> {
    std::mem::take(&mut state.military.alarms)
}

/// The last status of each rule (the run result's `military`), or None when nothing ran.
pub(super) fn digest(state: &State) -> Option<Value> {
    (!state.military.notes.is_empty()).then(|| json!(state.military.notes))
}

/// The military rules as lanes of the pass (plan_run.rs `lanes`): rests that are over, the
/// running naval invasion, the casualty and air superiority rules, army groups, the navy.
pub(super) const LANES: [super::Lane; 9] = [
    ("rests", |state, tools, _, lease, now| {
        rest_step(state, tools, lease, now)
    }),
    ("invasion", invasion_step),
    ("casualties", casualty_rule),
    ("air_superiority", air_superiority_rule),
    ("air_attach", air_attach_rule),
    ("air_situation", super::plan_air::air_situation_step),
    ("airborne", super::plan_airborne::airborne_step),
    ("army_groups", army_group_step),
    ("navy", navy_step),
];

/// The military rules in one chain (the tests' view of the old domain).
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    // a direct call stands for a tick at `now` (the ledger counts game hours)
    state.clock = now;
    for (_, rule) in LANES {
        if let Some(done) = rule(state, tools, plan, lease, now)? {
            return Ok(Some(done));
        }
    }
    Ok(None)
}

// ---------------------------------------------------------------------------------------------
// Shared helpers.

/// Whether a plan item's `when` holds now: missing or empty holds; anything else is a
/// `crate::plan_predicate` predicate (an unknown atom is Unknown: the item waits).
fn when_holds(state: &mut State, tools: &dyn Tools, when: &Value, now: GameHour) -> Truth {
    match when {
        Value::Null => Truth::True,
        Value::String(s) if s.trim().is_empty() => Truth::True,
        _ => super::judge(state, tools, when, now),
    }
}

/// A section's last status line (the alerts rule reads the owning step's reason here).
/// Every note of these rules (the lane-turn record reads them).
pub(super) fn notes(state: &State) -> &BTreeMap<String, String> {
    &state.military.notes
}

pub(super) fn note_of<'a>(state: &'a State, key: &str) -> Option<&'a str> {
    state.military.notes.get(key).map(String::as_str)
}

fn note(state: &mut State, rule: &str, line: impl Into<String>) {
    state.military.notes.insert(rule.to_string(), line.into());
}

/// [`note`] for the command rules kept in plan_formations.rs (their lane is `command`).
pub(super) fn set_note(state: &mut State, rule: &str, line: impl Into<String>) {
    note(state, rule, line);
}

fn off(plan: &Value, rule: &str) -> bool {
    strings(&plan["manage"], "off").iter().any(|r| r == rule)
}

/// A fraction: 0.5 or 50 (percent) both mean one half.
fn as_fraction(v: &Value) -> Option<f64> {
    v.as_f64().map(|f| if f > 1.0 { f / 100.0 } else { f })
}

fn fraction(v: &Value, default: f64) -> f64 {
    as_fraction(v).unwrap_or(default)
}

/// A positive whole number of game days, else `default`.
fn days(v: &Value, default: i64) -> i64 {
    v.as_i64().filter(|d| *d > 0).unwrap_or(default)
}

/// The error code of a refused order (`State::act` reports "code: message").
pub(super) fn code(why: &str) -> &str {
    why.split(':').next().unwrap_or("").trim()
}

/// Raise a `wake_player` alarm for `reason` when its situation is new (plan_manage `wake_due`).
fn wake(
    state: &mut State,
    plan: &Value,
    now: GameHour,
    rule: Value,
    reason: &str,
    message: String,
    evidence: Value,
) {
    if !super::plan_manage::wake_due(state, plan, now, reason, &message, &evidence) {
        return;
    }
    state
        .military
        .alarms
        .retain(|a| a["reason"] != json!(reason));
    state.military.alarms.push(
        json!({"code": "wake_player", "rule": rule, "reason": reason,
        "message": message, "evidence": evidence}),
    );
}

/// An army entry of a plan item: an army_layout name_hint means the army playing that role,
/// anything else is an army name.
fn resolve(state: &State, hint: &str) -> String {
    state
        .layout
        .get(hint)
        .filter(|a| !a.is_empty())
        .cloned()
        .unwrap_or_else(|| hint.to_string())
}

fn army_row<'a>(roster: &'a Value, name: &str) -> Option<&'a Value> {
    list(roster, "armies")
        .iter()
        .find(|a| text(&a["army"]) == name)
}

/// The strength of a task force (hoi4_fleets) as a fraction, None when unreadable.
fn strength(tf: &Value) -> Option<f64> {
    tf["strength_percent"]
        .as_f64()
        .map(|p| p / 100.0)
        .or_else(|| {
            let max = tf["max_strength"].as_f64().filter(|m| *m > 0.0)?;
            Some(tf["strength"].as_f64()? / max)
        })
}

pub(super) fn same_name(a: &str, b: &str) -> bool {
    !a.trim().is_empty() && a.trim().eq_ignore_ascii_case(b.trim())
}

// ---------------------------------------------------------------------------------------------
// Rests (rules 27 and 28): stop an army's plan, hold the war step off it, resume at the end.

/// Whether the army rests for either rule.
fn resting(state: &State, army: &str) -> bool {
    state.done.keys().any(|k| {
        k.strip_prefix("mrest:")
            .and_then(|r| r.split_once(':'))
            .is_some_and(|(_, a)| a == army)
    })
}

/// Whether the army's last rest ended less than `span` game hours ago.
fn resumed_within(state: &State, army: &str, now: GameHour, span: GameHour) -> bool {
    state
        .done
        .get(&format!("mresumed:{army}"))
        .is_some_and(|at| now - *at < span)
}

/// Start a rest of `rest_days`: an executing plan is stopped first (the only input). Returns
/// the action's line when an order was sent.
fn start_rest(
    state: &mut State,
    tools: &dyn Tools,
    lease: &str,
    row: &Value,
    why: &str,
    rest_days: i64,
    now: GameHour,
) -> Result<Option<String>> {
    let army = text(&row["army"]).to_string();
    if army.is_empty() || state.skipped(now, "mrestfail", &army) {
        return Ok(None);
    }
    let mut line = None;
    if row["plan_executing"] == json!(true) {
        let (ok, msg) = state.act(
            tools,
            lease,
            "hoi4_army_plan",
            json!({"army": army, "execute": false}),
            "mr",
        )?;
        if !ok {
            state.skip(now, "mrestfail", &army, 2 * DAY);
            return Ok(Some(format!("rest {army}: stop plan: {ok} {msg}")));
        }
        state.done.insert(format!("mstopped:{army}"), now);
        line = Some(format!(
            "{army} rests {rest_days} days, plan stopped: {ok} {msg}"
        ));
    }
    state.done.insert(format!("mrest:{why}:{army}"), now);
    state.skip(now, "mrest", &army, rest_days * DAY);
    state.war_cool.insert(army.clone(), now + rest_days * DAY);
    state.military.cooled.insert(army);
    Ok(line)
}

/// Rests that are over end here: the war step may drive the army again, and a plan the rule
/// stopped is executed again.
fn rest_step(
    state: &mut State,
    _tools: &dyn Tools,
    _lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let rests: Vec<(String, String, String)> = state
        .done
        .keys()
        .filter_map(|k| {
            let (why, army) = k.strip_prefix("mrest:")?.split_once(':')?;
            Some((k.clone(), why.to_string(), army.to_string()))
        })
        .collect();
    if rests.is_empty() {
        return Ok(None);
    }
    for (key, why, army) in rests {
        let until = state
            .bad
            .get(&format!("mrest:{army}"))
            .copied()
            .filter(|u| *u > now);
        if let Some(until) = until {
            if state.military.cooled.insert(army.clone()) {
                state.war_cool.insert(army, until);
            }
            continue;
        }
        state.done.remove(&key);
        state.military.cooled.remove(&army);
        state.war_cool.remove(&army);
        state.done.insert(format!("mresumed:{army}"), now);
        if state.done.remove(&format!("mstopped:{army}")).is_none() {
            note(state, "rest", format!("{army}: rest ({why}) over"));
            continue;
        }
        // The plan stays stopped: the war step brings a stopped plan back through its own gates
        // (planning, supply, organisation, equipment fill). An execute order from here went past
        // them, and armies at a third of their equipment attacked again after every rest.
        note(
            state,
            "rest",
            format!(
                "{army}: rest ({why}) over; the war step executes its plan again through its gates"
            ),
        );
    }
    Ok(None)
}

/// Armies attacking now: plan executing, or driven by the war step; never guards or the
/// `claimed` ones, never resting ones or ones resumed less than `span` ago.
fn attacking<'a>(
    state: &State,
    roster: &'a Value,
    claimed: &HashSet<String>,
    now: GameHour,
    span: GameHour,
) -> Vec<&'a Value> {
    list(roster, "armies")
        .iter()
        .filter(|a| {
            let n = text(&a["army"]);
            !n.is_empty()
                && !claimed.contains(n)
                && !state.war_guard.contains_key(n)
                && !resting(state, n)
                && !resumed_within(state, n, now, span)
                && (a["plan_executing"] == json!(true) || state.war_assign.contains_key(n))
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// W2-11: naval invasions.

fn invasion_key(entry: &Value, index: usize) -> String {
    item_id(entry).unwrap_or_else(|| format!("#{index}"))
}

fn invasion_ended(state: &State, id: &str) -> bool {
    state.done.contains_key(&format!("inv:{id}:landed"))
        || state.done.contains_key(&format!("inv:{id}:aborted"))
}

/// Restarts an invasion one aborted: a landing is the only way into a country with no land
/// border, so the war retries it (c11n, 6 Dec 2026: after the abort op_weser_nor drew land
/// fronts against Norway, 'no_border', for two weeks). INVASION_RESTARTS times, each
/// INVASION_RESTART_DAYS after the abort; its `when` is read again; the landing army's binding,
/// the route and the declaration stay, the rest of its memory is cleared.
const INVASION_RESTARTS: i64 = 2;
const INVASION_RESTART_DAYS: i64 = 5;
fn restart_aborted(state: &mut State, id: &str, now: GameHour) {
    let Some(at) = state.done.get(&format!("inv:{id}:aborted")).copied() else {
        return;
    };
    let tries = format!("inv:{id}:restarts");
    let done = state.done.get(&tries).copied().unwrap_or(0);
    if state.done.contains_key(&format!("inv:{id}:landed"))
        || done >= INVASION_RESTARTS
        || now - at < INVASION_RESTART_DAYS * DAY
    {
        return;
    }
    let prefix = format!("inv:{id}:");
    state.done.retain(|k, _| {
        !k.starts_with(&prefix)
            || ["reg:", "route", "declared", "formed", "beach", "notkept:"]
                .iter()
                .any(|keep| k[prefix.len()..].starts_with(keep))
    });
    state.done.insert(tries, done + 1);
    // the abort is the changed fact: the landing's refused orders count as new (F77: no order
    // goes a third time unchanged; a restart after an abort is not unchanged)
    state.ledger_release_where("hoi4_naval_invasion", |_| true);
    note(
        state,
        &format!("invasion:{id}"),
        format!(
            "restarted after its abort ({} of {INVASION_RESTARTS})",
            done + 1
        ),
    );
}

/// The landing armies the invasions hold -> the invasion: every started entry not landed and not
/// given up for good (aborted with its restarts used) holds the army bound to its landing role
/// (the force it formed) and a planned army it marched or ordered itself. An operation takes
/// such an army over only once a division is ashore (c13n, 6 Dec 2026: op_weser_nor owned the
/// landing force Army 9 from the day it formed; 21 marches to Kiel refused, no landing order).
pub(super) fn landing_owned(state: &State, plan: &Value) -> HashMap<String, String> {
    let mut held = HashMap::new();
    for (i, e) in list(plan, "invasions").iter().enumerate() {
        let id = invasion_key(e, i);
        let given_up = state.done.contains_key(&format!("inv:{id}:aborted"))
            && state
                .done
                .get(&format!("inv:{id}:restarts"))
                .copied()
                .unwrap_or(0)
                >= INVASION_RESTARTS;
        if !state.done.contains_key(&format!("inv:{id}:start"))
            || state.done.contains_key(&format!("inv:{id}:landed"))
            || given_up
        {
            continue;
        }
        for planned in strings(e, "armies") {
            if let Some(army) = state
                .layout
                .get(&landing_hint(&id, &planned))
                .filter(|a| !a.is_empty())
            {
                held.insert(army.clone(), id.clone());
            } else {
                let army = resolve(state, &planned);
                if state.done.contains_key(&format!("inv:{id}:move:{army}"))
                    || state.done.contains_key(&format!("inv:{id}:ordered:{army}"))
                {
                    held.insert(army, id.clone());
                }
            }
        }
    }
    held
}

/// The running invasion: the first started and not finished.
fn active_invasion(state: &State, plan: &Value) -> Option<(String, Value)> {
    list(plan, "invasions")
        .iter()
        .enumerate()
        .find_map(|(i, e)| {
            let id = invasion_key(e, i);
            (state.done.contains_key(&format!("inv:{id}:start")) && !invasion_ended(state, &id))
                .then(|| (id, e.clone()))
        })
}

/// The role name of the army an invasion's planned army lands with (its own army, detached
/// without front orders); bound in `State::layout` once made.
fn landing_hint(id: &str, planned: &str) -> String {
    format!("{planned} ({id})")
}

/// The army that lands for a planned invasion army: its own landing army once detached, else
/// the planned army (a role name means the army playing that role).
fn landing_army(state: &State, id: &str, planned: &str) -> String {
    state
        .layout
        .get(&landing_hint(id, planned))
        .filter(|a| !a.is_empty())
        .cloned()
        .unwrap_or_else(|| resolve(state, planned))
}

/// The landing force for an invasion army that is not on the map (s2aw, 5 Dec 2026: the plan
/// named "Armee Garnison Ost", no army of that name or binding existed, the step waited 30 days
/// and aborted without one order). Computed from the roster, any country: an army that no plan
/// role holds (the layout's bindings, the armies the plan's operations, army groups and other
/// invasions name), in no army group, without battle plan orders and not executing; one
/// standing in the port state `from` first, then the most divisions, then the name. None when
/// no army is free. The caller detaches the tech cap from it or takes it whole.
fn fallback_landing_force(
    state: &State,
    plan: &Value,
    roster: &Value,
    from: i64,
    own: &[String],
) -> Option<Value> {
    let mut held: HashSet<String> = state
        .layout
        .values()
        .filter(|a| !a.is_empty())
        .cloned()
        .collect();
    held.extend(own.iter().cloned());
    let mut name = |h: &str| {
        if !h.is_empty() {
            held.insert(resolve(state, h));
        }
    };
    for op in list(plan, "operations") {
        for part in list(op, "formations")
            .iter()
            .chain(list(op, "holds").iter())
        {
            name(text(&part["army"]));
            name(text(&part["from"]));
        }
    }
    for group in list(plan, "army_group") {
        for army in strings(group, "armies") {
            name(&army);
        }
    }
    for entry in list(plan, "invasions") {
        for army in strings(entry, "armies") {
            name(&army);
        }
    }
    list(roster, "armies")
        .iter()
        .filter(|a| {
            let army = text(&a["army"]);
            !army.is_empty()
                && !held.contains(army)
                && a["army_group"].as_str().is_none_or(str::is_empty)
                && a["battle_plan_orders"].as_i64().unwrap_or(0) == 0
                && a["plan_executing"] != json!(true)
                && a["division_count"].as_i64().unwrap_or(0) > 0
        })
        .max_by(|a, b| {
            let key = |r: &Value| {
                (
                    r["main_state"].as_i64() == Some(from),
                    r["division_count"].as_i64().unwrap_or(0),
                )
            };
            key(a)
                .cmp(&key(b))
                .then_with(|| text(&b["army"]).cmp(text(&a["army"])))
        })
        .cloned()
}

/// The game's invasion techs (1.19.4 files): (tech, preparation days, division cap) changes.
/// Man the Guns' tree first, then the base tree.
const INVASION_TECHS: [(&str, i64, i64); 6] = [
    ("mtg_transport", -10, 2),
    ("mtg_landing_craft", -10, 4),
    ("mtg_tank_landing_craft", -10, 5),
    ("transport", -30, 2),
    ("landing_craft", -30, 2),
    ("tank_landing_craft", -15, 8),
];

/// Preparation days and division cap of one invasion plan from the techs researched: base
/// `manage.invasion_base_days` (60, NAVAL_INVASION_PREPARE_DAYS) and
/// `manage.invasion_base_divisions` (4), plus each researched tech of the table (4/6/10/15
/// divisions and 60/50/40/30 days along Man the Guns' tree); `manage.invasion_techs`
/// {"<tech>":{"prep_days":-10,"divisions":2}} adds or replaces rows (mods). A tech that cannot be
/// read counts as not researched. Returns (days, cap, the techs counted).
fn invasion_capacity(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    now: GameHour,
) -> (i64, i64, Vec<String>) {
    let m = &plan["manage"];
    let mut table: BTreeMap<String, (i64, i64)> = INVASION_TECHS
        .iter()
        .map(|(t, d, c)| (t.to_string(), (*d, *c)))
        .collect();
    if let Some(extra) = m["invasion_techs"].as_object() {
        for (tech, row) in extra {
            table.insert(
                tech.clone(),
                (
                    row["prep_days"].as_i64().unwrap_or(0),
                    row["divisions"].as_i64().unwrap_or(0),
                ),
            );
        }
    }
    let mut prep = m["invasion_base_days"].as_i64().unwrap_or(60);
    let mut cap = m["invasion_base_divisions"].as_i64().unwrap_or(4);
    let mut known = Vec::new();
    for (tech, (d, c)) in table {
        if super::judge(state, tools, &json!(format!("tech_done:{tech}")), now) == Truth::True {
            prep += d;
            cap += c;
            known.push(tech);
        }
    }
    (prep.max(1), cap.max(1), known)
}

/// The armies and the fleet of the running invasion (other steps leave them alone).
fn invasion_claims(state: &State, plan: &Value) -> (HashSet<String>, Option<String>) {
    let Some((id, entry)) = active_invasion(state, plan) else {
        return (HashSet::new(), None);
    };
    let armies = strings(&entry, "armies")
        .iter()
        .map(|h| landing_army(state, &id, h))
        .collect();
    let fleet = entry["fleet"]
        .as_str()
        .filter(|f| !f.trim().is_empty())
        .map(String::from);
    (armies, fleet)
}

/// REVIEW-WAR-LANE M3: the task forces the active invasion put on patrol over its route
/// (`inv:<id>:tf:<task force>`): the navy step leaves their missions alone until the landing
/// ends (before, a task force whose plan mission it already had was given that mission again
/// over the invasion's patrol on the next navy turn, and the invasion never patrolled it again).
fn invasion_task_forces(state: &State, plan: &Value) -> HashSet<String> {
    let Some((id, _)) = active_invasion(state, plan) else {
        return HashSet::new();
    };
    let prefix = format!("inv:{id}:tf:");
    state
        .done
        .keys()
        .filter_map(|k| k.strip_prefix(&prefix).map(str::to_string))
        .collect()
}

/// Whether the landing holds: `province` (else any province of the state) is held by `me`.
fn landed(tools: &dyn Tools, target: i64, province: Option<i64>, me: &str) -> Truth {
    if me.is_empty() {
        return Truth::Unknown;
    }
    let Ok(read) = tools.call("hoi4_states", &json!({"query": target.to_string()})) else {
        return Truth::Unknown;
    };
    let rows = list(&read, "states");
    let Some(row) = rows
        .iter()
        .find(|r| r["state_id"].as_i64() == Some(target))
        .or(rows.first())
    else {
        return Truth::Unknown;
    };
    if text(&row["controller"]) == me {
        return Truth::True;
    }
    let provinces = list(row, "provinces");
    match province {
        Some(p) => provinces
            .iter()
            .find(|r| r["province"].as_i64() == Some(p))
            .map_or(Truth::Unknown, |r| {
                Truth::from_bool(text(&r["controller"]) == me)
            }),
        None if provinces.is_empty() => Truth::Unknown,
        None => Truth::from_bool(provinces.iter().any(|r| text(&r["controller"]) == me)),
    }
}

/// The transports a sea operation with gates or a route needs (divisions x
/// `gates.convoys_per_division`, default 6), reserved for the convoy rule from the operation's
/// start: (need, per division).
fn reserve_convoys(state: &mut State, id: &str, entry: &Value, divisions: i64) -> (f64, f64) {
    let per = entry["gates"]["convoys_per_division"]
        .as_f64()
        .filter(|v| *v >= 0.0)
        .unwrap_or(CONVOYS_PER_DIVISION);
    let need = (per * divisions as f64).ceil();
    state.manage.convoy_reserve = Some((need, id.to_string()));
    (need, per)
}

/// The convoys an ended operation reserved go back to the convoy rule's ordinary floor.
fn release_convoys(state: &mut State, id: &str) {
    if state
        .manage
        .convoy_reserve
        .as_ref()
        .is_some_and(|(_, owner)| owner == id)
    {
        state.manage.convoy_reserve = None;
    }
}

/// Abort the invasion: no more input for it, the player decides.
fn abort_invasion(
    state: &mut State,
    plan: &Value,
    now: GameHour,
    id: &str,
    armies: &[String],
    why: String,
    evidence: Value,
) {
    state.done.insert(format!("inv:{id}:aborted"), now);
    release_convoys(state, id);
    for army in armies {
        state.war_cool.remove(army);
    }
    note(state, &format!("invasion:{id}"), format!("aborted: {why}"));
    wake(
        state,
        plan,
        now,
        json!("H16"),
        &format!("invasion:{id}"),
        format!("naval invasion {id} aborted: {why}"),
        evidence,
    );
}

/// `fleet` of an invasion: every sound task force not on patrol or strike force gets
/// invasion_support, once per invasion.
fn invasion_fleet(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    id: &str,
    entry: &Value,
    now: GameHour,
) -> Result<Option<String>> {
    let Some(fleet) = entry["fleet"].as_str().filter(|f| !f.trim().is_empty()) else {
        return Ok(None);
    };
    let key = format!("inv:{id}:fleet");
    // the supremacy of every route region, each day until the landing is ashore: no tool reads
    // the game's naval dominance yet, so the value prints as 'unread' against the 0.6 it needs
    if !state.done.contains_key(&format!("inv:{id}:landed")) && !state.skipped(now, "invsup", id) {
        state.skip(now, "invsup", id, DAY);
        for r in list(entry, "route_regions") {
            if let Some((region, _)) = region_spec(r) {
                eprintln!("[ops] supremacy {region}: unread of 0.6 ({id})");
            }
        }
    }
    if state.done.contains_key(&key) || state.skipped(now, "invfleet", id) {
        return Ok(None);
    }
    let Ok(read) = tools.call("hoi4_fleets", &json!({})) else {
        state.skip(now, "invfleet", id, DAY);
        return Ok(None);
    };
    let Some(row) = list(&read, "fleets")
        .iter()
        .find(|f| same_name(fleet, text(&f["fleet"])))
    else {
        note(
            state,
            &format!("invasion:{id}"),
            format!("fleet {fleet} not found (hoi4_fleets): no invasion support"),
        );
        state.skip(now, "invfleet", id, 7 * DAY);
        return Ok(None);
    };
    let _ = row;
    // EVERY SURFACE TASK FORCE ON PATROL OVER EVERY REGION OF THE ROUTE while the landing runs:
    // the landing sails only with supremacy (DOMINANCE_CONTROLLED_THRESHOLD_RATIO 0.6 of the
    // needed dominance against all enemies) in each region of its path (l2c15, 6 Dec 2026: Oslo's
    // only sea is Eastern North Sea; two task forces on invasion support in Danish Belts, the plan
    // 'executing' from 06.20 and nothing sailed). PATROL, not strike force: both count 1.0
    // (NNavy MISSION_DOMINANCE_RATIOS), but a strike force's dominance multiplier decays 5% per
    // extra region (NAVAL_DOMINANCE_STRIKE_FORCE_MULTIREGION_DECAY 0.05) and the route has two or
    // more; invasion support also counts 1.0 but acts only beside an executing landing. The
    // missions they had are kept (`inv:<id>:prev:<task force>:<mission>`) and given back after the
    // landing or the final abort (`restore_invasion_fleets`). Submarines keep their raiding.
    let route: Vec<String> = list(entry, "route_regions")
        .iter()
        .filter_map(|r| region_spec(r).map(|(name, _)| name))
        .collect();
    let from = entry["from_state"].as_i64();
    let mut lines: Vec<String> = Vec::new();
    for fl in list(&read, "fleets") {
        let fname = text(&fl["fleet"]).to_string();
        let surface: Vec<&Value> = list(fl, "task_forces")
            .iter()
            .filter(|tf| {
                tf["ships_by_type"]
                    .as_object()
                    .is_none_or(|m| m.keys().any(|k| k != "submarine"))
            })
            .collect();
        if surface.is_empty() || fname.is_empty() {
            continue;
        }
        // the route's regions into this fleet's area (the named fleet's come from the route step)
        let assigned: Vec<String> = list(fl, "assigned_regions")
            .iter()
            .flat_map(|r| [text(&r["key"]).to_string(), text(&r["name"]).to_string()])
            .collect();
        let home = fl["home_port"]["state_id"].as_i64();
        for region in &route {
            let rk = format!("inv:{id}:reg:{fname}:{region}");
            let by_route = same_name(&fname, fleet)
                && state.done.contains_key(&format!("inv:{id}:reg:{region}"));
            if by_route
                || assigned.iter().any(|a| same_name(a, region))
                || state.done.contains_key(&rk)
            {
                continue;
            }
            let Some(sid) = from.or(home) else {
                continue;
            };
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_fleet_region",
                json!({"fleet": fname, "region": region, "state_id": sid}),
                "ir",
            )?;
            state.done.insert(rk, now);
            // M3: a region the landing added to a fleet's area is taken out again when it ends
            if ok {
                state.done.insert(
                    format!("inv:{id}:added:{fname}\u{1}{region}\u{1}{sid}"),
                    now,
                );
            }
            lines.push(format!(
                "invasion {id}: {fname} route region {region}: {ok} {why}"
            ));
        }
        // the launch rule found the route's dominance short on a one-region route: the strongest
        // task force engages there (strike force) while the others patrol (a strike force's
        // dominance decays per extra region, so longer routes keep patrolling)
        let contest = route.len() == 1
            && note_of(state, &format!("invasion_assess:{id}"))
            .is_some_and(|n| n.contains("dominance"));
        let strongest = surface
            .iter()
            .max_by(|a, b| strength(a).unwrap_or(0.0).total_cmp(&strength(b).unwrap_or(0.0)))
            .map(|tf| text(&tf["task_force"]).to_string());
        for tf in surface {
            let name = text(&tf["task_force"]).to_string();
            let mission = tf["mission"]["name"].as_str().unwrap_or("").to_string();
            let want = if contest && strongest.as_deref() == Some(name.as_str()) {
                "strike_force"
            } else {
                "patrol"
            };
            let strike_key = format!("inv:{id}:tfs:{name}");
            let given = state.done.contains_key(&format!("inv:{id}:tf:{name}"))
                && state.done.contains_key(&strike_key) == (want == "strike_force");
            if name.is_empty() || mission == want || state.skipped(now, "navtf", &name) || given {
                continue;
            }
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_fleet_mission",
                json!({"task_force": name, "mission": want}),
                "ni",
            )?;
            if ok || code(&why) == "nothing_to_change" {
                if want == "strike_force" {
                    state.done.insert(strike_key, now);
                } else {
                    state.done.remove(&strike_key);
                }
                state.done.insert(format!("inv:{id}:tf:{name}"), now);
                if !mission.is_empty() {
                    state
                        .done
                        .insert(format!("inv:{id}:prev:{name}:{mission}"), now);
                }
            } else {
                state.skip(now, "navtf", &name, 3 * DAY);
                if code(&why) == "no_assigned_region" {
                    wake(
                        state,
                        plan,
                        now,
                        json!("H16"),
                        &format!("invasion_fleet:{id}"),
                        format!("invasion {id}: fleet {fname} has no sea region; add the route's regions (navy.fleets[].missions[].regions)"),
                        json!({"fleet": fname, "task_force": name, "refusal": why}),
                    );
                }
            }
            lines.push(format!("invasion {id}: {name} patrol: {ok} {why}"));
        }
    }
    if lines.iter().all(|l| l.contains(": true ")) {
        state.done.insert(key, now);
    } else {
        state.skip(now, "invfleet", id, DAY);
    }
    Ok((!lines.is_empty()).then(|| lines.join("; ")))
}

/// Gives the task forces the missions they had before a landing took them for its route
/// (`inv:<id>:prev:<task force>:<mission>`), once the landing is ashore or given up for good;
/// all in one turn.
fn restore_invasion_fleets(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
) -> Result<Option<String>> {
    let mut lines = Vec::new();
    for (i, e) in list(plan, "invasions").iter().enumerate() {
        let id = invasion_key(e, i);
        let given_up = state.done.contains_key(&format!("inv:{id}:aborted"))
            && state
                .done
                .get(&format!("inv:{id}:restarts"))
                .copied()
                .unwrap_or(0)
                >= INVASION_RESTARTS;
        if !(state.done.contains_key(&format!("inv:{id}:landed")) || given_up) {
            continue;
        }
        let prefix = format!("inv:{id}:prev:");
        let mut prev: Vec<String> = state
            .done
            .keys()
            .filter(|k| k.starts_with(&prefix))
            .cloned()
            .collect();
        // (the done map is unordered: the task forces in name order, the same every run)
        prev.sort();
        for k in prev {
            state.done.remove(&k);
            let Some((tf, mission)) = k[prefix.len()..].rsplit_once(':') else {
                continue;
            };
            let (tf, mission) = (tf.to_string(), mission.to_string());
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_fleet_mission",
                json!({"task_force": tf, "mission": mission}),
                "nr",
            )?;
            lines.push(format!(
                "invasion {id} over: {tf} back to {mission}: {ok} {why}"
            ));
        }
        // M3: the route regions the landing added to the fleets' areas go out of them again
        let prefix = format!("inv:{id}:added:");
        let mut added: Vec<String> = state
            .done
            .keys()
            .filter(|k| k.starts_with(&prefix))
            .cloned()
            .collect();
        added.sort();
        for k in added {
            state.done.remove(&k);
            let parts: Vec<&str> = k[prefix.len()..].split('\u{1}').collect();
            let [fleet, region, sid] = parts[..] else {
                continue;
            };
            let Ok(sid) = sid.parse::<i64>() else {
                continue;
            };
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_fleet_region",
                json!({"fleet": fleet, "region": region, "state_id": sid, "remove": true}),
                "nr",
            )?;
            lines.push(format!(
                "invasion {id} over: {region} out of {fleet}'s area: {ok} {why}"
            ));
        }
    }
    Ok((!lines.is_empty()).then(|| lines.join("; ")))
}

/// The game's own estimate of convoys one invading division needs (NAI
/// ESTIMATED_CONVOYS_PER_DIVISION 6; the exact need is the army card's "Reserved Convoys
/// VAL/NEED"): the default of `gates.convoys_per_division`.
const CONVOYS_PER_DIVISION: f64 = 6.0;
/// Days of patrol before the dominance on a route is full: dominance grows 2% of its target a day
/// (NNavy DOMINANCE_DAILY_GAIN_FACTOR 0.02), so about 50 days; the default of `gates.patrol_days`
/// while no tool reads the dominance itself.
const PATROL_DAYS: i64 = 50;

/// The sea side of an invasion in ONE turn: the route's regions into the fleet's area and the
/// task forces the route needs on invasion support. Called once the landing army is formed and
/// on its way (the army first: c11n, 6 Dec 2026, the fleet steps from 02.28 delayed the detach
/// to 04.08 and the stage clock aborted the landing); the dominance builds while it marches
/// and prepares (NNavy MISSION_DOMINANCE_RATIOS: training and hold give 0).
fn invasion_support(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    id: &str,
    entry: &Value,
    now: GameHour,
) -> Result<Option<String>> {
    let route = invasion_route(state, tools, plan, lease, id, entry, now)?;
    let fleet = invasion_fleet(state, tools, plan, lease, id, entry, now)?;
    Ok(match (route, fleet) {
        (Some(a), Some(b)) => Some(format!("{a}; {b}")),
        (a, b) => a.or(b),
    })
}

/// `route_regions` of a sea operation: every sea region the transports cross is added to the
/// invasion fleet's area (hoi4_fleet_region, one order per tick) before its task forces get
/// invasion_support, so the fleet patrols and supports over the whole route (control is
/// needed in every region of the path, and the transports are spotted x10). Each
/// region once per operation (`inv:<id>:reg:<region>`); `inv:<id>:route` records when the last
/// one was in place: the start of the patrol-days proxy for the dominance. A region the game
/// cannot find from its coastal state wakes the player; the operation waits for it.
fn invasion_route(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    id: &str,
    entry: &Value,
    now: GameHour,
) -> Result<Option<String>> {
    let regions = list(entry, "route_regions");
    let Some(fleet) = entry["fleet"].as_str().filter(|f| !f.trim().is_empty()) else {
        return Ok(None);
    };
    if regions.is_empty() || state.done.contains_key(&format!("inv:{id}:route")) {
        return Ok(None);
    }
    if state.skipped(now, "invroute", id) {
        return Ok(None);
    }
    let Ok(read) = tools.call("hoi4_fleets", &json!({})) else {
        state.skip(now, "invroute", id, DAY);
        return Ok(None);
    };
    let Some(row) = list(&read, "fleets")
        .iter()
        .find(|f| same_name(fleet, text(&f["fleet"])))
        .cloned()
    else {
        note(
            state,
            &format!("invasion:{id}"),
            format!("fleet {fleet} not found (hoi4_fleets): route regions wait"),
        );
        state.skip(now, "invroute", id, 7 * DAY);
        return Ok(None);
    };
    let assigned: Vec<String> = list(&row, "assigned_regions")
        .iter()
        .flat_map(|r| [text(&r["key"]).to_string(), text(&r["name"]).to_string()])
        .collect();
    let home = row["home_port"]["state_id"].as_i64();
    let from = entry["from_state"].as_i64();
    let mut lines: Vec<String> = Vec::new();
    for spec in regions {
        let Some((region, sid)) = region_spec(spec) else {
            continue;
        };
        let key = format!("inv:{id}:reg:{region}");
        if state.done.contains_key(&key) || assigned.iter().any(|a| same_name(a, &region)) {
            state.done.entry(key).or_insert(now);
            continue;
        }
        let Some(sid) = sid.or(from).or(home) else {
            continue;
        };
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_fleet_region",
            json!({"fleet": fleet, "region": region, "state_id": sid}),
            "ir",
        )?;
        if ok || code(&why) == "already_assigned" {
            state.done.insert(key, now);
        } else {
            state.skip(now, "invroute", id, 7 * DAY);
            wake(
                state,
                plan,
                now,
                json!("H16"),
                &format!("invasion_route:{id}"),
                format!("invasion {id}: sea region {region} of the route could not be given to {fleet}: {why}"),
                json!({"fleet": fleet, "region": region, "state_id": sid, "refusal": why}),
            );
        }
        lines.push(format!(
            "invasion {id}: {fleet} route region {region}: {ok} {why}"
        ));
    }
    if !lines.is_empty() {
        // all of the route in one turn; `inv:<id>:route` on the next read finds them assigned
        return Ok(Some(lines.join("; ")));
    }
    state.done.insert(format!("inv:{id}:route"), now);
    note(
        state,
        &format!("invasion:{id}"),
        format!("route regions in {fleet}'s area"),
    );
    Ok(None)
}

/// Whether a sea operation may execute now: None = go, Some(reason) = hold. Only what the entry
/// asks for is checked (an entry without `execute_when`, `gates` or `route_regions` executes as
/// soon as it is prepared, as before):
///   `execute_when`  a predicate that must hold (e.g. "at_war_with:NOR": the order is tried
///                   before the war and prepares in peace, else it follows the declaration);
///   convoys         `gates.convoys_per_division` (default 6, the game's estimate) times the
///                   landing armies' divisions free (hoi4_convoys); the need is reserved for the
///                   convoy rule meanwhile (`State::manage.convoy_reserve`), so idle dockyards
///                   build toward it;
///   dominance       `gates.when` (e.g. "naval_dominance:<region> >= 0.6" per route region,
///                   NNavy DOMINANCE_CONTROLLED_THRESHOLD_RATIO 0.6): false holds; unknown (no
///                   tool reads the dominance yet) passes once the route has been patrolled
///                   `gates.patrol_days` (default 50: 2% of the target a day) since its regions
///                   were in the fleet's area (`inv:<id>:route`); without `gates.when` the same
///                   patrol-days proxy applies when the entry has route_regions.
/// The game still refuses an execute without dominance or transports (plan_not_executable); this
/// keeps the executor from asking before the means are there and says which one is missing.
fn invasion_gates(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    id: &str,
    entry: &Value,
    divisions: i64,
    now: GameHour,
) -> Option<String> {
    let gates = &entry["gates"];
    if !entry["execute_when"].is_null() {
        match when_holds(state, tools, &entry["execute_when"], now) {
            Truth::True => {
                state
                    .done
                    .entry(format!("inv:{id}:declared"))
                    .or_insert(now);
            }
            t => return Some(format!("execute_when {}", t.label())),
        }
    }
    // THE LAUNCH RULE at the execution: the route's dominance, the air, the convoys and the beach
    let verdict = assess_invasion(
        state,
        tools,
        plan,
        id,
        entry,
        None,
        Some(divisions),
        assess::Stage::Execute,
        now,
    );
    if !verdict.go {
        return Some(format!("not yet: {}", verdict.shortfall.join("; ")));
    }
    if gates.is_object() || !list(entry, "route_regions").is_empty() {
        let (need, per) = reserve_convoys(state, id, entry, divisions);
        if need > 0.0 {
            match tools
                .call("hoi4_convoys", &json!({}))
                .ok()
                .and_then(|r| r["convoys"]["free"].as_f64())
            {
                Some(free) if free < need => {
                    return Some(format!(
                        "convoys {free} free of {need} needed ({divisions} divisions x {per})"
                    ))
                }
                None => return Some("convoys unread (hoi4_convoys)".into()),
                _ => {}
            }
        }
        let patrol = gates["patrol_days"].as_i64().unwrap_or(PATROL_DAYS) * DAY;
        let route_since = state.done.get(&format!("inv:{id}:route")).copied();
        let patrolled = |since: Option<GameHour>| match since {
            Some(t) if now - t >= patrol => None,
            Some(t) => Some(format!(
                "route patrolled {} of {} days (dominance proxy: no tool reads the dominance)",
                (now - t) / DAY,
                patrol / DAY
            )),
            None => Some("route regions not yet in the fleet's area".to_string()),
        };
        if gates["when"].is_null() {
            if !list(entry, "route_regions").is_empty() {
                if let Some(wait) = patrolled(route_since) {
                    return Some(wait);
                }
            }
        } else {
            match when_holds(state, tools, &gates["when"], now) {
                Truth::True => {}
                Truth::False => {
                    return Some("gates.when false (dominance or cover lost: hold)".into())
                }
                Truth::Unknown => {
                    if let Some(wait) = patrolled(route_since) {
                        return Some(format!("gates.when unknown; {wait}"));
                    }
                }
            }
        }
    }
    None
}

/// The launch rule's inputs for one invasion entry, from the reads a player has (see `assess`):
/// enemy divisions seen in the target state (hoi4_wars), the divisions the landing armies can
/// carry (at START armies holding a front count for nothing; at EXECUTE the landing armies'
/// `divisions`), the dominance of each `route_regions` region (hoi4_fleets), air superiority
/// over `air_regions` (hoi4_air_regions, the lowest), free convoys (EXECUTE), the target's victory
/// points and port (hoi4_states) and the plan's prior `prior_when`.
#[allow(clippy::too_many_arguments)]
fn assess_inputs(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    id: &str,
    entry: &Value,
    roster: Option<&Value>,
    divisions: Option<i64>,
    now: GameHour,
) -> assess::Inputs {
    let target = entry["target_state"].as_i64().unwrap_or(0);
    let from = entry["from_state"].as_i64().unwrap_or(0);
    let defenders_seen = match cached(state, tools, "hoi4_wars", &json!({}), now) {
        Some(w) if w["enemy_divisions_by_province"].is_object() => {
            Ok(assess::defenders_seen(&w, target))
        }
        Some(_) => Err("hoi4_wars reads no seen enemy divisions".to_string()),
        None => Err("hoi4_wars unreadable".to_string()),
    };
    let mut on_front = Vec::new();
    let landable = match (divisions, roster) {
        (Some(d), _) => d,
        (None, Some(roster)) => {
            let (_, cap, _) = invasion_capacity(state, tools, plan, now);
            let planned = strings(entry, "armies");
            let mut n = 0;
            for h in &planned {
                let name = landing_army(state, id, h);
                let row = army_row(roster, &name)
                    .cloned()
                    .or_else(|| fallback_landing_force(state, plan, roster, from, &planned));
                let Some(row) = row else { continue };
                // an army ATTACKING (its plan executing) is left out: the operation needs it; an
                // army holding a line gives the landing its divisions (the start detaches them up
                // to the cap into their own army, the line keeps the rest) and is named in the row
                if row["plan_executing"] == json!(true) {
                    on_front.push(text(&row["army"]).to_string());
                    continue;
                }
                if row["battle_plan_orders"].as_i64().unwrap_or(0) > 0 {
                    on_front.push(text(&row["army"]).to_string());
                }
                n += row["division_count"].as_i64().unwrap_or(0).min(cap.max(1));
            }
            n
        }
        (None, None) => 0,
    };
    let fleets = tools.call("hoi4_fleets", &json!({})).ok();
    let dominance = list(entry, "route_regions")
        .iter()
        .map(|r| (assess::region_label(r), assess::dominance_of(fleets.as_ref(), r)))
        .collect();
    let regions: Vec<i64> = list(entry, "air_regions")
        .iter()
        .filter_map(Value::as_i64)
        .collect();
    let air = if regions.is_empty() {
        Err("the row names no air_regions".to_string())
    } else {
        match tools.call("hoi4_air_regions", &json!({})) {
            Ok(read) => regions
                .iter()
                .map(|r| crate::plan_predicate::air_superiority_of(&read, *r))
                .try_fold(1.0f64, |m, v| v.map(|x| m.min(x))),
            Err(e) => Err(format!("hoi4_air_regions unreadable: {}", e.message)),
        }
    };
    let convoys = match divisions {
        Some(d) => {
            let (need, _) = reserve_convoys(state, id, entry, d);
            tools
                .call("hoi4_convoys", &json!({}))
                .ok()
                .and_then(|r| r["convoys"]["free"].as_f64())
                .map(|free| (free, need))
                .filter(|(_, need)| *need > 0.0)
        }
        None => None,
    };
    let worth = cached(state, tools, "hoi4_states", &json!({"query": target.to_string()}), now)
        .and_then(|r| assess::worth(&r, target));
    let prior = if entry["prior_when"].is_null() {
        Truth::True
    } else {
        when_holds(state, tools, &entry["prior_when"], now)
    };
    assess::Inputs {
        defenders_seen,
        landable,
        on_front,
        dominance,
        air,
        convoys,
        worth,
        prior,
    }
}

/// The launch rule for one entry at one stage: the verdict, its `invasion_assessment` feed row when
/// the decision or its shortfall changed, and the lane's note.
#[allow(clippy::too_many_arguments)]
fn assess_invasion(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    id: &str,
    entry: &Value,
    roster: Option<&Value>,
    divisions: Option<i64>,
    stage: assess::Stage,
    now: GameHour,
) -> assess::Verdict {
    let inputs = assess_inputs(state, tools, plan, id, entry, roster, divisions, now);
    let verdict = assess::assess(&inputs, &assess::Thresholds::from_plan(plan), stage);
    let target = entry["target_state"].as_i64().unwrap_or(0);
    let row = assess::row(id, target, &inputs, &verdict, stage);
    let key = format!("invasion_assess:{id}");
    let sig = format!("{} {}", row["decision"], row["shortfall"]);
    if note_of(state, &key) != Some(sig.as_str()) {
        crate::watch::feed().note("invasion_assessment", false, row);
        set_note(state, &key, sig);
    }
    verdict
}

/// After a landing, the port first: the first landing army moves on the target state's port
/// another country still holds (hoi4_army_move with province_id), once; reinforcement and supply
/// go through it. Done-memory `inv:<id>:port` (also when the state has no port to take).
fn take_port(
    state: &mut State,
    tools: &dyn Tools,
    entry: &Value,
    id: &str,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let key = format!("inv:{id}:port");
    if !state.done.contains_key(&format!("inv:{id}:landed"))
        || state.done.contains_key(&key)
        || state.skipped(now, "invport", id)
    {
        return Ok(None);
    }
    let Some(target) = entry["target_state"].as_i64() else {
        return Ok(None);
    };
    let me = tools
        .call("hoi4_overview", &json!({}))
        .map(|o| text(&o["player"]).to_string())
        .unwrap_or_default();
    let read = cached(state, tools, "hoi4_states", &json!({"query": target.to_string()}), now);
    let (Some(read), false) = (read, me.is_empty()) else {
        state.skip(now, "invport", id, DAY);
        return Ok(None);
    };
    let Some(port) = assess::port_to_take(&read, target, &me) else {
        state.done.insert(key, now);
        return Ok(None);
    };
    let Some(army) = strings(entry, "armies")
        .first()
        .map(|h| landing_army(state, id, h))
    else {
        state.done.insert(key, now);
        return Ok(None);
    };
    let (ok, why) = state.act(
        tools,
        lease,
        "hoi4_army_move",
        json!({"army": army, "state_id": target, "province_id": port}),
        "if",
    )?;
    if ok {
        state.done.insert(key, now);
    } else {
        state.skip(now, "invport", id, DAY);
    }
    note(state, &format!("invasion:{id}"), format!("{army} takes the port {port}: {ok}"));
    Ok(Some(format!(
        "invasion {id}: {army} to the port {port} of state {target} first: {ok} {why}"
    )))
}

/// After a landing (`follow_up`): `reinforce` armies cross to the taken state once
/// (hoi4_army_move; with a port held the game ships them by convoy without dominance, research
/// I9), and for `watch_days` (default 30) the beachhead is checked once a game day: lost (the
/// target state and province held by nobody of ours) means `on_cut_off`: "reinforce" (the
/// reinforcement is sent again), "withdraw" (the landing armies go back to `from_state`), or
/// "wake" (default: the player decides). The front on the beachhead is the plan's: an
/// operations[] entry whose `when` is controls_state:<target_state> takes the landed armies, the
/// same model as on land. One action per tick; done-memory `inv:<id>:reinf:<army>`,
/// `inv:<id>:cut`.
fn invasion_follow_up(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    for (i, entry) in list(plan, "invasions").iter().enumerate() {
        let id = invasion_key(entry, i);
        if let Some(line) = take_port(state, tools, entry, &id, lease, now)? {
            return Ok(Some(line));
        }
        let follow = &entry["follow_up"];
        if !follow.is_object() {
            continue;
        }
        let Some(&landed_at) = state.done.get(&format!("inv:{id}:landed")) else {
            continue;
        };
        let watch = days(&follow["watch_days"], 30) * DAY;
        if now - landed_at > watch || state.skipped(now, "invfollow", &id) {
            continue;
        }
        let Some(target) = entry["target_state"].as_i64() else {
            continue;
        };
        let label = format!("invasion:{id}");
        for army in strings(follow, "reinforce") {
            let key = format!("inv:{id}:reinf:{army}");
            if state.done.contains_key(&key) {
                continue;
            }
            let army = resolve(state, &army);
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_army_move",
                json!({"army": army, "state_id": target}),
                "if",
            )?;
            if ok {
                state.done.insert(key, now);
            } else {
                state.skip(now, "invfollow", &id, DAY);
            }
            note(
                state,
                &label,
                format!("reinforcement {army} to state {target}: {ok}"),
            );
            return Ok(Some(format!(
                "invasion {id}: reinforcement {army} through the beachhead {target}: {ok} {why}"
            )));
        }
        let how = text(&follow["on_cut_off"]).to_string();
        if state.done.contains_key(&format!("inv:{id}:cut")) {
            // withdrawing: every landing army back to the port it sailed from, one a tick
            if how == "withdraw" {
                if let Some(from) = entry["from_state"].as_i64() {
                    for planned_army in strings(entry, "armies") {
                        let army = landing_army(state, &id, &planned_army);
                        let key = format!("inv:{id}:wd:{army}");
                        if state.done.contains_key(&key) {
                            continue;
                        }
                        let (ok, why) = state.act(
                            tools,
                            lease,
                            "hoi4_army_move",
                            json!({"army": army, "state_id": from}),
                            "iw",
                        )?;
                        if ok {
                            state.done.insert(key, now);
                        } else {
                            state.skip(now, "invfollow", &id, DAY);
                        }
                        note(
                            state,
                            &label,
                            format!("beachhead lost: {army} withdraws to {from}: {ok}"),
                        );
                        return Ok(Some(format!(
                            "invasion {id}: beachhead lost, {army} withdraws to state {from}: {ok} {why}"
                        )));
                    }
                }
            }
            continue;
        }
        state.skip(now, "invfollow", &id, DAY);
        let me = tools
            .call("hoi4_overview", &json!({}))
            .map(|o| text(&o["player"]).to_string())
            .unwrap_or_default();
        if landed(tools, target, entry["target_province"].as_i64(), &me) != Truth::False {
            continue;
        }
        state.done.insert(format!("inv:{id}:cut"), now);
        if how == "reinforce" {
            for army in strings(follow, "reinforce") {
                state.done.remove(&format!("inv:{id}:reinf:{army}"));
            }
            state.skip(now, "invfollow", &id, 0);
            note(state, &label, "beachhead lost: reinforcing again");
        }
        wake(
            state,
            plan,
            now,
            json!("H16"),
            &format!("invasion_cut:{id}"),
            format!("invasion {id}: the beachhead in state {target} was lost ({}): reinforce, withdraw or hold", if how.is_empty() { "wake" } else { how.as_str() }),
            json!({"target_state": target, "landed_at_hour": landed_at, "on_cut_off": how}),
        );
    }
    Ok(None)
}

/// The invasion's fast turn (plan_run FAST_LANES): only while an invasion runs (started, not
/// landed or aborted), so the lane's checks cost nothing otherwise; the lane's own skip timers
/// keep it to one read a tick at most while it waits (march, preparation).
pub(super) fn invasion_fast_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    match active_invasion(state, plan) {
        Some((id, _)) if !state.skipped(now, "inv", &id) => {
            invasion_step(state, tools, plan, lease, now)
        }
        _ => Ok(None),
    }
}

/// Game hours after its march order an army still standing where it was ordered from is
/// ordered again (a sea-crossing march shows no heading until it sails, so not at once).
const MARCH_CHECK: GameHour = 2 * DAY;

/// The refusals of an order drawn from afar that send the army to the port first: the source,
/// the army's place, or a drawing the game did not keep (`order_may_go`, J2o).
const STAGE_FIRST_CODES: [&str; 5] = [
    "source_not_coastal",
    "army_location_unknown",
    "order_not_kept",
    "input_readback_failed",
    "invasion_refused",
];

/// Whether the landing order may be drawn now: no `execute_when`, or it holds, or the entry's
/// pre-war opt-in (`prewar_order: true`) the game has not refused.
fn order_may_go(
    state: &mut State,
    tools: &dyn Tools,
    entry: &Value,
    id: &str,
    now: GameHour,
) -> bool {
    if entry["execute_when"].is_null()
        || when_holds(state, tools, &entry["execute_when"], now) == Truth::True
    {
        return true;
    }
    entry["prewar_order"] == json!(true)
        && !state.done.contains_key(&format!("inv:{id}:prewar_refused"))
}

/// The preparation days the game counts on the landing order (hoi4_invasion_gates
/// `preparation_days_done`): the order onto `province` when it is given and read, else the one
/// non-executing order when there is one; None when unread or not told apart.
fn prepared_days(tools: &dyn Tools, province: Option<i64>) -> Option<f64> {
    let gates = tools.call("hoi4_invasion_gates", &json!({})).ok()?;
    let rows: Vec<&Value> = list(&gates, "invasions")
        .iter()
        .filter(|r| r["executing"] != json!(true))
        .collect();
    let by_province = province.and_then(|p| {
        rows.iter()
            .find(|r| r["landing_province"].as_i64() == Some(p))
            .copied()
    });
    let row = by_province.or_else(|| (rows.len() == 1).then(|| rows[0]))?;
    row["preparation_days_done"].as_f64()
}

/// The states the landing army was seen in while it marched, each with the date it was first
/// seen there, and the times it was ordered again (the abort's evidence).
fn march_trail(state: &State, id: &str) -> String {
    let prefix = format!("inv:{id}:at:");
    let mut seen: Vec<(GameHour, String)> = state
        .done
        .iter()
        .filter_map(|(k, t)| Some((*t, k.strip_prefix(&prefix)?.to_string())))
        .collect();
    seen.sort();
    let reorders = state
        .done
        .get(&format!("inv:{id}:reorders"))
        .copied()
        .unwrap_or(0);
    format!(
        "{}; ordered again {reorders} time(s)",
        seen.iter()
            .map(|(t, s)| format!("state {s} from {}", super::hour_ymd(*t)))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

/// THE LANDING AHEAD OF THE WAR STEP (R-q17, J2m 11 Dec 2026): while the war leads every tick
/// and its step ends each one at the tick's budget ('tick ended at its budget: war carried to the
/// next tick' every day from 04.20 to 05.07), the invasion lane's turn never came: from NOR's
/// declaration (04.12) inv_weser_oslo had no note and no order until 05.10. The war-first tick
/// offers it first: an invasion that runs every tick, its start (a `when` check) a quarter day
/// apart.
pub(super) fn invasion_first(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if list(plan, "invasions").is_empty() {
        return Ok(None);
    }
    let running = active_invasion(state, plan).is_some();
    if !running && state.skipped(now, "invfirst", "x") {
        return Ok(None);
    }
    let out = invasion_step(state, tools, plan, lease, now)?;
    if out.is_none() && active_invasion(state, plan).is_none() {
        state.skip(now, "invfirst", "x", DAY / 4);
    }
    Ok(out)
}

/// The invasion lane: its orders on its own landing armies pass the landing guard (and only
/// its own: `landing_owned` is worked out again before and after it acts).
fn invasion_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    state.inv_owned = landing_owned(state, plan);
    let was = state.inv_acting;
    state.inv_acting = true;
    let out = invasion_lane(state, tools, plan, lease, now);
    state.inv_acting = was;
    state.inv_owned = landing_owned(state, plan);
    out
}

/// The plan's operations whose front names `target` (a land route to the same state); pure.
fn land_routes(plan: &Value, target: Option<i64>) -> Vec<String> {
    fn names(v: &Value, s: i64) -> bool {
        match v {
            Value::Number(n) => n.as_i64() == Some(s),
            Value::Array(a) => a.iter().any(|x| names(x, s)),
            Value::Object(o) => o.values().any(|x| names(x, s)),
            _ => false,
        }
    }
    let Some(s) = target else { return Vec::new() };
    list(plan, "operations")
        .iter()
        .filter(|o| names(&o["front"], s))
        .map(|o| text(&o["id"]).to_string())
        .collect()
}

fn invasion_lane(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let entries = list(plan, "invasions");
    if entries.is_empty() {
        return Ok(None);
    }
    if let Some(line) = invasion_follow_up(state, tools, plan, lease, now)? {
        return Ok(Some(line));
    }
    if let Some(line) = restore_invasion_fleets(state, tools, plan, lease)? {
        return Ok(Some(line));
    }
    let (id, entry) = match active_invasion(state, plan) {
        Some(active) => active,
        None => {
            let mut start = None;
            // read once for the launch rule of every entry whose `when` holds
            let mut roster: Option<Option<Value>> = None;
            for (i, e) in entries.iter().enumerate() {
                let id = invasion_key(e, i);
                restart_aborted(state, &id, now);
                if invasion_ended(state, &id) {
                    continue;
                }
                match when_holds(state, tools, &e["when"], now) {
                    Truth::True => {
                        // THE LAUNCH RULE: the force is committed only when the beach is weak
                        // against what the free armies can land, whatever the date
                        let read = roster
                            .get_or_insert_with(|| {
                                tools.call("hoi4_armies", &json!({"threat": false})).ok()
                            })
                            .clone();
                        let v = assess_invasion(
                            state,
                            tools,
                            plan,
                            &id,
                            e,
                            read.as_ref(),
                            None,
                            assess::Stage::Start,
                            now,
                        );
                        // a roster read without its army list is unread: the start goes on
                        if read.as_ref().is_some_and(|r| r["armies"].is_array()) && !v.go {
                            note(
                                state,
                                &format!("invasion:{id}"),
                                format!("not yet: {}", v.shortfall.join("; ")),
                            );
                            continue;
                        }
                        start = Some((id, e.clone()));
                        break;
                    }
                    t => note(
                        state,
                        &format!("invasion:{id}"),
                        format!("waits: when {}", t.label()),
                    ),
                }
            }
            let Some((id, e)) = start else {
                return Ok(None);
            };
            state.done.insert(format!("inv:{id}:start"), now);
            (id, e)
        }
    };
    let planned = strings(&entry, "armies");
    let armies: Vec<String> = planned
        .iter()
        .map(|h| landing_army(state, &id, h))
        .collect();
    // the war step leaves the invasion's armies alone while it runs
    for army in &armies {
        let until = state.war_cool.get(army).copied().unwrap_or(0);
        state
            .war_cool
            .insert(army.clone(), until.max(now + 2 * DAY));
    }
    if state.skipped(now, "inv", &id) {
        return Ok(None);
    }
    let label = format!("invasion:{id}");
    let (Some(from), Some(target)) = (entry["from_state"].as_i64(), entry["target_state"].as_i64())
    else {
        abort_invasion(
            state,
            plan,
            now,
            &id,
            &armies,
            "from_state and target_state (the state of target_province) are needed".into(),
            json!({"entry": entry}),
        );
        return Ok(None);
    };
    // THE BEACH THE GAME KEEPS: `landing_states` [state ids] are the coasts the order turns to,
    // in order, when the game keeps no order drawn onto the one before (order_not_kept at war,
    // after the tool aimed at every coastal province of it); the land war goes on from the beachhead (t297m, 6 Dec 2026: every
    // order onto Oslo 110 was dropped after the drawing, from 56 and from 58; 58 -> 142 kept)
    let beaches: Vec<i64> = std::iter::once(target)
        .chain(
            entry["landing_states"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_i64).collect::<Vec<_>>())
                .unwrap_or_default(),
        )
        .collect();
    let beach = beaches[(state
        .done
        .get(&format!("inv:{id}:beach"))
        .copied()
        .unwrap_or(0)
        .max(0) as usize)
        .min(beaches.len() - 1)];
    if armies.is_empty() {
        abort_invasion(
            state,
            plan,
            now,
            &id,
            &armies,
            "no armies".into(),
            json!({"entry": entry}),
        );
        return Ok(None);
    }
    let province = entry["target_province"].as_i64();
    let started = state
        .done
        .get(&format!("inv:{id}:start"))
        .copied()
        .unwrap_or(now);
    let stage_days = days(&entry["stage_days"], 20) * DAY;
    let (tech_days, cap, techs) = invasion_capacity(state, tools, plan, now);
    let prepare = days(&entry["prepare_days"], tech_days) * DAY;
    let execute_days = days(&entry["execute_days"], 60) * DAY;
    let land_days = days(&entry["land_days"], 30) * DAY;
    let me = tools
        .call("hoi4_overview", &json!({}))
        .map(|o| text(&o["player"]).to_string())
        .unwrap_or_default();
    let roster = match tools.call("hoi4_armies", &json!({"threat": false})) {
        Ok(r) => r,
        // a read the tick's budget cut is no evidence: the next tick reads again (R-q17, J2m:
        // inv_weser_oslo 'hoi4_armies unreadable' from 05.10, each a day's skip, while no
        // hoi4_armies call that reached the game failed)
        Err(e) if e.code == "tick_budget" => {
            note(
                state,
                &label,
                "hoi4_armies: read cut by the tick's budget (read again next tick)",
            );
            return Ok(None);
        }
        Err(e) => {
            state.skip(now, "inv", &id, DAY);
            note(
                state,
                &label,
                format!("hoi4_armies unreadable: {}", e.message),
            );
            return Ok(None);
        }
    };
    if entry["gates"].is_object() || !list(&entry, "route_regions").is_empty() {
        let divisions: i64 = armies
            .iter()
            .filter_map(|a| army_row(&roster, a))
            .filter_map(|r| r["division_count"].as_i64())
            .sum();
        reserve_convoys(state, &id, &entry, divisions);
    }
    let exec_at =
        |state: &State, army: &str| state.done.get(&format!("inv:{id}:exec:{army}")).copied();
    let mut landing = landed(tools, target, province, &me);
    if landing != Truth::True && beach != target {
        landing = landed(tools, beach, None, &me);
    }
    let any_exec = armies.iter().any(|a| exec_at(state, a).is_some());
    if landing == Truth::True {
        state.done.insert(format!("inv:{id}:landed"), now);
        release_convoys(state, &id);
        for army in &armies {
            state.war_cool.remove(army);
        }
        let how = if any_exec {
            "landed"
        } else {
            "target already held, nothing ordered"
        };
        note(state, &label, format!("{how} in state {target}"));
        return Ok(None);
    }
    let mut turn = started;
    for (index, army) in armies.iter().enumerate() {
        if let Some(at) = exec_at(state, army) {
            if army_row(&roster, army).is_none() {
                abort_invasion(
                    state,
                    plan,
                    now,
                    &id,
                    &armies,
                    format!("{army} was lost before the landing"),
                    json!({"army": army, "target_state": target}),
                );
                return Ok(None);
            }
            turn = at;
            continue;
        }
        let ordered = state.done.get(&format!("inv:{id}:ordered:{army}")).copied();
        let row = army_row(&roster, army).cloned();
        if let Some(at) = ordered {
            // ordered: wait for the preparation, then execute
            let Some(row) = row else {
                abort_invasion(
                    state,
                    plan,
                    now,
                    &id,
                    &armies,
                    format!("{army} was lost after the order"),
                    json!({"army": army}),
                );
                return Ok(None);
            };
            // The order must still be in the army's plan: hoi4_armies reads the same order
            // lists the tool counted (battle_plan_orders 0 = gone). A lapsed pre-war order
            // means the game does not keep one: wait for the declaration; a lapsed order at war
            // is drawn again. Not judged when the field is unread.
            if row["battle_plan_orders"].as_i64() == Some(0) && row["plan_executing"] != json!(true)
            {
                state.done.remove(&format!("inv:{id}:ordered:{army}"));
                let pre_war = !entry["execute_when"].is_null()
                    && !state.done.contains_key(&format!("inv:{id}:declared"));
                if pre_war {
                    state.done.insert(format!("inv:{id}:prewar_refused"), now);
                }
                note(
                    state,
                    &label,
                    format!(
                        "{army}'s invasion order is gone from its plan (hoi4_armies battle_plan_orders 0); {}",
                        if pre_war {
                            "no pre-war order kept: the order waits for the declaration"
                        } else {
                            "it is drawn again"
                        }
                    ),
                );
                return Ok(None);
            }
            if row["plan_executing"] == json!(true) {
                state.done.insert(format!("inv:{id}:exec:{army}"), now);
                note(state, &label, format!("{army} executing"));
                return Ok(None);
            }
            // ONE ARMY, ONE OWNER (J3b, 11 Dec 2026: Army 5, the Oslo landing army, kept a land
            // front on [42] with an offensive into state 8 beside its invasion order; its divisions
            // walked to the port 58 and back to 42, and the execute was clicked 15 times
            // plan_not_executable): an order of the landing army that is not its invasion's (its
            // line on none of the beaches) is deleted, one a turn, before anything else
            let ints = |v: &Value| -> Vec<i64> {
                v.as_array()
                    .map(|a| a.iter().filter_map(Value::as_i64).collect())
                    .unwrap_or_default()
            };
            if let Some(foreign) = list(&row, "plan")
                .iter()
                .find(|o| {
                    let st = ints(&o["line"]["states"]);
                    !st.is_empty() && !st.iter().any(|s| beaches.contains(s))
                })
                .and_then(|o| o["id"].as_i64().map(|i| (i, ints(&o["line"]["states"]))))
            {
                let (ok, why) = state.act(
                    tools,
                    lease,
                    "hoi4_army_plan",
                    json!({"army": army, "delete_order": foreign.0}),
                    "io",
                )?;
                if !ok {
                    state.skip(now, "inv", &id, DAY);
                }
                let line = format!(
                    "{army}'s order {} on {:?} is not its invasion's (the landing army is its invasion's alone): deleted: {ok} {why}",
                    foreign.0, foreign.1
                );
                note(state, &label, line.clone());
                return Ok(Some(format!("invasion {id}: {line}")));
            }
            // AN ORDER DRAWN FROM AFAR (J2o): the game walks the divisions to the port while the
            // order prepares; one that still stands in the state it was ordered from MARCH_CHECK
            // after the order is sent to the port state once by name
            let stands = row["main_state"].as_i64();
            if stands != Some(from) {
                state
                    .done
                    .entry(format!("inv:{id}:at:{}", stands.unwrap_or(-1)))
                    .or_insert(now);
                let moved = format!("inv:{id}:move:{army}");
                let ordered_in = state.done.get(&format!("inv:{id}:orderfrom")).copied();
                if stands.is_some()
                    && ordered_in == stands
                    && now.saturating_sub(at) >= MARCH_CHECK
                    && !state.done.contains_key(&moved)
                {
                    let (ok, why) = state.act(
                        tools,
                        lease,
                        "hoi4_army_move",
                        json!({"army": army, "state_id": from}),
                        "im",
                    )?;
                    if ok {
                        state.done.insert(moved, now);
                        state
                            .done
                            .insert(format!("inv:{id}:movefrom"), stands.unwrap_or(-1));
                        state.done.entry(format!("inv:{id}:march0")).or_insert(now);
                    } else {
                        state.skip(now, "inv", &id, DAY);
                    }
                    note(
                        state,
                        &label,
                        format!(
                            "{army} still stands in state {} {} days after its order: to the port state {from}: {ok} {why}",
                            stands.unwrap_or(-1),
                            now.saturating_sub(at) / DAY
                        ),
                    );
                    return Ok(Some(format!(
                        "invasion {id}: {army} to the port state {from}: {ok} {why}"
                    )));
                }
            }
            // THE WAIT FROM THE ORDER'S OWN PREPARATION (J2o): the days the game counts on the
            // order (hoi4_invasion_gates) against the days it needs (`prepare_days`, else the
            // techs' days); the order's hour is the count only when the order is not read
            let read = prepared_days(tools, province.filter(|_| beach == target));
            let needed = prepare as f64 / DAY as f64;
            let done_days = read.unwrap_or((now - at) as f64 / DAY as f64);
            let ready_key = format!("inv:{id}:ready:{army}");
            if done_days < needed && !state.done.contains_key(&ready_key) {
                let left = ((needed - done_days) * DAY as f64).ceil() as GameHour;
                note(
                    state,
                    &label,
                    format!(
                        "{army} prepares ({} of {} days, {}; ready about {}){}",
                        done_days as i64,
                        prepare / DAY,
                        if read.is_some() {
                            "read from the order"
                        } else {
                            "counted from the order's hour"
                        },
                        super::hour_ymd(now + left),
                        if stands != Some(from) {
                            format!(
                                "; in state {} on its way to the port state {from}",
                                stands.map_or("unknown".into(), |h| h.to_string())
                            )
                        } else {
                            String::new()
                        }
                    ),
                );
                state.skip(now, "inv", &id, left.clamp(1, DAY));
                return Ok(None);
            }
            // the hour the preparation was first seen complete: the abort clock runs from it
            let ready_at = *state.done.entry(ready_key).or_insert(if read.is_some() {
                now
            } else {
                (at + prepare).min(now)
            });
            // the operation's gates: the declaration, convoys, the route's dominance; the abort
            // clock runs from the declaration when the entry waits for one
            let divisions: i64 = armies
                .iter()
                .filter_map(|a| army_row(&roster, a))
                .filter_map(|r| r["division_count"].as_i64())
                .sum();
            let hold = invasion_gates(state, tools, plan, &id, &entry, divisions, now);
            let declared = state.done.get(&format!("inv:{id}:declared")).copied();
            let ready_from = ready_at.max(declared.unwrap_or(0));
            if let Some(wait) = &hold {
                if !entry["execute_when"].is_null() && declared.is_none() {
                    note(state, &label, format!("{army} prepared; holds: {wait}"));
                    state.skip(now, "inv", &id, DAY);
                    return Ok(None);
                }
            }
            if now - ready_from > execute_days {
                abort_invasion(
                    state,
                    plan,
                    now,
                    &id,
                    &armies,
                    format!(
                        "{army}'s invasion plan could not be executed for {} days after its preparation (naval dominance on the route, or the divisions not at the source; last seen in state {})",
                        (now - ready_from) / DAY,
                        stands.map_or("unknown".into(), |h| h.to_string())
                    ),
                    json!({"army": army, "ordered_at_hour": at, "ready_at_hour": ready_at,
                        "prepared_days_read": read, "main_state": stands, "from_state": from,
                        "seen": march_trail(state, &id), "fleet": entry["fleet"]}),
                );
                return Ok(None);
            }
            if let Some(wait) = hold {
                note(state, &label, format!("{army} prepared; holds: {wait}"));
                state.skip(now, "inv", &id, DAY);
                return Ok(None);
            }
            if state.skipped(now, "invexec", army) {
                return Ok(None);
            }
            // NOT AT THE PORT, NO EXECUTE (J3b: 15 equal execute clicks while Army 5 stood in 42):
            // a prepared army that does not stand in the port state is sent there, said so, and
            // the execute waits a day for it
            if let Some(here) = stands.filter(|h| *h != from) {
                let (ok, why) = state.act(
                    tools,
                    lease,
                    "hoi4_army_move",
                    json!({"army": army, "state_id": from}),
                    "im",
                )?;
                state.skip(now, "invexec", army, DAY);
                let line = format!(
                    "{army} is prepared but stands in state {here}, not in the port state {from}: no execute; to the port state: {ok} {why}"
                );
                note(state, &label, line.clone());
                return Ok(Some(format!("invasion {id}: {line}")));
            }
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_army_plan",
                json!({"army": army, "execute": true}),
                "ie",
            )?;
            if ok {
                state.done.insert(format!("inv:{id}:exec:{army}"), now);
                state.done.remove(&format!("inv:{id}:nx:{army}"));
            } else if code(&why) == "plan_not_executable" {
                // prepared and not sailing (no supremacy on the route yet): tried again each day
                // until the abort clock, never dropped by the unchanged-refusal hold (l3e297h,
                // 6 Dec 2026: the execute was skipped as 'not taken 2 times in a row'); one
                // turn a day, the reads between are the lane's own
                state.skip(now, "invexec", army, DAY);
                // NOT SAILING IS RAISED ONCE (coordinator 9, J3b/J3d: 15 equal daily clicks): the
                // second refusal in a row at war raises the landing failing with the game's own
                // reason and the routes the plan names (its other beaches, its follow-up, the
                // land operations whose front names the target state), and the execute goes every third day after it
                let nx = format!("inv:{id}:nx:{army}");
                let n = state.done.get(&nx).copied().unwrap_or(0) + 1;
                state.done.insert(nx, n);
                let raised = format!("inv:{id}:notsailing");
                if n >= 2 && !state.done.contains_key(&raised) {
                    state.done.insert(raised, now);
                    let detail = json!({"kind": crate::watch::OPERATION_FAILING, "state": "raised",
                        "operation": id, "verdict": "landing_not_sailing", "severity": "critical",
                        "source": "invasion", "game_hour": now,
                        "summary": format!("invasion {id}: {army} is prepared at war and does not sail: {why}"),
                        "routes": {"landing_states": entry["landing_states"],
                            "follow_up": entry["follow_up"],
                            "land_operations": land_routes(plan, entry["target_state"].as_i64())}});
                    crate::watch::feed().note(crate::watch::OPERATION_FAILING, true, detail);
                }
                if n >= 2 {
                    state.skip(now, "invexec", army, 3 * DAY);
                }
            } else {
                // 5 game days apart: never 3 refusals in the ledger's 10 days
                state.skip(now, "invexec", army, 5 * DAY);
            }
            note(state, &label, format!("{army} execute: {ok} {why}"));
            return Ok(Some(format!("invasion {id}: {army} executes: {ok} {why}")));
        }
        // this army's turn: transports, staging, the order; a named army that is not on the map
        // gives way to a landing force computed from the roster
        let hint = landing_hint(&id, &planned[index]);
        let (army, row) = match row {
            Some(row) => (army.clone(), Some(row)),
            None if !state.layout.contains_key(&hint) => {
                match fallback_landing_force(state, plan, &roster, from, &armies) {
                    Some(donor) => {
                        let name = text(&donor["army"]).to_string();
                        let count = donor["division_count"].as_i64().unwrap_or(0);
                        if count <= cap {
                            state.layout.insert(hint.clone(), name.clone());
                            state.done.insert(format!("inv:{id}:formed"), now);
                        }
                        note(
                            state,
                            &label,
                            format!(
                                "{army} is not on the map: the landing force comes from {name} ({count} divisions in state {}, cap {cap})",
                                donor["main_state"]
                            ),
                        );
                        (name, Some(donor))
                    }
                    None => (army.clone(), None),
                }
            }
            None => (army.clone(), None),
        };
        let army = &army;
        let Some(row) = row else {
            if now - turn > stage_days {
                abort_invasion(
                    state,
                    plan,
                    now,
                    &id,
                    &armies,
                    format!("{army} did not appear in {} days", stage_days / DAY),
                    json!({"army": army}),
                );
            } else {
                note(
                    state,
                    &label,
                    format!(
                        "waiting for {army}: not on the map and no free army for a landing force ({} of {} days)",
                        (now - turn) / DAY,
                        stage_days / DAY
                    ),
                );
                state.skip(now, "inv", &id, DAY);
            }
            return Ok(None);
        };
        // Its own army first: a front order keeps an invasion from starting, and one plan
        // carries at most `cap` divisions (techs). Divisions with orders or over the cap are
        // detached into a new army (no orders); the landing army is bound to a role name.
        let count = row["division_count"].as_i64().unwrap_or(0);
        let orders = row["battle_plan_orders"].as_i64().unwrap_or(0);
        if !state.layout.contains_key(&hint) && (count > cap || (orders > 0 && count > 1)) {
            let take = if count > cap { cap } else { count - 1 };
            let pick: Vec<String> = strings(&row, "divisions")
                .into_iter()
                .take(take as usize)
                .collect();
            if pick.len() as i64 != take {
                note(
                    state,
                    &label,
                    format!(
                        "{army}: division ids unreadable (hoi4_armies), no landing army of its own"
                    ),
                );
                state.layout.insert(hint, String::new());
                return Ok(None);
            }
            let present: HashSet<String> = list(&roster, "armies")
                .iter()
                .map(|a| text(&a["army"]).to_string())
                .collect();
            // the plan names this army as the invasion's source: its landing divisions leave an
            // operation's formation the way the operation's own assemble and the layout's carve
            // move them (op_acting for this one order); a computed donor is never an operation's
            // (fixa10b: Armee West Nord, op_france's, refused owned_by_operation four times)
            let carve = state.op_owned.contains_key(army.as_str())
                && resolve(state, &planned[index]) == *army;
            let was = state.op_acting;
            state.op_acting = was || carve;
            let sent = state.act(
                tools,
                lease,
                "hoi4_army_detach",
                json!({"army": army, "divisions": pick}),
                "id",
            );
            state.op_acting = was;
            let (ok, why) = sent?;
            let new = if ok {
                tools
                    .call("hoi4_armies", &json!({"threat": false}))
                    .ok()
                    .and_then(|after| {
                        list(&after, "armies")
                            .iter()
                            .map(|a| text(&a["army"]).to_string())
                            .find(|n| !present.contains(n))
                    })
            } else {
                None
            };
            match &new {
                Some(new) => {
                    state.layout.insert(hint.clone(), new.clone());
                    state.done.insert(format!("inv:{id}:formed"), now);
                    state.war_cool.insert(new.clone(), now + 2 * DAY);
                    note(
                        state,
                        &label,
                        format!("{} of {army}'s divisions (cap {cap}, {orders} orders) form the landing army {new}", pick.len()),
                    );
                }
                None => state.skip(now, "inv", &id, DAY),
            }
            return Ok(Some(format!(
                "invasion {id}: {} divisions of {army} into their own army ({hint}): {ok} {why}",
                pick.len()
            )));
        }
        let here = row["main_state"].as_i64();
        // THE STAGE CLOCK RUNS FROM THE ARMY'S OWN START: its forming (detach or binding) and
        // its march order, never the operation's start (t297l2, 6 Dec 2026: detached 05.02,
        // aborted 05.05 'did not reach state 58 in 30 days' with no march ever ordered)
        let marched = state.done.get(&format!("inv:{id}:move:{army}")).copied();
        let formed = state.done.get(&format!("inv:{id}:formed")).copied();
        // (the first march order: an order sent again does not restart the clock)
        let first_march = state
            .done
            .get(&format!("inv:{id}:march0"))
            .copied()
            .or(marched);
        let stage_from = turn.max(formed.unwrap_or(0)).max(first_march.unwrap_or(0));
        if here != Some(from) {
            // WHERE IT STOOD EACH TIME IT WAS LOOKED AT (R-q19): the first hour in each state
            let seen_key = format!("inv:{id}:at:{}", here.unwrap_or(-1));
            state.done.entry(seen_key).or_insert(now);
        }
        // THE ORDER AT ONCE (coordinator 9, 11 Dec 2026, J2o): the tool takes the port state as
        // `source_state_id` wherever the army stands (the army's own place is asked only when no
        // source is given), and the game's own text has the source picked among the highlighted
        // provinces, the preparation starting when the plan is drawn; the game's readiness test
        // (`can_transfer`, hoi4_invasion_gates) wants the divisions at the source only to sail.
        // So when the order may go now (at war, or the entry's pre-war opt-in) it is drawn from
        // where the army stands and staging runs inside the preparation. A refusal of an order
        // drawn from afar sets `inv:<id>:stagefirst`: the army walks to the port first, as before.
        let order_now = here != Some(from)
            && !state.done.contains_key(&format!("inv:{id}:stagefirst"))
            && order_may_go(state, tools, &entry, &id, now);
        if here != Some(from) && !order_now {
            if marched.is_some() && now - stage_from > stage_days {
                let seen = march_trail(state, &id);
                abort_invasion(
                    state,
                    plan,
                    now,
                    &id,
                    &armies,
                    format!(
                        "{army} did not reach state {from} in {} days (seen: {seen})",
                        stage_days / DAY
                    ),
                    json!({"army": army, "main_state": here, "from_state": from, "seen": seen}),
                );
                return Ok(None);
            }
            let moved = format!("inv:{id}:move:{army}");
            // A MOVE THAT DID NOT MOVE IS NOT ON ITS WAY (R-q19, J2n: 'Army 7 to the port state
            // 58: true Verified' with divisions_heading 0, then 'on its way' for 30 days and the
            // abort): the army still in the state it was ordered from MARCH_CHECK after its
            // order is ordered again (the ledger forgets the order), and told by name
            let ordered_in = state.done.get(&format!("inv:{id}:movefrom")).copied();
            if let (Some(at), Some(h)) = (marched, here) {
                if ordered_in == Some(h) && now.saturating_sub(at) >= MARCH_CHECK {
                    state.done.remove(&moved);
                    let args = json!({"army": army, "state_id": from});
                    state.ledger_forget("hoi4_army_move", &args);
                    let n = state.done.entry(format!("inv:{id}:reorders")).or_insert(0);
                    *n += 1;
                    note(
                        state,
                        &label,
                        format!(
                            "{army} still stands in state {h} {} days after its move to state {from}: ordered again",
                            now.saturating_sub(at) / DAY
                        ),
                    );
                }
            }
            if here.is_some() && !state.done.contains_key(&moved) {
                let (ok, why) = state.act(
                    tools,
                    lease,
                    "hoi4_army_move",
                    json!({"army": army, "state_id": from}),
                    "im",
                )?;
                if ok {
                    state.done.insert(moved, now);
                    state
                        .done
                        .insert(format!("inv:{id}:movefrom"), here.unwrap_or(-1));
                    state.done.entry(format!("inv:{id}:march0")).or_insert(now);
                } else {
                    state.skip(now, "inv", &id, DAY);
                }
                return Ok(Some(format!(
                    "invasion {id}: {army} to the port state {from}: {ok} {why}"
                )));
            }
            if let Some(line) = invasion_support(state, tools, plan, lease, &id, &entry, now)? {
                return Ok(Some(line));
            }
            note(
                state,
                &label,
                format!(
                    "{army} on its way to state {from} (in state {})",
                    here.map_or("unknown".into(), |h| h.to_string())
                ),
            );
            state.skip(now, "inv", &id, DAY / 2);
            return Ok(None);
        }
        // Before `execute_when` (the declaration) the order is tried as a pre-war order
        // (hoi4_naval_invasion before_war: players draw a landing in peace, it prepares, and it
        // is executed at the declaration; the plan's design). Whether this game build takes it is
        // read back by the tool: `before_war_not_taken` (or a pre-war attempt that keeps failing
        // for stage_days) sets `inv:<id>:prewar_refused`, and the staged army then waits in its
        // port for the declaration, without the stage clock, as the order is drawn onto enemy
        // coast only (s2aw, 5 Dec 2026: without this the row aborted before the declaration).
        if let Some(line) = invasion_support(state, tools, plan, lease, &id, &entry, now)? {
            return Ok(Some(line));
        }
        let mut before_war = false;
        if !entry["execute_when"].is_null() {
            match when_holds(state, tools, &entry["execute_when"], now) {
                Truth::True => {
                    state
                        .done
                        .entry(format!("inv:{id}:declared"))
                        .or_insert(now);
                }
                // 297P3 (5 Dec 2026): the game keeps no landing order drawn in peace; the
                // pre-war try is the entry's opt-in (`prewar_order: true`) for a build that
                // does. Without it the staged army waits, and the wait re-reads every quarter
                // day so the order is drawn in the declaration's tick or the next (297PW: the
                // same tool path keeps the order at war)
                t if state.done.contains_key(&format!("inv:{id}:prewar_refused"))
                    || entry["prewar_order"] != json!(true) =>
                {
                    note(
                        state,
                        &label,
                        format!(
                            "{army} staged in state {from}; {}: the order waits for execute_when ({})",
                            if state.done.contains_key(&format!("inv:{id}:prewar_refused")) {
                                "the game took no pre-war order"
                            } else {
                                "no landing order is kept in peace"
                            },
                            t.label()
                        ),
                    );
                    state.skip(now, "inv", &id, DAY / 4);
                    return Ok(None);
                }
                _ => before_war = true,
            }
        }
        let turn = stage_from.max(
            state
                .done
                .get(&format!("inv:{id}:declared"))
                .copied()
                .unwrap_or(0),
        );
        let mut args = json!({"state_id": beach, "army": army, "source_state_id": from});
        // the landing goes by its NAMED DIVISIONS (the game's own command, no battle-plan bar):
        // the army's divisions as hoi4_armies lists them, at the plan cap
        let named: Vec<Value> = army_row(&roster, army)
            .and_then(|r| r["divisions"].as_array())
            .map(|d| {
                d.iter()
                    .filter(|x| x.as_str().is_some_and(|s| s.len() == 17))
                    .take(cap.clamp(1, 40) as usize)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        if !named.is_empty() {
            args["divisions"] = json!(named);
        }
        // the plan's landing province is aimed at first (t297l3: the tool's own pick, the
        // coastal province nearest the screen centre, was not kept)
        if let Some(p) = province.filter(|_| beach == target) {
            args["target_province"] = json!(p);
        }
        for key in ["with_harbor", "source_offset", "landing_offset"] {
            if !entry[key].is_null() {
                args[key] = entry[key].clone();
            }
        }
        if before_war {
            args["before_war"] = json!(true);
        }
        let (ok, why) = state.act(tools, lease, "hoi4_naval_invasion", args, "in")?;
        if !ok && here != Some(from) && STAGE_FIRST_CODES.contains(&code(&why)) {
            // drawn from afar and refused for the source or the drawing: the army walks to the
            // port first and the order is drawn there (the path before the order at once)
            state.done.insert(format!("inv:{id}:stagefirst"), now);
            state.skip(now, "inv", &id, DAY / 4);
            note(
                state,
                &label,
                format!("{army}: no order from state {} ({why}): it walks to the port state {from} first", here.map_or("unknown".into(), |h| h.to_string())),
            );
            return Ok(Some(format!(
                "invasion {id}: {army} from {from} to state {beach} (army in state {}): {ok} {why}",
                here.map_or("unknown".into(), |h| h.to_string())
            )));
        }
        if ok {
            state.done.insert(format!("inv:{id}:ordered:{army}"), now);
            if here != Some(from) {
                state
                    .done
                    .insert(format!("inv:{id}:orderfrom"), here.unwrap_or(-1));
            }
            note(
                state,
                &label,
                format!(
                    "{army} ordered{}{}; preparation {} days, cap {cap} divisions (techs: {})",
                    if before_war { " before the war" } else { "" },
                    if here != Some(from) {
                        format!(
                            " from state {} (it walks to the port state {from} while it prepares)",
                            here.map_or("unknown".into(), |h| h.to_string())
                        )
                    } else {
                        String::new()
                    },
                    prepare / DAY,
                    if techs.is_empty() {
                        "none known".to_string()
                    } else {
                        techs.join(", ")
                    }
                ),
            );
        } else {
            let transient = matches!(
                code(&why),
                "no_transports"
                    | "enemy_required"
                    | "order_not_kept"
                    | "army_location_unknown"
                    | "selection_mismatch"
                    | "button_disabled"
                    | "input_readback_failed"
                    | "gui_target_unavailable"
                    | "gui_geometry_unavailable"
            );
            if !before_war && !ok && why.contains("order_not_kept") {
                let key = format!("inv:{id}:notkept:{beach}");
                let n = state.done.get(&key).copied().unwrap_or(0) + 1;
                state.done.insert(key, n);
                let at = beaches.iter().position(|b| *b == beach).unwrap_or(0);
                if at + 1 < beaches.len() {
                    state
                        .done
                        .insert(format!("inv:{id}:beach"), (at + 1) as i64);
                    note(
                        state,
                        &label,
                        format!("no order onto state {beach} is kept ({n} tries): the landing turns to state {}", beaches[at + 1]),
                    );
                }
            }
            // a coast the game dropped an order on is retried within the stage clock even when the
            // ledger holds the unchanged re-send (its answer is then no order_not_kept text)
            let transient = transient
                || (!before_war
                    && state
                        .done
                        .contains_key(&format!("inv:{id}:notkept:{beach}")));
            if before_war && (code(&why) == "before_war_not_taken" || now - turn > stage_days) {
                // no abort before the war: the order waits for the declaration
                state.done.insert(format!("inv:{id}:prewar_refused"), now);
                state.skip(now, "inv", &id, DAY);
                note(
                    state,
                    &label,
                    format!("{army}: the game took no pre-war order ({why}); the order waits for the declaration"),
                );
            } else if (transient || before_war) && now - turn <= stage_days {
                state.skip(now, "inv", &id, 2 * DAY);
                note(
                    state,
                    &label,
                    format!("{army} order refused, retried: {why}"),
                );
            } else {
                abort_invasion(
                    state,
                    plan,
                    now,
                    &id,
                    &armies,
                    format!("the order for {army} was refused: {why}"),
                    json!({"army": army, "target_state": target, "from_state": from, "refusal": why}),
                );
            }
        }
        return Ok(Some(format!(
            "invasion {id}: {army} from {from} to state {beach}: {ok} {why}"
        )));
    }
    // every army executes: wait for the landing
    if now - turn > land_days {
        abort_invasion(
            state,
            plan,
            now,
            &id,
            &armies,
            format!(
                "no landing in state {target} {} days after the last execute",
                land_days / DAY
            ),
            json!({"target_state": target, "target_province": province, "landing": landing.label()}),
        );
        return Ok(None);
    }
    note(
        state,
        &label,
        format!("executing, landing {}", landing.label()),
    );
    state.skip(now, "inv", &id, DAY / 2);
    Ok(None)
}

// ---------------------------------------------------------------------------------------------
// W2-9, rule 28: casualty ratio per enemy front.

/// Own and enemy losses per enemy tag from hoi4_war_stats (the relations with the player);
/// None when the read has no player.
pub(super) fn losses_by_enemy(stats: &Value) -> Option<Losses> {
    let me = stats["player"]["tag"].as_str()?;
    let mut out: Losses = BTreeMap::new();
    for war in list(stats, "wars")
        .iter()
        .filter(|w| w["includes_player"] == json!(true))
    {
        for rel in list(war, "relations") {
            if rel["attributed"] == json!(false) {
                continue;
            }
            let countries = list(rel, "countries");
            let [a, b] = countries else { continue };
            let (own, other) = if text(&a["tag"]) == me {
                (a, b)
            } else if text(&b["tag"]) == me {
                (b, a)
            } else {
                continue;
            };
            let (Some(o), Some(e)) = (own["casualties"].as_f64(), other["casualties"].as_f64())
            else {
                continue;
            };
            let entry = out.entry(text(&other["tag"]).to_string()).or_default();
            entry.0 += o;
            entry.1 += e;
        }
    }
    Some(out)
}

fn casualty_rule(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let m = &plan["manage"];
    if !m.is_object() || off(plan, "casualties") || state.skipped(now, "mcas", "x") {
        return Ok(None);
    }
    let max = m["casualty_ratio_max"]
        .as_f64()
        .filter(|v| *v > 0.0)
        .unwrap_or(2.0);
    let window = days(&m["casualty_window_days"], 14) * DAY;
    let min_losses = m["casualty_min_losses"].as_f64().unwrap_or(1000.0);
    let rest_days = days(&m["casualty_rest_days"], 7);
    let sample = tools
        .call("hoi4_war_stats", &json!({}))
        .ok()
        .and_then(|s| losses_by_enemy(&s))
        .filter(|s| !s.is_empty());
    let Some(sample) = sample else {
        state.military.losses.clear();
        state.skip(now, "mcas", "x", DAY);
        note(
            state,
            "casualty_ratio",
            "not at war, or hoi4_war_stats unreadable: nothing to judge",
        );
        return Ok(None);
    };
    let losses = &mut state.military.losses;
    if losses.last().is_none_or(|(h, _)| now - *h >= DAY) {
        losses.push((now, sample.clone()));
    }
    losses.retain(|(h, _)| now - *h <= window + 30 * DAY);
    let base = losses
        .iter()
        .rev()
        .find(|(h, _)| now - *h >= window)
        .map(|(_, b)| b.clone());
    let Some(base) = base else {
        state.skip(now, "mcas", "x", DAY);
        note(
            state,
            "casualty_ratio",
            format!("collecting loss history ({} game days)", window / DAY),
        );
        return Ok(None);
    };
    let mut bad = Vec::new();
    let mut lines = Vec::new();
    for (tag, (own, enemy)) in &sample {
        let Some((own0, enemy0)) = base.get(tag) else {
            lines.push(format!("{tag}: no {}-day history yet", window / DAY));
            continue;
        };
        let lost = (own - own0).max(0.0);
        let killed = (enemy - enemy0).max(0.0);
        let ratio = if killed > 0.0 {
            lost / killed
        } else if lost > 0.0 {
            f64::INFINITY
        } else {
            lines.push(format!("{tag}: no losses in {} days", window / DAY));
            continue;
        };
        lines.push(format!("{tag}: {lost}/{killed} = {ratio:.2} (max {max})"));
        if lost >= min_losses && ratio > max {
            bad.push((tag.clone(), lost, killed, ratio));
        }
    }
    note(state, "casualty_ratio", lines.join("; "));
    if bad.is_empty() {
        state.skip(now, "mcas", "x", DAY);
        return Ok(None);
    }
    let Ok(roster) = tools.call("hoi4_armies", &json!({"threat": false})) else {
        state.skip(now, "mcas", "x", DAY);
        return Ok(None);
    };
    let (claimed, _) = invasion_claims(state, plan);
    let single = sample.len() == 1;
    let mut controllers: HashMap<i32, Option<String>> = HashMap::new();
    for (tag, lost, killed, ratio) in bad {
        let mut front: Vec<Value> = Vec::new();
        let mut unknown: Vec<String> = Vec::new();
        for a in attacking(state, &roster, &claimed, now, window) {
            let name = text(&a["army"]).to_string();
            let facing = if single {
                Some(tag.clone())
            } else {
                state.war_assign.get(&name).and_then(|t| {
                    controllers
                        .entry(*t)
                        .or_insert_with(|| {
                            tools
                                .call("hoi4_states", &json!({"query": t.to_string()}))
                                .ok()
                                .and_then(|v| {
                                    list(&v, "states")
                                        .first()
                                        .map(|r| text(&r["controller"]).to_string())
                                })
                                .filter(|c| !c.is_empty())
                        })
                        .clone()
                })
            };
            match facing {
                Some(f) if f == tag => front.push(a.clone()),
                Some(_) => {}
                None => unknown.push(name),
            }
        }
        let names: Vec<&str> = front.iter().map(|a| text(&a["army"])).collect();
        wake(
            state,
            plan,
            now,
            json!(28),
            &format!("casualty_ratio:{tag}"),
            format!(
                "own losses against {tag} over {} game days are {ratio:.2} times the enemy's ({lost} vs {killed}, limit {max}); resting {} for {rest_days} days",
                window / DAY,
                if names.is_empty() { "no army (none known on that front)".to_string() } else { names.join(", ") }
            ),
            json!({"enemy": tag, "own_losses": lost, "enemy_losses": killed,
                "ratio": if ratio.is_finite() { json!((ratio * 1000.0).round() / 1000.0) } else { Value::Null },
                "max": max, "window_days": window / DAY, "armies": names, "front_unknown": unknown}),
        );
        for row in &front {
            if let Some(line) = start_rest(state, tools, lease, row, "cas", rest_days, now)? {
                return Ok(Some(format!(
                    "casualty ratio {ratio:.2} against {tag}: {line}"
                )));
            }
        }
    }
    state.skip(now, "mcas", "x", DAY);
    Ok(None)
}

// ---------------------------------------------------------------------------------------------
// Air to armies: close air support and the armour's fighter cover attached to the attacking armies.

/// The done key that remembers an attachment across restarts and loads (a wing loaded attached
/// from a save reads unlinked until attached again: it goes back to the same army, never another).
fn attach_key(army: &str, wing: &str) -> String {
    format!("airatt:{army}\u{1}{wing}")
}

/// The army a wing was last attached to by this rule, from the done keys.
fn attached_before(state: &State, wing: &str) -> Option<String> {
    let tail = format!("\u{1}{wing}");
    state.done.keys().find_map(|k| {
        k.strip_prefix("airatt:")?
            .strip_suffix(&tail)
            .map(String::from)
    })
}

/// Squared map distance between two own states' centres (unknown: far).
pub(super) fn state_distance(state: &State, a: Option<i64>, b: Option<i64>) -> f64 {
    match (a, b) {
        (Some(a), Some(b)) => match (
            state.centers.get(&(a as i32)),
            state.centers.get(&(b as i32)),
        ) {
            (Some(p), Some(q)) => (p.0 - q.0).powi(2) + (p.1 - q.1).powi(2),
            _ => f64::MAX / 4.0,
        },
        _ => f64::MAX / 4.0,
    }
}

/// At war, the close air support wings are attached to the armies that attack (battle plan
/// executing or driven by the war step), shared evenly, each wing to the attacking army nearest
/// its base; the armies the plan names in `manage.air_attach.fighters_for` (its armour) also get
/// `fighters_per_army` fighter wings (default 1) as cover. An attached wing flies over that army's
/// battles and follows it; the air plan leaves it alone. One army per pass, one call for its
/// wings. No churn: a wing attached stays with its army (a wing that reads unlinked after a load
/// goes back to the army it had); it is moved only when its army is gone. `manage.off:
/// ["air_attach"]` turns the rule off.
pub(super) fn air_attach_rule(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if off(plan, "air_attach") || state.skipped(now, "mattach", "x") {
        return Ok(None);
    }
    state.skip(now, "mattach", "x", DAY);
    let at_war = tools
        .call("hoi4_wars", &json!({}))
        .is_ok_and(|w| !list(&w["wars"], "enemies").is_empty());
    if !at_war {
        return Ok(None);
    }
    let Ok(roster) = tools.call("hoi4_armies", &json!({"threat": false})) else {
        return Ok(None);
    };
    let (claimed, _) = invasion_claims(state, plan);
    let attackers: Vec<(String, Option<i64>)> = attacking(state, &roster, &claimed, now, 0)
        .iter()
        .map(|a| (text(&a["army"]).to_string(), a["main_state"].as_i64()))
        .collect();
    if attackers.is_empty() {
        note(state, "air_attach", "no army attacks: nothing to attach");
        return Ok(None);
    }
    let existing: HashSet<String> = list(&roster, "armies")
        .iter()
        .map(|a| text(&a["army"]).to_string())
        .collect();
    let Ok(air) = tools.call("hoi4_air", &json!({})) else {
        return Ok(None);
    };
    let wings = list(&air, "wings");
    // only the CAS airframes join an army: a tactical bomber flies its ground support as a
    // region mission (war_mission), never attached
    let kind = |w: &Value| {
        let t = text(&w["aircraft_type"]);
        super::war_mission(t).filter(|m| *m != "cas" || t.to_lowercase().contains("cas"))
    };
    let base_state = |w: &Value| w["air_base"]["state_id"].as_i64();
    let linked = |w: &Value| {
        w["attached_army"]
            .as_str()
            .filter(|a| !a.is_empty())
            .map(String::from)
    };
    // REVIEW-WAR-LANE M5: an army that stopped attacking keeps no wings idle: from a day after
    // it was first seen not attacking, its wings are free for an army that attacks (attaching
    // to another army moves the wing, the game's way); the mark ends when it attacks again
    let attacking_now: HashSet<&str> = attackers.iter().map(|(a, _)| a.as_str()).collect();
    for a in &existing {
        let key = format!("airatt_idle:{a}");
        if attacking_now.contains(a.as_str()) {
            state.done.remove(&key);
        } else {
            state.done.entry(key).or_insert(now);
        }
    }
    let idle_since: HashMap<String, GameHour> = existing
        .iter()
        .filter_map(|a| Some((a.clone(), *state.done.get(&format!("airatt_idle:{a}"))?)))
        .collect();
    let idle_owner = |o: &str| idle_since.get(o).is_some_and(|at| now - *at >= DAY);
    // who flies for whom now: the memory link, else this rule's record of an army that still exists
    let owner_of = |w: &Value| -> Option<String> {
        linked(w)
            .or_else(|| attached_before(state, text(&w["wing"])).filter(|a| existing.contains(a)))
    };
    let cfg = &plan["manage"]["air_attach"];
    let fighters_for: Vec<String> = strings(cfg, "fighters_for")
        .iter()
        .map(|h| state.layout.get(h).cloned().unwrap_or_else(|| h.clone()))
        .collect();
    let fighters_per = cfg["fighters_per_army"].as_u64().unwrap_or(1) as usize;
    let cas: Vec<&Value> = wings.iter().filter(|w| kind(w) == Some("cas")).collect();
    let cas_share = cas.len().div_ceil(attackers.len());
    // the army that lacks most, with the wings it should get now
    let mut best: Option<(String, Vec<String>, usize)> = None;
    for (army, main) in &attackers {
        let has = |k: &str| {
            wings
                .iter()
                .filter(|w| kind(w) == Some(k) && linked(w).as_deref() == Some(army.as_str()))
                .count()
        };
        let free = |k: &str| -> Vec<&Value> {
            let mut v: Vec<&Value> = wings
                .iter()
                .filter(|w| kind(w) == Some(k) && !text(&w["wing"]).is_empty())
                .filter(|w| !text(&w["aircraft_type"]).starts_with("cv_"))
                .filter(|w| !state.skipped(now, "airatt", text(&w["wing"])))
                .filter(|w| match owner_of(w) {
                    // the wing of an army that no longer attacks: free (M5)
                    Some(o) if o != *army && idle_owner(&o) => true,
                    // unlinked after a load: back to its own army only
                    Some(o) => linked(w).is_none() && o == *army,
                    None => true,
                })
                .collect();
            v.sort_by(|a, b| {
                state_distance(state, base_state(a), *main)
                    .total_cmp(&state_distance(state, base_state(b), *main))
                    .then_with(|| text(&a["wing"]).cmp(text(&b["wing"])))
            });
            v
        };
        let mut want: Vec<String> = free("cas")
            .into_iter()
            .take(cas_share.saturating_sub(has("cas")))
            .map(|w| text(&w["wing"]).to_string())
            .collect();
        if fighters_for.iter().any(|f| f == army) {
            want.extend(
                free("air_superiority")
                    .into_iter()
                    .filter(|w| !super::plan_manage::air_plan_pinned(plan, w))
                    .take(fighters_per.saturating_sub(has("air_superiority")))
                    .map(|w| text(&w["wing"]).to_string()),
            );
        }
        want.truncate(24);
        if !want.is_empty() && best.as_ref().is_none_or(|b| want.len() > b.1.len()) {
            best = Some((army.clone(), want, has("cas")));
        }
    }
    let Some((army, want, had)) = best else {
        note(
            state,
            "air_attach",
            format!("{} attacking army(ies) have their wings", attackers.len()),
        );
        return Ok(None);
    };
    // REVIEW-WAR-LANE M5: the request id names the army and the wings (`plan-att-<name
    // length>-<hour>` repeated for two armies of names of equal length in one game hour). The
    // attach journals no receipt (it is not a RECEIPT_TOOLS tool: `act` would take its answer as
    // uncertain), so it is called directly; its own answer lists the wings attached
    let rid = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        army.hash(&mut h);
        want.hash(&mut h);
        format!("plan-att-{:x}-{now}", h.finish())
    };
    let reply = tools.call(
        "hoi4_air_attach",
        &json!({"wings": want, "army": army, "request_id": rid, "lease_token": lease}),
    );
    let done: Vec<String> = match &reply {
        Ok(v) if v["wings"].is_array() => list(v, "wings")
            .iter()
            .filter(|r| r["attached"] == json!(true))
            .map(|r| text(&r["wing"]).to_string())
            .collect(),
        Ok(_) => want.clone(),
        Err(_) => Vec::new(),
    };
    let said = match &reply {
        Err(e) => format!("{}: {}", e.code, e.message),
        Ok(_) => String::new(),
    };
    for w in &want {
        if done.contains(w) {
            // one record per wing: the old army's is dropped (its army is gone)
            let stale: Vec<String> = state
                .done
                .keys()
                .filter(|k| k.starts_with("airatt:") && k.ends_with(&format!("\u{1}{w}")))
                .cloned()
                .collect();
            for k in stale {
                state.done.remove(&k);
            }
            state.done.insert(attach_key(&army, w), now);
        } else {
            state.skip(now, "airatt", w, 3 * DAY);
        }
    }
    let why = if said.is_empty() {
        String::new()
    } else {
        format!(" ({said})")
    };
    let line = format!(
        "air to armies: {} of {} wing(s) attached to {army} (it had {had} CAS){why}",
        done.len(),
        want.len()
    );
    note(state, "air_attach", line.clone());
    Ok(Some(line))
}

// ---------------------------------------------------------------------------------------------
// W2-5, rule 27: enemy air superiority over our front.

/// How long a region window's estimate of the enemy's air share stands (`Memory::air_share`,
/// shared by this rule and the airborne drops): a week, as each read was kept before.
pub(super) const AIR_SHARE_FRESH: GameHour = 7 * DAY;

/// The front regions (where own CAS flies, then `manage.air_front_regions`), at most three, each
/// judged through hoi4_air_region_probe's enemy_air_superiority_estimate (input: the air map's
/// region window). A region read within AIR_SHARE_FRESH is answered from `Memory::air_share`;
/// at most ONE region window is opened a call (the stalest unread first). Each window is about
/// 4.3 s of input: three of them every third war day took 486 s of w129a's war ticks (113 probes,
/// 3 every 3-4 days). Empty when no front region is known or no read gives an estimate.
fn probe_front(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Vec<(i64, String, f64)> {
    // input on the map: only at war, where the rule has something to act on
    let at_war = tools
        .call("hoi4_wars", &json!({}))
        .is_ok_and(|w| !list(&w["wars"], "enemies").is_empty());
    if !at_war {
        return Vec::new();
    }
    let Ok(air) = tools.call("hoi4_air", &json!({})) else {
        return Vec::new();
    };
    let mut want: Vec<(String, Option<i64>, String)> = Vec::new();
    for w in list(&air, "wings") {
        if strings(w, "missions").iter().any(|m| m == "cas") {
            if let Some(id) = w["region"]["id"].as_i64() {
                if !want.iter().any(|x| x.1 == Some(id)) {
                    want.push((
                        id.to_string(),
                        Some(id),
                        text(&w["region"]["name"]).to_string(),
                    ));
                }
            }
        }
    }
    for r in list(&plan["manage"], "air_front_regions") {
        let (arg, id) = match r {
            Value::Number(n) => (n.to_string(), n.as_i64()),
            Value::String(t) => (t.clone(), t.trim().parse().ok()),
            _ => continue,
        };
        if !want
            .iter()
            .any(|x| x.0 == arg || (id.is_some() && x.1 == id))
        {
            want.push((arg.clone(), id, arg));
        }
    }
    let mut out = Vec::new();
    let mut probed = false;
    for (arg, id, name) in want.into_iter().take(3) {
        let fresh = id.and_then(|i| {
            state
                .military
                .air_share
                .get(&i)
                .filter(|(_, at)| now >= *at && now - *at < AIR_SHARE_FRESH)
                .map(|(v, _)| *v)
        });
        if let (Some(i), Some(v)) = (id, fresh) {
            out.push((i, name, v));
            continue;
        }
        if probed {
            continue;
        }
        probed = true;
        let Ok(seen) = tools.call(
            "hoi4_air_region_probe",
            &json!({"region": arg, "lease_token": lease}),
        ) else {
            continue;
        };
        let Some(v) = seen["enemy_air_superiority_estimate"].as_f64() else {
            continue;
        };
        let shown = seen["region"].as_str().unwrap_or(&name).to_string();
        // the window that opened is the region read; an id only when it is the one asked for
        let same = shown.eq_ignore_ascii_case(&name) || name.parse::<i64>().is_ok();
        if let Some(id) = id.filter(|_| same) {
            state.military.air_share.insert(id, (v, now));
            out.push((id, shown, v));
        }
    }
    out
}

fn air_superiority_rule(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let m = &plan["manage"];
    if !m.is_object() || off(plan, "air_superiority") || state.skipped(now, "mairsup", "x") {
        return Ok(None);
    }
    let limit = fraction(&m["enemy_air_superiority"], 0.6);
    let hold_days = days(&m["air_hold_days"], 10);
    let regions = tools
        .call("hoi4_air_regions", &json!({}))
        .unwrap_or(Value::Null);
    let mut read: Vec<(i64, String, f64)> = list(&regions, "regions")
        .iter()
        .filter_map(|r| {
            let id = r["region_id"].as_i64()?;
            // the enemy's share is the rest of the bridge's region bar (our / (our + enemy)) when
            // the tool gives no enemy figure of its own
            let enemy = as_fraction(&r["enemy_air_superiority"]).or_else(|| {
                crate::plan_predicate::air_superiority_of(&regions, id)
                    .ok()
                    .map(|own| 1.0 - own)
            })?;
            Some((id, text(&r["name"]).to_string(), enemy))
        })
        .collect();
    if read.is_empty() {
        // the game's own figure is not in memory: judge the front regions as the player's air
        // map shows them (hoi4_air_region_probe: active fighters times efficiency, each side)
        read = probe_front(state, tools, plan, lease, now);
    }
    if read.is_empty() {
        state.skip(now, "mairsup", "x", 3 * DAY);
        // The seam: hoi4_air_regions carries the field per region, null with the tool's reason
        // until the value is located in memory (gap register air.enemy_air_superiority_read).
        let why = list(&regions, "regions")
            .iter()
            .find_map(|r| r["enemy_air_superiority_reason"].as_str())
            .unwrap_or("hoi4_air_regions has no enemy_air_superiority")
            .to_string();
        note(state, "air_superiority", format!("unknown: no region has an enemy air superiority read ({why}; gap register air.enemy_superiority_read): no action"));
        return Ok(None);
    }
    let Ok(air) = tools.call("hoi4_air", &json!({})) else {
        state.skip(now, "mairsup", "x", 3 * DAY);
        note(state, "air_superiority", "hoi4_air unreadable");
        return Ok(None);
    };
    let wings = list(&air, "wings");
    let mut front: Vec<(i64, String)> = Vec::new();
    for w in wings {
        if strings(w, "missions").iter().any(|m| m == "cas") {
            if let Some(id) = w["region"]["id"].as_i64() {
                if !front.iter().any(|(f, _)| *f == id) {
                    front.push((id, text(&w["region"]["name"]).to_string()));
                }
            }
        }
    }
    for want in list(m, "air_front_regions") {
        let hit = read.iter().find(|(id, name, _)| {
            want.as_i64() == Some(*id) || want.as_str().is_some_and(|w| same_name(w, name))
        });
        if let Some((id, name, _)) = hit {
            if !front.iter().any(|(f, _)| f == id) {
                front.push((*id, name.clone()));
            }
        }
    }
    if front.is_empty() {
        state.skip(now, "mairsup", "x", 3 * DAY);
        note(
            state,
            "air_superiority",
            "no front region (no CAS wing over a region, no manage.air_front_regions)",
        );
        return Ok(None);
    }
    let level = |id: i64| read.iter().find(|r| r.0 == id).map(|r| r.2);
    let troubled: Vec<(i64, String, f64)> = front
        .iter()
        .filter_map(|(id, name)| {
            level(*id)
                .filter(|v| *v > limit)
                .map(|v| (*id, name.clone(), v))
        })
        .collect();
    if troubled.is_empty() {
        // every front region at or below the limit: offensives held for it go again
        let held: Vec<String> = state
            .done
            .keys()
            .filter_map(|k| k.strip_prefix("mrest:air:").map(String::from))
            .collect();
        for army in &held {
            state.bad.remove(&format!("mrest:{army}"));
        }
        state.skip(now, "mairsup", "x", 3 * DAY);
        note(
            state,
            "air_superiority",
            format!(
                "enemy at or below {limit} over every front region; {} hold(s) lifted",
                held.len()
            ),
        );
        return Ok(None);
    }
    let troubled_ids: HashSet<i64> = troubled.iter().map(|t| t.0).collect();
    let (claimed, _) = invasion_claims(state, plan);
    let roster = if front.len() == 1 {
        tools.call("hoi4_armies", &json!({"threat": false})).ok()
    } else {
        None
    };
    for (rid, rname, v) in &troubled {
        wake(
            state,
            plan,
            now,
            json!(27),
            &format!("air_superiority:{rid}"),
            format!("enemy air superiority over {rname} is {:.0}% (limit {:.0}%): fighters go there and offensives under it hold", v * 100.0, limit * 100.0),
            json!({"region": rid, "name": rname, "enemy_air_superiority": v, "limit": limit}),
        );
        let pick = wings
            .iter()
            .filter(|w| {
                let kind = text(&w["aircraft_type"]).to_lowercase();
                super::war_mission(&kind) == Some("air_superiority") && !kind.starts_with("cv_")
            })
            .filter(|w| {
                let over = w["region"]["id"].as_i64();
                over.is_none_or(|r| !troubled_ids.contains(&r))
            })
            .filter(|w| !super::plan_manage::air_plan_claims(plan, w))
            .filter(|w| w["attached_army"].as_str().is_none_or(str::is_empty))
            .filter(|w| {
                let n = text(&w["wing"]);
                !n.is_empty() && !state.skipped(now, "airsup", n)
            })
            .min_by_key(|w| w["standing_by"] != json!(true));
        if let Some(w) = pick {
            let name = text(&w["wing"]).to_string();
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_air_mission",
                json!({"wing": name, "mission": "air_superiority", "region": rid.to_string()}),
                "aa",
            )?;
            state.skip(now, "airsup", &name, if ok { 14 * DAY } else { 3 * DAY });
            return Ok(Some(format!(
                "air superiority: enemy {:.0}% over {rname}: {name} air_superiority there: {ok} {why}",
                v * 100.0
            )));
        }
        let Some(roster) = roster.as_ref() else {
            note(state, "air_superiority", format!("enemy {:.0}% over {rname}; no fighter left to send; offensives not held (several front regions: which armies fight under {rname} is unknown)", v * 100.0));
            continue;
        };
        let span = hold_days * DAY;
        let rows: Vec<Value> = attacking(state, roster, &claimed, now, span)
            .into_iter()
            .cloned()
            .collect();
        for row in &rows {
            if let Some(line) = start_rest(state, tools, lease, row, "air", hold_days, now)? {
                return Ok(Some(format!(
                    "air superiority: enemy {:.0}% over {rname}: {line}",
                    v * 100.0
                )));
            }
        }
        note(
            state,
            "air_superiority",
            format!(
                "enemy {:.0}% over {rname}; no fighter left to send; {} army(ies) hold",
                v * 100.0,
                rows.len()
            ),
        );
    }
    state.skip(now, "mairsup", "x", 3 * DAY);
    Ok(None)
}

// ---------------------------------------------------------------------------------------------
// W2-1: army groups and field marshals.

/// Game days an army group waits for a listed army that does not exist before it is formed
/// from the armies present.
const AGRP_WAIT_DAYS: GameHour = 30;

/// The field marshal candidates of an entry, in order.
fn marshals(entry: &Value) -> Vec<String> {
    match &entry["marshal"] {
        Value::String(s) if !s.trim().is_empty() => vec![s.trim().to_string()],
        Value::Array(a) => a
            .iter()
            .filter_map(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.trim().to_string())
            .collect(),
        _ => Vec::new(),
    }
}

pub(super) fn army_group_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let entries = list(plan, "army_group");
    if entries.is_empty() || state.skipped(now, "milag", "x") {
        return Ok(None);
    }
    let keyed: Vec<(String, &Value)> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| (item_id(e).unwrap_or_else(|| format!("#{i}")), e))
        .collect();
    let open = |state: &State, id: &str, e: &Value| {
        !state.done.contains_key(&format!("agrp:{id}"))
            || (e["marshal"] != json!(false) && !state.done.contains_key(&format!("agfm:{id}")))
    };
    // nothing left to do: no reads at all
    if !keyed.iter().any(|(id, e)| open(state, id, e)) {
        return Ok(None);
    }
    let Ok(roster) = tools.call("hoi4_armies", &json!({"threat": false})) else {
        state.skip(now, "milag", "x", DAY);
        note(state, "army_group", "hoi4_armies unreadable");
        return Ok(None);
    };
    let mut lines = Vec::new();
    for (id, entry) in keyed {
        if !open(state, &id, entry) || state.skipped(now, "agrp", &id) {
            continue;
        }
        let label = entry["name"]
            .as_str()
            .filter(|n| !n.trim().is_empty())
            .map_or_else(|| id.clone(), str::to_string);
        // each army once: two role names bound to one army (a merge) are one army
        let mut wanted: Vec<String> = Vec::new();
        for h in strings(entry, "armies") {
            let n = resolve(state, &h);
            if !wanted.contains(&n) {
                wanted.push(n);
            }
        }
        let rows: Vec<&Value> = wanted.iter().filter_map(|n| army_row(&roster, n)).collect();
        let groups: HashSet<Option<&str>> = rows.iter().map(|r| r["army_group"].as_str()).collect();
        let created = format!("agrp:{id}");
        if !state.done.contains_key(&created) {
            let when = when_holds(state, tools, &entry["when"], now);
            if when != Truth::True {
                lines.push(format!("{label}: waits, when {}", when.label()));
                continue;
            }
            if wanted.len() < 2 {
                lines.push(format!("{label}: a group needs two armies or more"));
                continue;
            }
            // THE OPERATION'S GROUP IS THIS GROUP: an operation whose `group` is this id forms it
            // in its prepare and adds the armies the layout forms later; its group is never
            // "another group" (p10a, 5 Dec 2026: ag_west saw West Süd in the Army Group 1 that
            // op_france made for it, woke the player and skipped 7 days, every week)
            if let Some(op) = super::plan_operation::group_formed_by(state, plan, &id) {
                let shared: HashSet<&str> = rows
                    .iter()
                    .filter_map(|r| r["army_group"].as_str())
                    .collect();
                if rows.len() == wanted.len() && groups.len() == 1 && shared.len() == 1 {
                    // whole: the field marshal step below leads it
                    state.done.insert(created.clone(), now);
                } else {
                    let missing: Vec<&str> = rows
                        .iter()
                        .filter(|r| r["army_group"].as_str().is_none())
                        .map(|r| text(&r["army"]))
                        .chain(
                            wanted
                                .iter()
                                .filter(|n| army_row(&roster, n).is_none())
                                .map(String::as_str),
                        )
                        .collect();
                    lines.push(format!(
                        "{label}: formed by operation {op}{}; it adds {}",
                        shared
                            .iter()
                            .next()
                            .map(|g| format!(" as {g}"))
                            .unwrap_or_default(),
                        if missing.is_empty() {
                            "nothing more".to_string()
                        } else {
                            missing.join(", ")
                        }
                    ));
                    state.skip(now, "agrp", &id, DAY);
                    continue;
                }
            }
            if rows.len() < wanted.len() {
                let missing: Vec<&str> = wanted
                    .iter()
                    .filter(|n| army_row(&roster, n).is_none())
                    .map(String::as_str)
                    .collect();
                // An army the layout never forms must not hold the group (and its field
                // marshal) back all game: after AGRP_WAIT_DAYS the armies present (two or more)
                // are grouped and the player is told once (g17e: Armee Nord never formed, no
                // field marshal in two game years, command power idle at 136).
                let since = *state.done.entry(format!("agwait:{id}")).or_insert(now);
                if rows.len() < 2 || now - since < AGRP_WAIT_DAYS * DAY {
                    lines.push(format!("{label}: waiting for {}", missing.join(", ")));
                    continue;
                }
                state.done.insert(format!("agpart:{id}"), now);
                wake(
                    state,
                    plan,
                    now,
                    json!("G4"),
                    &format!("army_group_partial:{id}"),
                    format!(
                        "army group {label}: {} did not form in {AGRP_WAIT_DAYS} game days; the {} \
                         armies present are grouped so a field marshal leads them (an army \
                         formed later is not added)",
                        missing.join(", "),
                        rows.len()
                    ),
                    json!({"army_group": id, "missing": missing, "armies": wanted}),
                );
            }
            if groups.len() == 1 && groups.iter().all(Option::is_some) {
                // already one group (made by hand, or before a restart)
                state.done.insert(created, now);
            } else if let Some(r) = rows.iter().find(|r| r["army_group"].as_str().is_some()) {
                let (army, group) = (text(&r["army"]), text(&r["army_group"]));
                lines.push(format!(
                    "{label}: {army} already belongs to {group}; not regrouped"
                ));
                wake(
                    state,
                    plan,
                    now,
                    json!("G4"),
                    &format!("army_group:{id}"),
                    format!("army group {label}: {army} already belongs to the army group {group}; armies are never regrouped by the executor"),
                    json!({"army_group": id, "army": army, "group": group, "armies": wanted}),
                );
                state.skip(now, "agrp", &id, 7 * DAY);
                continue;
            } else {
                // each army once (P2-o36: two role names bound to one army after a merge sent
                // ["Armee Mitte", "Armee Mitte", "Army 2"], refused twice); fewer than two left:
                // no group
                let mut names: Vec<&str> = Vec::new();
                for r in &rows {
                    let n = text(&r["army"]);
                    if !names.contains(&n) {
                        names.push(n);
                    }
                }
                if names.len() < 2 {
                    lines.push(format!("{label}: a group needs two armies or more"));
                    state.skip(now, "agrp", &id, DAY);
                    continue;
                }
                let (ok, why) = state.act(
                    tools,
                    lease,
                    "hoi4_army_group_create",
                    json!({"armies": names}),
                    "ag",
                )?;
                if ok {
                    state.done.insert(created, now);
                } else {
                    state.skip(now, "agrp", &id, 2 * DAY);
                }
                note(state, "army_group", format!("{label}: created {ok}"));
                return Ok(Some(format!(
                    "army group {label} from {}: {ok} {why}",
                    names.join(", ")
                )));
            }
        }
        // the field marshal, once
        let candidates = marshals(entry);
        let led = format!("agfm:{id}");
        if entry["marshal"] == json!(false) || state.done.contains_key(&led) {
            continue;
        }
        // A group formed from the armies present (agpart) is the one group those armies share;
        // an army formed later stands outside it.
        let partial = state.done.contains_key(&format!("agpart:{id}"));
        let shared: HashSet<&str> = rows
            .iter()
            .filter_map(|r| r["army_group"].as_str())
            .collect();
        let one = if partial {
            (shared.len() == 1)
                .then(|| shared.iter().next().copied())
                .flatten()
        } else {
            match groups.iter().next() {
                Some(Some(g)) if groups.len() == 1 && rows.len() == wanted.len() => Some(*g),
                _ => None,
            }
        };
        let group = match one {
            Some(g) => g.to_string(),
            None => {
                lines.push(format!("{label}: the armies are not one group now"));
                continue;
            }
        };
        let leader = list(&roster, "army_groups")
            .iter()
            .find(|g| text(&g["army_group"]) == group)
            .and_then(|g| g["field_marshal"].as_str())
            .filter(|m| !m.trim().is_empty());
        if let Some(leader) = leader {
            state.done.insert(led, now);
            lines.push(format!(
                "{label}: {group} is led by {leader} (never reassigned)"
            ));
            continue;
        }
        // The plan's names first; when none of them is free, the best free field marshal of the
        // country (a theatre group made by plan_formations.rs names none).
        // one decision (plan_command, builder 274): among the plan's names and every free field
        // marshal, the fittest; at equal fitness one who needs no promotion; the plan's first
        // name only when the read shows none of them
        let open_names: Vec<String> = candidates
            .iter()
            .filter(|c| !state.skipped(now, "agfmc", &format!("{id}|{c}")))
            .cloned()
            .collect();
        let fittest = tools
            .call("hoi4_commanders", &json!({}))
            .ok()
            .and_then(|read| {
                let tag = super::plan_formations::country_tag(state, tools, plan);
                let skip = |n: &str| state.skipped(now, "agfmc", &format!("{id}|{n}"));
                super::plan_command::fittest_first_marshal(
                    list(&read, "commanders"),
                    &tag,
                    &open_names,
                    &skip,
                )
            });
        let listed = fittest.or_else(|| open_names.first().cloned());
        let fallback = || {
            let skip = |n: &str| {
                candidates.iter().any(|c| c == n)
                    || state.skipped(now, "agfmc", &format!("{id}|{n}"))
            };
            super::plan_formations::best_marshal(state, tools, plan, &skip)
        };
        let Some(general) = listed.or_else(fallback) else {
            lines.push(format!("{label}: no listed field marshal is free"));
            wake(
                state,
                plan,
                now,
                json!("G5"),
                &format!("army_group_marshal:{id}"),
                format!("army group {label} ({group}): none of {} can lead it (unknown or leading another army; never reassigned)", candidates.join(", ")),
                json!({"army_group": id, "group": group, "marshal": candidates}),
            );
            continue;
        };
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_army_commander",
            json!({"army": group, "general": general}),
            "af",
        )?;
        if ok {
            state.done.insert(led, now);
        } else {
            match code(&why) {
                "commander_unavailable" | "unknown_commander" => {
                    state.skip(now, "agfmc", &format!("{id}|{general}"), 30 * DAY)
                }
                "insufficient_command_power" => {
                    state.skip(now, "agrp", &id, cp_wait_days(&why) * DAY)
                }
                "promotion_unavailable" => state.skip(now, "agrp", &id, 7 * DAY),
                _ => state.skip(now, "agrp", &id, 2 * DAY),
            }
        }
        note(
            state,
            "army_group",
            format!("{label}: field marshal {general} {ok}"),
        );
        return Ok(Some(format!(
            "army group {label} ({group}) field marshal {general}: {ok} {why}"
        )));
    }
    state.skip(now, "milag", "x", DAY);
    if !lines.is_empty() {
        note(state, "army_group", lines.join("; "));
    }
    Ok(None)
}

/// The field-marshal names the plan gives for a game army group: the `army_group` entries whose
/// armies stand in it (their `marshal`), then every operation's `marshals`; in order, once each.
fn planned_marshals(state: &State, plan: &Value, roster: &Value, group: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for entry in list(plan, "army_group") {
        let inside = strings(entry, "armies").iter().any(|h| {
            army_row(roster, &resolve(state, h))
                .is_some_and(|r| r["army_group"].as_str() == Some(group))
        });
        if inside {
            out.extend(marshals(entry));
        }
    }
    for op in list(plan, "operations") {
        out.extend(strings(op, "marshals"));
    }
    let mut seen = HashSet::new();
    out.retain(|n| seen.insert(n.clone()));
    out
}

/// The game army groups that lead something and have no field marshal: (group, divisions).
/// A group with no army and no plan is an empty shell the game keeps and is left alone; pure.
pub(super) fn groups_without_marshal(roster: &Value) -> Vec<(String, u64)> {
    list(roster, "army_groups")
        .iter()
        .filter(|g| {
            g["field_marshal"]
                .as_str()
                .is_none_or(|m| m.trim().is_empty())
        })
        .filter_map(|g| {
            let name = text(&g["army_group"]);
            if name.is_empty() {
                return None;
            }
            let in_armies: u64 = list(roster, "armies")
                .iter()
                .filter(|a| a["army_group"].as_str() == Some(name))
                .map(|a| a["division_count"].as_u64().unwrap_or(0))
                .sum();
            let in_plan: u64 = list(g, "plan")
                .iter()
                .map(|p| p["divisions"].as_u64().unwrap_or(0))
                .max()
                .unwrap_or(0);
            let divisions = in_armies.max(in_plan);
            (divisions > 0).then(|| (name.to_string(), divisions))
        })
        .collect()
}

/// The pick for a group without a field marshal, from a commander read: (general, promotes).
/// Order (value judgement, owner 23 Nov 2026): a free field marshal the plan names, then the
/// best free field marshal the country has, and only when no field marshal is free a general
/// the plan names, then the best free general (hoi4_army_commander promotes him for
/// PROMOTE_LEADER_CP_COST command power). `skip` drops refused names; pure.
pub(super) fn marshal_pick(
    rows: &[Value],
    tag: &str,
    named: &[String],
    skip: &dyn Fn(&str) -> bool,
) -> Option<(String, bool)> {
    let free = super::plan_formations::free_commanders(rows, tag);
    let free_named = |fm: bool| {
        named.iter().find(|n| {
            !skip(n)
                && free.iter().any(|c| {
                    text(&c["name"]) == n.as_str()
                        && super::plan_formations::is_field_marshal(c) == fm
                })
        })
    };
    if let Some(n) = free_named(true) {
        return Some((n.clone(), false));
    }
    let best = super::plan_formations::best_marshal_of(rows, tag, skip)?;
    let promotes = !free
        .iter()
        .any(|c| text(&c["name"]) == best && super::plan_formations::is_field_marshal(c));
    if !promotes {
        return Some((best, false));
    }
    if let Some(n) = free_named(false) {
        return Some((n.clone(), true));
    }
    Some((best, true))
}

/// Rule (manage.off "group_marshals"; on by default: it only fills a vacancy, never moves a
/// leader, and hoi4_army_commander on a group is live-verified, g17o 23 Nov 2026): every game
/// army group that leads divisions and has no field marshal gets one, once (no churn: a group
/// with a marshal is never touched). Value judgement: a field marshal lends half his traits and
/// skills to every army of the group (FIELD_MARSHAL_ARMY_BONUS_RATIO 0.5) and gains experience
/// from them (FIELD_MARSHAL_XP_RATIO 0.3); a group without one gets neither. The pick follows
/// [`marshal_pick`]: an existing free field marshal before any promotion. Root cause it closes:
/// g17n and g17o fought Poland and the West with "Army Group 2" (63 divisions) leaderless, because
/// the `army_group` entry's once-only memory `agfm` was kept from an earlier run whose group the
/// pre-war regroup replaced, and op_poland named no `marshals`. Exception path: short command
/// power for a promotion waits for it; a refused name rests 30 days; no free commander notes it
/// (the omissions read names it for the player).
pub(super) fn group_marshal_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let key = "group_marshals";
    if off(plan, key) || state.skipped(now, "gfm", "x") {
        return Ok(None);
    }
    state.skip(now, "gfm", "x", DAY);
    let Ok(roster) = tools.call("hoi4_armies", &json!({"threat": false})) else {
        return Ok(None);
    };
    let mut vacant: Vec<(String, u64)> = groups_without_marshal(&roster)
        .into_iter()
        .filter(|(g, _)| !state.skipped(now, "gfmg", g))
        // one decision (plan_command, builder 274): the volunteers force's group is led by the
        // field marshal the volunteers step chooses for it (pr6b 09.24/09.26: this step gave it
        // Rundstedt, the volunteers step replaced him by Leeb two days later)
        .filter(|(g, _)| {
            super::plan_command::volunteer_row(plan, &roster, g)
                .is_none_or(|row| super::plan_command::volunteer_marshals(row).is_empty())
        })
        .collect();
    // the group that leads the most divisions first: the best free field marshal goes to it
    vacant.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    if vacant.is_empty() {
        note(
            state,
            key,
            "every army group with divisions has a field marshal",
        );
        return Ok(None);
    }
    let Ok(read) = tools.call("hoi4_commanders", &json!({})) else {
        note(state, key, "hoi4_commanders unreadable");
        return Ok(None);
    };
    let tag = super::plan_formations::country_tag(state, tools, plan);
    let rows = list(&read, "commanders");
    // leaders the game hides now (their role's visible trigger) cannot lead a group
    let hidden = super::plan_formations::hidden_now(state, tools, rows, now);
    for (group, divisions) in vacant {
        let named = planned_marshals(state, plan, &roster, &group);
        let skip =
            |n: &str| hidden.contains(n) || state.skipped(now, "gfmc", &format!("{group}|{n}"));
        // the commander list closed: the read knows only the leaders who lead something, so a
        // free field marshal is invisible (w46a1, 23 Nov 2026: leader_roster_read false, Army
        // Group 2 leaderless all war). The plan's named marshals who lead no group are tried by
        // name (hoi4_army_commander opens the list and refuses an unknown name); a refused name
        // rests 30 days like any other.
        let leading: Vec<String> = list(&roster, "army_groups")
            .iter()
            .filter_map(|g| g["field_marshal"].as_str().map(str::to_string))
            .collect();
        let blind = (read["leader_roster_read"] == json!(false))
            .then(|| {
                named
                    .iter()
                    .find(|n| !leading.contains(n) && !skip(n))
                    .map(|n| (n.clone(), false))
            })
            .flatten();
        // a side force (the plan's volunteers group naming no marshal) takes the least fit free
        // field marshal, never a promotion: the best stay free for the main force
        let side = super::plan_command::volunteer_row(plan, &roster, &group).is_some();
        let pick = if side {
            super::plan_command::least_fit_free_marshal(rows, &tag, &skip).map(|g| (g, false))
        } else {
            marshal_pick(rows, &tag, &named, &skip).or(blind)
        };
        let Some((general, promotes)) = pick else {
            note(
                state,
                key,
                format!("{group} ({divisions} divisions): no free field marshal or general"),
            );
            continue;
        };
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_army_commander",
            json!({"army": group, "general": general}),
            "gfm",
        )?;
        if !ok {
            match code(&why) {
                "insufficient_command_power" | "promotion_unavailable" => {
                    state.skip(now, "gfmg", &group, cp_wait_days(&why).max(1) * DAY)
                }
                _ => state.skip(now, "gfmc", &format!("{group}|{general}"), 30 * DAY),
            }
        }
        let how = if promotes {
            "promoted general"
        } else {
            "field marshal"
        };
        let line = format!("{group} ({divisions} divisions) led by {how} {general}: {ok} {why}");
        note(state, key, line.clone());
        return Ok(Some(format!("army group without a field marshal: {line}")));
    }
    Ok(None)
}

// ---------------------------------------------------------------------------------------------
// W2-4, rule 31: fleets, regions, missions, admirals, repair.

/// One listed fleet: its name, its coastal state for region orders and its mission entries
/// (entry key, entry) in order.
struct FleetPlan {
    fleet: String,
    state_id: Option<i64>,
    missions: Vec<(String, Value)>,
}

fn fleet_plans(cfg: &Value) -> Vec<FleetPlan> {
    let mut out: Vec<FleetPlan> = list(cfg, "fleets")
        .iter()
        .filter_map(|f| {
            let fleet = f["fleet"].as_str().filter(|n| !n.trim().is_empty())?;
            let missions = list(f, "missions")
                .iter()
                .enumerate()
                .map(|(i, m)| {
                    let key = item_id(m).unwrap_or_else(|| format!("{fleet}#{i}"));
                    (key, m.clone())
                })
                .collect();
            Some(FleetPlan {
                fleet: fleet.trim().to_string(),
                state_id: f["state_id"].as_i64(),
                missions,
            })
        })
        .collect();
    // builder 235 (A5): a task force with no planned mission in force trains (owner, 4 Dec 2026:
    // units not in use train, in peace and at war, where supply allows): one entry after the
    // fleet's own, in the first sea region the plan names for that fleet; the training fuel
    // floor, the fuel reserve and the crews' training maximum still hold it in port (step 3).
    // film179: every task force on hold 1936-1939, navy experience 0 until 1938.05.
    // `navy.idle_training: false` keeps idle task forces in port.
    if cfg["idle_training"] != json!(false) {
        for p in out.iter_mut() {
            let region = p
                .missions
                .iter()
                .flat_map(|(_, m)| list(m, "regions").iter().cloned())
                .find(|r| region_spec(r).is_some());
            if let Some(region) = region {
                p.missions.push((
                    IDLE_TRAINING.to_string(),
                    json!({"mission": "training", "regions": [region]}),
                ));
            }
        }
    }
    let escort = &cfg["convoy_escort"];
    if let Some(fleet) = escort["fleet"].as_str().filter(|f| !f.trim().is_empty()) {
        if escort["on"] != json!(false) {
            let mut entry = json!({"mission": "convoy_escort", "regions": escort["regions"],
                "when": escort["when"], "task_force": escort["task_force"]});
            if let Some(map) = entry.as_object_mut() {
                map.retain(|_, v| !v.is_null());
            }
            let key = "convoy_escort".to_string();
            match out.iter_mut().find(|p| same_name(&p.fleet, fleet)) {
                Some(p) => p.missions.insert(0, (key, entry)),
                None => out.push(FleetPlan {
                    fleet: fleet.trim().to_string(),
                    state_id: None,
                    missions: vec![(key, entry)],
                }),
            }
        }
    }
    out
}

/// The key of the training entry put after a fleet's own mission entries (builder 235).
const IDLE_TRAINING: &str = "idle_training";

/// How many task forces of the plan's listed fleets (hoi4_fleets `fleets`) do not run the mission
/// the navy rule would give them now: the first mission entry whose `when` holds and whose
/// `task_force` (if named) is theirs, on no reserve, no repair order and no order already taken
/// for that entry (the rule's own choice, for the idle-lane omission row).
pub(super) fn missions_due(
    state: &mut State,
    tools: &dyn Tools,
    cfg: &Value,
    fleets: &[Value],
    now: GameHour,
) -> usize {
    let mut due = 0;
    for fp in fleet_plans(cfg) {
        let Some(row) = fleets
            .iter()
            .find(|f| same_name(&fp.fleet, text(&f["fleet"])))
        else {
            continue;
        };
        for tf in list(row, "task_forces") {
            let tname = text(&tf["task_force"]).to_string();
            let Some(current) = tf["mission"]["name"].as_str() else {
                continue;
            };
            if tname.is_empty()
                || current == "reserve"
                || state.done.contains_key(&format!("nrep:{tname}"))
            {
                continue;
            }
            let mut chosen = None;
            for (key, m) in &fp.missions {
                if m["task_force"]
                    .as_str()
                    .is_some_and(|t| !same_name(t, &tname))
                {
                    continue;
                }
                if when_holds(state, tools, &m["when"], now) == Truth::True {
                    chosen = Some((key.clone(), m["mission"].as_str().unwrap_or("").trim()));
                    break;
                }
            }
            let Some((key, mission)) = chosen else {
                continue;
            };
            if key == IDLE_TRAINING {
                // training is not a planned mission due: its fuel and crews gates decide
                continue;
            }
            let given =
                current != "hold" && state.done.contains_key(&format!("nmis:{tname}:{key}"));
            if !mission.is_empty() && mission != current && !given {
                due += 1;
            }
        }
    }
    due
}

/// The reserve fleet as hoi4_fleets lists it: the last of several fleets, every task force of
/// it on the reserve mission (the tools' own test, fleetops.rs reserve_index).
fn reserve_fleet(fleets: &[Value]) -> Option<&str> {
    let last = fleets.last()?;
    let tfs = list(last, "task_forces");
    (fleets.len() > 1
        && !tfs.is_empty()
        && tfs.iter().all(|t| t["mission"]["name"] == json!("reserve")))
    .then(|| text(&last["fleet"]))
}

/// (fleet, admiral) pairs: `fleets[].admiral`, then `admirals` (an object or a list).
pub(super) fn admiral_plans(cfg: &Value) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut add = |fleet: &str, admiral: &str| {
        if !fleet.trim().is_empty()
            && !admiral.trim().is_empty()
            && !out.iter().any(|(f, _)| same_name(f, fleet))
        {
            out.push((fleet.trim().to_string(), admiral.trim().to_string()));
        }
    };
    for f in list(cfg, "fleets") {
        add(text(&f["fleet"]), text(&f["admiral"]));
    }
    match &cfg["admirals"] {
        Value::Object(map) => {
            for (fleet, admiral) in map {
                add(fleet, text(admiral));
            }
        }
        Value::Array(rows) => {
            for r in rows {
                add(text(&r["fleet"]), text(&r["admiral"]));
            }
        }
        _ => {}
    }
    out
}

/// A region of a mission entry: a display name, or {"region","state_id"}.
fn region_spec(v: &Value) -> Option<(String, Option<i64>)> {
    match v {
        Value::String(s) if !s.trim().is_empty() => Some((s.trim().to_string(), None)),
        Value::Object(_) => {
            let name = v["region"].as_str().filter(|s| !s.trim().is_empty())?;
            Some((name.trim().to_string(), v["state_id"].as_i64()))
        }
        _ => None,
    }
}

/// Step 1b of the navy: one shaping order (assign, merge, split, reserve) or None.
fn fleet_shape(
    state: &mut State,
    tools: &dyn Tools,
    cfg: &Value,
    fleets: &[Value],
    invasion: Option<&str>,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let repairing = |state: &State, tf: &str| state.done.contains_key(&format!("nrep:{tf}"));
    let fleet_of = |tf: &str| {
        fleets.iter().find(|row| {
            list(row, "task_forces")
                .iter()
                .any(|t| same_name(text(&t["task_force"]), tf))
        })
    };
    let mut order: Option<(&'static str, Value, String, String)> = None;
    'fleets: for f in list(cfg, "fleets") {
        let Some(row) = fleets
            .iter()
            .find(|r| same_name(text(&f["fleet"]), text(&r["fleet"])))
        else {
            continue;
        };
        let fleet = text(&row["fleet"]).to_string();
        if invasion.is_some_and(|i| same_name(i, &fleet)) {
            continue;
        }
        // task forces the plan puts in this fleet
        for want in strings(f, "task_forces") {
            let Some(home) = fleet_of(&want) else {
                continue;
            };
            let home_name = text(&home["fleet"]);
            if same_name(home_name, &fleet)
                || invasion.is_some_and(|i| same_name(i, home_name))
                || repairing(state, &want)
                || state.skipped(now, "nshape", &want)
            {
                continue;
            }
            order = Some((
                "hoi4_fleet_assign",
                json!({"task_force": want, "to_fleet": fleet}),
                want.clone(),
                format!("{want} from {home_name} into {fleet}"),
            ));
            break 'fleets;
        }
        let tfs: Vec<&Value> = list(row, "task_forces")
            .iter()
            .filter(|t| t["mission"]["name"] != json!("reserve"))
            .collect();
        if f["merge"] == json!(true) {
            if tfs.len() > 1 && !state.skipped(now, "nshape", &fleet) {
                order = Some((
                    "hoi4_fleet_merge",
                    json!({"fleet": fleet}),
                    fleet.clone(),
                    format!("{fleet}: {} task forces into one", tfs.len()),
                ));
                break;
            }
            continue;
        }
        if let Some(max) = f["task_force_max"].as_u64().filter(|m| *m >= 1) {
            for t in &tfs {
                let name = text(&t["task_force"]).to_string();
                let ships = t["ship_count"].as_u64().unwrap_or(0);
                if ships > max
                    && !name.is_empty()
                    && !repairing(state, &name)
                    && !state.skipped(now, "nshape", &name)
                {
                    order = Some((
                        "hoi4_fleet_split",
                        json!({"task_force": name}),
                        name.clone(),
                        format!("{name} ({fleet}): {ships} ships above task_force_max {max}, split in half"),
                    ));
                    break 'fleets;
                }
            }
        }
    }
    if order.is_none() {
        for want in strings(cfg, "reserve") {
            let Some(home) = fleet_of(&want) else {
                continue;
            };
            let in_reserve = list(home, "task_forces").iter().any(|t| {
                same_name(text(&t["task_force"]), &want) && t["mission"]["name"] == json!("reserve")
            });
            if in_reserve
                || invasion.is_some_and(|i| same_name(i, text(&home["fleet"])))
                || state.skipped(now, "nshape", &want)
            {
                continue;
            }
            order = Some((
                "hoi4_fleet_reserve",
                json!({"task_force": want}),
                want.clone(),
                format!("{want} to the reserve fleet"),
            ));
            break;
        }
    }
    // the tool answered that no task force leaves the reserve fleet on this backend: the cause is
    // the route, not the task force, so no other reserve task force is tried either (g115a, 28 Nov
    // 2026: five moves out of the reserve, each refused reserve_fleet)
    let reserve_route_shut = state.skipped(now, "nres", RESERVE_ROUTE_SHUT);
    if order.is_none() && cfg["reserve_stays"] != json!(true) && !reserve_route_shut {
        order = reserve_out(state, cfg, fleets, invasion, now);
    }
    if order.is_none() {
        if let Some((fleet, members, what)) = fragment_merge(state, cfg, fleets, invasion, now) {
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_fleet_merge",
                json!({"fleet": fleet, "task_forces": members}),
                "ns",
            )?;
            // one tidy a week per fleet; a backend that cannot post it rests the fleet a month
            let days = if !ok && code(&why) == "in_process_unavailable" {
                30
            } else {
                7
            };
            state.skip(now, "ntidy", &fleet, days * DAY);
            if !ok {
                note(state, "navy_shape", format!("{what}: {why}"));
            }
            return Ok(Some(format!("navy shape: {what}: {ok} {why}")));
        }
    }
    let Some((tool, args, key, what)) = order else {
        return Ok(None);
    };
    let (ok, why) = state.act(tools, lease, tool, args, "ns")?;
    // a refused order waits a week; a merge or a move out of the reserve is not repeated within
    // the week either (task forces in other ports stay apart and would be merged again every
    // tick; a moved task force shows in its new fleet on the next read)
    if !ok || tool == "hoi4_fleet_merge" || what.contains("out of the reserve fleet") {
        state.skip(now, "nshape", &key, 7 * DAY);
    }
    if !ok && code(&why) == "nothing_to_change" {
        note(state, "navy_shape", format!("{what}: nothing to change"));
    }
    if !ok && code(&why) == "reserve_fleet" && what.contains("out of the reserve fleet") {
        // the whole class rests as a given-up order rests (the ledger's own span)
        let rest = super::ledger_rest(false, super::GIVE_UP_AFTER, 0, false).0;
        state.skip(now, "nres", RESERVE_ROUTE_SHUT, rest);
        note(
            state,
            "navy_shape",
            "reserve fleet: its task forces cannot be moved on this backend (reserve_fleet); new ships \
             stay there (tried again after the ledger's given-up rest)"
                .to_string(),
        );
    }
    Ok(Some(format!("navy shape: {what}: {ok} {why}")))
}

/// builder 235 (A5): one tidying merge, or None: in one fleet, task forces on hold in the same port
/// and of the same role (submarines or surface ships, by `ships_by_type`) are put together when
/// the smaller ones are fragments: one ship (it cannot screen or be screened), or under half the
/// largest. The largest with room is the receiver; fragments join smallest first while the result
/// stays within the fleet's `task_force_max` (so the split rule never undoes it). A task force the
/// plan names (fleets[].task_forces, a mission's task_force, `reserve`, the escort's) is never a
/// fragment; the reserve fleet, the running invasion's fleet and repairing task forces are left
/// alone. `navy.tidy: false` keeps fragments. film179: 13 one-ship task forces ("German Reich
/// Reserve fleet 1..13") sat in port from 1936 to 1940 next to their fleets' main task forces;
/// pure but for the skip check.
fn fragment_merge(
    state: &State,
    cfg: &Value,
    fleets: &[Value],
    invasion: Option<&str>,
    now: GameHour,
) -> Option<(String, Vec<String>, String)> {
    if cfg["tidy"] == json!(false) {
        return None;
    }
    let reserve = reserve_fleet(fleets);
    let mut named: Vec<String> = strings(cfg, "reserve");
    for f in list(cfg, "fleets") {
        named.extend(strings(f, "task_forces"));
        for m in list(f, "missions") {
            if let Some(t) = m["task_force"].as_str() {
                named.push(t.to_string());
            }
        }
    }
    if let Some(t) = cfg["convoy_escort"]["task_force"].as_str() {
        named.push(t.to_string());
    }
    let is_named = |n: &str| named.iter().any(|x| same_name(x, n));
    for row in fleets {
        let fleet = text(&row["fleet"]).trim().to_string();
        if fleet.is_empty()
            || reserve.is_some_and(|r| same_name(r, &fleet))
            || invasion.is_some_and(|i| same_name(i, &fleet))
            || state.skipped(now, "ntidy", &fleet)
        {
            continue;
        }
        let cap = list(cfg, "fleets")
            .iter()
            .find(|f| same_name(text(&f["fleet"]), &fleet))
            .and_then(|f| f["task_force_max"].as_u64())
            .filter(|m| *m >= 1)
            .unwrap_or(u64::MAX);
        // (province, submarines?) -> [(name, ships)]
        let mut groups: BTreeMap<(i64, bool), Vec<(String, u64)>> = BTreeMap::new();
        for tf in list(row, "task_forces") {
            let name = text(&tf["task_force"]).to_string();
            let Some(province) = tf["location"]["province"].as_i64() else {
                continue;
            };
            let (subs, all) = subs_of(tf);
            if name.is_empty()
                || all == 0
                || tf["mission"]["name"].as_str() != Some("hold")
                || tf["location"]["kind"] == json!("sea")
                || state.done.contains_key(&format!("nrep:{name}"))
            {
                continue;
            }
            groups
                .entry((province, subs * 2 >= all))
                .or_default()
                .push((name, all));
        }
        for ((_, subs), mut group) in groups {
            if group.len() < 2 {
                continue;
            }
            group.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            let Some(ri) = group.iter().position(|(_, n)| *n < cap) else {
                continue;
            };
            let (receiver, mut total) = group[ri].clone();
            let mut fragments: Vec<(String, u64)> = group
                .iter()
                .enumerate()
                .filter(|(i, (n, ships))| {
                    *i != ri && !is_named(n) && (*ships == 1 || ships * 2 < total)
                })
                .map(|(_, g)| g.clone())
                .collect();
            fragments.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
            let mut members = vec![receiver.clone()];
            for (n, ships) in fragments {
                if total + ships > cap {
                    break;
                }
                total += ships;
                members.push(n);
            }
            if members.len() < 2 {
                continue;
            }
            let what = format!(
                "{fleet}: {} fragment task force(s) into {receiver} ({total} {} in port)",
                members.len() - 1,
                if subs { "submarines" } else { "ships" }
            );
            return Some((fleet, members, what));
        }
    }
    None
}

/// Skip key: the fleet tool refused a move out of the reserve fleet for its route (reserve_fleet).
const RESERVE_ROUTE_SHUT: &str = "route_shut";

/// Submarines in a task force's `ships_by_type` (the unit type names the hull: "submarine").
fn subs_of(tf: &Value) -> (u64, u64) {
    tf["ships_by_type"].as_object().map_or((0, 0), |m| {
        m.iter().fold((0, 0), |(subs, all), (kind, n)| {
            let n = n.as_u64().unwrap_or(0);
            (
                subs + if kind.contains("submarine") { n } else { 0 },
                all + n,
            )
        })
    })
}

/// A task force of the reserve fleet the plan does not keep there (`navy.reserve`) goes to a
/// fleet with an admiral by its role: submarines to the fleet that holds the most submarines (the
/// raiders), surface ships to the one with the most surface ships. A reserve fleet takes no
/// admiral and no mission, and new ships land in it (t1939n, 27 Nov 2026: 23 ships idle there,
/// the admiral_assignable alert open 259 days on it). `navy.reserve_stays: true` keeps them; pure
/// but for the skip check.
fn reserve_out(
    state: &State,
    cfg: &Value,
    fleets: &[Value],
    invasion: Option<&str>,
    now: GameHour,
) -> Option<(&'static str, Value, String, String)> {
    let reserve = reserve_fleet(fleets)?;
    let kept = strings(cfg, "reserve");
    let led: Vec<&Value> = fleets
        .iter()
        .filter(|f| {
            let name = text(&f["fleet"]);
            !same_name(name, reserve)
                && !invasion.is_some_and(|i| same_name(i, name))
                && f["admiral"].as_str().is_some_and(|a| !a.trim().is_empty())
        })
        .collect();
    let share = |f: &Value, subs: bool| -> u64 {
        list(f, "task_forces")
            .iter()
            .map(|t| {
                let (s, all) = subs_of(t);
                if subs {
                    s
                } else {
                    all - s
                }
            })
            .sum()
    };
    let row = fleets
        .iter()
        .find(|f| same_name(text(&f["fleet"]), reserve))?;
    for tf in list(row, "task_forces") {
        let name = text(&tf["task_force"]).to_string();
        if name.is_empty()
            || kept.iter().any(|k| same_name(k, &name))
            || state.done.contains_key(&format!("nrep:{name}"))
            || state.skipped(now, "nshape", &name)
        {
            continue;
        }
        let (subs, all) = subs_of(tf);
        let raider = all > 0 && subs * 2 >= all;
        let to = led
            .iter()
            .max_by_key(|f| share(f, raider))
            .map(|f| text(&f["fleet"]).trim().to_string())?;
        return Some((
            "hoi4_fleet_assign",
            json!({"task_force": name, "to_fleet": to}),
            name.clone(),
            format!(
                "{name} ({all} ships{}) out of the reserve fleet into {to}",
                if raider { ", submarines" } else { "" }
            ),
        ));
    }
    None
}

fn navy_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    // the plan's navy block is a prior, never a precondition: without it the fleets get the
    // defaults (repair, a mission for an idle task force where a war is); "posture": "none" is
    // the plan's way to keep the navy still
    let empty = json!({});
    let cfg = if plan["navy"].is_object() { &plan["navy"] } else { &empty };
    if cfg["posture"] == json!("none") {
        note(state, "navy", "posture none: no naval orders");
        return Ok(None);
    }
    if state.skipped(now, "mnavy", "x") {
        return Ok(None);
    }
    let Ok(read) = tools.call("hoi4_fleets", &json!({})) else {
        state.skip(now, "mnavy", "x", 3 * DAY);
        note(state, "navy", "hoi4_fleets unreadable");
        return Ok(None);
    };
    let fleets = list(&read, "fleets");
    let repair_below = fraction(&cfg["repair_below"], 0.5);
    let repair_until = fraction(&cfg["repair_until"], 0.9).max(repair_below);
    let (_, invasion_fleet) = invasion_claims(state, plan);
    let invasion_tfs = invasion_task_forces(state, plan);
    // 1. damaged task forces to port (every fleet)
    for tf in fleets.iter().flat_map(|f| list(f, "task_forces")) {
        let name = text(&tf["task_force"]).to_string();
        let (Some(share), Some(mission)) = (strength(tf), tf["mission"]["name"].as_str()) else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let repairing = format!("nrep:{name}");
        if state.done.contains_key(&repairing) {
            if share >= repair_until {
                state.done.remove(&repairing);
            }
            continue;
        }
        if share >= repair_below || mission == "reserve" {
            continue;
        }
        if mission == "hold" {
            state.done.insert(repairing, now);
            continue;
        }
        if state.skipped(now, "navtf", &name) {
            continue;
        }
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_fleet_mission",
            json!({"task_force": name, "mission": "hold"}),
            "nh",
        )?;
        if ok {
            state.done.insert(repairing, now);
        } else {
            state.skip(now, "navtf", &name, 3 * DAY);
        }
        return Ok(Some(format!(
            "navy: {name} at {:.0}% strength to port (hold): {ok} {why}",
            share * 100.0
        )));
    }
    // THE PLAN'S FLEET ROWS GO BEFORE THE HOUSEKEEPING (LW-DENNOR 1940.03, f5fd782b: the
    // navy's three turns in 57 game days went to shape and admiral orders, one a turn, and the
    // Weser route rows never sailed): a mission row that holds (a war declared) sends its
    // regions and mission first (pass one); the shape and the admirals follow once the fleets
    // are on plan, and only then the idle-training default row (pass two): a default is
    // housekeeping too, it never jumps ahead of the shape.
    // 3. regions, then the planned mission per task force
    let mut on_plan = 0;
    let mut missing: Vec<String> = Vec::new();
    // the fuel ratio, read once per step and only when a task force would train
    let mut fuel: Option<Option<f64>> = None;
    for idle_pass in [false, true] {
        if idle_pass {
            // 1b, 2, 2b: shape and admirals
            if let Some(line) =
                navy_housekeeping(state, tools, plan, fleets, &invasion_fleet, lease, now)?
            {
                return Ok(Some(line));
            }
            on_plan = 0;
            missing.clear();
        }
        for fp in fleet_plans(cfg) {
            let Some(row) = fleets
                .iter()
                .find(|f| same_name(&fp.fleet, text(&f["fleet"])))
            else {
                missing.push(fp.fleet.clone());
                continue;
            };
            let fleet = text(&row["fleet"]).to_string();
            if invasion_fleet
                .as_deref()
                .is_some_and(|f| same_name(f, &fleet))
            {
                continue;
            }
            let assigned: Vec<(String, String)> = list(row, "assigned_regions")
                .iter()
                .map(|r| (text(&r["key"]).to_string(), text(&r["name"]).to_string()))
                .collect();
            let home = row["home_port"]["state_id"].as_i64();
            for tf in list(row, "task_forces") {
                let tname = text(&tf["task_force"]).to_string();
                if tname.is_empty()
                    || state.done.contains_key(&format!("nrep:{tname}"))
                    || state.skipped(now, "navtf", &tname)
                    || invasion_tfs.contains(&tname)
                {
                    continue;
                }
                let Some(current) = tf["mission"]["name"].as_str() else {
                    continue;
                };
                if current == "reserve" {
                    continue;
                }
                let mut holding: Vec<(GameHour, usize)> = Vec::new();
                for (i, (key, m)) in fp.missions.iter().enumerate() {
                    if m["task_force"]
                        .as_str()
                        .is_some_and(|t| !same_name(t, &tname))
                    {
                        continue;
                    }
                    let since = format!("nwhen:{fleet}|{key}");
                    if when_holds(state, tools, &m["when"], now) == Truth::True {
                        holding.push((*state.done.entry(since).or_insert(now), i));
                    } else {
                        state.done.remove(&since);
                    }
                }
                // pass one: only the plan's own rows; the idle-training default waits for pass two
                if !idle_pass {
                    holding.retain(|(_, j)| fp.missions[*j].0 != IDLE_TRAINING);
                }
                let Some(i) = newest_holding(&holding) else { continue };
                let (key, m) = fp.missions[i].clone();
                let Some(mission) = m["mission"].as_str().filter(|s| !s.trim().is_empty()) else {
                    continue;
                };
                // the entry's sea regions first
                let mut waiting = false;
                for spec in list(&m, "regions") {
                    let Some((region, sid)) = region_spec(spec) else {
                        continue;
                    };
                    let rkey = format!("{fleet}|{region}");
                    if assigned
                        .iter()
                        .any(|(k, n)| same_name(n, &region) || same_name(k, &region))
                        || state.done.contains_key(&format!("nreg:{rkey}"))
                    {
                        continue;
                    }
                    if state.skipped(now, "nreg", &rkey) {
                        waiting = true;
                        continue;
                    }
                    let Some(sid) = sid.or(m["state_id"].as_i64()).or(fp.state_id).or(home) else {
                        note(
                            state,
                            "navy",
                            format!("{fleet}: no coastal state for region {region}"),
                        );
                        waiting = true;
                        continue;
                    };
                    let (ok, why) = state.act(
                        tools,
                        lease,
                        "hoi4_fleet_region",
                        json!({"fleet": fleet, "region": region, "state_id": sid}),
                        "nr",
                    )?;
                    if ok || code(&why) == "already_assigned" {
                        state.done.insert(format!("nreg:{rkey}"), now);
                    } else if code(&why) == "region_not_found" {
                        // The sea does not move: the same name from the same state is not searched
                        // for again this year (each search holds the input for most of a minute).
                        state.skip(now, "nreg", &rkey, 365 * DAY);
                        wake(
                            state,
                            plan,
                            now,
                            json!(31),
                            &format!("sea_region:{rkey}"),
                            format!(
                                "fleet {fleet}: sea region {region} was not found from state {sid}"
                            ),
                            json!({"fleet": fleet, "region": region, "state_id": sid, "refusal": why}),
                        );
                    } else {
                        state.skip(now, "nreg", &rkey, 7 * DAY);
                    }
                    return Ok(Some(format!(
                        "navy: {fleet} region {region} (from state {sid}): {ok} {why}"
                    )));
                }
                if waiting {
                    continue;
                }
                // T160-3: below the plan's fuel reserve in a quiet period (no operation executing) a
                // task force burns no fuel on its mission: it goes on hold (one order) and takes its
                // mission again once the stock is back above the reserve or an operation executes;
                // an entry with `fuel_exempt` (a convoy escort the plan needs) keeps sailing
                if m["fuel_exempt"] != json!(true) && !plan["manage"]["fuel_reserve"].is_null() {
                    let ratio = *fuel.get_or_insert_with(|| {
                        tools
                            .call("hoi4_resources", &json!({}))
                            .ok()
                            .and_then(|r| r["fuel"]["ratio"].as_f64())
                    });
                    if let Some(held) = super::plan_manage::fuel_reserve_hold(state, plan, ratio) {
                        note(state, "navy_wait", format!("navy waits: {held}"));
                        if current == "hold" || state.skipped(now, "navres", &tname) {
                            continue;
                        }
                        state.skip(now, "navres", &tname, 7 * DAY);
                        let (ok, why) = state.act(
                            tools,
                            lease,
                            "hoi4_fleet_mission",
                            json!({"task_force": tname, "mission": "hold"}),
                            "nm",
                        )?;
                        if ok || code(&why) == "nothing_to_change" {
                            let prefix = format!("nmis:{tname}:");
                            state.done.retain(|k, _| !k.starts_with(&prefix));
                        }
                        return Ok(Some(format!(
                            "navy: {tname} ({fleet}) {current} -> hold: {held}: {ok} {why}"
                        )));
                    }
                }
                if mission == "training" {
                    // g141a (29 Nov 2026): six training task forces burned the fuel 0.80 -> 0.23 in
                    // 183 peace days (zero by September) while the air training was held. Ships
                    // train only while the stock stays above the plan's training floor; below it a
                    // training task force is put on hold (one order) and none starts training until
                    // the ratio is back at the resume level.
                    let ratio = *fuel.get_or_insert_with(|| {
                        tools
                            .call("hoi4_resources", &json!({}))
                            .ok()
                            .and_then(|r| r["fuel"]["ratio"].as_f64())
                    });
                    let (floor, resume) = fleet_training_fuel(plan);
                    let training = current == "training";
                    if let Some(r) = ratio.filter(|r| *r < if training { floor } else { resume }) {
                        state.skip(now, "navtf", &tname, 7 * DAY);
                        let wait = format!(
                            "fleet training waits for fuel: {r:.2} of capacity, below the {} \
                             {:.2} (manage.fleet_training_fuel{}); {tname} ({fleet}) {}; checked \
                             again in 7 days",
                            if training {
                                "training floor"
                            } else {
                                "resume level"
                            },
                            if training { floor } else { resume },
                            if training {
                                ""
                            } else {
                                " / fleet_training_resume"
                            },
                            if training {
                                "goes on hold"
                            } else {
                                "is not sent to train"
                            }
                        );
                        note(state, "navy_wait", wait);
                        if !training {
                            continue;
                        }
                        let (ok, why) = state.act(
                            tools,
                            lease,
                            "hoi4_fleet_mission",
                            json!({"task_force": tname, "mission": "hold"}),
                            "nm",
                        )?;
                        if ok || code(&why) == "nothing_to_change" {
                            let prefix = format!("nmis:{tname}:");
                            state.done.retain(|k, _| !k.starts_with(&prefix));
                        }
                        return Ok(Some(format!(
                            "navy: {tname} ({fleet}) training -> hold, fuel {r:.2} below the \
                             training floor {floor:.2}: {ok} {why}"
                        )));
                    }
                }
                if current == mission {
                    on_plan += 1;
                    continue;
                }
                let once = format!("nmis:{tname}:{key}");
                if current != "hold" && state.done.contains_key(&once) {
                    continue;
                }
                if returning_for_repair(tf, current) {
                    // The game's own repair-and-return (fleet repair priority, NNavy
                    // REPAIR_AND_RETURN_PRIO_*) took a damaged task force off its mission: it sails
                    // home on hold and takes no order until repaired (pp5, 17 Nov 2026: a U-boat
                    // flotilla hit by training accidents went hold at sea at 91% and the training
                    // order "did not change"; in port at 100% it trains again).
                    state.skip(now, "navtf", &tname, 3 * DAY);
                    note(
                        state,
                        "navy_wait",
                        format!(
                            "{tname} ({fleet}): held for repairs (hold, strength {}%); its mission is \
                             given once it is back at full strength",
                            tf["strength_percent"]
                                .as_f64()
                                .map_or("?".into(), |v| format!("{v:.0}"))
                        ),
                    );
                    continue;
                }
                if mission == "training" {
                    // Exercises raise crews to the training maximum and no further; the game drops
                    // the order of a task force whose every ship holds it (pr3b: 20 orders "did not
                    // change"). Such a task force is left on its current mission with the reason.
                    let (trained, crews) = training_crews(tools, &fleet, &tname);
                    if trained == Some(true) {
                        state.skip(now, "navtf", &tname, 60 * DAY);
                        note(
                            state,
                            "navy_wait",
                            format!(
                                "{tname} ({fleet}): no exercise, every crew is at the training \
                                 maximum ({crews}); checked again in 60 days"
                            ),
                        );
                        continue;
                    }
                }
                let (ok, why) = state.act(
                    tools,
                    lease,
                    "hoi4_fleet_mission",
                    json!({"task_force": tname, "mission": mission}),
                    "nm",
                )?;
                if ok || code(&why) == "nothing_to_change" {
                    let prefix = format!("nmis:{tname}:");
                    state.done.retain(|k, _| !k.starts_with(&prefix));
                    state.done.insert(once, now);
                } else if mission == "training" && code(&why) == "input_readback_failed" {
                    // The game takes the exercise order and drops it at once when the task force
                    // has nothing to train (pr3b, 17 Nov 2026: 20 orders "did not change", each
                    // between short Verified spells). Two causes are known: crews at the training
                    // maximum (checked before ordering) and the game's repair-and-return after
                    // training accidents (pp5). Crews at the maximum rest 60 days; anything else
                    // (ships repairing in port) is tried again in a week. The reason, with the
                    // crews' experience and strength, goes to the notes and the wake.
                    let (trained, crews) = training_crews(tools, &fleet, &tname);
                    let days = if trained == Some(true) { 60 } else { 7 };
                    state.skip(now, "navtf", &tname, days * DAY);
                    let why_text = format!(
                        "task force {tname} ({fleet}): the game drops the exercise order at once \
                         ({}); {crews}; next try in {days} days",
                        if trained == Some(true) {
                            "crews at the exercise maximum"
                        } else {
                            "ships damaged by training accidents under repair, or crews at the maximum"
                        }
                    );
                    note(state, "navy", why_text.clone());
                    wake(
                        state,
                        plan,
                        now,
                        json!(31),
                        &format!("fleet_training:{tname}"),
                        why_text,
                        json!({"fleet": fleet, "task_force": tname, "mission": mission,
                               "refusal": why, "crews": crews}),
                    );
                } else if code(&why) == "invalid_gui" {
                    // g141a (29 Nov 2026): the fleet panel's list did not match the task force
                    // (a sixth row) and the same order was refused four times: the panel does not
                    // change in a few days, so the task force rests a month and the plan is told.
                    state.skip(now, "navtf", &tname, 30 * DAY);
                    wake(
                        state,
                        plan,
                        now,
                        json!(31),
                        &format!("fleet_mission:{tname}"),
                        format!(
                            "task force {tname} ({fleet}) cannot take {mission}: {why}; next try in \
                             30 days"
                        ),
                        json!({"fleet": fleet, "task_force": tname, "mission": mission, "refusal": why}),
                    );
                } else {
                    state.skip(now, "navtf", &tname, 3 * DAY);
                    if matches!(code(&why), "no_assigned_region" | "mission_unavailable") {
                        wake(
                            state,
                            plan,
                            now,
                            json!(31),
                            &format!("fleet_mission:{tname}"),
                            format!("task force {tname} ({fleet}) cannot take {mission}: {why}"),
                            json!({"fleet": fleet, "task_force": tname, "mission": mission, "refusal": why}),
                        );
                    }
                }
                return Ok(Some(format!(
                    "navy: {tname} ({fleet}) {current} -> {mission}: {ok} {why}"
                )));
            }
        }
    }
    // 4. a task force no planned mission covers (engineer 102, 28 Nov 2026: task forces of fleets
    // the plan does not name sat on hold through the war)
    if let Some(line) = composition_mission(
        state,
        tools,
        cfg,
        fleets,
        invasion_fleet.as_deref(),
        lease,
        now,
    )? {
        return Ok(Some(line));
    }
    state.skip(now, "mnavy", "x", 3 * DAY);
    let mut line = format!("{on_plan} task force(s) on their planned mission");
    if !missing.is_empty() {
        line.push_str(&format!("; fleets not found: {}", missing.join(", ")));
    }
    note(state, "navy", line);
    Ok(None)
}

/// Steps 1b, 2 and 2b of navy_step: the task-force shape and the admirals, once the plan's due
/// fleet rows have had the turn.
fn navy_housekeeping(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    fleets: &[Value],
    invasion_fleet: &Option<String>,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let empty = json!({});
    let cfg = if plan["navy"].is_object() { &plan["navy"] } else { &empty };
    // 1b. task-force shape: assign, merge, split, reserve
    if let Some(line) = fleet_shape(
        state,
        tools,
        cfg,
        fleets,
        invasion_fleet.as_deref(),
        lease,
        now,
    )? {
        return Ok(Some(line));
    }
    // 2. admirals, once per fleet, never moved from another fleet
    for (fleet, admiral) in admiral_plans(cfg) {
        let Some(row) = fleets.iter().find(|f| same_name(&fleet, text(&f["fleet"]))) else {
            continue;
        };
        let name = text(&row["fleet"]).to_string();
        let key = format!("nadm:{name}");
        if state.done.contains_key(&key) || state.skipped(now, "nadm", &name) {
            continue;
        }
        if row["admiral"]
            .as_str()
            .is_some_and(|a| !a.trim().is_empty())
        {
            state.done.insert(key, now);
            continue;
        }
        if let Some(other) = fleets.iter().find(|f| {
            text(&f["fleet"]) != name
                && f["admiral"]
                    .as_str()
                    .is_some_and(|a| same_name(a, &admiral))
        }) {
            let other = text(&other["fleet"]).to_string();
            state.skip(now, "nadm", &name, 30 * DAY);
            wake(
                state,
                plan,
                now,
                json!(31),
                &format!("admiral:{name}"),
                format!("fleet {name}: the planned admiral {admiral} leads {other}; he is not moved (no reassignment churn)"),
                json!({"fleet": name, "admiral": admiral, "leads": other}),
            );
            continue;
        }
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_fleet_admiral",
            json!({"fleet": name, "admiral": admiral}),
            "na",
        )?;
        if ok || code(&why) == "nothing_to_change" {
            state.done.insert(key, now);
        } else if code(&why) == "unknown_commander" {
            state.skip(now, "nadm", &name, 30 * DAY);
            wake(
                state,
                plan,
                now,
                json!(31),
                &format!("admiral:{name}"),
                format!("fleet {name}: no admiral {admiral} is offered"),
                json!({"fleet": name, "admiral": admiral, "refusal": why}),
            );
        } else {
            state.skip(now, "nadm", &name, 7 * DAY);
        }
        return Ok(Some(format!(
            "navy: admiral {admiral} -> {name}: {ok} {why}"
        )));
    }
    // 2b. a fleet with no admiral that the plan does not name (the shape step founds fleets:
    // pr3b, 17 Nov 2026, "German Reich Flotta 1" kept the admiral_assignable alert open): the
    // most skilled admiral its commander list offers who leads no fleet and is planned for none,
    // once (no reassignment churn).
    let planned = admiral_plans(cfg);
    // The reserve fleet has no admiral slot: the tool refuses it every time (g17a, 17 Nov 2026:
    // "German Reich Flotta 1", reserve_fleet x8 until the ledger gave up).
    let reserve = reserve_fleet(fleets);
    let mut none_offered: Vec<String> = Vec::new();
    for row in fleets {
        let name = text(&row["fleet"]).to_string();
        if name.trim().is_empty()
            || reserve.is_some_and(|r| same_name(r, &name))
            || row["admiral"]
                .as_str()
                .is_some_and(|a| !a.trim().is_empty())
            || planned.iter().any(|(f, _)| same_name(f, &name))
            || invasion_fleet
                .as_deref()
                .is_some_and(|f| same_name(f, &name))
        {
            continue;
        }
        let key = format!("nadmfree:{name}");
        if state.done.contains_key(&key) || state.skipped(now, "nadmfree", &name) {
            continue;
        }
        state.skip(now, "nadmfree", &name, 30 * DAY);
        let busy: Vec<String> = fleets
            .iter()
            .filter_map(|f| f["admiral"].as_str())
            .map(String::from)
            .chain(planned.iter().map(|(_, a)| a.clone()))
            .collect();
        let Ok(offered) = tools.call(
            "hoi4_fleet_admiral",
            &json!({"fleet": name, "list": true,
                    "request_id": format!("plan-nal-{}-{}", name.len(), now), "lease_token": lease}),
        ) else {
            continue;
        };
        let best = list(&offered, "admirals")
            .iter()
            .filter(|a| !text(&a["name"]).is_empty())
            .filter(|a| !busy.iter().any(|b| same_name(b, text(&a["name"]))))
            .max_by(|a, b| {
                a["skill"]
                    .as_f64()
                    .unwrap_or(0.0)
                    .total_cmp(&b["skill"].as_f64().unwrap_or(0.0))
            })
            .map(|a| text(&a["name"]).to_string());
        let Some(admiral) = best else {
            none_offered.push(name);
            continue;
        };
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_fleet_admiral",
            json!({"fleet": name, "admiral": admiral}),
            "na",
        )?;
        if ok || code(&why) == "nothing_to_change" {
            state.done.insert(key, now);
        } else if code(&why) == "reserve_fleet" {
            // read as a real fleet but the game calls it the reserve: never again
            state.done.insert(key, now);
        }
        return Ok(Some(format!(
            "navy: free admiral {admiral} -> {name} (the plan names none): {ok} {why}"
        )));
    }
    // the admiral_assignable alert's reason (plan_manage.rs alerts): each fleet's admiral, or
    // why it has none
    let admirals: Vec<String> = fleets
        .iter()
        .filter(|row| !text(&row["fleet"]).trim().is_empty())
        .map(|row| {
            let name = text(&row["fleet"]);
            match row["admiral"].as_str().filter(|a| !a.trim().is_empty()) {
                Some(a) => format!("{name}: {a}"),
                None if reserve.is_some_and(|r| same_name(r, name)) => {
                    format!("{name}: the reserve fleet, no admiral slot")
                }
                None if invasion_fleet
                    .as_deref()
                    .is_some_and(|f| same_name(f, name)) =>
                {
                    format!("{name}: the invasion fleet, its admiral comes with the invasion")
                }
                None if none_offered.iter().any(|f| f.as_str() == name) => {
                    format!("{name}: no admiral offered who leads no fleet and is planned for none")
                }
                None => format!(
                    "{name}: none yet (the planned or best free admiral is tried again within \
                     30 days)"
                ),
            }
        })
        .collect();
    if !admirals.is_empty() {
        // Every fleet that can take an admiral has one: say so, the alert then rests on the
        // reserve fleet or on admirals with no fleet (g17b, 17 Nov 2026: open 724 days with
        // every fleet listed as led).
        let all_led = fleets.iter().all(|row| {
            let name = text(&row["fleet"]);
            name.trim().is_empty()
                || row["admiral"]
                    .as_str()
                    .is_some_and(|a| !a.trim().is_empty())
                || reserve.is_some_and(|r| same_name(r, name))
        });
        let mut line = admirals.join("; ");
        if all_led {
            // The game's alert is the naval headquarters' own (alert_headquarter_admiral: "Assign
            // an admiral to increase effectiveness of Task Forces operating within the range of
            // Naval Headquarters"): a headquarters building takes admirals of its own (up to the
            // define MAX_ADMIRAL_HEADQUARTER_ASSIGNMENTS), and a led fleet never closes it
            // (g92a, 27 Nov 2026: open 150.8 days). The game's command is found (engineer 102,
            // 28 Nov: CAssignAdmiralToNavyHeadquarter, module op navyhq.admiral, its family off
            // until it passes live); the headquarters read it needs (the country's headquarters
            // items and the admirals they hold) is not built, and no mouse path is known, so the
            // lane names the gap.
            line.push_str(
                "; every fleet that takes an admiral has one: the alert is a naval headquarters \
                 without an admiral (the game's alert_headquarter_admiral), which no tool fills \
                 yet (gap navy.hq_admiral: the game's command navyhq.admiral is found and off \
                 until passed live; the headquarters read is missing); leave it open, it is a \
                 tool gap, not a lane choice",
            );
        }
        note(state, "admiral_assignable", line);
    }
    Ok(None)
}

/// The crews of one task force as hoi4_fleets {fleet, ships:true} reads them: ship count, the
/// lowest and highest experience and the strength, for the reason a training order is dropped.
/// A task force the game is sending home or holding for repairs: on hold below full strength,
/// at sea (sailing home) or in port (repairing). g17a (17 Nov 2026): a training school on hold
/// in port at 94% (weakest ship 89%) dropped the exercise order twice; orders wait for 100%.
/// The mission a task force's composition calls for: submarines raid convoys (a submarine's range
/// covers distant seas from few ports, and a raider that is not hunting is wasted), capital ships
/// and heavy cruisers form a strike force, screens alone patrol. The hull names are the game's
/// unit types as `ships_by_type` reads them, matched by part so modded hulls of the same kind fit.
/// The mission entry a task force flies among those whose `when` holds: `(since, index)`, the
/// game hour its `when` began to hold (as the lane saw it) and its place in the plan. The newest
/// situation wins (a Denmark/Norway war bed: a standing "at war with Britain" convoy raiding row
/// came before the Norway route's patrol in the plan, so first-match would never sail the route);
/// the plan's order breaks a tie; pure.
fn newest_holding(holding: &[(GameHour, usize)]) -> Option<usize> {
    holding
        .iter()
        .max_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)))
        .map(|&(_, i)| i)
}

fn mission_by_composition(tf: &Value) -> Option<&'static str> {
    let (subs, all) = subs_of(tf);
    if all == 0 {
        return None;
    }
    if subs * 2 >= all {
        return Some("convoy_raiding");
    }
    let heavy = tf["ships_by_type"].as_object().is_some_and(|m| {
        m.iter().any(|(kind, n)| {
            n.as_u64().unwrap_or(0) > 0
                && ["battleship", "battle_cruiser", "carrier", "heavy_cruiser"]
                    .iter()
                    .any(|h| kind.contains(h))
        })
    });
    Some(if heavy { "strike_force" } else { "patrol" })
}

/// Step 4 of the navy: at war, a task force on hold at full strength that no planned mission
/// covers gets the mission its composition calls for, in the sea regions its fleet holds. A fleet
/// with no region is named (the plan must give it one) rather than sent somewhere guessed. In
/// peace a task force waits in port (no fuel, no accidents). `navy.by_composition: false` with
/// `navy.by_composition_why` leaves them to the plan, with that reason in the notes.
fn composition_mission(
    state: &mut State,
    tools: &dyn Tools,
    cfg: &Value,
    fleets: &[Value],
    invasion: Option<&str>,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if cfg["by_composition"] == json!(false) {
        let why = text(&cfg["by_composition_why"]);
        note(
            state,
            "navy_composition",
            format!(
                "task forces with no planned mission are left by the plan: {}",
                if why.trim().is_empty() {
                    "no reason given"
                } else {
                    why.trim()
                }
            ),
        );
        return Ok(None);
    }
    // at war with anyone, as the game's war read says (an unreadable read is peace)
    let at_war = tools
        .call("hoi4_wars", &json!({}))
        .is_ok_and(|w| w["wars"]["at_war"] == json!(true));
    if !at_war {
        return Ok(None);
    }
    let reserve = reserve_fleet(fleets).map(str::to_string);
    let plans = fleet_plans(cfg);
    let mut unregioned: Vec<String> = Vec::new();
    for row in fleets {
        let fleet = text(&row["fleet"]).trim().to_string();
        if fleet.is_empty()
            || invasion.is_some_and(|i| same_name(i, &fleet))
            || reserve.as_deref().is_some_and(|r| same_name(r, &fleet))
        {
            continue;
        }
        let planned = plans.iter().find(|fp| same_name(&fp.fleet, &fleet));
        let has_region = !list(row, "assigned_regions").is_empty();
        for tf in list(row, "task_forces") {
            let tname = text(&tf["task_force"]).to_string();
            if tname.is_empty()
                || tf["mission"]["name"].as_str() != Some("hold")
                || returning_for_repair(tf, "hold")
                || state.done.contains_key(&format!("nrep:{tname}"))
                || state
                    .done
                    .contains_key(&format!("nmis:{tname}:composition"))
                || state.skipped(now, "navtf", &tname)
            {
                continue;
            }
            // a planned mission that names this task force or every task force: the plan's
            // step 3 owns it (its when may simply not hold yet)
            if planned.is_some_and(|fp| {
                fp.missions.iter().any(|(_, m)| {
                    m["task_force"]
                        .as_str()
                        .is_none_or(|t| same_name(t, &tname))
                })
            }) {
                continue;
            }
            let Some(mission) = mission_by_composition(tf) else {
                continue;
            };
            if !has_region {
                unregioned.push(format!("{tname} ({fleet}, {mission})"));
                continue;
            }
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_fleet_mission",
                json!({"task_force": tname, "mission": mission}),
                "nm",
            )?;
            if ok || code(&why) == "nothing_to_change" {
                state.done.insert(format!("nmis:{tname}:composition"), now);
            } else {
                state.skip(now, "navtf", &tname, 3 * DAY);
            }
            return Ok(Some(format!(
                "navy: {tname} ({fleet}) hold -> {mission} by its composition (no planned \
                 mission): {ok} {why}"
            )));
        }
    }
    if !unregioned.is_empty() {
        note(
            state,
            "navy_composition",
            format!(
                "at war on hold, no planned mission and no sea region in the fleet (the plan's \
                 navy.fleets[].missions[].regions names one): {}",
                unregioned.join(", ")
            ),
        );
    }
    Ok(None)
}

/// The fuel ratio below which training task forces go on hold, and the ratio at which they
/// train again: `manage.fleet_training_fuel` (else the air training floor
/// `manage.air_training_fuel`, one training floor for both; the schema default 0.5), and
/// `manage.fleet_training_resume` (else the floor). The plan computes them from the stock its
/// first war days need.
fn fleet_training_fuel(plan: &Value) -> (f64, f64) {
    let m = &plan["manage"];
    let floor = as_fraction(&m["fleet_training_fuel"])
        .or_else(|| as_fraction(&m["air_training_fuel"]))
        .unwrap_or(0.5);
    let resume = fraction(&m["fleet_training_resume"], floor).max(floor);
    (floor, resume)
}

fn returning_for_repair(tf: &Value, current: &str) -> bool {
    current == "hold" && tf["strength_percent"].as_f64().is_some_and(|s| s < 99.5)
}

/// Whether every ship is at the training maximum (hoi4_fleets training_max_experience, from the
/// game's defines), with the summary.
fn training_crews(tools: &dyn Tools, fleet: &str, task_force: &str) -> (Option<bool>, String) {
    let Ok(read) = tools.call("hoi4_fleets", &json!({"fleet": fleet, "ships": true})) else {
        return (None, "crews unreadable".into());
    };
    let Some(tf) = list(&read, "fleets")
        .iter()
        .flat_map(|f| list(f, "task_forces"))
        .find(|t| same_name(text(&t["task_force"]), task_force))
    else {
        return (None, "task force not in the read".into());
    };
    let ships = list(tf, "ships");
    // experience_points run 0..100 (pp5, 17 Nov 2026: crews on exercise rose 0 -> 12 in two
    // months, start crews read 20 and 30); experience_factor did not move and is not the level.
    let factor: Vec<f64> = ships
        .iter()
        .filter_map(|s| s["experience_points"].as_f64())
        .map(|p| p / 100.0)
        .collect();
    let lo_hi = |v: &[f64]| {
        let lo = v.iter().copied().fold(f64::INFINITY, f64::min);
        let hi = v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        if v.is_empty() {
            "?".to_string()
        } else {
            format!("{lo:.3}-{hi:.3}")
        }
    };
    let weakest = ships
        .iter()
        .filter_map(|s| {
            Some(s["strength"].as_f64()? / s["max_strength"].as_f64().filter(|m| *m > 0.0)?)
        })
        .fold(None, |a: Option<f64>, v| Some(a.map_or(v, |a| a.min(v))));
    let max = read["training_max_experience"].as_f64();
    let trained = max
        .filter(|_| !factor.is_empty() && factor.len() == ships.len())
        .map(|m| factor.iter().all(|f| *f >= m - 1e-6));
    (
        trained,
        format!(
            "{} ships, experience {} (training maximum {}), strength {}% (weakest ship {})",
            ships.len(),
            lo_hi(&factor),
            max.map_or("?".into(), |m| format!("{m}")),
            tf["strength_percent"]
                .as_f64()
                .map_or("?".into(), |v| format!("{v:.0}")),
            weakest.map_or("?".into(), |w| format!("{:.0}%", w * 100.0))
        ),
    )
}

// ---------------------------------------------------------------------------------------------
// hold_targets (lesson L01): an army holds the supply corridor behind the advance.

/// Candidate states read per call to learn the states of a corridor's provinces.
const HOLD_SCAN: usize = 8;

/// A running hold: its id, its army (resolved) and its plan entry.
struct Hold<'a> {
    id: String,
    army: String,
    entry: &'a Value,
}

/// Whether the army is bound to a running hold (the war step leaves it alone but for its
/// pocket fall-back).
pub(super) fn holding(state: &State, army: &str) -> bool {
    state.military.held.contains_key(army)
}

/// Whether `army` is one of the running naval invasion's armies.
pub(super) fn invading(state: &State, plan: &Value, army: &str) -> bool {
    invasion_claims(state, plan).0.contains(army)
}

/// The army is gone (merged into its formation): drop its hold and rest memory.
pub(super) fn forget_army(state: &mut State, army: &str) {
    if let Some((id, _)) = state.military.held.remove(army) {
        state.military.hold_orders.remove(&id);
    }
    state.military.cooled.remove(army);
}

/// A read through the tick's read cache (shared with the plan predicates): each tool and
/// arguments at most once per tick.
fn cached(
    state: &mut State,
    tools: &dyn Tools,
    name: &str,
    args: &Value,
    now: GameHour,
) -> Option<Value> {
    let cache = match state.pcache.take() {
        Some((hour, cache)) if hour == now => cache,
        _ => Cache::default(),
    };
    let mut ctx = Ctx::with_cache(tools, now, cache);
    let out = ctx.read(name, args).cloned();
    state.pcache = Some((now, ctx.into_cache()));
    out
}

/// Keeps the last reply of the calls made through it: `State::act` reports a receipt's status
/// only, and the hold reads the move pre-check's note in the receipt's detail.
struct Receipts<'a> {
    inner: &'a dyn Tools,
    last: RefCell<Option<Value>>,
}
impl Tools for Receipts<'_> {
    fn call(&self, name: &str, args: &Value) -> Result<Value> {
        let out = self.inner.call(name, args);
        *self.last.borrow_mut() = out.as_ref().ok().cloned();
        out
    }
}

/// The row of state `id` in a hoi4_states read.
fn state_row(read: &Value, id: i64) -> Option<&Value> {
    list(read, "states")
        .iter()
        .find(|r| r["state_id"].as_i64() == Some(id))
}

/// Whether `State::act` refused an order because the failure ledger holds it.
fn ledger_stopped(why: &str) -> bool {
    why.starts_with("skipped:") && !why.starts_with("skipped: held:")
}

/// Game hours before a hold move that is under way (or already there) is checked again.
const HOLD_RECHECK: GameHour = 10 * DAY;

/// A verified hoi4_army_move receipt detail says the army is heading for or standing in the
/// target: the pre-check sent nothing, every division heads there, or the divisions wait in
/// their port for a sea transfer (which shows no heading until it sails).
fn move_under_way(detail: &Value) -> bool {
    let note = text(&detail["note"]);
    let divisions = detail["divisions"].as_u64().unwrap_or(0);
    let heading = detail["divisions_heading"].as_u64().unwrap_or(0);
    note.contains("nothing was sent")
        || note.contains("own port")
        // (divisions moving elsewhere are not this order's move: the tool no longer confirms it,
        // and no caller counts it as under way; R-q19)
        || detail["sea_transfer_unverified"] == json!(true)
        // some divisions head there: the others already stand there or follow
        || (divisions > 0 && heading > 0)
}

/// The guard post army_layout gives the army playing a guard role (guard_states_in_order[0]).
fn layout_guard_post(state: &State, plan: &Value, army: &str) -> Option<i32> {
    list(plan, "army_layout")
        .iter()
        .filter(|e| text(&e["role"]) == "guard")
        .find(|e| {
            state
                .layout
                .get(text(&e["name_hint"]))
                .is_some_and(|a| a == army)
        })
        .and_then(|e| {
            list(e, "guard_states_in_order")
                .first()
                .and_then(Value::as_i64)
        })
        .map(|p| p as i32)
}

/// Bind the army to its hold: `war_guard` names its post's state (else what it named), so the
/// war step neither drives it nor draws it to a retake nor sends its guard order. The first
/// bind keeps the guard post the army had and clears what the war step drove it for.
fn bind(state: &mut State, plan: &Value, id: &str, army: &str, post_state: Option<i64>) {
    if !state.military.held.contains_key(army) {
        let guard = state
            .war_guard
            .get(army)
            .copied()
            .or_else(|| layout_guard_post(state, plan, army));
        state
            .military
            .held
            .insert(army.to_string(), (id.to_string(), guard));
        state.war_assign.remove(army);
        state.war_stage.remove(army);
        state.war_move.remove(army);
        state.war_since.remove(army);
        state.war_rest.remove(army);
        state.war_repeat.remove(army);
        state.war_province.remove(army);
    }
    let post = post_state
        .map(|s| s as i32)
        .or_else(|| state.war_guard.get(army).copied())
        .or_else(|| state.military.held.get(army).and_then(|(_, g)| *g))
        .unwrap_or(0);
    state.war_guard.insert(army.to_string(), post);
}

/// The hold is over for the army: bound to the guard post it had again with its guard stage
/// reset (the war step sends it back there and draws its front), else back to the war step.
fn unbind(state: &mut State, plan: &Value, army: &str, why: &str) {
    let Some((id, guard)) = state.military.held.remove(army) else {
        return;
    };
    state.military.hold_orders.remove(&id);
    state.war_stage.remove(&format!("guard:{army}"));
    let back = match guard.or_else(|| layout_guard_post(state, plan, army)) {
        Some(post) => {
            state.war_guard.insert(army.to_string(), post);
            format!("back to its guard post, state {post}")
        }
        None => {
            state.war_guard.remove(army);
            "back to the war step".to_string()
        }
    };
    note(
        state,
        &format!("hold:{id}"),
        format!("{army} released ({why}): {back}"),
    );
}

/// hold_targets: start and end the holds, bind every running hold's army (an army that left
/// its hold is released), and send at most one order (a move the pre-check settles without
/// input does not count: the next hold is looked at).
pub(super) fn hold_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let entries = list(plan, "hold_targets");
    if entries.is_empty() && state.military.held.is_empty() {
        return Ok(None);
    }
    if !super::land_orders(plan) {
        return Ok(None);
    }
    let (invading, _) = invasion_claims(state, plan);
    let roles: HashSet<&str> = list(plan, "army_layout")
        .iter()
        .map(|e| text(&e["name_hint"]))
        .filter(|h| !h.is_empty())
        .collect();
    let mut running: Vec<Hold> = Vec::new();
    for (i, e) in entries.iter().enumerate() {
        // an entry without an army is the player's (a mission to watch), never acted on
        let hint = text(&e["army"]).trim();
        if hint.is_empty() {
            continue;
        }
        let id = item_id(e).unwrap_or_else(|| format!("#{i}"));
        let label = format!("hold:{id}");
        if state.done.contains_key(&format!("hold:{id}:released")) {
            continue;
        }
        if !state.done.contains_key(&format!("hold:{id}:on")) {
            match when_holds(state, tools, &e["when"], now) {
                Truth::True => {
                    state.done.insert(format!("hold:{id}:on"), now);
                }
                t => {
                    note(state, &label, format!("waits: when {}", t.label()));
                    continue;
                }
            }
        }
        let until = &e["until"];
        let set = !(until.is_null() || until.as_str().is_some_and(|s| s.trim().is_empty()));
        if set && when_holds(state, tools, until, now) == Truth::True {
            state.done.insert(format!("hold:{id}:released"), now);
            note(state, &label, "over: until holds");
            continue;
        }
        if roles.contains(hint) && state.layout.get(hint).is_none_or(|a| a.is_empty()) {
            note(
                state,
                &label,
                format!("waits for the army playing {hint} (army_layout)"),
            );
            continue;
        }
        let army = resolve(state, hint);
        if invading.contains(&army) {
            note(
                state,
                &label,
                format!("{army} is in the running naval invasion; waits"),
            );
            continue;
        }
        if let Some(other) = running.iter().find(|h| h.army == army) {
            note(
                state,
                &label,
                format!("{army} already holds {}; waits", other.id),
            );
            continue;
        }
        running.push(Hold { id, army, entry: e });
    }
    let ended: Vec<(String, String)> = state
        .military
        .held
        .iter()
        .filter(|(army, (id, _))| !running.iter().any(|h| h.id == *id && h.army == **army))
        .map(|(army, (id, _))| (army.clone(), id.clone()))
        .collect();
    for (army, id) in ended {
        let why = if state.done.contains_key(&format!("hold:{id}:released")) {
            "until holds"
        } else {
            "its hold no longer runs for it"
        };
        unbind(state, plan, &army, why);
    }
    for hold in &running {
        if let Some(line) = hold_one(state, tools, plan, lease, now, hold)? {
            return Ok(Some(line));
        }
    }
    Ok(None)
}

/// Learn the state of every listed province (false while one is unknown): the own and the
/// enemies' hoi4_states rows name their victory point provinces and the provinces others hold;
/// the rest come from reading candidate states, the entry's `state` first and then the nearest
/// to the corridor (else to the army), at most HOLD_SCAN a call. A province in none of them
/// wakes the player.
fn locate(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    hold: &Hold,
    provinces: &[i64],
    me: &str,
    now: GameHour,
) -> bool {
    let missing = |s: &State| -> Vec<i64> {
        provinces
            .iter()
            .copied()
            .filter(|p| !s.military.province_state.contains_key(p))
            .collect()
    };
    if missing(state).is_empty() {
        return true;
    }
    let label = format!("hold:{}", hold.id);
    if state.skipped(now, "holdfind", &hold.id) {
        return false;
    }
    let mut candidates: Vec<(i64, Option<(f64, f64)>)> = Vec::new();
    let mut tags = vec![me.to_string()];
    for tag in strings(&plan["war"], "enemies") {
        if !tags.contains(&tag) {
            tags.push(tag);
        }
    }
    let mut next = 0;
    while next < tags.len() && next < 8 {
        let tag = tags[next].clone();
        next += 1;
        let Some(read) = cached(state, tools, "hoi4_states", &json!({"query": tag}), now) else {
            continue;
        };
        for row in list(&read, "states") {
            let Some(sid) = row["state_id"].as_i64() else {
                continue;
            };
            for key in ["provinces_held_by_others", "victory_points", "provinces"] {
                for p in list(row, key) {
                    if let Some(pid) = p["province"].as_i64() {
                        state.military.province_state.insert(pid, sid);
                    }
                }
            }
            // the countries holding parts of these states own the rest of the corridor
            let holders = list(row, "provinces_held_by_others")
                .iter()
                .map(|p| text(&p["controller"]))
                .chain([text(&row["owner"]), text(&row["controller"])]);
            for holder in holders {
                if !holder.is_empty() && !tags.iter().any(|t| t == holder) {
                    tags.push(holder.to_string());
                }
            }
            if !candidates.iter().any(|(s, _)| *s == sid) {
                candidates.push((sid, row["x"].as_f64().zip(row["z"].as_f64())));
            }
        }
    }
    if missing(state).is_empty() {
        return true;
    }
    // nearest to the corridor's states already known, else to the army's state
    let centre = |s: i64| {
        candidates
            .iter()
            .find(|(c, _)| *c == s)
            .and_then(|(_, at)| *at)
    };
    let known: Vec<(f64, f64)> = provinces
        .iter()
        .filter_map(|p| state.military.province_state.get(p))
        .filter_map(|s| centre(*s))
        .collect();
    let reference = if known.is_empty() {
        cached(state, tools, "hoi4_armies", &json!({}), now)
            .and_then(|r| army_row(&r, &hold.army).and_then(|a| a["main_state"].as_i64()))
            .and_then(centre)
    } else {
        let n = known.len() as f64;
        Some((
            known.iter().map(|k| k.0).sum::<f64>() / n,
            known.iter().map(|k| k.1).sum::<f64>() / n,
        ))
    };
    let first = hold.entry["state"].as_i64();
    let mut order: Vec<(i64, f64)> = candidates
        .iter()
        .map(|(s, at)| {
            let d = match (reference, at) {
                _ if Some(*s) == first => -1.0,
                (Some((rx, rz)), Some((x, z))) => (x - rx).powi(2) + (z - rz).powi(2),
                _ => f64::MAX,
            };
            (*s, d)
        })
        .collect();
    if let Some(s) = first.filter(|s| !candidates.iter().any(|(c, _)| c == s)) {
        order.push((s, -1.0));
    }
    order.retain(|(s, _)| !state.military.scanned.contains(s));
    order.sort_by(|a, b| a.1.total_cmp(&b.1));
    for (sid, _) in order.iter().take(HOLD_SCAN) {
        let Some(read) = cached(
            state,
            tools,
            "hoi4_states",
            &json!({"query": sid.to_string()}),
            now,
        ) else {
            continue;
        };
        let Some(row) = state_row(&read, *sid) else {
            continue;
        };
        let found = list(row, "provinces");
        if found.is_empty() {
            continue;
        }
        for p in found {
            if let Some(pid) = p["province"].as_i64() {
                state.military.province_state.insert(pid, *sid);
            }
        }
        state.military.scanned.insert(*sid);
        if missing(state).is_empty() {
            return true;
        }
    }
    let left = missing(state);
    if order.len() > HOLD_SCAN {
        note(
            state,
            &label,
            format!("{}: finding the states of provinces {left:?}", hold.army),
        );
        return false;
    }
    // every candidate state was read: these provinces are in none of them
    state.skip(now, "holdfind", &hold.id, DAY);
    note(
        state,
        &label,
        format!(
            "{}: provinces {left:?} are in no own or enemy state; waits",
            hold.army
        ),
    );
    wake(
        state,
        plan,
        now,
        json!("L01"),
        &format!("hold_province:{}", hold.id),
        format!(
            "hold {}: provinces {left:?} are in no own or enemy state read (hoi4_states); check the ids",
            hold.id
        ),
        json!({"army": hold.army, "provinces": left}),
    );
    false
}

/// One running hold: the post from the corridor's controllers, the binding, at most one order.
fn hold_one(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
    hold: &Hold,
) -> Result<Option<String>> {
    let (id, army) = (hold.id.as_str(), hold.army.as_str());
    let label = format!("hold:{id}");
    let provinces: Vec<i64> = list(hold.entry, "provinces")
        .iter()
        .filter_map(Value::as_i64)
        .collect();
    if provinces.is_empty() {
        bind(state, plan, id, army, None);
        note(state, &label, format!("{army}: no provinces listed"));
        return Ok(None);
    }
    let me = cached(state, tools, "hoi4_overview", &json!({}), now)
        .map(|o| text(&o["player"]).to_string())
        .unwrap_or_default();
    if me.is_empty() {
        bind(state, plan, id, army, None);
        note(state, &label, "player unknown (hoi4_overview unreadable)");
        return Ok(None);
    }
    if !locate(state, tools, plan, hold, &provinces, &me, now) {
        bind(state, plan, id, army, None);
        return Ok(None);
    }
    // who holds each listed province: its state's read, every tick (a change acts at once)
    let mut mine: Vec<Option<bool>> = Vec::new();
    let mut seen = String::new();
    for p in &provinces {
        let sid = state.military.province_state.get(p).copied().unwrap_or(0);
        let read = cached(
            state,
            tools,
            "hoi4_states",
            &json!({"query": sid.to_string()}),
            now,
        );
        let holder = read
            .as_ref()
            .and_then(|r| state_row(r, sid))
            .and_then(|row| {
                list(row, "provinces")
                    .iter()
                    .find(|x| x["province"].as_i64() == Some(*p))
                    .map(|x| text(&x["controller"]).to_string())
            })
            .filter(|c| !c.is_empty());
        seen.push_str(&format!("{p}:{} ", holder.as_deref().unwrap_or("?")));
        mine.push(holder.map(|c| c == me));
    }
    let changed = state.military.hold_seen.get(id) != Some(&seen);
    state.military.hold_seen.insert(id.to_string(), seen);
    if !changed && state.skipped(now, "hold", id) {
        bind(state, plan, id, army, None);
        return Ok(None);
    }
    state.skip(now, "hold", id, DAY);
    if mine.iter().any(Option::is_none) {
        bind(state, plan, id, army, None);
        state.skip(now, "hold", id, DAY / 4);
        note(
            state,
            &label,
            format!("{army}: who holds a listed province is unknown (hoi4_states); waits"),
        );
        return Ok(None);
    }
    let mine: Vec<bool> = mine.into_iter().map(|m| m == Some(true)).collect();
    let Some(front) = mine.iter().rposition(|m| *m) else {
        bind(state, plan, id, army, None);
        note(
            state,
            &label,
            format!("{army}: no listed province is held; waits"),
        );
        wake(
            state,
            plan,
            now,
            json!("L01"),
            &format!("hold_lost:{id}"),
            format!("hold {id}: every province of the corridor is lost; {army} has no post"),
            json!({"army": army, "provinces": provinces}),
        );
        return Ok(None);
    };
    // a lost province behind the most forward held one comes first: the rearmost
    let at = mine[..front].iter().position(|m| !*m).unwrap_or(front);
    let post = provinces[at];
    let post_state = state
        .military
        .province_state
        .get(&post)
        .copied()
        .unwrap_or(0);
    bind(state, plan, id, army, Some(post_state));
    let why = if at < front {
        format!("province {post} behind the post is lost: retaken first")
    } else {
        "the most forward held province".to_string()
    };
    // the war step's pocket fall-back owns the army and voids the last order
    if state.skipped(now, "pocket", army) {
        state.military.hold_orders.remove(id);
        note(
            state,
            &label,
            format!("{army} falls back from a pocket (war step); province {post} waits"),
        );
        return Ok(None);
    }
    if let Some(o) = state
        .military
        .hold_orders
        .get(id)
        .filter(|o| o.army == army && o.post == post)
    {
        // A move on its way (or one the game took: a sea transfer waiting in port shows no
        // heading) is not sent again for HOLD_RECHECK; the shakedown of 10 Nov 2026 re-sent the
        // same verified move every game day, 20 times.
        if now - o.at < if o.under_way { HOLD_RECHECK } else { DAY } {
            let how = if o.under_way {
                "heading there or standing there"
            } else {
                "ordered"
            };
            note(
                state,
                &label,
                format!("{army} holds province {post} (state {post_state}), {why}: {how}"),
            );
            return Ok(None);
        }
    }
    let Some(roster) = cached(state, tools, "hoi4_armies", &json!({}), now) else {
        state.skip(now, "hold", id, DAY / 4);
        note(state, &label, "hoi4_armies unreadable; waits");
        return Ok(None);
    };
    let Some(row) = army_row(&roster, army).cloned() else {
        note(
            state,
            &label,
            format!("{army} not found (hoi4_armies); waits"),
        );
        return Ok(None);
    };
    if row["threat"]["encirclement_risk"] == json!(true) {
        state.military.hold_orders.remove(id);
        note(
            state,
            &label,
            format!("{army} is at risk of encirclement: no hold order (the war step's pocket fall-back owns it)"),
        );
        return Ok(None);
    }
    let claim = plan["war"]["player_claim_seconds"].as_u64().unwrap_or(300);
    if crate::autopilot::autopilot()
        .claimed(Duration::from_secs(claim))
        .iter()
        .any(|a| a == army)
    {
        note(
            state,
            &label,
            format!("{army} was ordered by the player: left alone"),
        );
        return Ok(None);
    }
    let stopped = |state: &mut State, what: &str, why: &str| {
        note(state, &label, format!("{army}: {what}: {why}"));
        wake(
            state,
            plan,
            now,
            json!("L01"),
            &label,
            format!("hold {id}: {what} for {army} failed 3 times in 10 game days; the corridor is not held"),
            json!({"army": army, "province": post, "state_id": post_state}),
        );
    };
    // an executing battle plan would take the army away again: stopped first
    if row["plan_executing"] == json!(true) {
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_army_plan",
            json!({"army": army, "execute": false}),
            "hp",
        )?;
        if ledger_stopped(&why) {
            stopped(state, "stopping the battle plan", &why);
            return Ok(None);
        }
        // the move follows in two game hours
        state.skip(now, "hold", id, if ok { 2 } else { DAY });
        note(
            state,
            &label,
            format!("{army} stops its battle plan: {ok} {why}"),
        );
        return Ok(Some(format!(
            "hold {id}: {army} stops its battle plan to hold the corridor: {ok} {why}"
        )));
    }
    let receipts = Receipts {
        inner: tools,
        last: RefCell::new(None),
    };
    let (ok, why_sent) = state.act(
        &receipts,
        lease,
        "hoi4_army_move",
        json!({"army": army, "state_id": post_state, "province_id": post}),
        "hd",
    )?;
    let line = format!(
        "hold {id}: {army} -> province {post} (state {post_state}), {why}: {ok} {why_sent}"
    );
    if !ok {
        state.military.hold_orders.remove(id);
        if ledger_stopped(&why_sent) {
            stopped(state, &format!("the move to province {post}"), &why_sent);
            return Ok(None);
        }
        note(state, &label, line.clone());
        return Ok(Some(line));
    }
    let under_way = receipts
        .last
        .borrow()
        .as_ref()
        .is_some_and(|r| move_under_way(&r["receipt"]["detail"]));
    state.military.hold_orders.insert(
        id.to_string(),
        HoldOrder {
            army: army.to_string(),
            post,
            at: now,
            under_way,
        },
    );
    let presettled = receipts
        .last
        .borrow()
        .as_ref()
        .and_then(|r| r["receipt"]["detail"]["note"].as_str().map(str::to_string))
        .is_some_and(|n| n.contains("nothing was sent"));
    if presettled {
        // the pre-check settled it without input: not an action, the next hold is looked at
        note(
            state,
            &label,
            format!("{army} holds province {post} (state {post_state}), {why}: already heading or standing there"),
        );
        return Ok(None);
    }
    note(state, &label, line.clone());
    Ok(Some(line))
}

// Test-only: other modules' tests set a military note through this (kept after the code so
// the plan-key reader, which stops at the first test item, reads every step).
#[cfg(test)]
pub(super) fn put_note(state: &mut State, key: &str, line: &str) {
    note(state, key, line);
}

#[cfg(test)]
mod tests {
    use super::super::{date_hour, tick, Tick};
    use super::*;

    #[test]
    fn a_new_wars_fleet_mission_wins_over_a_standing_one() {
        // the Denmark/Norway bed's Kriegsmarine: convoy raiding while at war with Britain (plan
        // row 5) held from the start; the Norway route's patrol (row 9) began to hold on the
        // declaration, 31 days later
        let start: GameHour = 60_796_009;
        let declared = start + 31 * DAY;
        assert_eq!(newest_holding(&[(start, 5), (start, 8), (declared, 9)]), Some(9));
        // the same hour: the plan's order
        assert_eq!(newest_holding(&[(start, 5), (start, 8)]), Some(5));
        assert_eq!(newest_holding(&[]), None);
    }
    use crate::error::Error;
    use std::cell::RefCell;

    const START: GameHour = 1_000_000;

    /// Reads answer from `replies`; actions are Verified unless `refuse` names their tool.
    struct Fake {
        calls: RefCell<Vec<(String, Value)>>,
        replies: RefCell<HashMap<String, Value>>,
        refuse: RefCell<HashMap<String, &'static str>>,
    }
    impl Tools for Fake {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            self.calls
                .borrow_mut()
                .push((name.to_string(), args.clone()));
            if args.get("request_id").is_some() && args.get("list").is_none() {
                if let Some(code) = self.refuse.borrow().get(name) {
                    return Err(Error::new(code, "refused by the fake"));
                }
                // a placed invasion order is in the army's plan (hoi4_armies counts it)
                if name == "hoi4_naval_invasion" {
                    if let Some(roster) = self.replies.borrow_mut().get_mut("hoi4_armies") {
                        if let Some(rows) = roster["armies"].as_array_mut() {
                            for row in rows.iter_mut().filter(|r| r["army"] == args["army"]) {
                                let n = row["battle_plan_orders"].as_i64().unwrap_or(0);
                                row["battle_plan_orders"] = json!(n + 1);
                            }
                        }
                    }
                }
                return Ok(json!({"receipt": {"status": "Verified"}}));
            }
            Ok(self
                .replies
                .borrow()
                .get(name)
                .cloned()
                .unwrap_or_else(|| json!({})))
        }
    }
    fn fake(replies: Vec<(&str, Value)>) -> Fake {
        Fake {
            calls: RefCell::new(Vec::new()),
            replies: RefCell::new(
                replies
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), v))
                    .collect(),
            ),
            refuse: RefCell::new(HashMap::new()),
        }
    }
    impl Fake {
        fn reply(&self, tool: &str, value: Value) {
            self.replies.borrow_mut().insert(tool.to_string(), value);
        }
        fn refusing(&self, tool: &str, code: &'static str) {
            self.refuse.borrow_mut().insert(tool.to_string(), code);
        }
        fn allow(&self) {
            self.refuse.borrow_mut().clear();
        }
    }
    fn actions(f: &Fake) -> Vec<(String, Value)> {
        f.calls
            .borrow()
            .iter()
            .filter(|(_, a)| a.get("request_id").is_some())
            .cloned()
            .collect()
    }
    fn restarted(state: &State, now: GameHour) -> State {
        let memory = state.memory(now);
        let mut fresh = State::default();
        fresh.restore(&memory, now);
        fresh
    }

    fn roster(armies: &[(&str, Option<&str>, bool)], groups: &[(&str, Option<&str>)]) -> Value {
        json!({
            "armies": armies.iter().map(|(a, g, exec)| json!({"army": a, "army_group": g,
                "commander": null, "plan_executing": exec, "battle_plan_orders": 3,
                "division_count": 8, "main_state": 2})).collect::<Vec<_>>(),
            "army_groups": groups.iter().map(|(g, m)| json!({"army_group": g, "field_marshal": m}))
                .collect::<Vec<_>>()})
    }

    // --- W2-1 army groups -------------------------------------------------------------------

    /// P2-o36 (11 Dec 2026): two role names bound to one army after a merge sent
    /// ["Armee Mitte", "Armee Mitte", "Army 2"] and the game refused it twice: each army once.
    #[test]
    fn an_army_group_lists_each_army_once_when_two_names_mean_one_army() {
        let tools = fake(vec![(
            "hoi4_armies",
            roster(
                &[("Armee Mitte", None, false), ("Army 2", None, false)],
                &[],
            ),
        )]);
        let plan = json!({"army_group": [{"id": "north", "name": "Heeresgruppe Nord",
            "armies": ["Armee Mitte", "Armee Pommern", "Army 2"], "when": "date:1936.1.1"}]});
        let t0 = date_hour("1936.1.1").unwrap();
        let mut state = State::default();
        state
            .layout
            .insert("Armee Pommern".into(), "Armee Mitte".into());
        let _ = army_group_step(clocked(&mut state, t0), &tools, &plan, "l", t0).unwrap();
        let sent = actions(&tools);
        let create = sent
            .iter()
            .find(|(n, _)| n == "hoi4_army_group_create")
            .expect("the group is made");
        assert_eq!(create.1["armies"], json!(["Armee Mitte", "Army 2"]));
        // one army left under two names: no group
        let tools = fake(vec![(
            "hoi4_armies",
            roster(&[("Armee Mitte", None, false)], &[]),
        )]);
        let plan = json!({"army_group": [{"id": "north", "name": "Heeresgruppe Nord",
            "armies": ["Armee Mitte", "Armee Pommern"], "when": "date:1936.1.1"}]});
        let mut state = State::default();
        state
            .layout
            .insert("Armee Pommern".into(), "Armee Mitte".into());
        let _ = army_group_step(clocked(&mut state, t0), &tools, &plan, "l", t0).unwrap();
        assert!(!actions(&tools)
            .iter()
            .any(|(n, _)| n == "hoi4_army_group_create"));
    }

    #[test]
    fn an_army_group_is_made_once_its_armies_exist_and_gets_its_marshal_once() {
        let tools = fake(vec![(
            "hoi4_armies",
            roster(&[("1. Armee", None, false)], &[]),
        )]);
        let plan = json!({"army_group": [{"id": "south", "name": "Heeresgruppe Süd",
            "armies": ["strike_north", "2. Armee"], "marshal": ["Rundstedt", "Bock"],
            "when": "date:1936.1.1"}]});
        let t0 = date_hour("1936.1.1").unwrap();
        let mut state = State::default();
        state
            .layout
            .insert("strike_north".into(), "1. Armee".into());
        // before its date: waits
        assert_eq!(
            army_group_step(clocked(&mut state, t0 - DAY), &tools, &plan, "l", t0 - DAY).unwrap(),
            None
        );
        assert!(state.military.notes["army_group"].contains("when false"));
        // the second army does not exist yet: waits, nothing sent
        assert_eq!(
            army_group_step(clocked(&mut state, t0), &tools, &plan, "l", t0).unwrap(),
            None
        );
        assert!(state.military.notes["army_group"].contains("waiting for 2. Armee"));
        tools.reply(
            "hoi4_armies",
            roster(&[("1. Armee", None, false), ("2. Armee", None, false)], &[]),
        );
        // checked once a game day
        assert_eq!(
            army_group_step(clocked(&mut state, t0 + 12), &tools, &plan, "l", t0 + 12).unwrap(),
            None
        );
        let out =
            army_group_step(clocked(&mut state, t0 + DAY), &tools, &plan, "l", t0 + DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("army group Heeresgruppe Süd from 1. Armee, 2. Armee: true Verified")
        );
        let sent = actions(&tools);
        assert_eq!(sent[0].0, "hoi4_army_group_create");
        assert_eq!(sent[0].1["armies"], json!(["1. Armee", "2. Armee"]));
        // grouped: the first marshal is refused (leads another army), the next one is tried
        tools.reply(
            "hoi4_armies",
            roster(
                &[
                    ("1. Armee", Some("HG 1"), false),
                    ("2. Armee", Some("HG 1"), false),
                ],
                &[("HG 1", None)],
            ),
        );
        tools.refusing("hoi4_army_commander", "commander_unavailable");
        let out =
            army_group_step(clocked(&mut state, t0 + DAY), &tools, &plan, "l", t0 + DAY).unwrap();
        assert!(out
            .unwrap()
            .contains("Rundstedt: false commander_unavailable"));
        assert!(
            actions(&tools)[1].1.get("reassign").is_none(),
            "never reassign"
        );
        tools.allow();
        let out =
            army_group_step(clocked(&mut state, t0 + DAY), &tools, &plan, "l", t0 + DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("army group Heeresgruppe Süd (HG 1) field marshal Bock: true Verified")
        );
        assert_eq!(actions(&tools)[2].1["army"], "HG 1");
        // never repeats, also after a restart through plan_state.json
        let later = t0 + 3 * DAY;
        assert_eq!(
            army_group_step(clocked(&mut state, later), &tools, &plan, "l", later).unwrap(),
            None
        );
        let mut fresh = restarted(&state, later);
        assert!(fresh.done.contains_key("agrp:south") && fresh.done.contains_key("agfm:south"));
        assert_eq!(
            army_group_step(&mut fresh, &tools, &plan, "l", later).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 3);
    }

    #[test]
    fn p10a_the_group_an_operation_formed_for_this_entry_is_its_own_and_never_woken_about() {
        // p10a (5 Dec 2026): op_france formed Army Group 1 for ag_west from the two armies
        // present; ag_west read it as another group, woke the player and skipped 7 days, weekly
        let tools = fake(vec![(
            "hoi4_armies",
            roster(
                &[
                    ("Armee West Süd", Some("Army Group 1"), false),
                    ("Army 1", Some("Army Group 1"), false),
                    ("Army 2", None, false),
                ],
                &[("Army Group 1", None)],
            ),
        )]);
        let plan = json!({"army_group": [{"id": "ag_west", "name": "Heeresgruppe A",
            "armies": ["Armee West Süd", "Armee Garnison West", "Armee Weißrussland", "Armee Rhein"],
            "marshal": ["Rundstedt"], "when": "date:1936.1.1"}],
            "operations": [{"id": "op_france", "group": "ag_west"}]});
        let t0 = date_hour("1939.9.28").unwrap();
        let mut state = State::default();
        state
            .layout
            .insert("Armee Garnison West".into(), "Army 1".into());
        state
            .layout
            .insert("Armee Weißrussland".into(), "Army 2".into());
        state.done.insert("op:op_france:prep".into(), t0 - DAY);
        assert_eq!(
            army_group_step(clocked(&mut state, t0), &tools, &plan, "l", t0).unwrap(),
            None
        );
        let note = state.military.notes["army_group"].clone();
        assert!(
            note.contains(
                "formed by operation op_france as Army Group 1; it adds Army 2, Armee Rhein"
            ),
            "{note}"
        );
        assert!(actions(&tools).is_empty());
        assert!(!state.done.contains_key("agrp:ag_west"));
        // the operation added the late armies: the group is whole and gets its field marshal
        tools.reply(
            "hoi4_armies",
            roster(
                &[
                    ("Armee West Süd", Some("Army Group 1"), false),
                    ("Army 1", Some("Army Group 1"), false),
                    ("Army 2", Some("Army Group 1"), false),
                    ("Army 3", Some("Army Group 1"), false),
                ],
                &[("Army Group 1", None)],
            ),
        );
        state.layout.insert("Armee Rhein".into(), "Army 3".into());
        let later = t0 + 2 * DAY;
        let out = army_group_step(clocked(&mut state, later), &tools, &plan, "l", later).unwrap();
        assert!(state.done.contains_key("agrp:ag_west"));
        assert_eq!(
            out.as_deref(),
            Some("army group Heeresgruppe A (Army Group 1) field marshal Rundstedt: true Verified")
        );
        assert!(!actions(&tools)
            .iter()
            .any(|(n, _)| n == "hoi4_army_group_create"));
    }

    #[test]
    fn an_army_group_missing_an_army_for_a_month_forms_from_the_armies_present() {
        let present = || roster(&[("A", None, false), ("B", None, false)], &[]);
        let tools = fake(vec![("hoi4_armies", present())]);
        let plan = json!({"army_group": [{"id": "ost", "name": "Heeresgruppe Ost",
            "armies": ["A", "B", "Nord"], "marshal": ["Bock"]}]});
        let t0 = date_hour("1936.1.1").unwrap();
        let mut state = State::default();
        for day in [0, 10, 29] {
            assert_eq!(
                army_group_step(
                    clocked(&mut state, t0 + day * DAY),
                    &tools,
                    &plan,
                    "l",
                    t0 + day * DAY
                )
                .unwrap(),
                None
            );
        }
        assert!(state.military.notes["army_group"].contains("waiting for Nord"));
        assert!(actions(&tools).is_empty());
        let out = army_group_step(
            clocked(&mut state, t0 + 31 * DAY),
            &tools,
            &plan,
            "l",
            t0 + 31 * DAY,
        )
        .unwrap();
        assert_eq!(
            out.as_deref(),
            Some("army group Heeresgruppe Ost from A, B: true Verified")
        );
        assert_eq!(actions(&tools)[0].1["armies"], json!(["A", "B"]));
        // the two armies share a group: its field marshal is given although Nord is missing
        tools.reply(
            "hoi4_armies",
            roster(
                &[("A", Some("HG 1"), false), ("B", Some("HG 1"), false)],
                &[("HG 1", None)],
            ),
        );
        let out = army_group_step(
            clocked(&mut state, t0 + 32 * DAY),
            &tools,
            &plan,
            "l",
            t0 + 32 * DAY,
        )
        .unwrap();
        assert_eq!(
            out.as_deref(),
            Some("army group Heeresgruppe Ost (HG 1) field marshal Bock: true Verified")
        );
        // Nord formed later stays outside: nothing more is sent
        tools.reply(
            "hoi4_armies",
            roster(
                &[
                    ("A", Some("HG 1"), false),
                    ("B", Some("HG 1"), false),
                    ("Nord", None, false),
                ],
                &[("HG 1", Some("Bock"))],
            ),
        );
        assert_eq!(
            army_group_step(
                clocked(&mut state, t0 + 40 * DAY),
                &tools,
                &plan,
                "l",
                t0 + 40 * DAY
            )
            .unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 2);
    }

    #[test]
    fn an_army_group_never_regroups_or_reassigns_a_commander() {
        // one army already belongs to another group: never regrouped, the player is woken
        let tools = fake(vec![(
            "hoi4_armies",
            roster(
                &[("A", Some("Other"), false), ("B", None, false)],
                &[("Other", Some("X"))],
            ),
        )]);
        let plan =
            json!({"army_group": [{"id": "g", "armies": ["A", "B"], "marshal": "Manstein"}]});
        let mut state = State::default();
        assert_eq!(
            army_group_step(clocked(&mut state, START), &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(actions(&tools).is_empty());
        let alarms = take_alarms(&mut state);
        assert_eq!(alarms[0]["reason"], "army_group:g");
        // the group exists with a field marshal already: done, never reassigned
        tools.reply(
            "hoi4_armies",
            roster(
                &[("A", Some("HG"), false), ("B", Some("HG"), false)],
                &[("HG", Some("Bock"))],
            ),
        );
        assert_eq!(
            army_group_step(
                clocked(&mut state, START + 8 * DAY),
                &tools,
                &plan,
                "l",
                START + 8 * DAY
            )
            .unwrap(),
            None
        );
        assert!(actions(&tools).is_empty());
        assert!(state.done.contains_key("agrp:g") && state.done.contains_key("agfm:g"));
        assert!(state.military.notes["army_group"].contains("led by Bock (never reassigned)"));
    }

    #[test]
    fn an_army_group_marshal_short_of_command_power_waits_and_the_ledger_holds() {
        let tools = fake(vec![(
            "hoi4_armies",
            roster(
                &[("A", Some("HG"), false), ("B", Some("HG"), false)],
                &[("HG", None)],
            ),
        )]);
        let plan = json!({"army_group": [{"id": "g", "armies": ["A", "B"], "marshal": "Rommel"}]});
        let mut state = State {
            clock: START,
            ..Default::default()
        };
        tools.refusing("hoi4_army_commander", "insufficient_command_power");
        assert!(
            army_group_step(clocked(&mut state, START), &tools, &plan, "l", START)
                .unwrap()
                .is_some()
        );
        // waits 7 game days for command power
        for day in 1..7 {
            assert_eq!(
                army_group_step(
                    clocked(&mut state, START + day * DAY),
                    &tools,
                    &plan,
                    "l",
                    START + day * DAY
                )
                .unwrap(),
                None
            );
        }
        assert_eq!(actions(&tools).len(), 1);
        // a generic refusal 3 times in 10 days: the ledger stops sending it
        tools.refusing("hoi4_army_commander", "input_readback_failed");
        let mut sent = 1;
        for hour in [7 * DAY, 9 * DAY + 1, 11 * DAY + 2, 13 * DAY + 3] {
            state.clock = START + hour;
            army_group_step(
                clocked(&mut state, START + hour),
                &tools,
                &plan,
                "l",
                START + hour,
            )
            .unwrap();
            sent = actions(&tools).len();
        }
        assert_eq!(
            sent, 3,
            "the order failed 3 times since it last worked (the command power refusal counts): not sent again"
        );
    }

    #[test]
    fn the_tick_reaches_the_military_step() {
        let tools = fake(vec![(
            "hoi4_armies",
            roster(&[("A", None, false), ("B", None, false)], &[]),
        )]);
        let plan = json!({"army_group": [{"id": "g", "armies": ["A", "B"]}]});
        let mut state = State::default();
        let out = tick(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out,
            Tick::Acted("army group g from A, B: true Verified".into())
        );
    }

    // --- W2-4 navy -------------------------------------------------------------------------

    fn fleets(tfs: &[(&str, &str, f64)], regions: &[&str], admiral: Option<&str>) -> Value {
        json!({"fleets": [
            {"fleet": "Squadra 1", "admiral": admiral, "home_port": {"state_id": 2},
             "assigned_regions": regions.iter().map(|r| json!({"key": r, "name": r})).collect::<Vec<_>>(),
             "task_forces": tfs.iter().map(|(t, m, s)| json!({"task_force": t, "strength_percent": s,
                "mission": {"name": m}})).collect::<Vec<_>>()},
            {"fleet": "Squadra 2", "admiral": "Cavagnari", "home_port": {"state_id": 9},
             "assigned_regions": [], "task_forces": []}]})
    }

    #[test]
    fn the_navy_shapes_task_forces_before_their_missions() {
        let read = |tfs: &[(&str, &str, u64)], other: &[(&str, &str, u64)]| {
            let rows = |v: &[(&str, &str, u64)]| {
                v.iter()
                    .map(|(t, m, n)| {
                        json!({"task_force": t, "ship_count": n,
                        "strength_percent": 100.0, "mission": {"name": m}})
                    })
                    .collect::<Vec<_>>()
            };
            json!({"fleets": [
                {"fleet": "Squadra 1", "admiral": "A", "home_port": {"state_id": 2},
                 "assigned_regions": [], "task_forces": rows(tfs)},
                {"fleet": "Squadra 2", "admiral": "B", "home_port": {"state_id": 9},
                 "assigned_regions": [], "task_forces": rows(other)}]})
        };
        let tools = fake(vec![(
            "hoi4_fleets",
            read(
                &[("Screens", "hold", 20)],
                &[("Cruisers", "hold", 4), ("Old BB", "hold", 2)],
            ),
        )]);
        let plan = json!({"navy": {"posture": "coastal", "reserve": ["Old BB"],
            "fleets": [{"fleet": "Squadra 1", "task_forces": ["Cruisers"], "task_force_max": 12},
                       {"fleet": "Squadra 2", "merge": true}]}});
        let mut state = State::default();
        // 1. the planned task force joins its fleet
        let out = navy_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("navy shape: Cruisers from Squadra 2 into Squadra 1: true Verified")
        );
        // 2. 20 ships above task_force_max 12: split in half
        tools.reply(
            "hoi4_fleets",
            read(
                &[("Screens", "hold", 20), ("Cruisers", "hold", 4)],
                &[("Old BB", "hold", 2), ("Sub", "hold", 3)],
            ),
        );
        let out = navy_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("navy shape: Screens (Squadra 1): 20 ships above task_force_max 12, split in half: true Verified")
        );
        // 3. Squadra 2 is merged into one task force, once a week at most
        tools.reply(
            "hoi4_fleets",
            read(
                &[
                    ("Screens", "hold", 10),
                    ("Screens 2", "hold", 10),
                    ("Cruisers", "hold", 4),
                ],
                &[("Old BB", "hold", 2), ("Sub", "hold", 3)],
            ),
        );
        let out = navy_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("navy shape: Squadra 2: 2 task forces into one: true Verified")
        );
        // 4. the planned reserve; the merge waits its week (the other port's task force stays)
        let out = navy_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("navy shape: Old BB to the reserve fleet: true Verified")
        );
        let sent: Vec<String> = actions(&tools).iter().map(|(n, _)| n.clone()).collect();
        assert_eq!(
            sent,
            [
                "hoi4_fleet_assign",
                "hoi4_fleet_split",
                "hoi4_fleet_merge",
                "hoi4_fleet_reserve"
            ]
        );
        // in the reserve fleet: nothing more to shape, the missions step runs
        tools.reply(
            "hoi4_fleets",
            read(
                &[
                    ("Screens", "hold", 10),
                    ("Screens 2", "hold", 10),
                    ("Cruisers", "hold", 4),
                ],
                &[("Old BB", "reserve", 2), ("Sub", "hold", 3)],
            ),
        );
        let out = navy_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(out, None);
    }

    /// REVIEW-WAR-LANE M3 (holds): the invasion put every fleet's surface task forces on patrol
    /// over its route, and the navy step gave a task force whose plan mission it had before
    /// that mission again over the patrol on its next turn; the regions it added stayed. A small
    /// naval game: the escort fleet's task force is on convoy escort (its plan mission). While
    /// the landing runs it patrols in the game through four navy turns; once it is ashore the
    /// escort mission is back and the route region is out of the escort fleet's area again.
    #[test]
    fn wl_m3_the_invasion_keeps_its_patrol_and_gives_back_what_it_took() {
        struct SeaGame {
            missions: RefCell<HashMap<String, String>>,
            regions: RefCell<HashMap<String, Vec<String>>>,
        }
        impl Tools for SeaGame {
            fn call(&self, name: &str, args: &Value) -> Result<Value> {
                let fleet = |f: &str, home: i64, tf: &str| {
                    json!({"fleet": f, "admiral": "A", "home_port": {"state_id": home},
                        "assigned_regions": self.regions.borrow().get(f).cloned().unwrap_or_default()
                            .iter().map(|r| json!({"key": r, "name": r})).collect::<Vec<_>>(),
                        "task_forces": [{"task_force": tf, "ship_count": 4,
                            "strength_percent": 100.0, "ships_by_type": {"destroyer": 4},
                            "mission": {"name": self.missions.borrow()[tf]}}]})
                };
                Ok(match name {
                    "hoi4_fleets" => json!({"fleets": [fleet("Escort Fleet", 9, "Escorts"),
                        fleet("Invasion Fleet", 5, "Cover")]}),
                    "hoi4_fleet_mission" => {
                        self.missions.borrow_mut().insert(
                            text(&args["task_force"]).to_string(),
                            text(&args["mission"]).to_string(),
                        );
                        json!({"receipt": {"status": "Verified"}})
                    }
                    "hoi4_fleet_region" => {
                        let mut r = self.regions.borrow_mut();
                        let list = r.entry(text(&args["fleet"]).to_string()).or_default();
                        let region = text(&args["region"]).to_string();
                        if args["remove"] == json!(true) {
                            list.retain(|x| *x != region);
                        } else if !list.contains(&region) {
                            list.push(region);
                        }
                        json!({"receipt": {"status": "Verified"}})
                    }
                    _ => json!({"receipt": {"status": "Verified"}}),
                })
            }
        }
        let game = SeaGame {
            missions: RefCell::new(
                [("Escorts", "convoy_escort"), ("Cover", "hold")]
                    .iter()
                    .map(|(a, b)| (a.to_string(), b.to_string()))
                    .collect(),
            ),
            regions: RefCell::new(
                [("Escort Fleet".to_string(), vec!["North Sea".to_string()])]
                    .into_iter()
                    .collect(),
            ),
        };
        let plan = json!({
            "navy": {"posture": "coastal", "idle_training": false,
                "fleets": [{"fleet": "Escort Fleet",
                    "missions": [{"mission": "convoy_escort", "regions": ["North Sea"]}]}]},
            "invasions": [{"id": "i1", "fleet": "Invasion Fleet",
                "route_regions": ["Danish Belts"], "from_state": 5, "armies": []}]});
        let entry = plan["invasions"][0].clone();
        let mut state = State::default();
        state.done.insert("inv:i1:start".into(), START);
        invasion_fleet(&mut state, &game, &plan, "l", "i1", &entry, START).unwrap();
        let patrolled = game.missions.borrow()["Escorts"] == "patrol";
        let mut held = true;
        for d in 1..=4 {
            navy_step(&mut state, &game, &plan, "l", START + d * DAY).unwrap();
            held &= game.missions.borrow()["Escorts"] == "patrol";
        }
        state.done.insert("inv:i1:landed".into(), START + 5 * DAY);
        restore_invasion_fleets(&mut state, &game, &plan, "l").unwrap();
        let back = game.missions.borrow()["Escorts"].clone();
        let area = game.regions.borrow()["Escort Fleet"].clone();
        assert!(
            patrolled && held && back == "convoy_escort" && area == ["North Sea"],
            "patrolled {patrolled}; held while the landing ran {held}; after it {back}; escort \
             area {area:?}"
        );
    }

    #[test]
    fn one_ship_task_forces_join_their_fleets_main_task_force_and_idle_ones_train_where_fuel_allows(
    ) {
        // film179 1938.09: "German Reich Reserve fleet 1..13", one ship each on hold in port 241
        // beside Hochseeflotte; every task force on hold 1936-1939
        let tf = |name: &str, kind: &str, n: u64, province: i64, mission: &str| {
            json!({"task_force": name, "ship_count": n, "ships_by_type": {kind: n},
                   "location": {"province": province, "kind": "land_or_port"},
                   "strength_percent": 100.0, "mission": {"name": mission}})
        };
        let read = |tfs: Vec<Value>, regions: &[&str]| {
            json!({"fleets": [{"fleet": "Kriegsmarine", "admiral": "Erich Raeder",
                "home_port": {"state_id": 56},
                "assigned_regions": regions.iter().map(|r| json!({"key": r, "name": r})).collect::<Vec<_>>(),
                "task_forces": tfs}]})
        };
        let tools = fake(vec![
            (
                "hoi4_fleets",
                read(
                    vec![
                        tf("Hochseeflotte", "destroyer", 12, 241, "hold"),
                        tf("Ostseeflotte", "light_cruiser", 10, 6332, "hold"),
                        tf("German Reich Reserve fleet 6", "destroyer", 1, 241, "hold"),
                        tf(
                            "German Reich Reserve fleet 7",
                            "light_cruiser",
                            1,
                            241,
                            "hold",
                        ),
                        tf("U 1", "submarine", 1, 241, "hold"),
                    ],
                    &[],
                ),
            ),
            ("hoi4_resources", json!({"fuel": {"ratio": 0.9}})),
            ("hoi4_wars", json!({"wars": {"at_war": false}})),
        ]);
        let plan = json!({"manage": {"air_training_fuel": 0.8},
            "navy": {"posture": "coastal", "fleets": [{"fleet": "Kriegsmarine",
            "missions": [{"mission": "strike_force", "regions": [{"region": "Eastern North Sea", "state_id": 56}],
                          "when": "false"}]}]}});
        let mut state = State::default();
        let out = navy_step(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(
            out.contains(
                "Kriegsmarine: 2 fragment task force(s) into Hochseeflotte (14 ships in port)"
            ),
            "{out}"
        );
        let merge = actions(&tools).pop().unwrap();
        assert_eq!(merge.0, "hoi4_fleet_merge");
        assert_eq!(
            merge.1["task_forces"],
            json!([
                "Hochseeflotte",
                "German Reich Reserve fleet 6",
                "German Reich Reserve fleet 7"
            ])
        );
        // merged; the lone submarine has no submarine task force in port to join: it stays
        tools.reply(
            "hoi4_fleets",
            read(
                vec![
                    tf("Hochseeflotte", "destroyer", 14, 241, "hold"),
                    tf("Ostseeflotte", "light_cruiser", 10, 6332, "hold"),
                    tf("U 1", "submarine", 1, 241, "hold"),
                ],
                &[],
            ),
        );
        // no planned mission holds in peace: the fleet's planned sea region, then training
        let out = navy_step(&mut state, &tools, &plan, "l", START + DAY)
            .unwrap()
            .unwrap();
        assert!(
            out.contains("region Eastern North Sea (from state 56): true"),
            "{out}"
        );
        tools.reply(
            "hoi4_fleets",
            read(
                vec![
                    tf("Hochseeflotte", "destroyer", 14, 241, "hold"),
                    tf("Ostseeflotte", "light_cruiser", 10, 6332, "hold"),
                ],
                &["Eastern North Sea"],
            ),
        );
        let out = navy_step(&mut state, &tools, &plan, "l", START + DAY)
            .unwrap()
            .unwrap();
        assert_eq!(
            out,
            "navy: Hochseeflotte (Kriegsmarine) hold -> training: true Verified"
        );
        // below the plan's training floor nothing more trains
        tools.reply("hoi4_resources", json!({"fuel": {"ratio": 0.5}}));
        let before = actions(&tools).len();
        let _ = navy_step(&mut state, &tools, &plan, "l", START + 5 * DAY).unwrap();
        assert!(actions(&tools)[before..]
            .iter()
            .all(|(_, a)| a["mission"] != json!("training")));
        // the plan keeps them in port: no training entry
        let kept = json!({"navy": {"posture": "coastal", "idle_training": false, "tidy": false,
            "fleets": [{"fleet": "Kriegsmarine", "missions": [{"mission": "strike_force",
            "regions": ["Eastern North Sea"], "when": "date:2100.1.1"}]}]}});
        assert!(fleet_plans(&kept["navy"])[0].missions.len() == 1);
    }

    #[test]
    fn a_fleet_the_plan_does_not_name_gets_the_best_free_admiral_once() {
        let tools = fake(vec![
            (
                "hoi4_fleets",
                json!({"fleets": [
                    {"fleet": "Squadra 1", "admiral": "Iachino", "task_forces": []},
                    {"fleet": "Flotta 3", "admiral": null, "task_forces": []}]}),
            ),
            (
                "hoi4_fleet_admiral",
                json!({"admirals": [{"name": "Iachino", "skill": 5},
                    {"name": "Bergamini", "skill": 3}, {"name": "Da Zara", "skill": 2}]}),
            ),
        ]);
        let plan = json!({"navy": {"fleets": [{"fleet": "Squadra 1", "admiral": "Iachino"}]}});
        let mut state = State::default();
        let mut out = Vec::new();
        for _ in 0..4 {
            if let Some(line) = navy_step(&mut state, &tools, &plan, "l", START).unwrap() {
                out.push(line);
            }
        }
        let sent: Vec<_> = actions(&tools)
            .into_iter()
            .filter(|(n, a)| n == "hoi4_fleet_admiral" && a.get("admiral").is_some())
            .collect();
        assert_eq!(sent.len(), 1, "{out:?}");
        assert_eq!(sent[0].1["fleet"], "Flotta 3");
        // the leader of another fleet is never moved: the best free one
        assert_eq!(sent[0].1["admiral"], "Bergamini");
    }

    #[test]
    fn the_reserve_fleet_gets_no_admiral_and_the_alert_reason_names_every_fleet() {
        // g17a (17 Nov 2026): Lütjens was sent to the reserve fleet eight times (reserve_fleet)
        let tools = fake(vec![
            (
                "hoi4_fleets",
                json!({"fleets": [
                    {"fleet": "Kriegsmarine", "admiral": "Raeder", "task_forces": []},
                    {"fleet": "Flotta 1", "admiral": null, "task_forces": [
                        {"task_force": "Old", "mission": {"name": "reserve"}}]}]}),
            ),
            (
                "hoi4_fleet_admiral",
                json!({"admirals": [{"name": "Lütjens", "skill": 3}]}),
            ),
        ]);
        let plan = json!({"navy": {"posture": "coastal"}});
        let mut state = State::default();
        for day in 0..3 {
            navy_step(&mut state, &tools, &plan, "l", START + day * DAY).unwrap();
        }
        assert!(!actions(&tools)
            .iter()
            .any(|(n, a)| n == "hoi4_fleet_admiral" && a.get("admiral").is_some()));
        let why = note_of(&state, "admiral_assignable").unwrap();
        assert!(
            why.starts_with("Kriegsmarine: Raeder; Flotta 1: the reserve fleet, no admiral slot; every fleet that takes an admiral has one"),
            "{why}"
        );
    }

    #[test]
    fn reserve_fleet_ships_go_to_a_led_fleet_by_role_unless_the_plan_keeps_them() {
        let fleets = json!([
            {"fleet": "Kriegsmarine", "admiral": "Raeder", "task_forces": [
                {"task_force": "Main", "mission": {"name": "strike_force"},
                 "ships_by_type": {"heavy_cruiser": 3, "destroyer": 6}}]},
            {"fleet": "U-Boote", "admiral": "Dönitz", "task_forces": [
                {"task_force": "Wolf", "mission": {"name": "convoy_raiding"},
                 "ships_by_type": {"submarine": 12}}]},
            {"fleet": "Flotta 1", "admiral": null, "task_forces": [
                {"task_force": "New subs", "mission": {"name": "reserve"},
                 "ships_by_type": {"submarine": 4}},
                {"task_force": "New screens", "mission": {"name": "reserve"},
                 "ships_by_type": {"destroyer": 2}}]}]);
        let rows = fleets.as_array().unwrap();
        let state = State::default();
        let (tool, args, _, what) = reserve_out(&state, &json!({}), rows, None, START).unwrap();
        assert_eq!(tool, "hoi4_fleet_assign");
        assert_eq!(
            args,
            json!({"task_force": "New subs", "to_fleet": "U-Boote"})
        );
        assert!(what.contains("4 ships, submarines"), "{what}");
        let keep = json!({"reserve": ["New subs"]});
        let (_, args, _, _) = reserve_out(&state, &keep, rows, None, START).unwrap();
        assert_eq!(
            args,
            json!({"task_force": "New screens", "to_fleet": "Kriegsmarine"})
        );
        // the move goes out once a week, not every tick
        let tools = fake(vec![("hoi4_fleets", json!({"fleets": fleets}))]);
        let plan = json!({"navy": {"posture": "coastal", "reserve": ["New screens"]}});
        let mut state = State::default();
        for day in 0..3 {
            navy_step(&mut state, &tools, &plan, "l", START + day * DAY).unwrap();
        }
        let moved: Vec<Value> = actions(&tools)
            .into_iter()
            .filter(|(n, _)| n == "hoi4_fleet_assign")
            .map(|(_, a)| a["task_force"].clone())
            .collect();
        assert_eq!(moved, vec![json!("New subs")]);
    }

    #[test]
    fn a_route_refusal_out_of_the_reserve_stops_every_reserve_move_not_one_task_force() {
        // g115a (28 Nov 2026): the moves out of the reserve fleet were refused reserve_fleet five
        // times, each a new task force or the same one after its week
        let fleets = json!([
            {"fleet": "U-Boote", "admiral": "Dönitz", "task_forces": [
                {"task_force": "Wolf", "mission": {"name": "convoy_raiding"},
                 "ships_by_type": {"submarine": 12}}]},
            {"fleet": "Reserve fleet 1", "admiral": null, "task_forces": [
                {"task_force": "New subs", "mission": {"name": "reserve"},
                 "ships_by_type": {"submarine": 4}},
                {"task_force": "More subs", "mission": {"name": "reserve"},
                 "ships_by_type": {"submarine": 2}}]}]);
        let tools = fake(vec![("hoi4_fleets", json!({"fleets": fleets}))]);
        tools.refusing("hoi4_fleet_assign", "reserve_fleet");
        let plan = json!({"navy": {"posture": "coastal"}});
        let mut state = State::default();
        for day in 0..30 {
            navy_step(&mut state, &tools, &plan, "l", START + day * DAY).unwrap();
        }
        let sent = actions(&tools)
            .into_iter()
            .filter(|(n, _)| n == "hoi4_fleet_assign")
            .count();
        assert_eq!(sent, 1);
        // the rest survives a restart (the skip timers are the run's memory)
        let mut again = restarted(&state, START + 30 * DAY);
        navy_step(&mut again, &tools, &plan, "l", START + 31 * DAY).unwrap();
        assert_eq!(
            actions(&tools)
                .into_iter()
                .filter(|(n, _)| n == "hoi4_fleet_assign")
                .count(),
            1
        );
    }

    #[test]
    fn the_navy_adds_regions_then_gives_idle_task_forces_their_mission() {
        let tools = fake(vec![(
            "hoi4_fleets",
            fleets(
                &[("TF 1", "hold", 100.0), ("TF 2", "training", 100.0)],
                &[],
                Some("Bergamini"),
            ),
        )]);
        let plan = json!({"navy": {"posture": "coastal", "fleets": [{"fleet": "Squadra 1",
            "admiral": "Iachino",
            "missions": [{"id": "war", "mission": "strike_force", "regions": ["Central Mediterranean"],
                          "when": "date:2000.1.1"},
                         {"id": "peace", "mission": "patrol",
                          "regions": ["Central Mediterranean", {"region": "Ionian Sea", "state_id": 5}]}]}]}});
        let mut state = State::default();
        // the fleet has an admiral: never reassigned; the regions come first
        let out = navy_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("navy: Squadra 1 region Central Mediterranean (from state 2): true Verified")
        );
        let out = navy_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("navy: Squadra 1 region Ionian Sea (from state 5): true Verified")
        );
        // the idle task force gets the planned mission, the training one once
        tools.reply(
            "hoi4_fleets",
            fleets(
                &[("TF 1", "hold", 100.0), ("TF 2", "training", 100.0)],
                &["Central Mediterranean", "Ionian Sea"],
                Some("Bergamini"),
            ),
        );
        let out = navy_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("navy: TF 1 (Squadra 1) hold -> patrol: true Verified")
        );
        tools.reply(
            "hoi4_fleets",
            fleets(
                &[("TF 1", "patrol", 100.0), ("TF 2", "training", 100.0)],
                &["Central Mediterranean", "Ionian Sea"],
                Some("Bergamini"),
            ),
        );
        let out = navy_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("navy: TF 2 (Squadra 1) training -> patrol: true Verified")
        );
        // the player puts TF 2 back on training: that stands; done -> every 3 game days
        tools.reply(
            "hoi4_fleets",
            fleets(
                &[("TF 1", "patrol", 100.0), ("TF 2", "training", 100.0)],
                &["Central Mediterranean", "Ionian Sea"],
                Some("Bergamini"),
            ),
        );
        assert_eq!(
            navy_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert_eq!(
            state.military.notes["navy"],
            "1 task force(s) on their planned mission"
        );
        // the admiral check follows once the fleet is on plan: it has one, never reassigned
        assert!(state.done.contains_key("nadm:Squadra 1"));
        assert_eq!(
            navy_step(&mut state, &tools, &plan, "l", START + DAY).unwrap(),
            None
        );
        // persisted: a restart repeats nothing
        let mut fresh = restarted(&state, START + 3 * DAY);
        assert_eq!(
            navy_step(&mut fresh, &tools, &plan, "l", START + 3 * DAY).unwrap(),
            None
        );
        let sent = actions(&tools);
        assert_eq!(sent.len(), 4);
        assert_eq!(sent[1].1["state_id"], 5);
        // posture none: nothing at all
        let none = json!({"navy": {"posture": "none", "reason": "landlocked"}});
        assert_eq!(
            navy_step(&mut fresh, &tools, &none, "l", START + 9 * DAY).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 4);
    }

    #[test]
    fn a_task_force_whose_crews_hold_the_training_maximum_is_not_sent_to_train() {
        let read = |xp: f64| {
            json!({"training_max_experience": 0.3, "fleets": [
                {"fleet": "Squadra 1", "admiral": "A", "home_port": {"state_id": 2},
                 "assigned_regions": [{"key": "Central Mediterranean", "name": "Central Mediterranean"}],
                 "task_forces": [{"task_force": "TF 1", "strength_percent": 100.0,
                    "mission": {"name": "hold"},
                    "ships": [{"experience_points": 30.0}, {"experience_points": xp}]}]}]})
        };
        let tools = fake(vec![("hoi4_fleets", read(30.0))]);
        let plan = json!({"navy": {"posture": "coastal", "fleets": [{"fleet": "Squadra 1",
            "missions": [{"id": "drill", "mission": "training",
                          "regions": ["Central Mediterranean"]}]}]}});
        let mut state = State::default();
        // every crew at Regular (30 of 100 = 0.3): no order, the reason in the notes
        assert_eq!(
            navy_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(actions(&tools).is_empty());
        assert!(
            state.military.notes["navy_wait"].contains(
                "training maximum (2 ships, experience 0.300-0.300 (training maximum 0.3)"
            ),
            "{}",
            state.military.notes["navy_wait"]
        );
        // a crew below it: the task force trains (after the 60-day rest)
        tools.reply("hoi4_fleets", read(10.0));
        let out = navy_step(&mut state, &tools, &plan, "l", START + 61 * DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("navy: TF 1 (Squadra 1) hold -> training: true Verified")
        );
    }

    #[test]
    fn fleet_training_stops_below_the_fuel_floor_and_starts_again_at_the_resume_level() {
        // g141a (29 Nov 2026): training task forces burned the fuel 0.80 -> 0.23 in 183 days
        let tools = fake(vec![("hoi4_resources", json!({"fuel": {"ratio": 0.40}}))]);
        // the game: each task force does what it was last ordered
        let mut shown = vec![
            ("TF 1", "training".to_string()),
            ("TF 2", "hold".to_string()),
        ];
        let show = |shown: &Vec<(&'static str, String)>| {
            let rows: Vec<(&str, &str, f64)> =
                shown.iter().map(|(t, m)| (*t, m.as_str(), 100.0)).collect();
            tools.reply("hoi4_fleets", fleets(&rows, &["Sea"], Some("A")));
        };
        let plan = json!({"manage": {"fleet_training_fuel": 0.5, "fleet_training_resume": 0.8},
            "navy": {"posture": "coastal", "fleets": [{"fleet": "Squadra 1",
            "missions": [{"id": "drill", "mission": "training", "regions": ["Sea"]}]}]}});
        let mut state = State::default();
        let run = |state: &mut State, days: std::ops::Range<i64>, shown: &mut Vec<_>| {
            for d in days {
                show(shown);
                navy_step(state, &tools, &plan, "l", START + d * DAY).unwrap();
                for (_, a) in actions(&tools) {
                    for (t, m) in shown.iter_mut() {
                        if a["task_force"] == json!(*t) {
                            *m = text(&a["mission"]).to_string();
                        }
                    }
                }
            }
        };
        let missions = |tools: &Fake| -> Vec<String> {
            actions(tools)
                .into_iter()
                .filter(|(n, _)| n == "hoi4_fleet_mission")
                .map(|(_, a)| format!("{} {}", text(&a["task_force"]), text(&a["mission"])))
                .collect()
        };
        // below the floor: the training task force goes on hold (one order), the other waits
        run(&mut state, 0..40, &mut shown);
        assert_eq!(missions(&tools), vec!["TF 1 hold"]);
        assert!(
            state.military.notes["navy_wait"].contains("fleet training waits for fuel"),
            "{:?}",
            state.military.notes
        );
        // above the floor but under the resume level: still nothing
        tools.reply("hoi4_resources", json!({"fuel": {"ratio": 0.6}}));
        run(&mut state, 40..80, &mut shown);
        assert_eq!(missions(&tools).len(), 1);
        // at the resume level both train again, one order each
        tools.reply("hoi4_resources", json!({"fuel": {"ratio": 0.85}}));
        run(&mut state, 80..120, &mut shown);
        let mut sent = missions(&tools);
        sent[1..].sort();
        assert_eq!(sent, vec!["TF 1 hold", "TF 1 training", "TF 2 training"]);
        // no key: the air training floor is the fleet's too
        assert_eq!(
            fleet_training_fuel(&json!({"manage": {"air_training_fuel": 0.6}})),
            (0.6, 0.6)
        );
        assert_eq!(fleet_training_fuel(&json!({})), (0.5, 0.5));
    }

    #[test]
    fn a_task_force_the_fleet_panel_cannot_show_rests_a_month_not_three_days() {
        // g141a (29 Nov 2026): 'Task force list and shown entries disagree' four times
        let tools = fake(vec![(
            "hoi4_fleets",
            fleets(&[("Reserve fleet 4", "hold", 100.0)], &["Sea"], Some("A")),
        )]);
        tools.refusing("hoi4_fleet_mission", "invalid_gui");
        let plan = json!({"navy": {"posture": "coastal", "fleets": [{"fleet": "Squadra 1",
            "missions": [{"id": "p", "mission": "patrol", "regions": ["Sea"]}]}]}});
        let mut state = State::default();
        for d in 0..29 {
            navy_step(&mut state, &tools, &plan, "l", START + d * DAY).unwrap();
        }
        assert_eq!(actions(&tools).len(), 1);
        // the rest is a month (the ledger then judges a resend)
        assert!(state.skipped(START + 29 * DAY, "navtf", "Reserve fleet 4"));
        assert!(!state.skipped(START + 31 * DAY, "navtf", "Reserve fleet 4"));
    }

    #[test]
    fn a_task_force_the_game_sends_home_for_repair_gets_no_order_until_in_port() {
        let read = |kind: &str, strength: f64| {
            json!({"fleets": [
                {"fleet": "Squadra 1", "admiral": "A", "home_port": {"state_id": 2},
                 "assigned_regions": [{"key": "Central Mediterranean", "name": "Central Mediterranean"}],
                 "task_forces": [{"task_force": "TF 1", "strength_percent": strength,
                    "location": {"kind": kind}, "mission": {"name": "hold"}}]}]})
        };
        let tools = fake(vec![("hoi4_fleets", read("sea", 91.4))]);
        let plan = json!({"navy": {"posture": "coastal", "fleets": [{"fleet": "Squadra 1",
            "missions": [{"id": "p", "mission": "patrol", "regions": ["Central Mediterranean"]}]}]}});
        let mut state = State::default();
        assert_eq!(
            navy_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(actions(&tools).is_empty());
        assert!(state.military.notes["navy_wait"].contains("held for repairs"));
        tools.reply("hoi4_fleets", read("land_or_port", 100.0));
        let out = navy_step(&mut state, &tools, &plan, "l", START + 4 * DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("navy: TF 1 (Squadra 1) hold -> patrol: true Verified")
        );
    }

    #[test]
    fn damaged_task_forces_go_to_port_and_return_to_their_mission_when_repaired() {
        let tools = fake(vec![(
            "hoi4_fleets",
            fleets(&[("TF 1", "patrol", 40.0)], &["Sea"], Some("A")),
        )]);
        let plan = json!({"navy": {"posture": "blue_water",
            "fleets": [{"fleet": "Squadra 1", "missions": [{"mission": "patrol", "regions": ["Sea"]}]}]}});
        let mut state = State::default();
        let out = navy_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("navy: TF 1 at 40% strength to port (hold): true Verified")
        );
        assert_eq!(actions(&tools)[0].1["mission"], "hold");
        // in port, still repairing at 70%: left alone
        tools.reply(
            "hoi4_fleets",
            fleets(&[("TF 1", "hold", 70.0)], &["Sea"], Some("A")),
        );
        assert_eq!(
            navy_step(&mut state, &tools, &plan, "l", START + 3 * DAY).unwrap(),
            None
        );
        // repaired to full strength: idle again, so it gets its mission back (a hold below
        // full strength is a repair, g17a)
        tools.reply(
            "hoi4_fleets",
            fleets(&[("TF 1", "hold", 100.0)], &["Sea"], Some("A")),
        );
        let out = navy_step(&mut state, &tools, &plan, "l", START + 6 * DAY).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("navy: TF 1 (Squadra 1) hold -> patrol: true Verified")
        );
        assert_eq!(actions(&tools).len(), 2);
    }

    #[test]
    fn an_admiral_is_assigned_once_and_never_moved_from_another_fleet() {
        let tools = fake(vec![("hoi4_fleets", fleets(&[], &[], None))]);
        let plan = json!({"navy": {"posture": "coastal",
            "admirals": {"Squadra 1": "Cavagnari"}}});
        let mut state = State::default();
        assert_eq!(
            navy_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(actions(&tools).is_empty(), "Cavagnari leads Squadra 2");
        assert_eq!(take_alarms(&mut state)[0]["reason"], "admiral:Squadra 1");
        let plan = json!({"navy": {"posture": "coastal", "admirals": [{"fleet": "squadra 1", "admiral": "Iachino"}]}});
        let mut state = State::default();
        let out = navy_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("navy: admiral Iachino -> Squadra 1: true Verified")
        );
        assert_eq!(
            navy_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 1);
    }

    #[test]
    fn convoy_escort_comes_before_the_fleet_missions_when_it_holds() {
        let tools = fake(vec![(
            "hoi4_fleets",
            fleets(&[("TF 1", "hold", 100.0)], &["Red Sea"], Some("A")),
        )]);
        let plan = json!({"navy": {"posture": "coastal",
            "fleets": [{"fleet": "Squadra 1", "missions": [{"mission": "patrol", "regions": ["Red Sea"]}]}],
            "convoy_escort": {"fleet": "Squadra 1", "regions": ["Red Sea"]}}});
        let mut state = State::default();
        let out = navy_step(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("navy: TF 1 (Squadra 1) hold -> convoy_escort: true Verified")
        );
    }

    // --- air to armies -----------------------------------------------------------------------

    fn air_wings(rows: &[(&str, &str, i64, Option<&str>)]) -> Value {
        json!({"wings": rows.iter().map(|(w, t, base, att)| json!({"wing": w, "aircraft_type": t,
            "air_base": {"state_id": base}, "attached_army": att})).collect::<Vec<_>>()})
    }

    /// REVIEW-WAR-LANE M5 (holds): the attach went around State::act with a request id
    /// `plan-att-<name length>-<hour>`, and no wing ever left an army that stopped attacking.
    /// A small game: Armee Nord attacks and gets both CAS wings; then it stops and PG Ost
    /// attacks. Within three game days both wings fly for PG Ost in the game, and every attach
    /// order carried the executor's own request id.
    #[test]
    fn wl_m5_the_wings_of_an_army_that_stopped_attacking_go_to_one_that_attacks() {
        struct AirGame {
            calls: RefCell<Vec<(String, Value)>>,
            attached: RefCell<HashMap<String, String>>,
            attacker: RefCell<String>,
        }
        impl Tools for AirGame {
            fn call(&self, name: &str, args: &Value) -> Result<Value> {
                self.calls
                    .borrow_mut()
                    .push((name.to_string(), args.clone()));
                let who = self.attacker.borrow().clone();
                Ok(match name {
                    "hoi4_wars" => json!({"wars": {"enemies": ["POL"]}}),
                    "hoi4_armies" => roster(
                        &[
                            ("Armee Nord", None, who == "Armee Nord"),
                            ("PG Ost", None, who == "PG Ost"),
                        ],
                        &[],
                    ),
                    "hoi4_air" => {
                        let a = self.attached.borrow();
                        let wings: Vec<Value> = ["StG 1", "StG 2"]
                            .iter()
                            .map(|w| {
                                json!({"wing": w, "aircraft_type": "small_plane_cas_airframe_1",
                                    "air_base": {"state_id": 2}, "attached_army": a.get(*w)})
                            })
                            .collect();
                        json!({ "wings": wings })
                    }
                    "hoi4_air_attach" => {
                        let army = text(&args["army"]).to_string();
                        for w in strings(args, "wings") {
                            self.attached.borrow_mut().insert(w, army.clone());
                        }
                        json!({"receipt": {"status": "Verified"}})
                    }
                    _ => json!({"receipt": {"status": "Verified"}}),
                })
            }
        }
        let game = AirGame {
            calls: RefCell::new(Vec::new()),
            attached: RefCell::new(HashMap::new()),
            attacker: RefCell::new("Armee Nord".into()),
        };
        let plan = json!({});
        let mut state = State::default();
        state.centers.insert(2, (0.0, 0.0));
        air_attach_rule(&mut state, &game, &plan, "l", START).unwrap();
        let first = game.attached.borrow().clone();
        *game.attacker.borrow_mut() = "PG Ost".into();
        for d in 1..=3 {
            air_attach_rule(&mut state, &game, &plan, "l", START + d * DAY).unwrap();
        }
        let now = game.attached.borrow().clone();
        let ids: Vec<String> = game
            .calls
            .borrow()
            .iter()
            .filter(|(n, _)| n == "hoi4_air_attach")
            .map(|(_, a)| text(&a["request_id"]).to_string())
            .collect();
        assert!(
            first.values().all(|a| a == "Armee Nord")
                && first.len() == 2
                && now.values().all(|a| a == "PG Ost")
                && now.len() == 2
                // the request ids name army and wings (no two orders share one)
                && ids.iter().all(|i| !i.is_empty())
                && ids.iter().collect::<HashSet<_>>().len() == ids.len(),
            "first {first:?}; now {now:?}; request ids {ids:?}"
        );
    }

    #[test]
    fn cas_is_shared_among_the_attacking_armies_nearest_first_and_fighters_cover_the_armour() {
        let tools = fake(vec![
            ("hoi4_wars", json!({"wars": {"enemies": ["POL"]}})),
            (
                "hoi4_armies",
                roster(
                    &[
                        ("Armee Nord", None, true),
                        ("PG Ost", None, true),
                        ("Home", None, false),
                    ],
                    &[],
                ),
            ),
            (
                "hoi4_air",
                air_wings(&[
                    ("StG 1", "small_plane_cas_airframe_1", 10, None),
                    ("StG 2", "small_plane_cas_airframe_1", 2, None),
                    ("StG 3", "small_plane_cas_airframe_1", 2, None),
                    ("StG 4", "small_plane_cas_airframe_1", 10, None),
                    ("JG 1", "small_plane_airframe_1", 2, None),
                    ("Bomber", "medium_plane_airframe_1", 2, None),
                ]),
            ),
        ]);
        let plan = json!({"manage": {"air_attach": {"fighters_for": ["armour"]}}});
        let mut state = State::default();
        state.layout.insert("armour".into(), "PG Ost".into());
        state.centers.insert(2, (0.0, 0.0));
        state.centers.insert(10, (100.0, 0.0));
        let line = air_attach_rule(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        // PG Ost lacks most (2 CAS + its fighter cover); the CAS nearest its state 2 go first
        assert!(line.contains("3 of 3") && line.contains("PG Ost"), "{line}");
        let sent = actions(&tools);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "hoi4_air_attach");
        assert_eq!(sent[0].1["wings"], json!(["StG 2", "StG 3", "JG 1"]));
        // the next day the other attacking army gets the other two CAS; the bomber never attaches
        tools.reply(
            "hoi4_air",
            air_wings(&[
                ("StG 1", "small_plane_cas_airframe_1", 10, None),
                ("StG 2", "small_plane_cas_airframe_1", 2, Some("PG Ost")),
                ("StG 3", "small_plane_cas_airframe_1", 2, Some("PG Ost")),
                ("StG 4", "small_plane_cas_airframe_1", 10, None),
                ("JG 1", "small_plane_airframe_1", 2, Some("PG Ost")),
                ("Bomber", "medium_plane_airframe_1", 2, None),
            ]),
        );
        assert_eq!(
            air_attach_rule(&mut state, &tools, &plan, "l", START + 2).unwrap(),
            None
        );
        let line = air_attach_rule(&mut state, &tools, &plan, "l", START + DAY)
            .unwrap()
            .unwrap();
        assert!(line.contains("Armee Nord"), "{line}");
        assert_eq!(actions(&tools)[1].1["wings"], json!(["StG 1", "StG 4"]));
        // a wing that reads unlinked after a load goes back to its own army, never to another
        tools.reply(
            "hoi4_air",
            air_wings(&[
                (
                    "StG 1",
                    "small_plane_cas_airframe_1",
                    10,
                    Some("Armee Nord"),
                ),
                ("StG 2", "small_plane_cas_airframe_1", 2, None),
                ("StG 3", "small_plane_cas_airframe_1", 2, Some("PG Ost")),
                (
                    "StG 4",
                    "small_plane_cas_airframe_1",
                    10,
                    Some("Armee Nord"),
                ),
                ("JG 1", "small_plane_airframe_1", 2, Some("PG Ost")),
            ]),
        );
        let line = air_attach_rule(&mut state, &tools, &plan, "l", START + 2 * DAY)
            .unwrap()
            .unwrap();
        assert!(line.contains("1 of 1") && line.contains("PG Ost"), "{line}");
        // all placed: nothing sent; off by the plan: nothing read
        tools.reply(
            "hoi4_air",
            air_wings(&[
                (
                    "StG 1",
                    "small_plane_cas_airframe_1",
                    10,
                    Some("Armee Nord"),
                ),
                ("StG 2", "small_plane_cas_airframe_1", 2, Some("PG Ost")),
            ]),
        );
        assert_eq!(
            air_attach_rule(&mut state, &tools, &plan, "l", START + 3 * DAY).unwrap(),
            None
        );
        let off = json!({"manage": {"off": ["air_attach"]}});
        assert_eq!(
            air_attach_rule(&mut state, &tools, &off, "l", START + 9 * DAY).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 3);
    }

    #[test]
    fn no_wing_is_attached_in_peace_or_without_an_attacking_army() {
        let tools = fake(vec![
            ("hoi4_wars", json!({"wars": {"enemies": []}})),
            ("hoi4_armies", roster(&[("Armee Nord", None, true)], &[])),
            (
                "hoi4_air",
                air_wings(&[("StG 1", "small_plane_cas_airframe_1", 2, None)]),
            ),
        ]);
        let plan = json!({"manage": {}});
        let mut state = State::default();
        assert_eq!(
            air_attach_rule(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        tools.reply("hoi4_wars", json!({"wars": {"enemies": ["POL"]}}));
        tools.reply("hoi4_armies", roster(&[("Armee Nord", None, false)], &[]));
        assert_eq!(
            air_attach_rule(&mut state, &tools, &plan, "l", START + DAY).unwrap(),
            None
        );
        assert!(actions(&tools).is_empty());
    }

    // --- W2-9 casualty ratio ----------------------------------------------------------------

    fn stats(own: f64, enemy: f64) -> Value {
        json!({"player": {"tag": "ITA"}, "wars": [{"includes_player": true, "relations": [
            {"attributed": true, "countries": [{"tag": "ITA", "casualties": own},
                                               {"tag": "ETH", "casualties": enemy}]}]}]})
    }

    #[test]
    fn a_bad_casualty_ratio_rests_the_front_armies_and_wakes_with_the_numbers() {
        let tools = fake(vec![
            ("hoi4_war_stats", stats(1000.0, 1000.0)),
            (
                "hoi4_armies",
                roster(
                    &[
                        ("1. Armata", None, true),
                        ("Guard", None, false),
                        ("Home", None, false),
                    ],
                    &[],
                ),
            ),
        ]);
        let plan = json!({"manage": {"casualty_ratio_max": 2.0}});
        let mut state = State::default();
        state.war_guard.insert("Guard".into(), 5);
        assert_eq!(
            casualty_rule(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(state.military.notes["casualty_ratio"].contains("collecting"));
        // 14 days later: 7000 own vs 2000 enemy = 3.5 > 2
        tools.reply("hoi4_war_stats", stats(8000.0, 3000.0));
        let at = START + 14 * DAY;
        let out = casualty_rule(&mut state, &tools, &plan, "l", at).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("casualty ratio 3.50 against ETH: 1. Armata rests 7 days, plan stopped: true Verified")
        );
        let sent = actions(&tools);
        assert_eq!(sent[0].1["execute"], false);
        let alarms = take_alarms(&mut state);
        assert_eq!(alarms[0]["rule"], 28);
        assert_eq!(alarms[0]["evidence"]["own_losses"], 7000.0);
        assert_eq!(alarms[0]["evidence"]["enemy_losses"], 2000.0);
        assert_eq!(alarms[0]["evidence"]["armies"], json!(["1. Armata"]));
        assert_eq!(
            state.war_cool["1. Armata"],
            at + 7 * DAY,
            "the war step leaves it alone"
        );
        // not repeated (the guard and the idle home army are not on the front)
        assert_eq!(
            casualty_rule(&mut state, &tools, &plan, "l", at).unwrap(),
            None
        );
        assert_eq!(
            casualty_rule(&mut state, &tools, &plan, "l", at + DAY).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 1);
        // the rest survives a restart and ends after 7 days: the plan executes again
        tools.reply("hoi4_armies", roster(&[("1. Armata", None, false)], &[]));
        let mut fresh = restarted(&state, at + 2 * DAY);
        assert_eq!(
            step(&mut fresh, &tools, &plan, "l", at + 2 * DAY).unwrap(),
            None
        );
        assert_eq!(
            fresh.war_cool["1. Armata"],
            at + 7 * DAY,
            "held again after the restart"
        );
        // the rest ends without an order of its own: the war step executes the stopped plan
        // again through its gates (planning, supply, organisation, equipment fill)
        let out = rest_step(&mut fresh, &tools, "l", at + 7 * DAY).unwrap();
        assert_eq!(out, None);
        assert_eq!(actions(&tools).len(), 1, "no execute order from the rest");
        assert!(!fresh.war_cool.contains_key("1. Armata"));
        assert!(fresh.military.notes["rest"].contains("through its gates"));
        // judged again only a full window after it resumed
        tools.reply("hoi4_armies", roster(&[("1. Armata", None, true)], &[]));
        assert_eq!(
            casualty_rule(&mut fresh, &tools, &plan, "l", at + 8 * DAY).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 1);
    }

    #[test]
    fn small_or_good_casualty_ratios_rest_nothing_and_the_rule_can_be_off() {
        let tools = fake(vec![
            ("hoi4_war_stats", stats(0.0, 0.0)),
            ("hoi4_armies", roster(&[("A", None, true)], &[])),
        ]);
        let plan = json!({"manage": {}});
        let mut state = State::default();
        casualty_rule(&mut state, &tools, &plan, "l", START).unwrap();
        tools.reply("hoi4_war_stats", stats(900.0, 100.0));
        assert_eq!(
            casualty_rule(&mut state, &tools, &plan, "l", START + 14 * DAY).unwrap(),
            None,
            "below casualty_min_losses"
        );
        tools.reply("hoi4_war_stats", stats(5000.0, 4000.0));
        assert_eq!(
            casualty_rule(&mut state, &tools, &plan, "l", START + 15 * DAY).unwrap(),
            None,
            "1.25 <= 2.0"
        );
        let quiet = json!({"manage": {"off": ["casualties"]}});
        tools.reply("hoi4_war_stats", stats(90000.0, 100.0));
        assert_eq!(
            casualty_rule(&mut state, &tools, &quiet, "l", START + 20 * DAY).unwrap(),
            None
        );
        assert!(actions(&tools).is_empty());
    }

    // --- W2-5 air superiority --------------------------------------------------------------

    fn air() -> Value {
        json!({"wings": [
            {"wing": "CAS 1", "aircraft_type": "small_plane_cas_airframe_1", "missions": ["cas"],
             "region": {"id": 273, "name": "Ethiopia"}, "standing_by": false},
            {"wing": "Planned", "aircraft_type": "small_plane_airframe_1", "missions": [],
             "region": null, "standing_by": true},
            {"wing": "Caccia 1", "aircraft_type": "fighter_equipment_0", "missions": ["interception"],
             "region": {"id": 10, "name": "Italy"}, "standing_by": false},
            {"wing": "Caccia 2", "aircraft_type": "fighter_equipment_0", "missions": [],
             "region": null, "standing_by": true}]})
    }

    #[test]
    fn without_a_superiority_read_the_air_rule_is_unknown_and_acts_on_nothing() {
        let tools = fake(vec![
            (
                "hoi4_air_regions",
                json!({"regions": [{"region_id": 273, "name": "Ethiopia"}]}),
            ),
            ("hoi4_air", air()),
        ]);
        let plan = json!({"manage": {}});
        let mut state = State::default();
        assert_eq!(
            air_superiority_rule(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(state.military.notes["air_superiority"].starts_with("unknown"));
        assert!(actions(&tools).is_empty());
        assert!(take_alarms(&mut state).is_empty());
    }

    #[test]
    fn at_war_without_the_figure_the_front_is_judged_from_the_region_window() {
        let mut wings = air();
        wings["wings"] = json!([{"wing": "StG 1", "missions": ["cas"],
            "region": {"id": 31, "name": "Western Poland"}}]);
        let tools = fake(vec![
            (
                "hoi4_air_regions",
                json!({"regions": [{"region_id": 31, "name": "Western Poland",
                    "enemy_air_superiority": null}]}),
            ),
            ("hoi4_air", wings),
            ("hoi4_wars", json!({"wars": {"enemies": ["POL"]}})),
            (
                "hoi4_air_region_probe",
                json!({"region": "Western Poland", "enemy_air_superiority_estimate": 0.38}),
            ),
        ]);
        let plan = json!({"manage": {"enemy_air_superiority": 0.6}});
        let mut state = State::default();
        let _ = air_superiority_rule(&mut state, &tools, &plan, "l", START).unwrap();
        let line = &state.military.notes["air_superiority"];
        assert!(!line.starts_with("unknown"), "{line}");
        assert!(line.starts_with("enemy at or below 0.6"), "{line}");
    }

    #[test]
    fn front_regions_open_one_window_a_call_and_reuse_a_fresh_read() {
        let mut wings = air();
        wings["wings"] = json!([
            {"wing": "StG 1", "missions": ["cas"], "region": {"id": 31, "name": "Western Poland"}},
            {"wing": "StG 2", "missions": ["cas"], "region": {"id": 32, "name": "Eastern Poland"}},
            {"wing": "StG 3", "missions": ["cas"], "region": {"id": 33, "name": "Silesia"}}]);
        let tools = fake(vec![
            ("hoi4_air", wings),
            ("hoi4_wars", json!({"wars": {"enemies": ["POL"]}})),
            (
                "hoi4_air_region_probe",
                json!({"region": "Western Poland", "enemy_air_superiority_estimate": 0.4}),
            ),
        ]);
        let probes = |t: &Fake| {
            t.calls
                .borrow()
                .iter()
                .filter(|(n, _)| n == "hoi4_air_region_probe")
                .count()
        };
        let mut state = State::default();
        // region 32 was read two days ago: it stands; of 31 and 33 one window opens
        state.military.air_share.insert(32, (0.2, START - 2 * DAY));
        let read = probe_front(&mut state, &tools, &json!({}), "l", START);
        assert_eq!(probes(&tools), 1);
        assert!(read.iter().any(|r| r.0 == 32 && r.2 == 0.2));
        assert!(read.iter().any(|r| r.0 == 31 && r.2 == 0.4));
        assert!(state.military.air_share.contains_key(&31));
        // the next call opens the next unread window only
        let _ = probe_front(&mut state, &tools, &json!({}), "l", START + DAY);
        assert_eq!(probes(&tools), 2);
        // a week later every read is stale again: one window
        let _ = probe_front(&mut state, &tools, &json!({}), "l", START + 9 * DAY);
        assert_eq!(probes(&tools), 3);
    }

    /// The air rule on the bridge's region bar (coordinator 9, 10 Dec): enemy 70% over the CAS
    /// wings' region (our bar 30%) sends a standing-by fighter wing there.
    #[test]
    fn the_air_rule_reads_the_bridges_region_bar() {
        let mut wings = air();
        wings["wings"] = json!([
            {"wing": "StG 1", "missions": ["cas"], "region": {"id": 31, "name": "Western Poland"}},
            {"wing": "JG 1", "aircraft_type": "fighter_equipment_1", "missions": [],
             "standing_by": true}]);
        let tools = fake(vec![
            (
                "hoi4_air_regions",
                json!({"regions": [{"region_id": 31, "name": "Western Poland",
                    "enemy_air_superiority": null,
                    "air_superiority": {"region_id": 31, "shown": true, "superiority_pct": 30.0}}],
                    "air_superiority": [{"region_id": 31, "shown": true, "superiority_pct": 30.0}]}),
            ),
            ("hoi4_air", wings),
            (
                "hoi4_air_mission",
                json!({"receipt": {"status": "Verified"}}),
            ),
        ]);
        let plan = json!({"manage": {"enemy_air_superiority": 0.6}});
        let mut state = State::default();
        let line = air_superiority_rule(&mut state, &tools, &plan, "l", START)
            .unwrap()
            .unwrap_or_default();
        assert!(
            line.contains("enemy 70%") && line.contains("JG 1"),
            "{line}"
        );
    }

    #[test]
    fn a_null_superiority_seam_says_why_and_acts_on_nothing() {
        let tools = fake(vec![
            (
                "hoi4_air_regions",
                json!({"regions": [{"region_id": 273, "name": "Ethiopia",
                    "enemy_air_superiority": null,
                    "enemy_air_superiority_reason": "not_mapped: test"}]}),
            ),
            ("hoi4_air", air()),
        ]);
        let plan = json!({"manage": {"enemy_air_superiority": 0.6}});
        let mut state = State::default();
        assert_eq!(
            air_superiority_rule(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        let line = &state.military.notes["air_superiority"];
        assert!(
            line.starts_with("unknown") && line.contains("not_mapped: test"),
            "{line}"
        );
        assert!(actions(&tools).is_empty());
        // read once per 3 game days, not every tick
        assert!(state.skipped(START + DAY, "mairsup", "x"));
    }

    #[test]
    fn enemy_air_superiority_over_the_front_sends_fighters_and_holds_offensives() {
        let tools = fake(vec![
            (
                "hoi4_air_regions",
                json!({"regions": [{"region_id": 273, "name": "Ethiopia", "enemy_air_superiority": 75},
                                   {"region_id": 10, "name": "Italy", "enemy_air_superiority": 0.0}]}),
            ),
            ("hoi4_air", air()),
            ("hoi4_armies", roster(&[("1. Armata", None, true)], &[])),
        ]);
        let plan = json!({"manage": {"enemy_air_superiority": 0.6},
            "air_plan": [{"wing": "Planned", "mission": "air_superiority", "region": 10}]});
        let mut state = State::default();
        // standing-by fighters first; the air plan's wing is never taken
        let out = air_superiority_rule(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("air superiority: enemy 75% over Ethiopia: Caccia 2 air_superiority there: true Verified")
        );
        let sent = actions(&tools);
        assert_eq!(sent[0].1["region"], "273");
        let out = air_superiority_rule(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(out.unwrap().contains("Caccia 1 air_superiority there"));
        assert_eq!(take_alarms(&mut state)[0]["rule"], 27);
        // no fighter left: the only front region's offensive holds
        let out = air_superiority_rule(&mut state, &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("air superiority: enemy 75% over Ethiopia: 1. Armata rests 10 days, plan stopped: true Verified")
        );
        assert_eq!(
            air_superiority_rule(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 3);
        // superiority back below the limit: the hold is lifted and the plan resumes
        tools.reply(
            "hoi4_air_regions",
            json!({"regions": [{"region_id": 273, "name": "Ethiopia", "enemy_air_superiority": 0.3}]}),
        );
        tools.reply("hoi4_armies", roster(&[("1. Armata", None, false)], &[]));
        let at = START + 3 * DAY;
        assert_eq!(
            air_superiority_rule(&mut state, &tools, &plan, "l", at).unwrap(),
            None
        );
        let out = rest_step(&mut state, &tools, "l", at).unwrap();
        assert_eq!(
            out, None,
            "the war step executes it again through its gates"
        );
        assert!(!state.war_cool.contains_key("1. Armata"));
    }

    // --- W2-11 naval invasions ---------------------------------------------------------------

    fn landing(controller: &str) -> Value {
        json!({"states": [{"state_id": 120, "controller": "ENG",
            "provinces": [{"province": 3320, "controller": controller}, {"province": 3321, "controller": "ENG"}]}]})
    }
    fn invader(state_id: i64, executing: bool) -> Value {
        json!({"armies": [{"army": "Seelöwe", "main_state": state_id, "plan_executing": executing,
            "battle_plan_orders": 0, "division_count": 4}]})
    }

    /// R-q17 (J2m, 11 Dec 2026): inv_weser_oslo's only note from 05.10 was 'hoi4_armies
    /// unreadable' (with a day's skip each time) while every hoi4_armies call that reached the
    /// game read; the tick's budget had cut it. A cut read is read again in the next tick, and
    /// the war-first tick offers the landing ahead of the war step.
    #[test]
    fn r_q17_a_landing_read_cut_by_the_tick_budget_is_no_unreadable_roster() {
        struct Cut(Fake, std::cell::Cell<bool>);
        impl Tools for Cut {
            fn call(&self, name: &str, args: &Value) -> Result<Value> {
                if name == "hoi4_armies" && self.1.get() {
                    return Err(Error::new("tick_budget", "the tick's budget is spent"));
                }
                self.0.call(name, args)
            }
        }
        let tools = Cut(
            fake(vec![
                ("hoi4_overview", json!({"player": "GER"})),
                ("hoi4_armies", invader(58, false)),
                ("hoi4_states", landing("NOR")),
            ]),
            std::cell::Cell::new(true),
        );
        let plan = json!({"invasions": [{"id": "inv_weser_oslo", "from_state": 58,
            "target_state": 120, "armies": ["Seelöwe"]}]});
        let mut state = State::default();
        let out = invasion_first(clocked(&mut state, START), &tools, &plan, "l", START).unwrap();
        assert_eq!(out, None);
        assert_eq!(
            note_of(&state, "invasion:inv_weser_oslo"),
            Some("hoi4_armies: read cut by the tick's budget (read again next tick)")
        );
        assert!(
            !state.skipped(START + 1, "inv", "inv_weser_oslo"),
            "no day's skip for a cut read"
        );
        // the next tick reads it and the landing goes on
        tools.1.set(false);
        let _ = invasion_first(
            clocked(&mut state, START + 1),
            &tools,
            &plan,
            "l",
            START + 1,
        )
        .unwrap();
        assert_ne!(
            note_of(&state, "invasion:inv_weser_oslo"),
            Some("hoi4_armies: read cut by the tick's budget (read again next tick)")
        );
    }

    #[test]
    fn invading_divisions_get_their_own_army_up_to_the_tech_cap_and_prepare_by_tech() {
        /// hoi4_army_detach makes "Army 9" from the picked divisions.
        struct Detach(Fake);
        impl Tools for Detach {
            fn call(&self, name: &str, args: &Value) -> Result<Value> {
                if name == "hoi4_army_detach" && args.get("request_id").is_some() {
                    self.0.reply(
                        "hoi4_armies",
                        json!({"armies": [
                            {"army": "Seelöwe", "main_state": 50, "battle_plan_orders": 2,
                             "division_count": 2, "divisions": ["g", "h"]},
                            {"army": "Army 9", "main_state": 50, "battle_plan_orders": 0,
                             "division_count": 6, "divisions": ["a", "b", "c", "d", "e", "f"]}]}),
                    );
                }
                self.0.call(name, args)
            }
        }
        let tools = Detach(fake(vec![
            ("hoi4_overview", json!({"player": "GER"})),
            (
                "hoi4_armies",
                json!({"armies": [{"army": "Seelöwe", "main_state": 50, "battle_plan_orders": 2,
                    "division_count": 8, "divisions": ["a", "b", "c", "d", "e", "f", "g", "h"]}]}),
            ),
            ("hoi4_states", landing("ENG")),
            (
                "hoi4_research",
                json!({"researched": [{"id": "mtg_transport"}]}),
            ),
        ]));
        let plan = json!({"invasions": [{"id": "sealion", "from_state": 59, "target_state": 120,
            "armies": ["Seelöwe"]}]});
        let mut state = State::default();
        // Man the Guns' transport: cap 6, preparation 50 days
        let out = invasion_step(clocked(&mut state, START), &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("invasion sealion: 6 divisions of Seelöwe into their own army (Seelöwe (sealion)): true Verified")
        );
        let sent = actions(&tools.0);
        assert_eq!(
            sent[0].1["divisions"],
            json!(["a", "b", "c", "d", "e", "f"])
        );
        assert_eq!(state.layout["Seelöwe (sealion)"], "Army 9");
        assert_eq!(state.war_cool["Army 9"], START + 2 * DAY);
        // the landing army is ordered at once (at war), not the planned one: the port state is
        // the order's source wherever the army stands (J2o), and it walks while it prepares
        let out = invasion_step(clocked(&mut state, START), &tools, &plan, "l", START).unwrap();
        assert!(out.unwrap().starts_with("invasion sealion: Army 9 from 59"));
        assert!(state.military.notes["invasion:sealion"]
            .contains("preparation 50 days, cap 6 divisions (techs: mtg_transport)"));
        tools.0.reply(
            "hoi4_armies",
            json!({"armies": [{"army": "Army 9", "main_state": 59, "battle_plan_orders": 1,
                "division_count": 6, "divisions": ["a"]}]}),
        );
        assert_eq!(
            invasion_step(
                clocked(&mut state, START + 49 * DAY),
                &tools,
                &plan,
                "l",
                START + 49 * DAY
            )
            .unwrap(),
            None
        );
        let out = invasion_step(
            clocked(&mut state, START + 50 * DAY),
            &tools,
            &plan,
            "l",
            START + 50 * DAY,
        )
        .unwrap();
        assert_eq!(
            out.as_deref(),
            Some("invasion sealion: Army 9 executes: true Verified")
        );
    }

    #[test]
    fn a_sea_operation_sets_its_route_waits_for_its_gates_and_follows_up() {
        let tools = fake(vec![
            ("hoi4_overview", json!({"player": "GER"})),
            ("hoi4_armies", invader(59, false)),
            ("hoi4_states", landing("ENG")),
            ("hoi4_convoys", json!({"convoys": {"free": 10.0}})),
            (
                "hoi4_fleets",
                json!({"fleets": [{"fleet": "Hochseeflotte", "assigned_regions": [],
                "home_port": {"state_id": 59}, "task_forces": [
                {"task_force": "TF 1", "mission": {"name": "hold"}, "strength_percent": 100.0}]}]}),
            ),
        ]);
        let plan = json!({"invasions": [
            {"id": "weser", "from_state": 59, "target_state": 120, "target_province": 3320,
             "armies": ["Seelöwe"], "fleet": "Hochseeflotte", "prepare_days": 10,
             "route_regions": ["Skagerrak"],
             "gates": {"convoys_per_division": 6, "patrol_days": 50},
             "execute_when": "date >= 1950.1.1", "prewar_order": true,
             "follow_up": {"reinforce": ["Armee Nord"], "on_cut_off": "withdraw"}}]});
        let mut state = State::default();
        let at = |state: &mut State, d: i64| {
            let now = START + d * DAY;
            invasion_step(clocked(state, now), &tools, &plan, "l", now).unwrap()
        };
        // the route's region into the fleet's area and invasion support in one turn, then the order
        assert_eq!(
            at(&mut state, 0).as_deref(),
            Some("invasion weser: Hochseeflotte route region Skagerrak: true Verified; invasion weser: TF 1 patrol: true Verified")
        );
        // 4 divisions x 6 convoys are reserved for the convoy rule from the start
        assert_eq!(
            state.manage.convoy_reserve,
            Some((24.0, "weser".to_string()))
        );
        assert!(at(&mut state, 0)
            .unwrap()
            .contains("Seelöwe from 59 to state 120: true"));
        // drawn before the war (the declaration is execute_when): a pre-war order
        let sent = actions(&tools);
        assert_eq!(sent.last().unwrap().1["before_war"], true);
        assert!(state.military.notes["invasion:weser"].contains("ordered before the war"));
        // prepared but the declaration has not come: hold, no abort however long it takes
        assert_eq!(at(&mut state, 11), None);
        assert!(state.military.notes["invasion:weser"].contains("holds: execute_when false"));
        assert_eq!(at(&mut state, 200), None);
        assert!(!state.done.contains_key("inv:weser:aborted"));
        // declared: the convoys are short
        let mut declared = plan.clone();
        declared["invasions"][0]["execute_when"] = json!("");
        let at = |state: &mut State, d: i64| {
            let now = START + d * DAY;
            invasion_step(clocked(state, now), &tools, &declared, "l", now).unwrap()
        };
        assert_eq!(at(&mut state, 201), None);
        // the launch rule at the execution names the shortfall and its lane
        assert!(state.military.notes["invasion:weser"].contains("convoys 10 free < 24 needed"));
        // convoys there; the route was patrolled long enough (route since day 0): execute
        tools.reply("hoi4_convoys", json!({"convoys": {"free": 30.0}}));
        assert_eq!(
            at(&mut state, 202).as_deref(),
            Some("invasion weser: Seelöwe executes: true Verified")
        );
        // landed: the convoys are released, the reinforcement crosses through the beachhead
        tools.reply("hoi4_states", landing("GER"));
        assert_eq!(at(&mut state, 203), None);
        assert!(state.done.contains_key("inv:weser:landed"));
        assert_eq!(state.manage.convoy_reserve, None);
        assert_eq!(
            at(&mut state, 204).as_deref(),
            Some(
                "invasion weser: reinforcement Armee Nord through the beachhead 120: true Verified"
            )
        );
        // the beachhead is lost within the watch: the landing army withdraws to its port
        tools.reply("hoi4_states", landing("ENG"));
        // the landing is ashore: the task forces get their earlier missions back first
        assert_eq!(
            at(&mut state, 205).as_deref(),
            Some("invasion weser over: TF 1 back to hold: true Verified")
        );
        // (the same tick reads the beachhead lost: the cut is marked with the give-back)
        assert!(state.done.contains_key("inv:weser:cut"));
        assert_eq!(
            at(&mut state, 206).as_deref(),
            Some("invasion weser: beachhead lost, Seelöwe withdraws to state 59: true Verified")
        );
        let wakes = take_alarms(&mut state);
        assert!(wakes
            .iter()
            .any(|w| w["reason"] == json!("invasion_cut:weser")));
    }

    #[test]
    fn a_sea_operation_holds_while_its_dominance_gate_is_false() {
        let tools = fake(vec![
            ("hoi4_overview", json!({"player": "GER"})),
            ("hoi4_armies", invader(59, false)),
            ("hoi4_states", landing("ENG")),
            ("hoi4_convoys", json!({"convoys": {"free": 100.0}})),
        ]);
        let plan = json!({"invasions": [
            {"id": "op", "from_state": 59, "target_state": 120, "armies": ["Seelöwe"],
             "prepare_days": 10, "gates": {"when": "date >= 1950.1.1"}}]});
        let mut state = State::default();
        let at = |state: &mut State, d: i64| {
            let now = START + d * DAY;
            invasion_step(clocked(state, now), &tools, &plan, "l", now).unwrap()
        };
        assert!(at(&mut state, 0)
            .unwrap()
            .contains("from 59 to state 120: true"));
        assert_eq!(at(&mut state, 11), None);
        assert!(state.military.notes["invasion:op"].contains("gates.when false"));
        // held past execute_days: the ordinary abort with a wake (supremacy never came)
        assert_eq!(at(&mut state, 80), None);
        assert!(state.done.contains_key("inv:op:aborted"));
    }

    #[test]
    fn a_naval_invasion_stages_orders_prepares_executes_and_lands() {
        let tools = fake(vec![
            ("hoi4_overview", json!({"player": "GER"})),
            ("hoi4_armies", invader(50, false)),
            ("hoi4_states", landing("ENG")),
            (
                "hoi4_fleets",
                json!({"fleets": [{"fleet": "Hochseeflotte", "task_forces": [
                {"task_force": "TF 1", "mission": {"name": "hold"}, "strength_percent": 100.0},
                {"task_force": "TF 2", "mission": {"name": "strike_force"}, "strength_percent": 100.0}]}]}),
            ),
        ]);
        let plan = json!({
            "invasions": [
                {"id": "sealion", "from_state": 59, "target_state": 120, "target_province": 3320,
                 "armies": ["Seelöwe"], "fleet": "Hochseeflotte", "when": "at_war_with:ENG",
                 "prepare_days": 10},
                {"id": "second", "from_state": 59, "target_state": 121, "armies": ["Other"],
                 "when": "date:1936.1.1"}],
            "navy": {"posture": "blue_water",
                     "fleets": [{"fleet": "Hochseeflotte", "missions": [{"mission": "patrol"}]}]}});
        let mut state = State::default();
        // not at war: the when is unknown/false, nothing starts
        assert_eq!(
            invasion_step(clocked(&mut state, START), &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(actions(&tools).is_empty());
        let plan_at_war = {
            let mut p = plan.clone();
            p["invasions"][0]["when"] = json!("");
            p
        };
        let plan = plan_at_war;
        // at war the fleet supports first (TF 2 is already on strike force), then the order goes
        // at once from where the army stands, the port state its source (J2o: it walks while it
        // prepares)
        let out = invasion_step(clocked(&mut state, START), &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("invasion sealion: TF 1 patrol: true Verified; invasion sealion: TF 2 patrol: true Verified")
        );
        assert_eq!(
            state.war_cool["Seelöwe"],
            START + 2 * DAY,
            "the war step leaves it alone"
        );
        // the navy step leaves the invasion fleet alone while it runs
        assert_eq!(
            navy_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        let out = invasion_step(clocked(&mut state, START), &tools, &plan, "l", START).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("invasion sealion: Seelöwe from 59 to state 120: true Verified")
        );
        // (every surface task force patrols since c5f22a64: the order is found by its tool, not
        // by its place among the actions)
        let sent = actions(&tools);
        let order = sent
            .iter()
            .find(|(n, _)| n == "hoi4_naval_invasion")
            .expect("the invasion order");
        assert_eq!(order.1["state_id"], 120);
        assert_eq!(order.1["source_state_id"], 59);
        assert!(!sent.iter().any(|(n, _)| n == "hoi4_army_move"));
        // the game walks it to the port inside the preparation
        tools.reply("hoi4_armies", {
            let mut r = invader(59, false);
            r["armies"][0]["battle_plan_orders"] = json!(1);
            r
        });
        // preparing: nothing for 10 days; then execute, refused while not ready, tried again each
        // day (267db53a: a prepared landing's execute is never held as unchanged)
        let ordered = START;
        assert_eq!(
            invasion_step(
                clocked(&mut state, ordered + 9 * DAY),
                &tools,
                &plan,
                "l",
                ordered + 9 * DAY
            )
            .unwrap(),
            None
        );
        tools.refusing("hoi4_army_plan", "plan_not_executable");
        let out = invasion_step(
            clocked(&mut state, ordered + 10 * DAY),
            &tools,
            &plan,
            "l",
            ordered + 10 * DAY,
        )
        .unwrap();
        assert!(out.unwrap().contains("executes: false plan_not_executable"));
        assert!(invasion_step(
            clocked(&mut state, ordered + 12 * DAY),
            &tools,
            &plan,
            "l",
            ordered + 12 * DAY
        )
        .unwrap()
        .is_some_and(|o| o.contains("executes: false plan_not_executable")));
        tools.allow();
        let out = invasion_step(
            clocked(&mut state, ordered + 15 * DAY),
            &tools,
            &plan,
            "l",
            ordered + 15 * DAY,
        )
        .unwrap();
        assert_eq!(
            out.as_deref(),
            Some("invasion sealion: Seelöwe executes: true Verified")
        );
        // persisted across a restart; landed when the province is ours
        let mut fresh = restarted(&state, ordered + 16 * DAY);
        assert_eq!(
            invasion_step(&mut fresh, &tools, &plan, "l", ordered + 16 * DAY).unwrap(),
            None
        );
        tools.reply("hoi4_states", landing("GER"));
        assert_eq!(
            invasion_step(&mut fresh, &tools, &plan, "l", ordered + 17 * DAY).unwrap(),
            None
        );
        assert!(fresh.done.contains_key("inv:sealion:landed"));
        // two patrols, order, two refused executes (a day or more apart), execute
        assert_eq!(actions(&tools).len(), 6);
        assert!(
            !fresh.war_cool.contains_key("Seelöwe"),
            "released after the landing"
        );
        // the next invasion is judged only now (one at a time); its date is not reached
        // (c5f22a64: first the task forces get their earlier missions back, one tick)
        assert_eq!(
            invasion_step(&mut fresh, &tools, &plan, "l", ordered + 18 * DAY)
                .unwrap()
                .as_deref(),
            Some(
                "invasion sealion over: TF 1 back to hold: true Verified; invasion sealion over: \
                 TF 2 back to strike_force: true Verified"
            )
        );
        invasion_step(&mut fresh, &tools, &plan, "l", ordered + 19 * DAY).unwrap();
        assert!(!fresh.done.contains_key("inv:second:start"));
        assert_eq!(fresh.military.notes["invasion:second"], "waits: when false");
    }

    #[test]
    fn a_refused_invasion_order_aborts_and_wakes_once() {
        let tools = fake(vec![
            ("hoi4_overview", json!({"player": "GER"})),
            ("hoi4_armies", invader(59, false)),
            ("hoi4_states", landing("ENG")),
        ]);
        tools.refusing("hoi4_naval_invasion", "not_coastal");
        let plan = json!({"invasions": [
            {"id": "a", "from_state": 59, "target_state": 120, "armies": ["Seelöwe"]},
            {"id": "b", "from_state": 59, "target_state": 120, "armies": ["Seelöwe"],
             "when": "date:2000.1.1"}]});
        let mut state = State::default();
        let out = invasion_step(clocked(&mut state, START), &tools, &plan, "l", START).unwrap();
        assert!(out.unwrap().contains("false not_coastal"));
        assert!(state.done.contains_key("inv:a:aborted"));
        assert!(
            !state.war_cool.contains_key("Seelöwe"),
            "the armies are released"
        );
        let alarms = take_alarms(&mut state);
        assert_eq!(alarms.len(), 1);
        assert_eq!(alarms[0]["reason"], "invasion:a");
        assert_eq!(alarms[0]["rule"], "H16");
        // never repeated; the next one waits for its date
        assert_eq!(
            invasion_step(
                clocked(&mut state, START + DAY),
                &tools,
                &plan,
                "l",
                START + DAY
            )
            .unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), 1);
        // transports missing: waits, then aborts after stage_days
        let plan = json!({"invasions": [{"id": "c", "from_state": 59, "target_state": 120,
            "armies": ["Seelöwe"], "stage_days": 4}]});
        tools.refusing("hoi4_naval_invasion", "no_transports");
        let mut state = State::default();
        let out = invasion_step(clocked(&mut state, START), &tools, &plan, "l", START).unwrap();
        assert!(out.unwrap().contains("no_transports"));
        assert!(!state.done.contains_key("inv:c:aborted"));
        invasion_step(
            clocked(&mut state, START + 2 * DAY),
            &tools,
            &plan,
            "l",
            START + 2 * DAY,
        )
        .unwrap();
        assert!(!state.done.contains_key("inv:c:aborted"));
        invasion_step(
            clocked(&mut state, START + 5 * DAY),
            &tools,
            &plan,
            "l",
            START + 5 * DAY,
        )
        .unwrap();
        assert!(state.done.contains_key("inv:c:aborted"));
        assert_eq!(take_alarms(&mut state)[0]["reason"], "invasion:c");
    }

    #[test]
    fn invasion_when_is_a_plan_predicate() {
        let tools = fake(vec![]);
        let plan = json!({"invasions": [{"id": "x", "from_state": 1, "target_state": 2,
            "armies": ["A"], "when": "date:1936.6.1"}]});
        let mut state = State::default();
        let at = date_hour("1936.6.1").unwrap();
        assert_eq!(
            invasion_step(clocked(&mut state, at - DAY), &tools, &plan, "l", at - DAY).unwrap(),
            None
        );
        assert!(!state.done.contains_key("inv:x:start"));
        invasion_step(clocked(&mut state, at), &tools, &plan, "l", at).unwrap();
        assert!(state.done.contains_key("inv:x:start"));
    }

    /// s2aw (5 Dec 2026, cut9, plan cut9w/film-e97eda25cf8d): inv_weser_oslo started
    /// 1940.04.04 (plan_state inv:inv_weser_oslo:start 60796647), its army "Armee Garnison Ost"
    /// was in no roster and no layout binding (weser/armies-1940.04.03.json, plan_state layout),
    /// the step waited at "waiting for" before the route and the fleet, and aborted 05.05 with 0
    /// hoi4_fleet_region and 0 hoi4_naval_invasion in game-actions.jsonl. Replayed on that
    /// roster and fleet read: the route and the fleet's invasion support first, then a landing
    /// force from the free army in the roster (Army 7, 8 divisions, no group, no orders), the
    /// cap detached, staging and the order.
    fn s2aw_weser_replay(prewar_taken: bool) {
        let roster = json!({"armies": [
            {"army": "Army 8", "army_group": null, "battle_plan_orders": 0, "plan_executing": false, "division_count": 1, "main_state": 64},
            {"army": "Army 7", "army_group": null, "battle_plan_orders": 0, "plan_executing": false, "division_count": 8, "main_state": 64,
             "divisions": ["00001269:0000468e", "00001269:00004698", "00001269:00004699", "00001269:000046c7",
                           "00001269:000046fc", "00001269:000046fd", "00001269:000046fe", "00001269:000048c5"]},
            {"army": "Army 6", "army_group": null, "battle_plan_orders": 0, "plan_executing": false, "division_count": 7, "main_state": 51},
            {"army": "Panzergruppe Ost", "army_group": null, "battle_plan_orders": 0, "plan_executing": false, "division_count": 15, "main_state": 51},
            {"army": "Armee Pommern", "army_group": "Army Group 2", "battle_plan_orders": 0, "plan_executing": false, "division_count": 8, "main_state": 51},
            {"army": "Armee Mitte", "army_group": "Army Group 2", "battle_plan_orders": 0, "plan_executing": false, "division_count": 10, "main_state": 56},
            {"army": "Armee Nord", "army_group": null, "battle_plan_orders": 1, "plan_executing": true, "division_count": 23, "main_state": 763},
            {"army": "Armee West Nord", "army_group": null, "battle_plan_orders": 1, "plan_executing": false, "division_count": 20, "main_state": 56},
            {"army": "Army 2", "army_group": null, "battle_plan_orders": 1, "plan_executing": false, "division_count": 10, "main_state": 56},
            {"army": "Army 1", "army_group": "Army Group 1", "battle_plan_orders": 0, "plan_executing": false, "division_count": 24, "main_state": 42},
            {"army": "Army 3", "army_group": null, "battle_plan_orders": 0, "plan_executing": false, "division_count": 10, "main_state": 56},
            {"army": "Army 4", "army_group": null, "battle_plan_orders": 0, "plan_executing": false, "division_count": 10, "main_state": 56},
            {"army": "Army 5", "army_group": null, "battle_plan_orders": 1, "plan_executing": false, "division_count": 12, "main_state": 55}]});
        /// hoi4_army_detach makes "Army 9" of the picked divisions in Army 7's state.
        struct Detach(Fake, Value);
        impl Tools for Detach {
            fn call(&self, name: &str, args: &Value) -> Result<Value> {
                if name == "hoi4_army_detach" && args.get("request_id").is_some() {
                    let mut after = self.1.clone();
                    after["armies"][1]["division_count"] = json!(4);
                    after["armies"].as_array_mut().unwrap().push(
                        json!({"army": "Army 9", "army_group": null, "battle_plan_orders": 0,
                            "plan_executing": false, "division_count": 4, "main_state": 64}),
                    );
                    self.0.reply("hoi4_armies", after);
                }
                self.0.call(name, args)
            }
        }
        let tools = Detach(
            fake(vec![
                ("hoi4_overview", json!({"player": "GER"})),
                ("hoi4_armies", roster.clone()),
                ("hoi4_states", landing("NOR")),
                ("hoi4_convoys", json!({"convoys": {"free": 60.0}})),
                (
                    "hoi4_fleets",
                    json!({"fleets": [{"fleet": "Kriegsmarine", "home_port": {"state_id": 58},
                    "assigned_regions": [{"key": "STRATEGICREGION_173", "name": "Eastern North Sea"},
                                         {"key": "STRATEGICREGION_206", "name": "Lower Baltic Sea"}],
                    "task_forces": [
                        {"task_force": "Hochseeflotte", "mission": {"name": "training"}, "strength_percent": 91.088},
                        {"task_force": "Ostseeflotte", "mission": {"name": "hold"}, "strength_percent": 100.0}]}]}),
                ),
            ]),
            roster,
        );
        // the s2aw row (its `when` held; `execute_when` waits for the declaration)
        let plan = json!({
            "invasions": [{"id": "inv_weser_oslo", "from_state": 58, "target_state": 110,
                "target_province": 6115, "armies": ["Armee Garnison Ost"], "fleet": "Kriegsmarine",
                "prepare_days": 50, "gates": {"convoys_per_division": 6, "patrol_days": 50},
                "route_regions": ["Danish Belts", "Eastern North Sea"],
                "execute_when": "date >= 1950.1.1", "prewar_order": true, "stage_days": 30, "land_days": 30}],
            "operations": [{"id": "op_weser_den", "formations": [
                {"army": "Armee Dänemark", "from": "Armee Garnison Ost"}]}]});
        let mut state = State::default();
        // the s2aw layout: the plan's roles bound to their armies
        for (role, army) in [
            ("Armee Garnison West", "Army 1"),
            ("Armee Rhein", "Army 4"),
            ("Armee Weißrussland", "Army 3"),
            ("Panzergruppe Nord", "Army 2"),
            ("Panzergruppe Ost", "Panzergruppe Ost"),
            ("Armee Nord", "Armee Nord"),
        ] {
            state.layout.insert(role.into(), army.into());
        }
        let at = |state: &mut State, d: i64| {
            let now = START + d * DAY;
            invasion_step(clocked(state, now), &tools, &plan, "l", now).unwrap()
        };
        // 1. no "Armee Garnison Ost": the free army with the most divisions gives the cap (4),
        // the landing force first (c11n: the fleet steps went first and the force came late)
        let out = at(&mut state, 0).unwrap();
        assert_eq!(
            out,
            "invasion inv_weser_oslo: 4 divisions of Army 7 into their own army (Armee Garnison Ost (inv_weser_oslo)): true Verified"
        );
        assert_eq!(
            state.layout["Armee Garnison Ost (inv_weser_oslo)"],
            "Army 9"
        );
        let sent = actions(&tools.0);
        assert_eq!(sent[0].0, "hoi4_army_detach");
        assert_eq!(sent[0].1["army"], "Army 7");
        assert_eq!(sent[0].1["divisions"].as_array().unwrap().len(), 4);
        // 2. the route's missing region and both task forces in one turn (Hochseeflotte
        // trained: no dominance)
        let out = at(&mut state, 1).unwrap();
        assert!(
            out.contains("Kriegsmarine route region Danish Belts: true Verified"),
            "{out}"
        );
        assert!(out.contains("Hochseeflotte patrol: true"), "{out}");
        assert!(out.contains("Ostseeflotte patrol: true"), "{out}");
        // 3. the pre-war order at once (the entry's opt-in), from state 64 with Kiel as its
        // source (J2o: the army walks while it prepares)
        if !prewar_taken {
            tools
                .0
                .refusing("hoi4_naval_invasion", "before_war_not_taken");
        }
        let out = at(&mut state, 1).unwrap();
        let sent = actions(&tools.0);
        let order = &sent.last().unwrap().1;
        assert_eq!(sent.last().unwrap().0, "hoi4_naval_invasion");
        assert_eq!(order["army"], "Army 9");
        assert_eq!(order["state_id"], 110);
        assert_eq!(order["source_state_id"], 58);
        assert_eq!(order["before_war"], true);
        let declared = {
            let mut p = plan.clone();
            p["invasions"][0]["execute_when"] = json!("");
            p
        };
        let then = |state: &mut State, d: i64| {
            let now = START + d * DAY;
            invasion_step(clocked(state, now), &tools, &declared, "l", now).unwrap()
        };
        let to_kiel = |tools: &Detach| {
            let mut kiel = tools.0.replies.borrow()["hoi4_armies"].clone();
            let rows = kiel["armies"].as_array_mut().unwrap();
            rows.last_mut().unwrap()["main_state"] = json!(58);
            tools.0.reply("hoi4_armies", kiel);
        };
        if prewar_taken {
            // the game took it: 50 days of preparation in peace, then held for the declaration
            assert_eq!(
                out,
                "invasion inv_weser_oslo: Army 9 from 58 to state 110: true Verified"
            );
            assert!(state.military.notes["invasion:inv_weser_oslo"]
                .contains("Army 9 ordered before the war from state 64"));
            to_kiel(&tools);
            assert_eq!(at(&mut state, 30), None);
            assert!(state.military.notes["invasion:inv_weser_oslo"].contains("prepares (29 of 50"));
            assert_eq!(at(&mut state, 60), None);
            assert!(state.military.notes["invasion:inv_weser_oslo"]
                .contains("prepared; holds: execute_when false"));
            // 6. declared (s2aw: 66 days after the start): executed at once
            assert_eq!(
                then(&mut state, 66).as_deref(),
                Some("invasion inv_weser_oslo: Army 9 executes: true Verified")
            );
            // detach, region, 2 x support, order, execute: nothing repeated, no move
            assert_eq!(actions(&tools.0).len(), 6);
        } else {
            // the game took none: no abort; the army walks to Kiel and waits there
            assert!(out.contains("from 58 to state 110: false before_war_not_taken"));
            assert!(state.done.contains_key("inv:inv_weser_oslo:prewar_refused"));
            assert_eq!(
                at(&mut state, 2).as_deref(),
                Some("invasion inv_weser_oslo: Army 9 to the port state 58: true Verified")
            );
            to_kiel(&tools);
            assert_eq!(at(&mut state, 4), None);
            assert!(state.military.notes["invasion:inv_weser_oslo"].contains(
                "Army 9 staged in state 58; the game took no pre-war order: the order waits for execute_when (false)"
            ));
            assert_eq!(at(&mut state, 66), None);
            assert!(!state.done.contains_key("inv:inv_weser_oslo:aborted"));
            // 6. declared: the ordinary order
            tools.0.allow();
            assert_eq!(
                then(&mut state, 67).as_deref(),
                Some("invasion inv_weser_oslo: Army 9 from 58 to state 110: true Verified")
            );
            let sent = actions(&tools.0);
            assert!(sent.last().unwrap().1.get("before_war").is_none());
            // detach, region, 2 x support, the refused pre-war order, move, the order
            assert_eq!(sent.len(), 7);
        }
        assert!(!state.done.contains_key("inv:inv_weser_oslo:aborted"));
    }

    /// fixa10b (5 Dec 2026): the plan names Armee West Nord, op_france's formation, as the
    /// Oslo source; the detach of its landing divisions was refused owned_by_operation four
    /// times. The plan-named source gives them up the way the operation's own assemble moves
    /// divisions (op_acting for that one order), and the landing army is the invasion's after.
    #[test]
    fn fixa10b_an_operation_owned_source_gives_its_landing_divisions() {
        let ids: Vec<String> = (0..20)
            .map(|i| format!("00001269:{:08x}", 0x4600 + i))
            .collect();
        let roster = json!({"armies": [
            {"army": "Armee West Nord", "army_group": "Army Group 1", "battle_plan_orders": 1,
             "plan_executing": false, "division_count": 20, "main_state": 58, "divisions": ids}]});
        struct Detach(Fake, Value);
        impl Tools for Detach {
            fn call(&self, name: &str, args: &Value) -> Result<Value> {
                if name == "hoi4_army_detach" && args.get("request_id").is_some() {
                    let mut after = self.1.clone();
                    after["armies"][0]["division_count"] = json!(14);
                    after["armies"].as_array_mut().unwrap().push(
                        json!({"army": "Army 9", "army_group": "Army Group 1", "battle_plan_orders": 0,
                            "plan_executing": false, "division_count": 6, "main_state": 58}),
                    );
                    self.0.reply("hoi4_armies", after);
                }
                self.0.call(name, args)
            }
        }
        let tools = Detach(
            fake(vec![
                ("hoi4_overview", json!({"player": "GER"})),
                ("hoi4_armies", roster.clone()),
                ("hoi4_states", landing("NOR")),
                ("hoi4_convoys", json!({"convoys": {"free": 60.0}})),
            ]),
            roster,
        );
        let plan = json!({
            "invasions": [{"id": "inv_weser_oslo", "from_state": 58, "target_state": 110,
                "target_province": 6115, "armies": ["Armee West Nord"],
                "prepare_days": 50, "stage_days": 30, "land_days": 30}],
            "manage": {"invasion_base_divisions": 6},
            "operations": [{"id": "op_france", "formations": [{"army": "Armee West Nord"}]}]});
        let mut state = State::default();
        state
            .op_owned
            .insert("Armee West Nord".into(), "op_france".into());
        let now = START;
        let out = invasion_step(clocked(&mut state, now), &tools, &plan, "l", now)
            .unwrap()
            .unwrap();
        assert!(
            out.starts_with(
                "invasion inv_weser_oslo: 6 divisions of Armee West Nord into their own army"
            ),
            "{out}"
        );
        assert!(out.ends_with("true Verified"), "{out}");
        assert!(!state.op_acting, "op_acting is only lent for the one order");
        assert_eq!(state.layout["Armee West Nord (inv_weser_oslo)"], "Army 9");
        // the landing army is the invasion's: no other step takes it back
        assert!(invading(&state, &plan, "Army 9"));
        // a computed donor or any other step's detach on the owned army is still refused
        let (ok, why) = state
            .act(
                &tools,
                "l",
                "hoi4_army_detach",
                json!({"army": "Armee West Nord", "divisions": ["x"]}),
                "t",
            )
            .unwrap();
        assert!(!ok && why.contains("owned_by_operation"), "{why}");
    }

    #[test]
    fn s2aw_weser_prewar_order_taken_prepares_in_peace() {
        s2aw_weser_replay(true);
    }

    #[test]
    fn s2aw_weser_prewar_order_refused_waits_for_the_declaration() {
        s2aw_weser_replay(false);
    }

    /// 297P (t297p, 5 Dec 2026): the pre-war order was Verified, and hoi4_armies read 0 orders
    /// two seconds later. A lapsed pre-war order means the game keeps none: wait for the
    /// declaration (no abort, no re-order before it); at war the order is drawn again.
    #[test]
    fn a_lapsed_invasion_order_is_seen_and_handled() {
        let tools = fake(vec![
            ("hoi4_overview", json!({"player": "GER"})),
            ("hoi4_armies", invader(59, false)),
            ("hoi4_states", landing("NOR")),
        ]);
        let plan = json!({"invasions": [{"id": "p", "from_state": 59, "target_state": 110,
            "armies": ["Seelöwe"], "prepare_days": 50, "execute_when": "date >= 1950.1.1",
            "prewar_order": true}]});
        let mut state = State::default();
        let at = |state: &mut State, d: i64, plan: &Value| {
            let now = START + d * DAY;
            invasion_step(clocked(state, now), &tools, plan, "l", now).unwrap()
        };
        assert!(at(&mut state, 0, &plan)
            .unwrap()
            .contains("from 59 to state 110: true"));
        assert_eq!(actions(&tools)[0].1["before_war"], true);
        // the order is gone from the army's plan
        tools.reply("hoi4_armies", invader(59, false));
        assert_eq!(at(&mut state, 1, &plan), None);
        assert!(state.done.contains_key("inv:p:prewar_refused"));
        assert!(!state.done.contains_key("inv:p:ordered:Seelöwe"));
        assert!(state.military.notes["invasion:p"].contains("is gone from its plan"));
        assert_eq!(at(&mut state, 30, &plan), None);
        assert_eq!(
            actions(&tools).len(),
            1,
            "no re-order before the declaration"
        );
        // declared: the ordinary order
        let mut declared = plan.clone();
        declared["invasions"][0]["execute_when"] = json!("");
        let out = at(&mut state, 31, &declared).unwrap();
        assert!(out.contains("from 59 to state 110: true"));
        assert!(actions(&tools)[1].1.get("before_war").is_none());
        assert!(!state.done.contains_key("inv:p:aborted"));
    }

    /// 297P3/297PW (5 Dec 2026): the game keeps no landing order drawn in peace and keeps it at
    /// war. By default the staged army waits without a pre-war try, and the order is drawn in
    /// the declaration's tick or the next (the wait re-reads every quarter day).
    #[test]
    fn the_order_is_drawn_at_the_declaration_not_in_peace() {
        let tools = fake(vec![
            ("hoi4_overview", json!({"player": "GER"})),
            ("hoi4_armies", invader(59, false)),
            ("hoi4_states", landing("NOR")),
        ]);
        let plan = json!({"invasions": [{"id": "p", "from_state": 59, "target_state": 110,
            "armies": ["Seelöwe"], "prepare_days": 50, "execute_when": "date >= 1950.1.1"}]});
        let mut state = State::default();
        let at = |state: &mut State, h: i64, plan: &Value| {
            let now = START + h;
            invasion_step(clocked(state, now), &tools, plan, "l", now).unwrap()
        };
        assert_eq!(at(&mut state, 0, &plan), None);
        assert!(actions(&tools).is_empty(), "no order in peace");
        assert!(state.military.notes["invasion:p"].contains("no landing order is kept in peace"));
        assert_eq!(at(&mut state, 30 * DAY, &plan), None);
        assert!(!state.done.contains_key("inv:p:aborted"));
        // the declaration lands between two reads: the order follows within a quarter day
        let mut declared = plan.clone();
        declared["invasions"][0]["execute_when"] = json!("");
        assert_eq!(at(&mut state, 30 * DAY + 1, &declared), None);
        let out = at(&mut state, 30 * DAY + DAY / 4, &declared).unwrap();
        assert!(out.contains("from 59 to state 110: true"), "{out}");
        assert!(actions(&tools)[0].1.get("before_war").is_none());
        assert!(state.done.contains_key("inv:p:declared"));
    }

    /// c11n and t297l2 (6 Dec 2026): twelve fleet steps, one a turn, went first; the landing force
    /// was detached a month late and aborted three days later ('did not reach state 58 in 30
    /// days', no march ever ordered). The army forms and marches first, the route and the task
    /// forces the route needs follow in ONE turn, and the stage clock runs from the march.
    #[test]
    fn c11n_the_landing_force_marches_first_and_its_clock_runs_from_the_march() {
        let ids: Vec<String> = (0..20)
            .map(|i| format!("00001269:{:08x}", 0x4600 + i))
            .collect();
        let roster = json!({"armies": [
            {"army": "Armee West Nord", "army_group": null, "battle_plan_orders": 1,
             "plan_executing": false, "division_count": 20, "main_state": 56, "divisions": ids}]});
        struct Detach(Fake, Value);
        impl Tools for Detach {
            fn call(&self, name: &str, args: &Value) -> Result<Value> {
                if name == "hoi4_army_detach" && args.get("request_id").is_some() {
                    let mut after = self.1.clone();
                    after["armies"][0]["division_count"] = json!(14);
                    after["armies"].as_array_mut().unwrap().push(
                        json!({"army": "Army 5", "army_group": null, "battle_plan_orders": 0,
                            "plan_executing": false, "division_count": 6, "main_state": 56}),
                    );
                    self.0.reply("hoi4_armies", after);
                }
                self.0.call(name, args)
            }
        }
        let tf = |name: &str, max: f64, ships: Value| {
            json!({"task_force": name, "mission": {"name": "hold"}, "strength_percent": 100.0,
                "max_strength": max, "ships_by_type": ships})
        };
        let tools = Detach(
            fake(vec![
                ("hoi4_overview", json!({"player": "GER"})),
                ("hoi4_armies", roster.clone()),
                ("hoi4_states", landing("NOR")),
                ("hoi4_convoys", json!({"convoys": {"free": 60.0}})),
                (
                    "hoi4_fleets",
                    json!({"fleets": [{"fleet": "Kriegsmarine", "home_port": {"state_id": 58},
                    "assigned_regions": [], "task_forces": [
                        tf("German Reich Reserve fleet 5", 40.0, json!({"destroyer": 1})),
                        tf("Hochseeflotte", 1280.0, json!({"heavy_cruiser": 2, "destroyer": 4})),
                        tf("Marineschule Kiel", 200.0, json!({"light_cruiser": 2})),
                        tf("Ostseeflotte", 830.0, json!({"battleship": 2})),
                        tf("U-Flottille", 105.0, json!({"submarine": 7})),
                        tf("German Reich Reserve fleet 6", 220.0, json!({"heavy_cruiser": 1}))]}]}),
                ),
            ]),
            roster,
        );
        let plan = json!({
            "invasions": [{"id": "inv_weser_oslo", "from_state": 58, "target_state": 110,
                "target_province": 6115, "armies": ["Armee West Nord"], "fleet": "Kriegsmarine",
                "route_regions": ["Danish Belts", "Eastern North Sea"], "prepare_days": 50,
                "execute_when": "date >= 1950.1.1", "stage_days": 30}],
            "manage": {"invasion_base_divisions": 6}});
        let mut state = State::default();
        // the operation started 40 days ago (its `when` held long before the force was free)
        state
            .done
            .insert("inv:inv_weser_oslo:start".into(), START - 40 * DAY);
        let at = |state: &mut State, d: i64| {
            let now = START + d * DAY;
            invasion_step(clocked(state, now), &tools, &plan, "l", now).unwrap()
        };
        // 1. the landing force first
        let out = at(&mut state, 0).unwrap();
        assert!(
            out.contains("6 divisions of Armee West Nord into their own army"),
            "{out}"
        );
        // 2. its march
        assert_eq!(
            at(&mut state, 1).as_deref(),
            Some("invasion inv_weser_oslo: Army 5 to the port state 58: true Verified")
        );
        // 3. on its way: the whole route and the task forces the route needs, in one turn
        let out = at(&mut state, 2).unwrap();
        assert!(out.contains("route region Danish Belts: true"), "{out}");
        assert!(
            out.contains("route region Eastern North Sea: true"),
            "{out}"
        );
        assert!(out.contains("Hochseeflotte patrol: true"), "{out}");
        assert!(out.contains("Ostseeflotte patrol: true"), "{out}");
        assert!(out.contains("Reserve fleet 5 patrol: true"), "{out}");
        assert!(!out.contains("U-Flottille"), "{out}");
        // R-q19 (J2n, 11 Dec 2026: 'Army 7 to the port state 58: true Verified' with
        // divisions_heading 0, the army never left, 'on its way' 30 days, then the abort): two
        // days after its order the army still stands where it was ordered from: ordered again
        let out = at(&mut state, 3).unwrap();
        assert!(out.contains("Army 5 to the port state 58: true"), "{out}");
        assert!(
            state.military.notes["invasion:inv_weser_oslo"]
                .contains("Army 5 still stands in state 56 2 days after its move to state 58"),
            "{:?}",
            state.military.notes
        );
        // 4. a slow march (it left: state 57): no abort 20 days after the first march order,
        // and the note says where it stands
        let mut moving = tools.1.clone();
        moving["armies"][0]["division_count"] = json!(14);
        moving["armies"].as_array_mut().unwrap().push(
            json!({"army": "Army 5", "army_group": null, "battle_plan_orders": 0,
                "plan_executing": false, "division_count": 6, "main_state": 57}),
        );
        tools.0.reply("hoi4_armies", moving);
        assert_eq!(at(&mut state, 21), None);
        assert!(!state.done.contains_key("inv:inv_weser_oslo:aborted"));
        assert!(state.military.notes["invasion:inv_weser_oslo"]
            .contains("on its way to state 58 (in state 57)"));
        // 5. 30 days after the first march order: the stage clock runs out, and the abort says
        // what each look saw
        assert_eq!(at(&mut state, 32), None);
        assert!(state.done.contains_key("inv:inv_weser_oslo:aborted"));
        let told = state.military.notes["invasion:inv_weser_oslo"].clone();
        assert!(
            told.contains("seen: state 56 from")
                && told.contains("state 57 from")
                && told.contains("ordered again 1 time(s)"),
            "{told}"
        );
    }

    /// t297l3 (6 Dec 2026): at war the order for Oslo was 'order_not_kept' and the landing was
    /// aborted on that one answer. The order names the plan's landing province, a not-kept order
    /// is retried, and an aborted landing restarts (a country with no land border is reached
    /// only by sea).
    #[test]
    fn t297l3_a_landing_not_kept_at_war_is_retried_and_an_abort_restarts() {
        let tools = fake(vec![
            ("hoi4_overview", json!({"player": "GER"})),
            ("hoi4_armies", invader(59, false)),
            ("hoi4_states", landing("NOR")),
        ]);
        let plan = json!({"invasions": [{"id": "p", "from_state": 59, "target_state": 110,
            "target_province": 3321, "armies": ["Seelöwe"], "prepare_days": 50, "stage_days": 10}]});
        let mut state = State {
            war_active: true,
            ..State::default()
        };
        let at = |state: &mut State, d: i64| {
            let now = START + d * DAY;
            invasion_step(clocked(state, now), &tools, &plan, "l", now).unwrap()
        };
        tools.refusing("hoi4_naval_invasion", "order_not_kept");
        let out = at(&mut state, 0).unwrap();
        assert!(out.contains("false order_not_kept"), "{out}");
        assert_eq!(actions(&tools)[0].1["target_province"], 3321);
        assert!(
            !state.done.contains_key("inv:p:aborted"),
            "retried, not aborted"
        );
        assert!(at(&mut state, 3).is_some());
        assert!(!state.done.contains_key("inv:p:aborted"));
        // past stage_days: aborted, then restarted INVASION_RESTART_DAYS later
        at(&mut state, 12);
        assert!(state.done.contains_key("inv:p:aborted"));
        tools.allow();
        assert_eq!(at(&mut state, 14), None, "no restart before 5 days");
        let out = at(&mut state, 18).unwrap();
        assert!(out.contains("from 59 to state 110: true"), "{out}");
        assert!(!state.done.contains_key("inv:p:aborted"));
        assert_eq!(state.done["inv:p:restarts"], 1);
    }

    /// t297m (6 Dec 2026): no order onto Oslo 110 was kept, from 56 or 58; 58 -> 142 was. After
    /// a not-kept order (the tool aimed at every coast of the state) the landing turns to the entry's next `landing_states` coast.
    #[test]
    fn t297m_a_coast_the_game_keeps_no_order_on_gives_way_to_the_next_beach() {
        let tools = fake(vec![
            ("hoi4_overview", json!({"player": "GER"})),
            ("hoi4_armies", invader(59, false)),
            ("hoi4_states", landing("NOR")),
        ]);
        let plan = json!({"invasions": [{"id": "p", "from_state": 59, "target_state": 110,
            "target_province": 3321, "landing_states": [921], "armies": ["Seelöwe"],
            "prepare_days": 50, "stage_days": 30}]});
        let mut state = State::default();
        let at = |state: &mut State, d: i64| {
            let now = START + d * DAY;
            invasion_step(clocked(state, now), &tools, &plan, "l", now).unwrap()
        };
        tools.refusing("hoi4_naval_invasion", "order_not_kept");
        at(&mut state, 0);
        assert_eq!(
            state.done["inv:p:beach"], 1,
            "the landing turns to state 921"
        );
        tools.allow();
        let out = at(&mut state, 3).unwrap();
        assert!(out.contains("from 59 to state 921: true"), "{out}");
        let sent = actions(&tools);
        assert_eq!(sent[1].1["state_id"], 921);
        assert!(sent[1].1.get("target_province").is_none());
        assert_eq!(sent[0].1["target_province"], 3321);
    }

    /// J2o (coordinator 9, 11 Dec 2026): Army 7 walked 57 -> 59 -> 58 and only then the order
    /// went, 50 days of preparation after it. The tool takes the port state as source_state_id
    /// wherever the army stands, so the order goes on the lane's first turn and the walk runs
    /// inside the preparation; the wait is the days the game counts on the order
    /// (hoi4_invasion_gates), and the abort clock runs from the hour it read prepared.
    /// Function-level.
    #[test]
    fn j2o_the_landing_order_goes_at_once_and_waits_on_the_orders_own_preparation() {
        let tools = fake(vec![
            ("hoi4_overview", json!({"player": "GER"})),
            ("hoi4_armies", invader(56, false)),
            ("hoi4_states", landing("NOR")),
        ]);
        let plan = json!({"invasions": [{"id": "p", "from_state": 58, "target_state": 110,
            "target_province": 3171, "armies": ["Seelöwe"], "prepare_days": 50,
            "stage_days": 30, "execute_days": 20}]});
        let mut state = State {
            war_active: true,
            ..State::default()
        };
        let at = |state: &mut State, d: i64| {
            let now = START + d * DAY;
            invasion_step(clocked(state, now), &tools, &plan, "l", now).unwrap()
        };
        // 1. the order on the first turn, from where the army stands, with the port as source
        let out = at(&mut state, 0).unwrap();
        assert!(out.contains("from 58 to state 110: true"), "{out}");
        let sent = actions(&tools);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0].0, "hoi4_naval_invasion");
        assert_eq!(sent[0].1["source_state_id"], 58);
        assert!(state.military.notes["invasion:p"]
            .contains("from state 56 (it walks to the port state 58 while it prepares)"));
        // 2. the game did not walk it: two days on it is sent to the port state by name, once
        let out = at(&mut state, 3).unwrap();
        assert!(out.contains("Seelöwe to the port state 58: true"), "{out}");
        assert!(at(&mut state, 4).is_none());
        assert_eq!(
            actions(&tools)
                .iter()
                .filter(|(n, _)| n == "hoi4_army_move")
                .count(),
            1
        );
        // 3. the wait is the order's own count, not the days since the order
        tools.reply(
            "hoi4_invasion_gates",
            json!({"invasions": [{"landing_province": 3171, "executing": false,
                "preparation_days_done": 12.0}]}),
        );
        assert!(at(&mut state, 20).is_none());
        let told = state.military.notes["invasion:p"].clone();
        assert!(
            told.contains("prepares (12 of 50 days, read from the order")
                && told.contains("on its way to the port state 58"),
            "{told}"
        );
        assert!(!state.done.contains_key("inv:p:ready:Seelöwe"));
        // 4. read prepared on day 60: the execute goes, and the abort clock runs from day 60
        tools.reply(
            "hoi4_invasion_gates",
            json!({"invasions": [{"landing_province": 3171, "executing": false,
                "preparation_days_done": 50.0}]}),
        );
        tools.reply("hoi4_armies", {
            let mut r = invader(58, false);
            r["armies"][0]["battle_plan_orders"] = json!(1);
            r
        });
        tools.refusing("hoi4_army_plan", "plan_not_executable");
        let out = at(&mut state, 60).unwrap();
        assert!(out.contains("executes: false"), "{out}");
        assert_eq!(state.done["inv:p:ready:Seelöwe"], START + 60 * DAY);
        at(&mut state, 75);
        assert!(
            !state.done.contains_key("inv:p:aborted"),
            "15 days after ready"
        );
        at(&mut state, 81);
        assert!(
            state.done.contains_key("inv:p:aborted"),
            "21 days after ready"
        );
    }

    /// J2o: an order drawn from afar that the game refuses for its drawing sends the army to
    /// the port first, as before the order at once. Function-level.
    #[test]
    fn j2o_an_order_refused_from_afar_stages_first() {
        let tools = fake(vec![
            ("hoi4_overview", json!({"player": "GER"})),
            ("hoi4_armies", invader(56, false)),
            ("hoi4_states", landing("NOR")),
        ]);
        let plan = json!({"invasions": [{"id": "p", "from_state": 58, "target_state": 110,
            "target_province": 3171, "armies": ["Seelöwe"], "prepare_days": 50,
            "stage_days": 30}]});
        let mut state = State {
            war_active: true,
            ..State::default()
        };
        let at = |state: &mut State, d: i64| {
            let now = START + d * DAY;
            invasion_step(clocked(state, now), &tools, &plan, "l", now).unwrap()
        };
        tools.refusing("hoi4_naval_invasion", "source_not_coastal");
        let out = at(&mut state, 0).unwrap();
        assert!(out.contains("(army in state 56): false"), "{out}");
        assert!(state.done.contains_key("inv:p:stagefirst"));
        assert!(!state.done.contains_key("inv:p:aborted"));
        tools.allow();
        let out = at(&mut state, 1).unwrap();
        assert!(out.contains("Seelöwe to the port state 58: true"), "{out}");
    }

    /// c13n (6 Dec 2026): the landing force Army 9 (formed 04.14 from Armee West Nord) was owned
    /// by op_weser_nor, the land operation that follows the landing: its march to Kiel was refused
    /// owned_by_operation 21 times, the operation put it in a group and the opening merged 16
    /// divisions into it; no landing order was ever posted. The invasion holds its landing army
    /// until a division is ashore; every other step, an operation included, is refused meanwhile.
    #[test]
    fn c13n_the_invasion_holds_its_landing_army_until_a_division_is_ashore() {
        let roster = json!({"armies": [
            {"army": "Army 9", "army_group": null, "battle_plan_orders": 0, "plan_executing": false,
             "division_count": 6, "main_state": 56},
            {"army": "Armee Dänemark", "army_group": null, "battle_plan_orders": 0,
             "plan_executing": false, "division_count": 5, "main_state": 909}]});
        let tools = fake(vec![
            ("hoi4_overview", json!({"player": "GER"})),
            ("hoi4_armies", roster),
            ("hoi4_states", landing("NOR")),
        ]);
        let plan = json!({
            "invasions": [{"id": "inv_weser_oslo", "from_state": 58, "target_state": 110,
                "target_province": 3171, "armies": ["Armee West Nord"], "prepare_days": 50,
                "execute_when": "date >= 1950.1.1", "stage_days": 30}],
            "operations": [{"id": "op_weser_nor", "formations": [
                {"army": "Armee West Nord (inv_weser_oslo)", "role": "line"},
                {"army": "Armee Dänemark", "role": "line"}]}],
            "manage": {"invasion_base_divisions": 6}});
        let mut state = State::default();
        state.done.insert("inv:inv_weser_oslo:start".into(), START);
        state.done.insert("inv:inv_weser_oslo:formed".into(), START);
        state
            .layout
            .insert("Armee West Nord (inv_weser_oslo)".into(), "Army 9".into());
        // the c13n ownership: the operation's refresh had taken the landing army
        state
            .op_owned
            .insert("Army 9".into(), "op_weser_nor".into());
        assert_eq!(
            landing_owned(&state, &plan)["Army 9"],
            "inv_weser_oslo",
            "held from its forming"
        );
        let now = START + DAY;
        let out = invasion_step(clocked(&mut state, now), &tools, &plan, "l", now).unwrap();
        assert_eq!(
            out.as_deref(),
            Some("invasion inv_weser_oslo: Army 9 to the port state 58: true Verified")
        );
        // an operation's orders on it (op_acting) are refused: its group, a merge into it, a front
        state.op_acting = true;
        for (tool, args) in [
            (
                "hoi4_army_group_create",
                json!({"armies": ["Army 9", "Armee Dänemark"]}),
            ),
            (
                "hoi4_army_merge",
                json!({"source": "Army 12", "target": "Army 9"}),
            ),
            (
                "hoi4_army_front",
                json!({"army": "Army 9", "state_id": 920}),
            ),
        ] {
            let (ok, why) = state.act(&tools, "l", tool, args, "t").unwrap();
            assert!(!ok && why.starts_with("held_by_landing"), "{tool}: {why}");
        }
        state.op_acting = false;
        // a division ashore: the operation takes it over
        state.done.insert("inv:inv_weser_oslo:landed".into(), now);
        assert!(landing_owned(&state, &plan).is_empty());
    }

    /// c15n (6 Dec 2026): five invasion lane turns in 35 days (force 04.15, march 04.24, support
    /// 05.13, order 05.20). The running invasion takes a fast turn every tick; none runs while no
    /// invasion has started (no `when` read every tick).
    #[test]
    fn c15n_a_running_invasion_takes_a_turn_every_tick() {
        let tools = fake(vec![
            ("hoi4_overview", json!({"player": "GER"})),
            ("hoi4_armies", invader(50, false)),
            ("hoi4_states", landing("NOR")),
        ]);
        let plan = json!({"invasions": [{"id": "p", "from_state": 59, "target_state": 110,
            "armies": ["Seelöwe"], "prepare_days": 50, "when": "date >= 1950.1.1"}]});
        let mut state = State::default();
        assert_eq!(
            invasion_fast_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(
            tools.calls.borrow().is_empty(),
            "nothing read while none runs"
        );
        state.done.insert("inv:p:start".into(), START);
        let out = invasion_fast_step(clocked(&mut state, START), &tools, &plan, "l", START)
            .unwrap()
            .unwrap();
        // (no execute_when: the order goes at once, from where the army stands; J2o)
        assert_eq!(
            out,
            "invasion p: Seelöwe from 59 to state 110: true Verified"
        );
    }

    #[test]
    fn no_free_army_waits_and_says_why() {
        let tools = fake(vec![
            ("hoi4_overview", json!({"player": "GER"})),
            (
                "hoi4_armies",
                json!({"armies": [
                {"army": "Armee Nord", "army_group": null, "battle_plan_orders": 1,
                 "plan_executing": true, "division_count": 23, "main_state": 763},
                {"army": "Army 1", "army_group": "Army Group 1", "battle_plan_orders": 0,
                 "plan_executing": false, "division_count": 24, "main_state": 42},
                {"army": "Army 4", "army_group": null, "battle_plan_orders": 0,
                 "plan_executing": false, "division_count": 10, "main_state": 56}]}),
            ),
            ("hoi4_states", landing("NOR")),
        ]);
        let plan = json!({"invasions": [{"id": "x", "from_state": 58, "target_state": 110,
            "armies": ["Missing"], "stage_days": 30}]});
        let mut state = State::default();
        state.layout.insert("Armee Rhein".into(), "Army 4".into());
        assert_eq!(
            invasion_step(clocked(&mut state, START), &tools, &plan, "l", START).unwrap(),
            None
        );
        // the launch rule refuses the start: nothing on the map can land
        assert!(state.military.notes["invasion:x"]
            .starts_with("not yet: landable: no free division"));
        assert!(!state.done.contains_key("inv:x:start"));
        assert!(actions(&tools).is_empty());
    }

    // --- hold_targets (lesson L01) ---------------------------------------------------------

    /// A small war map: Eritrea (1: 101, 102) and home (4: 401) are Italian, Tigray (2: 201,
    /// 202) and Wello (3: 301) Ethiopian; a province's controller is its state's owner unless
    /// `holder` says otherwise. Moves are Verified, with the pre-check's "nothing was sent"
    /// note while `heading`, or refused with `refuse`.
    struct Corridor {
        calls: RefCell<Vec<(String, Value)>>,
        holder: RefCell<HashMap<i64, &'static str>>,
        armies: RefCell<Value>,
        heading: RefCell<bool>,
        refuse: RefCell<Option<&'static str>>,
    }
    const MAP: [(i64, &str, f64, &[i64]); 4] = [
        (1, "ITA", 0.0, &[101, 102]),
        (2, "ETH", 100.0, &[201, 202]),
        (3, "ETH", 200.0, &[301]),
        (4, "ITA", -100.0, &[401]),
    ];
    impl Tools for Corridor {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            self.calls
                .borrow_mut()
                .push((name.to_string(), args.clone()));
            if args.get("request_id").is_some() {
                if name == "hoi4_army_move" {
                    if let Some(code) = *self.refuse.borrow() {
                        return Err(Error::new(code, "refused by the fake"));
                    }
                    if *self.heading.borrow() {
                        return Ok(json!({"receipt": {"status": "Verified", "detail": {
                            "note": "already heading or standing there: nothing was sent"}}}));
                    }
                }
                return Ok(json!({"receipt": {"status": "Verified"}}));
            }
            Ok(match name {
                "hoi4_overview" => json!({"player": "ITA"}),
                "hoi4_armies" => self.armies.borrow().clone(),
                "hoi4_states" => self.states(text(&args["query"])),
                _ => json!({}),
            })
        }
    }
    impl Corridor {
        fn new() -> Self {
            let c = Corridor {
                calls: RefCell::new(Vec::new()),
                holder: RefCell::new(HashMap::new()),
                armies: RefCell::new(json!({})),
                heading: RefCell::new(false),
                refuse: RefCell::new(None),
            };
            c.army(1, false);
            c
        }
        fn army(&self, main_state: i64, risk: bool) {
            *self.armies.borrow_mut() = json!({"armies": [{"army": "Guardia", "division_count": 8,
                "main_state": main_state, "plan_executing": false, "battle_plan_orders": 0,
                "threat": {"share": if risk { 0.8 } else { 0.1 }, "encirclement_risk": risk}}]});
        }
        fn take(&self, province: i64, tag: &'static str) {
            self.holder.borrow_mut().insert(province, tag);
        }
        fn controller(&self, province: i64, owner: &'static str) -> &'static str {
            self.holder
                .borrow()
                .get(&province)
                .copied()
                .unwrap_or(owner)
        }
        fn states(&self, query: &str) -> Value {
            let mut rows = Vec::new();
            for (id, owner, x, provinces) in MAP {
                let controller = self.controller(provinces[0], owner);
                let mut row = json!({"state_id": id, "owner": owner, "controller": controller,
                    "x": x, "z": 0.0});
                if query == id.to_string() {
                    row["provinces"] = provinces
                        .iter()
                        .map(|p| json!({"province": p, "controller": self.controller(*p, owner)}))
                        .collect();
                } else if query == owner || query == controller {
                    let others: Vec<Value> = provinces
                        .iter()
                        .filter(|p| self.controller(**p, owner) != owner)
                        .map(|p| json!({"province": p, "controller": self.controller(*p, owner)}))
                        .collect();
                    if !others.is_empty() {
                        row["provinces_held_by_others"] = json!(others);
                    }
                } else {
                    continue;
                }
                rows.push(row);
            }
            json!({"states": rows})
        }
        /// The moves sent (actions only), as their arguments.
        fn moves(&self) -> Vec<Value> {
            self.calls
                .borrow()
                .iter()
                .filter(|(n, a)| n == "hoi4_army_move" && a.get("request_id").is_some())
                .map(|(_, a)| a.clone())
                .collect()
        }
    }

    fn corridor_plan() -> Value {
        json!({"war": {"enemies": ["ETH"], "supply_first": false, "rest": false},
            "hold_targets": [{"id": "north", "army": "Guardia",
                "provinces": [101, 102, 201, 301]}]})
    }

    /// One hold step at game hour `now` (a fresh tick: its read cache is empty).
    /// The state at game hour `now` (a direct step call stands for a tick at `now`).
    fn clocked(state: &mut State, now: GameHour) -> &mut State {
        state.clock = now;
        state
    }

    fn hold_at(
        state: &mut State,
        tools: &dyn Tools,
        plan: &Value,
        now: GameHour,
    ) -> Option<String> {
        state.clock = now;
        state.pcache = None;
        hold_step(state, tools, plan, "l", now).unwrap()
    }

    fn war_at(state: &mut State, tools: &dyn Tools, plan: &Value, now: GameHour) -> Option<String> {
        state.clock = now;
        super::super::war_step(state, tools, plan, "l", now).unwrap()
    }

    #[test]
    fn a_hold_post_advances_as_the_corridor_provinces_are_taken() {
        let tools = Corridor::new();
        let plan = corridor_plan();
        let mut state = State::default();
        // Eritrea is held, Tigray not yet: the post is the last Eritrean province
        let out = hold_at(&mut state, &tools, &plan, START).unwrap();
        assert!(
            out.starts_with("hold north: Guardia -> province 102 (state 1)"),
            "{out}"
        );
        let first = &tools.moves()[0];
        assert_eq!(
            (&first["army"], &first["state_id"], &first["province_id"]),
            (&json!("Guardia"), &json!(1), &json!(102))
        );
        assert_eq!(state.war_guard.get("Guardia"), Some(&1));
        assert!(holding(&state, "Guardia"));
        // the provinces' states were learned once (map facts)
        assert_eq!(state.military.province_state.get(&301), Some(&3));
        // nothing changes within the day: no order
        assert_eq!(hold_at(&mut state, &tools, &plan, START + 6), None);
        // Tigray's province is taken: the post moves forward at once, not a day later
        tools.take(201, "ITA");
        let out = hold_at(&mut state, &tools, &plan, START + 8).unwrap();
        assert!(
            out.starts_with("hold north: Guardia -> province 201 (state 2)"),
            "{out}"
        );
        assert_eq!(tools.moves().len(), 2);
        assert_eq!(
            state.war_guard.get("Guardia"),
            Some(&2),
            "the binding follows the post"
        );
        tools.take(301, "ITA");
        hold_at(&mut state, &tools, &plan, START + 10).unwrap();
        assert_eq!(tools.moves()[2]["state_id"], 3);
        assert_eq!(tools.moves()[2]["province_id"], 301);
    }

    #[test]
    fn a_lost_province_behind_the_post_pulls_the_post_back() {
        let tools = Corridor::new();
        tools.take(201, "ITA");
        tools.take(301, "ITA");
        let plan = corridor_plan();
        let mut state = State::default();
        hold_at(&mut state, &tools, &plan, START).unwrap();
        assert_eq!(tools.moves()[0]["province_id"], 301);
        // Ethiopia retakes an Eritrean province behind the army: retaken first
        tools.take(102, "ETH");
        let out = hold_at(&mut state, &tools, &plan, START + 3).unwrap();
        assert!(
            out.contains("-> province 102 (state 1), province 102 behind the post is lost"),
            "{out}"
        );
        assert_eq!(tools.moves().len(), 2);
        // two lost behind the front: the rearmost first
        tools.take(201, "ETH");
        tools.take(101, "ETH");
        hold_at(&mut state, &tools, &plan, START + 5).unwrap();
        assert_eq!(tools.moves()[2]["province_id"], 101);
        // everything lost: no post, the player is woken
        tools.take(301, "ETH");
        tools.take(102, "ETH");
        assert_eq!(hold_at(&mut state, &tools, &plan, START + 7), None);
        assert_eq!(tools.moves().len(), 3);
        let alarms = take_alarms(&mut state);
        assert_eq!(alarms[0]["reason"], "hold_lost:north");
    }

    #[test]
    fn a_verified_move_waiting_in_port_is_not_sent_again_every_day() {
        // shakedown 10 Nov 2026: G_afar_a's move to 8043 went out 20 times while its division
        // waited in Massaua for the sea transfer (the receipt shows no heading until it sails)
        struct Port(Corridor);
        impl Tools for Port {
            fn call(&self, name: &str, args: &Value) -> Result<Value> {
                if name == "hoi4_army_move" && args.get("request_id").is_some() {
                    self.0
                        .calls
                        .borrow_mut()
                        .push((name.to_string(), args.clone()));
                    return Ok(json!({"receipt": {"status": "Verified", "detail": {
                        "divisions": 1, "divisions_heading": 0, "sea_transfer_unverified": true,
                        "under_way_by_other_route": false,
                        "note": "every division waits in an own port: a sea transfer shows no heading until it lands"}}}));
                }
                self.0.call(name, args)
            }
        }
        let tools = Port(Corridor::new());
        let plan = corridor_plan();
        let mut state = State::default();
        assert!(hold_at(&mut state, &tools, &plan, START).is_some());
        assert_eq!(tools.0.moves().len(), 1);
        for day in 1..10 {
            assert_eq!(hold_at(&mut state, &tools, &plan, START + day * DAY), None);
        }
        assert_eq!(
            tools.0.moves().len(),
            1,
            "no re-order while it waits in port"
        );
        // after HOLD_RECHECK the order is checked again (the tool's pre-check settles it)
        hold_at(&mut state, &tools, &plan, START + 10 * DAY + 1);
        assert_eq!(tools.0.moves().len(), 2);
        assert!(move_under_way(
            &json!({"divisions": 6, "divisions_heading": 2, "note": ""})
        ));
        assert!(!move_under_way(
            &json!({"divisions": 6, "divisions_heading": 0, "note": ""})
        ));
    }

    #[test]
    fn a_move_the_pre_check_reports_under_way_is_not_sent_again() {
        let tools = Corridor::new();
        let plan = corridor_plan();
        let mut state = State::default();
        hold_at(&mut state, &tools, &plan, START).unwrap();
        assert_eq!(tools.moves().len(), 1);
        // a day later the sent move is checked once more: the pre-check says it is under way
        *tools.heading.borrow_mut() = true;
        assert_eq!(
            hold_at(&mut state, &tools, &plan, START + DAY),
            None,
            "no input: no action"
        );
        assert_eq!(tools.moves().len(), 2);
        assert!(state.military.notes["hold:north"].contains("already heading or standing there"));
        // then never again while the post stands, whatever the days
        for day in 2..9 {
            hold_at(&mut state, &tools, &plan, START + day * DAY);
        }
        // a listed province ahead of the post changing hands is looked at at once, but the
        // post stands: still not sent again
        tools.take(301, "ENG");
        hold_at(&mut state, &tools, &plan, START + 9 * DAY + 1);
        assert_eq!(
            state.military.hold_seen["north"],
            "101:ITA 102:ITA 201:ETH 301:ENG "
        );
        assert_eq!(tools.moves().len(), 2);
        // a new post is ordered again
        tools.take(201, "ITA");
        hold_at(&mut state, &tools, &plan, START + 9 * DAY + 3);
        assert_eq!(tools.moves().len(), 3);
        assert_eq!(tools.moves()[2]["province_id"], 201);
    }

    #[test]
    fn the_failure_ledger_stops_a_refused_hold_move_and_wakes_the_player() {
        let tools = Corridor::new();
        *tools.refuse.borrow_mut() = Some("input_readback_failed");
        let plan = corridor_plan();
        // a war runs: the hold's march rests on the war's scale
        let mut state = State {
            war_active: true,
            ..State::default()
        };
        for day in 0..2 {
            let out = hold_at(&mut state, &tools, &plan, START + day * DAY).unwrap();
            assert!(out.contains("false input_readback_failed"), "{out}");
        }
        assert_eq!(tools.moves().len(), 2);
        assert!(take_alarms(&mut state).is_empty());
        // F77 (live zre3: one refused move sent 16 times): a war order the game refused twice
        // in a row goes no third time while nothing it depends on changed, and the player is
        // woken once when it is first held back
        for day in 2..=10 {
            let _ = hold_at(&mut state, &tools, &plan, START + day * DAY);
        }
        assert_eq!(tools.moves().len(), 2);
        let alarms = take_alarms(&mut state);
        assert!(!alarms.is_empty() && alarms.len() <= 2, "{alarms:?}");
    }

    #[test]
    fn the_war_step_never_retasks_a_held_army() {
        // without a hold the war step sends the army at the nearest Ethiopian state
        let tools = Corridor::new();
        let plan = corridor_plan();
        let mut free = State::default();
        let out = war_at(&mut free, &tools, &json!({"war": plan["war"]}), START).unwrap();
        assert!(
            out.starts_with("war front and offensive Guardia -> state 2"),
            "{out}"
        );
        // held: no order for it, also when an own province is lost (no retake draw either)
        let tools = Corridor::new();
        let mut state = State::default();
        state.war_assign.insert("Guardia".into(), 2);
        state.war_stage.insert("Guardia".into(), 1);
        hold_at(&mut state, &tools, &plan, START).unwrap();
        assert!(state.war_assign.is_empty() && state.war_stage.is_empty());
        let before = tools.calls.borrow().len();
        assert_eq!(war_at(&mut state, &tools, &plan, START + 1), None);
        tools.take(101, "ETH");
        assert_eq!(war_at(&mut state, &tools, &plan, START + 2), None);
        let sent: Vec<(String, Value)> = tools.calls.borrow()[before..]
            .iter()
            .filter(|(_, a)| a.get("request_id").is_some())
            .cloned()
            .collect();
        assert!(sent.is_empty(), "{sent:?}");
        assert!(!state.war_assign.contains_key("Guardia"));
    }

    #[test]
    fn until_releases_the_army_back_to_its_guard_post() {
        let tools = Corridor::new();
        let t0 = date_hour("1936.5.1").unwrap();
        let plan = json!({"war": {"enemies": ["ETH"], "supply_first": false, "rest": false},
            "army_layout": [{"name_hint": "guard_eritrea", "state": 4, "role": "guard",
                "templates": ["Fanteria"], "count": 2, "guard_states_in_order": [4]}],
            "hold_targets": [{"id": "north", "army": "guard_eritrea",
                "provinces": [101, 102, 201], "when": "date:1936.5.1", "until": "date:1936.6.1"}]});
        let mut state = State::default();
        state
            .layout
            .insert("guard_eritrea".into(), "Guardia".into());
        state.war_guard.insert("Guardia".into(), 4);
        state.war_stage.insert("guard:Guardia".into(), 2);
        // before `when`: not held, the guard post stands
        assert_eq!(hold_at(&mut state, &tools, &plan, t0 - DAY), None);
        assert!(!holding(&state, "Guardia"));
        hold_at(&mut state, &tools, &plan, t0).unwrap();
        assert_eq!(
            state.war_guard.get("Guardia"),
            Some(&1),
            "the hold replaces the guard post"
        );
        assert_eq!(war_at(&mut state, &tools, &plan, t0 + 1), None);
        // `until` holds: back to the guard post, which the war step orders at once
        let t1 = date_hour("1936.6.1").unwrap();
        assert_eq!(hold_at(&mut state, &tools, &plan, t1), None);
        assert!(!holding(&state, "Guardia"));
        assert_eq!(state.war_guard.get("Guardia"), Some(&4));
        assert!(state.done.contains_key("hold:north:released"));
        assert!(state.military.notes["hold:north"].contains("back to its guard post, state 4"));
        let out = war_at(&mut state, &tools, &plan, t1).unwrap();
        assert!(
            out.starts_with("war guard move Guardia -> state 4"),
            "{out}"
        );
        // over for good, also after a restart
        let mut fresh = restarted(&state, t1 + DAY);
        assert_eq!(hold_at(&mut fresh, &tools, &plan, t1 + DAY), None);
        assert!(!holding(&fresh, "Guardia"));
        assert_eq!(tools.moves().len(), 2);
    }

    #[test]
    fn a_held_army_in_a_pocket_is_left_to_the_war_steps_fall_back() {
        let tools = Corridor::new();
        let plan = corridor_plan();
        let mut state = State::default();
        tools.army(1, true);
        // at risk of encirclement: bound, but no hold order
        assert_eq!(hold_at(&mut state, &tools, &plan, START), None);
        assert!(tools.moves().is_empty());
        assert!(holding(&state, "Guardia"));
        assert!(state.military.notes["hold:north"].contains("pocket fall-back owns it"));
        // the war step's fall-back moves it to the nearest fully held own state
        let out = war_at(&mut state, &tools, &plan, START + 1).unwrap();
        assert!(out.starts_with("war pocket Guardia"), "{out}");
        assert_eq!(tools.moves()[0]["state_id"], 4);
        assert!(tools.moves()[0].get("province_id").is_none());
        // while it falls back the hold sends nothing
        tools.army(4, false);
        for hour in [DAY, 2 * DAY] {
            assert_eq!(hold_at(&mut state, &tools, &plan, START + hour), None);
        }
        assert_eq!(tools.moves().len(), 1);
        // the fall-back is over: the post is ordered again
        let out = hold_at(&mut state, &tools, &plan, START + 4 * DAY).unwrap();
        assert!(
            out.starts_with("hold north: Guardia -> province 102"),
            "{out}"
        );
    }

    #[test]
    fn the_tick_binds_holds_before_the_war_step() {
        let tools = Corridor::new();
        let plan = corridor_plan();
        let mut state = State::default();
        let out = tick(&mut state, &tools, &plan, "l", START).unwrap();
        assert!(
            matches!(&out, Tick::Acted(s) if s.starts_with("hold north: Guardia -> province 102")),
            "{out:?}"
        );
        // the next ticks leave the army to the hold: the war step sends it nowhere
        tick(&mut state, &tools, &plan, "l", START + 1).unwrap();
        assert_eq!(tools.moves().len(), 1);
        assert!(!tools
            .calls
            .borrow()
            .iter()
            .any(|(n, a)| a["army"] == "Guardia"
                && a.get("request_id").is_some()
                && n != "hoi4_army_move"));
    }

    #[test]
    fn at_war_a_task_force_no_plan_covers_takes_the_mission_its_composition_calls_for() {
        let tfs = |wolf: &str, main: &str| {
            json!({"fleets": [
                {"fleet": "Raiders", "admiral": "A", "home_port": {"state_id": 2},
                 "assigned_regions": [{"key": "North Atlantic", "name": "North Atlantic"}],
                 "task_forces": [
                    {"task_force": "Wolf", "mission": {"name": wolf}, "strength_percent": 100.0,
                     "ships_by_type": {"submarine": 8}},
                    {"task_force": "Main", "mission": {"name": main}, "strength_percent": 100.0,
                     "ships_by_type": {"battleship": 2, "destroyer": 4}}]},
                {"fleet": "Coast", "admiral": "B", "home_port": {"state_id": 9},
                 "assigned_regions": [],
                 "task_forces": [
                    {"task_force": "Screens", "mission": {"name": "hold"}, "strength_percent": 100.0,
                     "ships_by_type": {"destroyer": 6}},
                    {"task_force": "Hurt", "mission": {"name": "hold"}, "strength_percent": 70.0,
                     "ships_by_type": {"submarine": 3}}]}]})
        };
        let tools = fake(vec![
            ("hoi4_fleets", tfs("hold", "hold")),
            (
                "hoi4_wars",
                json!({"wars": {"at_war": false, "enemies": []}}),
            ),
        ]);
        let plan = json!({"navy": {"posture": "blue_water"}});
        let mut state = State::default();
        // in peace every task force waits in port
        assert_eq!(
            navy_step(&mut state, &tools, &plan, "l", START).unwrap(),
            None
        );
        assert!(actions(&tools).is_empty());
        tools.reply(
            "hoi4_wars",
            json!({"wars": {"at_war": true, "enemies": ["ENG"]}}),
        );
        let now = START + 4 * DAY;
        assert_eq!(
            navy_step(&mut state, &tools, &plan, "l", now).unwrap().as_deref(),
            Some("navy: Wolf (Raiders) hold -> convoy_raiding by its composition (no planned mission): true Verified")
        );
        tools.reply("hoi4_fleets", tfs("convoy_raiding", "hold"));
        assert_eq!(
            navy_step(&mut state, &tools, &plan, "l", now).unwrap().as_deref(),
            Some("navy: Main (Raiders) hold -> strike_force by its composition (no planned mission): true Verified")
        );
        tools.reply("hoi4_fleets", tfs("convoy_raiding", "strike_force"));
        // the screens' fleet holds no sea region: named, not guessed; a damaged task force waits
        assert_eq!(
            navy_step(&mut state, &tools, &plan, "l", now).unwrap(),
            None
        );
        let note = &state.military.notes["navy_composition"];
        assert!(note.contains("Screens (Coast, patrol)"), "{note}");
        assert!(!note.contains("Hurt"), "{note}");
        assert_eq!(actions(&tools).len(), 2);
        // a task force the plan names is the plan's (its when may not hold yet)
        let mut state = State::default();
        let planned = json!({"navy": {"fleets": [{"fleet": "Raiders",
            "missions": [{"mission": "convoy_escort", "when": "date >= 1950.1.1"}]}]}});
        tools.reply("hoi4_fleets", tfs("hold", "hold"));
        let before = actions(&tools).len();
        assert_eq!(
            navy_step(&mut state, &tools, &planned, "l", now).unwrap(),
            None
        );
        assert_eq!(actions(&tools).len(), before);
        // the plan can leave them with a reason
        let mut state = State::default();
        let off = json!({"navy": {"by_composition": false, "by_composition_why": "ports only"}});
        assert_eq!(navy_step(&mut state, &tools, &off, "l", now).unwrap(), None);
        assert!(state.military.notes["navy_composition"].contains("ports only"));
    }
    /// J3b fault C (11 Dec 2026: Army 5, the Oslo landing army, kept a land front on [42] with an
    /// offensive into state 8 beside its invasion order; it stood in 42 'on its way to the port
    /// state 58' through the preparation and the execute was clicked 15 times
    /// plan_not_executable): the landing army's foreign order is deleted, and a prepared army
    /// away from the port is sent there, said so, instead of an execute click.
    #[test]
    fn j3b_a_landing_army_has_one_owner_and_is_not_executed_away_from_its_port() {
        let tools = fake(vec![
            ("hoi4_overview", json!({"player": "GER"})),
            ("hoi4_armies", invader(50, false)),
            ("hoi4_states", landing("ENG")),
            (
                "hoi4_fleets",
                json!({"fleets": [{"fleet": "Hochseeflotte", "task_forces": [
                {"task_force": "TF 2", "mission": {"name": "patrol"}, "strength_percent": 100.0}]}]}),
            ),
        ]);
        let plan = json!({
            "invasions": [
                {"id": "sealion", "from_state": 59, "target_state": 120, "target_province": 3320,
                 "armies": ["Seelöwe"], "fleet": "Hochseeflotte", "when": "",
                 "prepare_days": 10}],
            "navy": {"posture": "blue_water",
                     "fleets": [{"fleet": "Hochseeflotte", "missions": [{"mission": "patrol"}]}]}});
        let mut state = State::default();
        let mut out = None;
        for _ in 0..4 {
            out = invasion_step(clocked(&mut state, START), &tools, &plan, "l", START).unwrap();
            if out
                .as_deref()
                .is_some_and(|o| o.contains("from 59 to state 120: true"))
            {
                break;
            }
        }
        assert!(out.is_some_and(|o| o.contains("from 59 to state 120: true")));
        // prepared, standing in 42 with a land front of a second owner on [42]
        let roster = |foreign: bool| {
            let mut r = invader(42, false);
            let mut plan = vec![json!({"id": 350, "kind": "kind_3", "line": {"states": [120]}})];
            if foreign {
                plan.insert(
                    0,
                    json!({"id": 338, "kind": "front", "line": {"states": [42]},
                    "offensives": [{"id": 341, "target": {"states": [8]}}]}),
                );
            }
            r["armies"][0]["battle_plan_orders"] = json!(plan.len());
            r["armies"][0]["plan"] = json!(plan);
            r
        };
        tools.reply("hoi4_armies", roster(true));
        tools.refusing("hoi4_army_plan", "plan_not_executable");
        let mut said = Vec::new();
        for d in 10..14 {
            let now = START + d * DAY;
            if d == 11 {
                tools.allow();
                tools.reply("hoi4_armies", roster(false));
                tools.refusing("hoi4_army_plan", "plan_not_executable");
            }
            if let Some(o) =
                invasion_step(clocked(&mut state, now), &tools, &plan, "l", now).unwrap()
            {
                said.push(o);
            }
        }
        let sent = actions(&tools);
        let executes = sent
            .iter()
            .filter(|(n, a)| n == "hoi4_army_plan" && a["execute"] == json!(true))
            .count();
        let deleted = sent
            .iter()
            .any(|(n, a)| n == "hoi4_army_plan" && a["delete_order"] == json!(338));
        let to_port = sent
            .iter()
            .any(|(n, a)| n == "hoi4_army_move" && a["state_id"] == json!(59));
        assert!(
            executes == 0 && deleted && to_port,
            "{executes} {deleted} {to_port}: {said:?}"
        );
        assert!(
            said.iter()
                .any(|s| s.contains("not in the port state 59: no execute")),
            "{said:?}"
        );
    }

    /// J3d item 3 (11 Dec 2026: the Oslo landing was clicked 15 days running, each refused
    /// plan_not_executable, with no word to the stage writer): a prepared landing at its port
    /// that the game will not sail is raised failing once, with the game's reason and the land
    /// routes the plan names, and the execute goes every third day after, not daily.
    #[test]
    fn j3d_a_landing_that_does_not_sail_is_raised_once_not_clicked_daily() {
        let tools = fake(vec![
            ("hoi4_overview", json!({"player": "GER"})),
            ("hoi4_armies", invader(59, false)),
            ("hoi4_states", landing("NOR")),
        ]);
        let plan = json!({
            "invasions": [
                {"id": "weser", "from_state": 59, "target_state": 120, "target_province": 3320,
                 "armies": ["Seelöwe"], "when": "", "prepare_days": 10}],
            "operations": [{"id": "op_norway_land", "front": {"states": [120, 121]}},
                           {"id": "op_france", "front": {"states": [16]}}]});
        let mut state = State {
            war_active: true,
            ..State::default()
        };
        for _ in 0..4 {
            let out = invasion_step(clocked(&mut state, START), &tools, &plan, "l", START).unwrap();
            if out.is_some_and(|o| o.contains("to state 120: true")) {
                break;
            }
        }
        tools.reply("hoi4_armies", {
            let mut r = invader(59, false);
            r["armies"][0]["battle_plan_orders"] = json!(1);
            r["armies"][0]["plan"] =
                json!([{"id": 350, "kind": "kind_3", "line": {"states": [120]}}]);
            r
        });
        tools.refusing("hoi4_army_plan", "plan_not_executable");
        for d in 10..22 {
            let now = START + d * DAY;
            let _ = invasion_step(clocked(&mut state, now), &tools, &plan, "l", now).unwrap();
        }
        let executes = actions(&tools)
            .iter()
            .filter(|(n, a)| n == "hoi4_army_plan" && a["execute"] == json!(true))
            .count();
        assert!(
            (2..=5).contains(&executes),
            "{executes} execute clicks in 12 days"
        );
        assert!(state.done.contains_key("inv:weser:notsailing"));
        assert_eq!(
            land_routes(&plan, Some(120)),
            vec!["op_norway_land".to_string()]
        );
    }
}

/// Game days until a refused promotion can be paid: the refusal names the cost and the command
/// power held ("costs 40 command power and 2 are held"); command power grows by about 0.4 a day
/// (BASE_COMMAND_POWER_GAIN). At least 7 days, and 7 when the refusal names no numbers. A 7-day
/// retry repeated the refusal five times a field marshal (pm1, 17 Nov 2026).
pub(super) fn cp_wait_days(why: &str) -> i64 {
    let numbers: Vec<f64> = why
        .split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .filter_map(|w| w.trim_matches('.').parse::<f64>().ok())
        .collect();
    match (numbers.first(), numbers.get(1)) {
        (Some(cost), Some(held)) if cost > held => (((cost - held) / 0.4).ceil() as i64).max(7),
        _ => 7,
    }
}

#[cfg(test)]
mod cp_wait_tests {
    #[test]
    fn a_refused_promotion_waits_until_the_power_has_grown() {
        assert_eq!(super::cp_wait_days("insufficient_command_power: Promoting Fedor von Bock to field marshal costs 40 command power and 2 are held; nothing was changed"), 95);
        assert_eq!(
            super::cp_wait_days(
                "insufficient_command_power: costs 40 command power and 39.5 are held"
            ),
            7
        );
        assert_eq!(super::cp_wait_days("insufficient_command_power"), 7);
    }
}
