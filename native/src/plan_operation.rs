//! The operation step: a large land war carried by drawn and executed battle plans (plan key
//! `operations`, one entry per operation).
//!
//! The game's own AI takes Poland in seven weeks with one army-group front on the border and one
//! offensive whose target line spans the country, executed on the declaration; per-army order
//! cascades and single-province strikes lose (beds e1b-e1h and Italy i23a, 18 Nov 2026). This
//! step does what the AI does and nothing else:
//!
//! - OWNERSHIP: from `prepare_from` until every enemy is out of the war the operation owns its
//!   formation armies, its hold armies and their army groups. [`guard`] refuses every other
//!   step's land order on an owned name (no move, regroup, exercise, strike, guard post or retake
//!   reaches them); the war step and the layout step do not see them at all.
//! - PREPARE (a reconciler, one order per call inside the war burst): exercises stopped, the
//!   group formed when its line armies have none, line armies without orders of their own, then
//!   each mobile and wing army's front and offensive, the group's front and its one offensive
//!   through the target line, each hold's front. Every call compares the wanted orders with the
//!   battle-plan read-back (`hoi4_armies` plan) and acts only on a difference; an offensive whose
//!   target misses the line is cleared and drawn again at most twice.
//! - EXECUTE in the tick `execute_on` holds (the declaration step is chained in front of this
//!   step in the same tick): the group and every mobile and wing army, never a hold; the
//!   executing flag is read back and an attacker found not executing is executed again.
//! - ADVANCE: every two game days the line's states are counted; when all are held or none was
//!   gained for `stall_days` (7) the next line is drawn: the plan's next phase line, else the one
//!   enemy state with the most victory points per distance. A mobile or wing army follows the
//!   operation's line once its own line is held.
//! - FAR LINE (`offensive.deep: true`): the group's one offensive is drawn once, in peace, at the
//!   far side of what must fall (see `far_line`: behind the states that hold DEEP_SHARE of the
//!   enemies' victory points), so no second arrow is ever needed; the plan's phase lines are not
//!   used, the war's progress is every enemy province taken, and a war that took none for
//!   `stall_days` turns the group's arrow on the touching states with the most points in one place.
//! - REPLACE, NEVER ADD (`replace_arrows: true`): an arrow that misses its unit's line is deleted
//!   alone (hoi4_army_plan delete_order: the front and its planning bonus stay) before the new
//!   one is drawn; at war, an arrow that will not delete alone clears the unit's orders once and
//!   the front and the arrow are drawn again. Without it a changed line adds an arrow, and the
//!   game gives a second arrow on one front no divisions.
//! - REGROUP AT WAR (`regroup_at_war: true`): the group is formed again with the line armies
//!   outside it while the country fights someone else, as long as the operation's own enemies are
//!   not at war with us; never with an army another running operation owns or one standing in
//!   contact with an enemy (see `in_contact`). Without it the regroup runs only at full peace.
//! - TWO GROUPS (`group_cap`): more line armies than one field marshal commands fight in two
//!   groups split by geography, each with ONE front on its own piece of the border and one
//!   offensive through its side of every line (see `Split`).
//! - RESERVES (`reserve_orders: true`): each `reserve` row's army is owned and gets a standing
//!   order (a march to its station, then a fallback line or an area defence there) until its
//!   release (see `reserves`).
//! - FINISH: every enemy out of the war: the attack orders are cleared, the `redeploy` rows move
//!   their armies as whole armies to the next theatre (see `redeploy`), and
//!   `on_capitulation.next` starts its PREPARE at once.
//!
//! State lives in the persisted done-memory (`op:<id>:...` keys), so a restart resumes.
use super::{ints, item_id, list, strings, text, GameHour, State, Tools, Truth, DAY};
use crate::error::Result;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

#[path = "plan_operation/air_gate.rs"]
mod air_gate;
#[path = "plan_operation/capacity.rs"]
mod capacity;
#[path = "plan_operation/ground.rs"]
mod ground;
/// The operational judge (L2): progress against the plan's need, `operation_failing` rows.
#[path = "plan_judge.rs"]
pub(super) mod judge;
#[path = "plan_operation/pace.rs"]
mod pace;
#[path = "plan_operation/ready.rs"]
mod ready;
#[path = "plan_operation/weather_gate.rs"]
mod weather_gate;

/// Game days without a gain on the line before the next line is drawn.
const STALL_DAYS: i64 = 7;
/// Game hours between two progress counts of an executing operation.
const CHECK_HOURS: GameHour = 2 * DAY;
/// Clear-and-redraws of one unit's orders for one line.
const REDRAWS: i64 = 2;
/// Share of a line's states an offensive's target must cover.
const COVER: f64 = 0.8;
/// Game hours a line army may stand at war without an executing order of its own before it
/// gets its own front and offensive.
const SOLO_AFTER: GameHour = 2 * DAY;
/// States in a solo line army's objective line.
const SOLO_STATES: usize = 2;
/// Organisation share under which a strike formation opens no new strike (qc4: strikes at
/// 17-31% organisation took nothing and cost 1:1), and the days it waits for it at most.
const STRIKE_WORN: f64 = 0.4;
const STRIKE_REST_DAYS: f64 = 3.0;
/// Divisions of a driven infantry army that strike from one province.
const STACK_INFANTRY: i64 = 4;
/// Tries to rename a formed army to its plan name.
/// Renames an operation's prepare sends: none. A name is cosmetic: the operation orders a formed
/// army under the game's name (bound by identity in `state.layout`) and the layout's own name step
/// renames it when the executor has nothing else to do. Every rename in the prepare cost ~5 s, a
/// game day before the war at speed 3, and half of them failed (qc5: five renames, all failed).
const RENAME_TRIES: i64 = 0;
/// Supply percent under which a strike formation opens no new strike.
const STRIKE_SUPPLY: f64 = 20.0;
/// War days a line army may stand in one state before it is driven by objectives.
const STUCK_DAYS: i64 = 7;
/// States in a rolling contact line of the operation's group.
const ROLL_STATES: usize = 3;
/// Game days without a gain before a rolling contact line rolls on.
const ROLL_STALL_DAYS: i64 = 4;
/// Game days a wing stands at war with no state of its line taken and no division across the
/// border before it gives the first state of its line up to the group's plan and attacks the next
/// one (qv1, rs5, qv2, 19 Nov 2026: Armee Nord's 17 divisions stood 14-21 days in East Prussia on
/// the save's arrow at Danzig and Gdynia, none of them in Poland, while the group fought alone).
const WING_STALL_DAYS: i64 = 5;
/// Game days an army rests from the operation's refinements at war (width thinning, an echelon fed
/// into it, an opening send, a supply stop) once one acted on it (`refine_days` on the
/// operation): each change takes divisions off their orders or stops the plan, so it acts at most
/// once in this many days per army (w92c, 28 Nov 2026: 13 detach and merge orders in 28 days moved
/// some 76 divisions between armies, each arriving with planning 0, while 14% of the divisions
/// fought).
const REFINE_DAYS: i64 = 5;
/// The far line (`offensive.deep`): the share of the enemies' victory points the line must lie
/// behind (the surrender limit, 0.8 at the base, with margin: Poland stood at 0.81 for weeks
/// without capitulating on the bed, b38f/b38g), the depth band of its states (a share of the
/// enemy's depth) and the sideways gap under which the nearer of two states gives way.
const DEEP_SHARE: f64 = 0.95;
const DEEP_BAND: f64 = 0.3;
const DEEP_GAP: f64 = 1.0 / 6.0;
/// Map distance within which the states of a stalled far line's next target lie together.
const DEEP_CLUSTER: f64 = 45.0;
/// Game days a strike formation keeps one objective before it turns to the next (qc1: at 4 the
/// column flipped between Warsaw and Krakow every four days and took neither).
const STRIKE_MAX_DAYS: f64 = 10.0;

/// Exact province lists to the army order tools (engineer 74, design only; OFF until the module's `orders` and
/// `orders2` families pass S4-ORDERS and S5-PLAN). When on, the operation's keys would map to in-process commands
/// through the EXISTING tools, the mouse path staying the fallback:
/// - `front` (a formation's own line) -> `hoi4_army_front` with `provinces` (the side_line/solo_line province ids) or
///   `against` + `own_states`: `orders2.new_root` (split 0) on an empty plan, then `orders.new_front` per chain;
///   `replace_arrows` / a changed line -> `replace_order` (`orders.set_path`, keeps the id and the planning bonus).
/// - `offensive` / `f["target"]` / `path_states` -> `hoi4_army_offensive` with `target_provinces`: with `armour` or
///   `spearheads(op)` `spearhead:true` (`orders2.spearhead` under the front's id); a moved target ->
///   `replace_order` (`orders.set_path`); a new plain offensive stays on the stroke (no command mapped yet).
/// - `execute_on` -> `orders.execute` (id 0 = the whole plan); `execution` (careful/balanced/rush) stays on the bar
///   (no command mapped yet).
/// - `reserve_orders` / hold groups' fallback -> `hoi4_army_fallback` with `provinces` (`orders2.fallback`).
/// - `group_cap` / hand-overs between formations -> `orders2.unassign` + `orders2.assign` (divisions to an order,
///   no new army, no general churn); area defence and naval invasion keep the mouse path.
#[allow(dead_code)]
const IN_PROCESS_PLAN_ARGS: bool = false;

/// Land order tools another step may not send for an owned army (by its `army` argument).
const LAND_ORDERS: [&str; 11] = [
    "hoi4_army_move",
    "hoi4_army_front",
    "hoi4_army_offensive",
    "hoi4_army_plan",
    "hoi4_army_fallback",
    "hoi4_army_area_defense",
    "hoi4_army_attack",
    "hoi4_army_gather",
    "hoi4_army_assign_plan",
    "hoi4_army_split",
    "hoi4_army_rename",
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Role {
    Group,
    Line,
    Mobile,
    /// a mobile formation with `drive: "strike"`: no battle plan; at war the strike engine
    /// moves it as one column on its line's victory points (plan_strike.rs)
    Strike,
    Wing,
    Hold,
}

/// One unit the operation orders: an army or an army group, by its game name.
#[derive(Clone, Debug)]
struct Unit {
    name: String,
    role: Role,
    /// the armies of a hold group (cleared of own orders: an army with own orders ignores its
    /// group's front, o1a: Armee West Mitte stayed on the Polish border)
    members: Vec<String>,
    enemy: String,
    own_states: Vec<i64>,
    click: Option<i64>,
    line: Vec<i64>,
    anchor: Option<i64>,
    /// an armour formation on its own front whose attack is the game's spearhead order painted
    /// through `line` (the owner's war model, 19 Nov 2026), not the strike engine's direct moves
    spear: bool,
    /// one of two army groups of an operation with `group_cap` (true: the low side of the split
    /// axis): its own piece of the front's states and of every line
    side: Option<bool>,
    /// the side names its own enemy (`front.low`/`front.high`): the plain click takes that
    /// country's whole border piece, no drag along the own states
    own_enemy: bool,
    /// an arm of a closed pocket (`spear_pockets`): it holds the ring, its orders stay as they are
    ring: bool,
    /// the ground model's axis (`axis_by: "terrain"`): (province, its state) from the start, for
    /// the in-process spearhead and set-path commands
    path: Vec<(i64, i64)>,
    /// BORDER FRONTS (`front.enemies`): the other enemies whose border pieces the unit's front
    /// takes by command, one plan root each, each with its own deep offensive
    enemies: Vec<String>,
}

fn key(id: &str, what: &str) -> String {
    format!("op:{id}:{what}")
}

/// The declaration of the operation's war is due and waits for its prepare (set by the
/// diplomacy step). From then on a secondary step that has had its try (a mobile formation's
/// assembly, a march to its start state) no longer holds the war: the formation fights with what
/// it has and the rest inside its own army (qs1, qu2, qv2, 19 Nov 2026: one failing detach of
/// Panzergruppe Nord held the declaration to 18-21 September, qv1 declared on the 2nd).
fn due(state: &State, id: &str) -> bool {
    state.done.contains_key(&key(id, "due"))
}

/// Marks the declaration against the operation `id` as due (see `due`).
pub(super) fn mark_due(state: &mut State, id: &str, now: GameHour) {
    state.done.entry(key(id, "due")).or_insert(now);
}

fn op_id(op: &Value, index: usize) -> String {
    item_id(op).unwrap_or_else(|| format!("#{index}"))
}

/// Whether a started operation sizes `army` (it owns the army and its prepare began): its
/// opening, choke cap, feed-forward and refinements move divisions in and out of it, so the
/// layout's top-up neither refills it nor takes from it. w126a (28 Nov 2026): the choke cap
/// took 3 divisions off Armee West Süd, the opening sent them on to Army 7, and the layout's
/// top-up of West Süd's role took the same 3 back out of Army 7 in the next steps.
pub(super) fn sizes_army(state: &State, army: &str) -> bool {
    state
        .op_owned
        .get(army)
        .is_some_and(|id| started(state, id))
}

/// The operation that forms the plan's army group `group` (its `group`), once its prepare has
/// begun and while it runs: that operation forms the group and adds the armies formed later
/// (see `prepare`), so the plan's army-group step leaves the forming to it. Pure.
pub(super) fn group_formed_by(state: &State, plan: &Value, group: &str) -> Option<String> {
    list(plan, "operations")
        .iter()
        .enumerate()
        .filter(|(_, op)| op["group"].as_str() == Some(group))
        .map(|(i, op)| op_id(op, i))
        .find(|id| started(state, id))
}

/// Whether operation `id` has executed (its execute order went out) or ended (an abort included).
pub(super) fn executed_or_ended(state: &State, id: &str) -> bool {
    state.done.contains_key(&key(id, "exec"))
        || state.done.contains_key(&key(id, "end"))
        || state.done.contains_key(&abort_key(id))
}

pub(super) fn started(state: &State, id: &str) -> bool {
    state.done.contains_key(&key(id, "prep")) && !state.done.contains_key(&key(id, "end"))
}

/// D5: how often (game hours) the abort rule reads the operations' home states.
const ABORT_RULE_HOURS: GameHour = 6;

/// D5: the done key that remembers an abort by rule (outside `op:<id>:`, so an operation the
/// plan drops and adds again still finds it).
pub(super) fn abort_key(id: &str) -> String {
    format!("opabort:{id}")
}

/// D5 (c): how long (game hours) an operation aborted by rule stays out: the operation's own
/// `patience` (days), else the plan's `war.abort_patience_days`, else its own `stall_days` (the
/// time the plan gives its line to move), else the hold an obliged own-soil order keeps (the
/// armies the abort freed answer the home states that long).
fn patience(plan: &Value, op: &Value) -> GameHour {
    let days = op["patience"]
        .as_i64()
        .or_else(|| plan["war"]["abort_patience_days"].as_i64())
        .or_else(|| op["stall_days"].as_i64());
    days.map_or_else(
        || {
            super::plan_oblige::deadline(plan, "high")
                .unwrap_or(0)
                .max(super::plan_oblige::OBLIGED_HOLD)
        },
        |d| d.max(0) * DAY,
    )
}

/// D5: the own states an operation stands on: its front's and its formations' `own_states`.
pub(super) fn core_states(op: &Value) -> Vec<i64> {
    let mut out = ints(&op["front"]["own_states"]);
    for f in list(op, "formations") {
        for s in ints(&f["front"]["own_states"]) {
            if !out.contains(&s) {
                out.push(s);
            }
        }
    }
    out
}

/// D5 (a, b), THE ABORT RULE (c9 round 5, class C2; live1206b: operations kept their armies until
/// the enemy's capitulation while home states were held, faults rows 18-21). A started operation
/// the plan does not `hold` is aborted when the judge read it failing past its point of no return
/// at `judge::ABORT_CHECKS` checks running, or when one of its core states ([`core_states`]) has
/// been enemy-held (`hoi4_wars` occupied_own_states, since the monitor first saw it or this rule
/// did) for longer than the high obliged deadline. The abort runs the operation's own finish
/// path (orders cleared, echelons merged back, the armies released); the first of its
/// `alternatives` rows ({operation, when}) whose `when` holds is started (prepares) at once.
fn abort_by_rule(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    active: &[(String, Value)],
    wars: &Value,
    now: GameHour,
) -> Vec<String> {
    let high = super::plan_oblige::deadline(plan, "high").unwrap_or(2 * DAY);
    let occupied: Vec<(i64, String)> = list(wars, "occupied_own_states")
        .iter()
        .filter_map(|r| Some((r["state_id"].as_i64()?, text(&r["controller"]).to_string())))
        .collect();
    let mut out = Vec::new();
    for (id, op) in active {
        if op["hold"] == json!(true) || state.done.contains_key(&key(id, "aborted")) {
            continue;
        }
        let mut why: Option<String> = None;
        for s in core_states(op) {
            let k = key(id, &format!("coreheld:{s}"));
            let Some((_, by)) = occupied.iter().find(|(o, _)| *o == s) else {
                state.done.remove(&k);
                continue;
            };
            let seen = state
                .issues
                .open
                .iter()
                .filter(|i| {
                    i["key"].as_str() == Some(&format!("{}:{s}", super::plan_oblige::SOIL_CLASS))
                })
                .filter_map(|i| {
                    let d = i["first_seen"].as_str()?;
                    let hour = d
                        .split('.')
                        .nth(3)
                        .and_then(|h| h.parse().ok())
                        .unwrap_or(0);
                    crate::plan_predicate::date_hour(d).map(|h| h + hour)
                })
                .min();
            let since = *state.done.entry(k).or_insert(now);
            let since = seen.map_or(since, |h| h.min(since));
            if why.is_none() && now - since > high {
                why = Some(format!(
                    "its own state {s} has been held by {by} for {} days, past the high deadline",
                    (now - since) / DAY
                ));
            }
        }
        let run = state
            .done
            .get(&format!("op:{id}:judge:pnr"))
            .copied()
            .unwrap_or(0);
        if why.is_none() && run >= judge::ABORT_CHECKS {
            why = Some(format!(
                "the judge read it failing past its point of no return at {run} checks running"
            ));
        }
        let Some(why) = why else {
            continue;
        };
        state.done.insert(key(id, "aborted"), now);
        state.done.insert(abort_key(id), now);
        let mut line = format!("operation {id}: aborted by rule: {why}");
        // (b) the first alternative whose `when` holds starts without a model
        for alt in list(op, "alternatives") {
            let Some(next) = alt["operation"].as_str() else {
                continue;
            };
            let known = list(plan, "operations")
                .iter()
                .any(|o| o["id"].as_str() == Some(next));
            let out_yet = state
                .done
                .get(&abort_key(next))
                .is_some_and(|at| now < at + patience(plan, alt));
            if !known
                || out_yet
                || state.done.contains_key(&key(next, "end"))
                || !holds(state, tools, &alt["when"], now)
            {
                continue;
            }
            state.done.entry(key(next, "prep")).or_insert(now);
            line.push_str(&format!("; alternative {next} prepares"));
            break;
        }
        state.op_notes.insert(id.clone(), line.clone());
        eprintln!("[operation] {line}");
        out.push(line);
    }
    out
}

/// An operation the plan no longer holds leaves no executor state (C2, c9): its steps
/// (`op:<id>:<step>` in the done-memory, so plan_state.json too) are forgotten, so it neither
/// reads as executing or preparing (holding lanes and reads on the war's scale) nor owns an
/// army. live1206b 1940.08.02.05: op_eastprussia, op_france and op_lowlands had left the plan
/// and op_eastprussia still read "executing". Put back in the plan, it starts afresh. A plan
/// without the `operations` key holds no operation, so it keeps none (c9 round 4: the rule held
/// only for a plan with the list, and a plan that dropped the key kept every operation's state).
fn forget_removed(state: &mut State, ops: &[Value]) {
    let ids: HashSet<String> = ops.iter().enumerate().map(|(i, op)| op_id(op, i)).collect();
    // an operation's memory is the one with a step of its life (due, prepared, ready, executing,
    // ended); the order kinds outside any operation keep their ledger (`op:station:ledger:..`)
    let removed: HashSet<String> = state
        .done
        .keys()
        .filter_map(|k| {
            let mut parts = k.splitn(3, ':');
            match (parts.next(), parts.next(), parts.next()) {
                (Some("op"), Some(id), Some(step))
                    if !ids.contains(id)
                        && matches!(step, "due" | "prep" | "ready" | "exec" | "end") =>
                {
                    Some(id.to_string())
                }
                _ => None,
            }
        })
        .collect();
    if removed.is_empty() {
        return;
    }
    state.done.retain(|k, _| {
        let mut parts = k.splitn(3, ':');
        match (parts.next(), parts.next(), parts.next()) {
            (Some("op"), Some(id), Some(_)) => !removed.contains(id),
            _ => true,
        }
    });
}

/// Whether a predicate holds (a missing or empty one holds).
fn holds(state: &mut State, tools: &dyn Tools, when: &Value, now: GameHour) -> bool {
    match when {
        Value::Null => true,
        Value::String(s) if s.trim().is_empty() => true,
        _ => super::judge(state, tools, when, now) == Truth::True,
    }
}

/// Starts the operations whose `prepare_from` (or `execute_on`) holds and maps every owned army
/// and army group to its operation (`State::op_owned`). Reads only.
pub(super) fn refresh(state: &mut State, tools: &dyn Tools, plan: &Value, now: GameHour) {
    let ops = list(plan, "operations");
    forget_removed(state, ops);
    if ops.is_empty() || layout_pending(state, plan, now).is_some() {
        state.op_owned.clear();
        super::plan_volunteers::own(state, plan);
        publish(&state.op_owned);
        return;
    }
    // D5: an operation that cannot win any more, or whose home states stay lost, gives its
    // armies back by rule (no model), checked every few game hours whatever else runs (the
    // refresh runs every tick; the operation step may not be reached in a tick)
    let active: Vec<(String, Value)> = ops
        .iter()
        .enumerate()
        .map(|(i, op)| (op_id(op, i), op.clone()))
        .filter(|(id, _)| started(state, id))
        .collect();
    if !active.is_empty() && !state.skipped(now, "opabort", "rule") {
        state.skip(now, "opabort", "rule", ABORT_RULE_HOURS);
        let wars = tools.call("hoi4_wars", &json!({})).unwrap_or(Value::Null);
        if !abort_by_rule(state, tools, plan, &active, &wars, now).is_empty() {
            state.op_owned_at = None;
        }
    }
    // s7m (24 Nov 2026): the paused setup stays in one game hour; Panzergruppe Nord formed after
    // the first read, was not counted as the operation's, and the idle-hold step sent it back to
    // its old state with an area-defence order: its march never ended and the operation never
    // read as ready, so the declaration waited past 1 September.
    let mut roles: Vec<String> = state
        .layout
        .iter()
        .map(|(h, a)| format!("{h}={a}"))
        .collect();
    roles.sort_unstable();
    let stamp = (now, roles.join("\u{1}"));
    if state.op_owned_at.as_ref() == Some(&stamp) {
        return;
    }
    state.op_owned_at = Some(stamp);
    let mut at_war_now: Option<Vec<String>> = None;
    for (i, op) in ops.iter().enumerate() {
        let id = op_id(op, i);
        if state.done.contains_key(&key(&id, "prep")) || state.done.contains_key(&key(&id, "end")) {
            continue;
        }
        // D5 (c), no flip-flop: an operation aborted by rule is not entered again for its
        // patience, unless a stage revision marks it `reenter`
        if let Some(&at) = state.done.get(&abort_key(&id)) {
            if now < at + patience(plan, op) && op["reenter"] != json!(true) {
                continue;
            }
        }
        // M3 abort before it started: the operation never prepares and owns nothing
        if !op["abort"].is_null()
            && op["abort"] != json!(false)
            && holds(state, tools, &op["abort"], now)
        {
            state.done.insert(key(&id, "end"), now);
            state.done.insert(key(&id, "aborted"), now);
            continue;
        }
        if op["prepare_from"].is_null() && op["execute_on"].is_null() {
            continue;
        }
        let at_war = at_war_now
            .get_or_insert_with(|| {
                tools
                    .call("hoi4_wars", &json!({}))
                    .map(|w| war_tags(&w))
                    .unwrap_or_default()
            })
            .clone();
        let from = !op["prepare_from"].is_null()
            && holds(
                state,
                tools,
                &neighbour_free(op, ops, &at_war, &op["prepare_from"]),
                now,
            );
        let on = !op["execute_on"].is_null()
            && holds(
                state,
                tools,
                &neighbour_free(op, ops, &at_war, &op["execute_on"]),
                now,
            );
        if !(from || on) {
            // THE WAR STARTS WHERE IT CAN: an operation whose enemy is already at war with us
            // starts with the force it has free and a border it can reach, whatever its plan
            // trigger names (t1939n, 27 Nov 2026: France at war since 1939, op_france waited on
            // Belgium's capitulation while the Belgian war stalled: a trigger that cannot fire
            // while the war stalls is the fault this reports)
            if let Some(why) = free_start(state, tools, ops, op, &id) {
                state.done.insert(key(&id, "prep"), now);
                state.done.insert(key(&id, "freestart"), now);
                state.op_notes.insert(id.clone(), why);
            }
            continue;
        }
        // OPERATIONS NEVER STEAL: an operation whose armies a running operation holds waits
        // until that one is done (g17k, 19 Nov 2026: op_sov fired on the Soviet declaration in
        // the middle of the Polish war, took the Polish armies east, and Poland walked into
        // Berlin). The new enemy meets the armies no operation owns (the war step's fronts).
        let mine = army_hints(op);
        let busy = ops.iter().enumerate().find(|(j, other)| {
            let oid = op_id(other, *j);
            oid != id && started(state, &oid) && army_hints(other).iter().any(|a| mine.contains(a))
        });
        if let Some((j, other)) = busy {
            let oid = op_id(other, j);
            // its war already on: it starts with the force no running operation holds
            if on {
                if let Some(why) = free_start(state, tools, ops, op, &id) {
                    state.done.insert(key(&id, "prep"), now);
                    state.done.insert(key(&id, "freestart"), now);
                    state.op_notes.insert(id.clone(), why);
                    continue;
                }
            }
            // ITS OWN TRIGGER HELD, PART OF ITS FORCE FREE: it prepares with its formations no
            // running operation holds; the shared ones stay with the operation that started
            // first (`owned` below) until they are handed on. w150a (29 Nov 2026): op_france
            // named Panzergruppe Nord as its second wave, op_lowlands held it, so op_france
            // waited from Poland's capitulation to the declaration hour: no group, no planning,
            // Panzergruppe Ost still in Poland on 10 May, Luxembourg faced by nobody.
            if !op["prepare_from"].is_null() && holds(state, tools, &op["prepare_from"], now) {
                if let Some(why) = partial_start(state, tools, ops, op, &id) {
                    state.done.insert(key(&id, "prep"), now);
                    state.op_notes.insert(id.clone(), why);
                    continue;
                }
            }
            state.op_notes.insert(
                id.clone(),
                format!("operation {id}: waits for operation {oid} (it holds the same armies) to finish"),
            );
            continue;
        }
        state.done.insert(key(&id, "prep"), now);
    }
    // the operation that started first keeps an army both name (a free start takes only what no
    // running operation holds); an aborted one owns nothing from the abort on (D5: its finish
    // path clears its orders when its step comes, the armies are free at once)
    let mut active: Vec<(String, &Value)> = ops
        .iter()
        .enumerate()
        .map(|(i, op)| (op_id(op, i), op))
        .filter(|(id, _)| started(state, id) && !state.done.contains_key(&key(id, "aborted")))
        .collect();
    active.sort_by_key(|(id, _)| state.done.get(&key(id, "prep")).copied().unwrap_or(0));
    let mut owned: HashMap<String, String> = HashMap::new();
    if active.is_empty() {
        state.op_owned = owned;
        // builder 241: the volunteer forces own their armies through every refresh (pr193a: this
        // step's refresh replaced the map without them, and in the same tick the armies step merged
        // Legion Condor II into Legion Condor and the idle-hold step gave it an area defence)
        super::plan_volunteers::own(state, plan);
        publish(&state.op_owned);
        return;
    }
    let roster = tools
        .call("hoi4_armies", &json!({"threat": false}))
        .unwrap_or(Value::Null);
    // a landing army belongs to its invasion until a division is ashore: the operation that
    // follows the landing takes it over then (c13n, 6 Dec 2026)
    state.inv_owned = super::plan_military::landing_owned(state, plan);
    // F89 (live zso2): an own-soil temporary army is the chain's alone (an operation taking it
    // in by its name refused its front on the lost state)
    let temps: HashSet<String> = state
        .oblige
        .temp_armies
        .values()
        .map(|t| t.name.clone())
        .collect();
    for (id, op) in active {
        for name in owned_names(state, plan, op, &roster) {
            // an army an own-soil duty or an obliged stop released stays out for the hold (c8)
            if !state.inv_owned.contains_key(&name)
                && !state.oblige.released(&name, now)
                && !temps.contains(&name)
            {
                owned.entry(name).or_insert_with(|| id.clone());
            }
        }
    }
    state.op_owned = owned;
    super::plan_volunteers::own(state, plan);
    publish(&state.op_owned);
}

/// NOT HELD BY A NEIGHBOUR'S CAPITULATION (war engineer 146): once one of the operation's own
/// enemies is at war with us, a `capitulated:<TAG>` part of its `prepare_from` or `execute_on`
/// whose country is another operation's enemy (not its own) holds: the war it waits for is on,
/// and the neighbour's war is a separate campaign the plan's formations decide, not a gate
/// (`start: "trigger"` keeps the plan's trigger as written). A top-level atom or an `all` list's
/// atoms are read so; other forms stay as written. Pure. w129a (28 Nov 2026): France at war since
/// 1939, op_france's trigger named Belgium's and Holland's capitulation; the main army group
/// attacked France on W+21.9, after Belgium was out.
fn neighbour_free(op: &Value, ops: &[Value], at_war: &[String], when: &Value) -> Value {
    let own = strings(op, "enemies");
    if op["start"] == json!("trigger") || !own.iter().any(|e| at_war.contains(e)) {
        return when.clone();
    }
    let neighbour = |atom: &str| {
        atom.strip_prefix("capitulated:").is_some_and(|t| {
            let t = t.trim();
            !own.iter().any(|e| e == t)
                && ops
                    .iter()
                    .any(|o| strings(o, "enemies").iter().any(|e| e == t))
        })
    };
    match when {
        Value::String(s) if neighbour(s.trim()) => Value::Null,
        Value::Object(m) if m.len() == 1 && m.get("all").is_some_and(Value::is_array) => {
            let kept: Vec<Value> = list(when, "all")
                .iter()
                .filter(|a| !a.as_str().is_some_and(|s| neighbour(s.trim())))
                .cloned()
                .collect();
            if kept.is_empty() {
                Value::Null
            } else {
                json!({ "all": kept })
            }
        }
        _ => when.clone(),
    }
}

/// The army names an operation's formations and holds use (as the plan writes them).
fn army_hints(op: &Value) -> Vec<String> {
    list(op, "formations")
        .iter()
        .map(|f| text(&f["army"]).to_string())
        .chain(
            list(op, "holds")
                .iter()
                .flat_map(|h| list(h, "armies").iter())
                .map(|a| text(&a["army"]).to_string()),
        )
        .filter(|a| !a.is_empty())
        .collect()
}

/// Whether an operation handed an army on to the next operation (`release_to_next`).
fn released(state: &State, id: &str, name: &str) -> bool {
    state
        .done
        .contains_key(&key(id, &format!("released:{name}")))
}

/// THE WAR STARTS WHERE IT CAN (`start: "trigger"` keeps an operation to its plan trigger): an
/// operation not started whose plan trigger has not held starts when (1) one of its enemies is
/// at war with us, (2) a border with that enemy can be reached (hoi4_wars: own border states
/// facing it) and (3) a force is free: one of its armies no running operation holds (or one a
/// running operation handed on). Some(the note) when it starts; reads only.
fn free_start(
    state: &State,
    tools: &dyn Tools,
    ops: &[Value],
    op: &Value,
    id: &str,
) -> Option<String> {
    if op["start"] == json!("trigger") {
        return None;
    }
    let enemies = strings(op, "enemies");
    if enemies.is_empty() {
        return None;
    }
    let wars = tools.call("hoi4_wars", &json!({})).ok()?;
    let fighting = war_tags(&wars);
    let reach: Vec<(String, Vec<i64>)> = enemies
        .iter()
        .filter(|e| fighting.contains(e))
        .filter_map(|e| {
            let own: Vec<i64> = list(&wars, "borders")
                .iter()
                .filter(|b| text(&b["neighbour_tag"]) == e.as_str())
                .flat_map(|b| ints(&b["own_border_states"]))
                .collect();
            (!own.is_empty()).then(|| (e.clone(), own))
        })
        .collect();
    let (enemy, own) = reach.first()?;
    let roster = tools.call("hoi4_armies", &json!({"threat": false})).ok()?;
    let holder = |name: &str| -> Option<String> {
        ops.iter().enumerate().find_map(|(j, other)| {
            let oid = op_id(other, j);
            (oid != id
                && started(state, &oid)
                && !released(state, &oid, name)
                && army_hints(other)
                    .iter()
                    .any(|h| name_of(state, &roster, h) == name))
            .then_some(oid)
        })
    };
    let mut free = Vec::new();
    let mut held = Vec::new();
    for hint in army_hints(op) {
        let name = name_of(state, &roster, &hint);
        if army_row(&roster, &name).is_none_or(|r| r["division_count"].as_i64() == Some(0)) {
            continue;
        }
        match holder(&name) {
            None => free.push(name),
            Some(o) => held.push(format!("{name} ({o})")),
        }
    }
    if free.is_empty() {
        return None;
    }
    let trigger = if op["prepare_from"].is_null() {
        &op["execute_on"]
    } else {
        &op["prepare_from"]
    };
    Some(format!(
        "operation {id}: started at war with {enemy} by the force it has free ({}) on the border \
         of own states {own:?}; its plan trigger {trigger} had not held{}",
        free.join(", "),
        if held.is_empty() {
            String::new()
        } else {
            format!("; the rest joins as it is handed on: {}", held.join(", "))
        }
    ))
}

/// A FORMATION FREE (pure on the roster): the operation's formation armies (holds left out: a
/// hold two operations share stays with the first) on the map with divisions that no running
/// operation holds or that one handed on. Some(the note) when at least one is free.
fn partial_start(
    state: &State,
    tools: &dyn Tools,
    ops: &[Value],
    op: &Value,
    id: &str,
) -> Option<String> {
    let roster = tools.call("hoi4_armies", &json!({"threat": false})).ok()?;
    let holder = |name: &str| -> Option<String> {
        ops.iter().enumerate().find_map(|(j, other)| {
            let oid = op_id(other, j);
            (oid != id
                && started(state, &oid)
                && !released(state, &oid, name)
                && army_hints(other)
                    .iter()
                    .any(|h| name_of(state, &roster, h) == name))
            .then_some(oid)
        })
    };
    let mut free = Vec::new();
    let mut held = Vec::new();
    for f in list(op, "formations") {
        let name = name_of(state, &roster, text(&f["army"]));
        if name.is_empty()
            || army_row(&roster, &name).is_none_or(|r| r["division_count"].as_i64() == Some(0))
        {
            continue;
        }
        match holder(&name) {
            None => free.push(name),
            Some(o) => held.push(format!("{name} ({o})")),
        }
    }
    if free.is_empty() {
        return None;
    }
    Some(format!(
        "operation {id}: prepares with the formations no running operation holds ({}); the rest joins as it is handed on: {}",
        free.join(", "),
        held.join(", ")
    ))
}

/// The game names an operation owns: its formation and hold armies and their army groups.
fn owned_names(state: &State, plan: &Value, op: &Value, roster: &Value) -> Vec<String> {
    let mut armies: Vec<String> = list(op, "formations")
        .iter()
        .map(|f| name_of(state, roster, text(&f["army"])))
        .collect();
    for hold in list(op, "holds") {
        armies.extend(
            list(hold, "armies")
                .iter()
                .map(|a| name_of(state, roster, text(&a["army"]))),
        );
    }
    armies.extend(reserve_names(state, op, roster));
    // the second echelons the operation made out of its line armies (STACKING)
    armies.extend(echelons(state, text(&op["id"])).into_iter().map(|(_, e)| e));
    // the other armies of the operation's group (THE GROUP COMMITS WHOLE)
    // a landing army an invasion detached into the group lands on its own order (the group's
    // clearing would erase its invasion plan)
    armies.extend(
        group_extras(state, text(&op["id"]), op, roster)
            .into_iter()
            .filter(|a| !super::plan_military::invading(state, plan, a)),
    );
    // SURPLUS TO THE NEXT OPERATION: an army released early is the next operation's from its
    // start (`joined`), kept by the releasing one until then (no other step takes it back)
    armies.extend(joined_armies(state, text(&op["id"])));
    if next_operation(plan, op).is_none_or(|n| !started(state, text(&n["id"]))) {
        armies.extend(surplus_armies(state, text(&op["id"])));
    }
    // an army handed on to the next operation is that operation's
    armies.retain(|a| !a.is_empty() && !released(state, text(&op["id"]), a));
    let mut names = armies.clone();
    for a in &armies {
        if let Some(g) = army_row(roster, a).and_then(|r| r["army_group"].as_str()) {
            if !names.iter().any(|n| n == g) {
                names.push(g.to_string());
            }
        }
    }
    names
}

/// THE GROUP COMMITS WHOLE: the armies standing in the operation's army group (the game group
/// of its line formations) that no formation, hold, reserve row or echelon of the operation
/// names, and no other running operation owns. They are the operation's line armies too: owned,
/// cleared of their own orders, so the group's front carries their divisions. t1939n (27 Nov
/// 2026): Armee Süd (15 divisions) stood in Army Group 2 through the whole West war on an area
/// defence in Poland, given by the idle-army hold because op_lowlands did not name it; an army
/// with its own order inside a group takes no part in the group's front.
fn group_extras(state: &State, id: &str, op: &Value, roster: &Value) -> Vec<String> {
    let lines: Vec<String> = list(op, "formations")
        .iter()
        .filter(|f| !matches!(text(&f["role"]), "mobile" | "wing"))
        .map(|f| name_of(state, roster, text(&f["army"])))
        .filter(|n| !n.is_empty())
        .collect();
    let Some(group) = lines
        .iter()
        .find_map(|n| army_row(roster, n)?["army_group"].as_str())
    else {
        return Vec::new();
    };
    let mut named: HashSet<String> = list(op, "formations")
        .iter()
        .map(|f| name_of(state, roster, text(&f["army"])))
        .collect();
    for hold in list(op, "holds") {
        named.extend(
            list(hold, "armies")
                .iter()
                .map(|a| name_of(state, roster, text(&a["army"]))),
        );
    }
    // every reserve row, owned or not: a reserve is never the group's line army
    named.extend(
        list(op, "reserve")
            .iter()
            .map(|r| name_of(state, roster, text(&r["army"]))),
    );
    named.extend(echelons(state, id).into_iter().map(|(_, e)| e));
    // the surplus it released to the next operation is no line army of its group
    named.extend(surplus_armies(state, id));
    list(roster, "armies")
        .iter()
        .filter(|r| r["army_group"].as_str() == Some(group))
        .filter(|r| r["division_count"].as_i64().unwrap_or(1) > 0)
        .map(|r| text(&r["army"]).to_string())
        .filter(|n| !n.is_empty() && !named.contains(n) && !owned_elsewhere(state, id, n))
        .collect()
}

/// Game days the operations wait at most for the army layout to form.
const LAYOUT_WAIT_DAYS: i64 = 14;

/// The army_layout roles not formed yet (no army bound, not given up), while the operations wait
/// for them: ownership and the prepare start only once the layout has formed, so the layout and
/// the operation's assembly never race over the same armies (it27b, 18 Nov 2026: the operation
/// named and owned Army 2 as North Strike before the layout split it). Dated roles (`when`) and
/// a plan without land orders whose operations name no layout role are not waited for; after
/// LAYOUT_WAIT_DAYS the operations go on.
pub(super) fn layout_pending(
    state: &mut State,
    plan: &Value,
    now: GameHour,
) -> Option<Vec<String>> {
    if !super::land_orders(plan) && !layout_needed(plan) {
        return None;
    }
    let pending: Vec<String> = list(plan, "army_layout")
        .iter()
        .filter(|e| e["when"].is_null())
        .map(|e| text(&e["name_hint"]).to_string())
        // only the roles an operation names: a guard no operation names forms later and must not
        // hold the operations back (t1939i, 24 Nov 2026: the guards held the prepare 14 days and
        // no line was drawn by 11 September)
        .filter(|h| {
            !h.is_empty()
                && names_army(plan, h)
                && !state.layout.contains_key(h)
                && !state.done.contains_key(&format!("layout:impossible:{h}"))
        })
        .collect();
    if pending.is_empty() {
        return None;
    }
    let since = *state.done.entry("op:layoutwait".to_string()).or_insert(now);
    (now - since < LAYOUT_WAIT_DAYS * DAY).then_some(pending)
}

/// Whether an operation of the plan names a role of the `army_layout`: then the layout binds its
/// roles even in a phase whose `war.land_orders` is false. `land_orders: false` hands the land war
/// to the operations' drawn plans, and those plans find their armies through the layout (t1939a,
/// 24 Nov 2026: the 1939 bookmark entered the Poland phase, land orders off, before any role was
/// bound; the layout never ran, op_poland read "Armee Nord is not on the map" and no front or
/// attack was drawn for two months of war).
pub(super) fn layout_needed(plan: &Value) -> bool {
    list(plan, "army_layout")
        .iter()
        .any(|e| names_army(plan, text(&e["name_hint"])))
}

/// Whether an operation of the plan names `hint` as one of its formation or hold armies.
pub(super) fn names_army(plan: &Value, hint: &str) -> bool {
    !hint.is_empty()
        && list(plan, "operations").iter().any(|op| {
            list(op, "formations")
                .iter()
                .any(|f| text(&f["army"]) == hint)
                || list(op, "holds")
                    .iter()
                    .flat_map(|h| list(h, "armies").iter())
                    .any(|a| text(&a["army"]) == hint)
        })
}

/// Whether an operation that names `hint` is due now: started and not ended, or its
/// `prepare_from` or `execute_on` holds, or it names neither (then it never starts by trigger and
/// its roles are counted as before). A role only a far operation names is not an open role
/// (coordinator 9, 11 Dec 2026, J2o: layoutopen:Panzergruppe Süd stood the whole leg in April
/// 1940 for op_sov, prepare_from capitulated:FRA and date >= 1941.3.1).
pub(super) fn names_army_due(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    hint: &str,
    now: GameHour,
) -> bool {
    if hint.is_empty() {
        return false;
    }
    for (i, op) in list(plan, "operations").iter().enumerate() {
        let names = list(op, "formations")
            .iter()
            .any(|f| text(&f["army"]) == hint)
            || list(op, "holds")
                .iter()
                .flat_map(|h| list(h, "armies").iter())
                .any(|a| text(&a["army"]) == hint);
        if !names {
            continue;
        }
        let id = op_id(op, i);
        if state.done.contains_key(&key(&id, "end")) {
            continue;
        }
        if started(state, &id)
            || (op["prepare_from"].is_null() && op["execute_on"].is_null())
            || (!op["prepare_from"].is_null() && holds(state, tools, &op["prepare_from"], now))
            || (!op["execute_on"].is_null() && holds(state, tools, &op["execute_on"], now))
        {
            return true;
        }
    }
    false
}

/// A layout role name means the army bound to it, anything else is an army name.
fn resolve(state: &State, hint: &str) -> String {
    state
        .layout
        .get(hint)
        .filter(|a| !a.is_empty())
        .cloned()
        .unwrap_or_else(|| hint.to_string())
}

/// The game name of `name` on the map: the game cuts long army names (g17k, pb1 19 Nov 2026:
/// "Grenzschutz Ostpreussen" read back as "Grenzschutz Ostpreus"); a hold the operation did not
/// recognise under its cut name was not owned, and the command step merged it into its wing.
fn on_map(roster: &Value, name: &str) -> String {
    if name.is_empty() || army_row(roster, name).is_some() || group_row(roster, name).is_some() {
        return name.to_string();
    }
    list(roster, "armies")
        .iter()
        .map(|a| text(&a["army"]))
        .filter(|a| a.chars().count() >= 10 && name.starts_with(a))
        .max_by_key(|a| a.len())
        .map_or_else(|| name.to_string(), str::to_string)
}

/// The game name of a plan army (layout role or name) on the map: the bound army, else the
/// plan's own name, each also under the game's cut form. A formation formed as "Army 3" and
/// renamed to a long name is on the map under the cut long name, not under "Army 3".
fn name_of(state: &State, roster: &Value, hint: &str) -> String {
    let bound = resolve(state, hint);
    let found = |n: &str| army_row(roster, n).is_some() || group_row(roster, n).is_some();
    if found(&bound) {
        return bound;
    }
    for n in [on_map(roster, &bound), on_map(roster, hint)] {
        if found(&n) {
            return n;
        }
    }
    bound
}

fn army_row<'a>(roster: &'a Value, name: &str) -> Option<&'a Value> {
    list(roster, "armies")
        .iter()
        .find(|a| text(&a["army"]) == name)
}

fn group_row<'a>(roster: &'a Value, name: &str) -> Option<&'a Value> {
    list(roster, "army_groups")
        .iter()
        .find(|g| text(&g["army_group"]) == name)
}

/// The battle-plan orders of an army or army group (the read-back).
fn orders<'a>(roster: &'a Value, name: &str) -> &'a [Value] {
    army_row(roster, name)
        .or_else(|| group_row(roster, name))
        .map_or(&[], |r| list(r, "plan"))
}

/// The owned names as the executor last worked them out, for the server's dispatch of calls
/// that do not come from the executor (the player's): the executor's own orders pass
/// `State::act`'s guard, a player's order on an owned army was let through (g17i, 18 Nov 2026:
/// the brief alone forbade it). Kept with the wall time it was set; a snapshot older than
/// `OWNED_FRESH` (an executor switched off) refuses nothing.
static OWNED_NOW: std::sync::Mutex<Option<(std::time::Instant, HashMap<String, String>)>> =
    std::sync::Mutex::new(None);
const OWNED_FRESH: std::time::Duration = std::time::Duration::from_secs(600);

fn publish(owned: &HashMap<String, String>) {
    // unit tests run side by side in one process: only a test that asks for it sets the snapshot
    if cfg!(test) && !owned.contains_key("__test_publish__") {
        return;
    }
    if let Ok(mut slot) = OWNED_NOW.lock() {
        *slot = Some((std::time::Instant::now(), owned.clone()));
    }
}

/// [`guard`] for a call from outside the executor: Some(refusal) for a land order on an army or
/// army group a running operation owns (an exercise list loses its owned armies instead).
pub(crate) fn guard_outside(tool: &str, args: &mut Value) -> Option<String> {
    let slot = OWNED_NOW.lock().ok()?;
    let (at, owned) = slot.as_ref()?;
    if at.elapsed() > OWNED_FRESH {
        return None;
    }
    guard(owned, tool, args)
}

/// Refuses another step's land order on an owned army or army group (None lets it pass). An
/// exercise start drops the owned armies from its list; a merge or detach may bring divisions
/// INTO a formation but never take them out; a commander is given only where none leads.
pub(super) fn guard(
    owned: &HashMap<String, String>,
    tool: &str,
    args: &mut Value,
) -> Option<String> {
    // an army over its commander's limit gives its excess away (the split-off army joins a line
    // army with room: the straggler rule); an operation keeps the army and its orders (s55a, 23
    // Nov 2026: Armee West Nord held 35 divisions the whole war, every split of the owned army
    // refused here). The marker is the executor's own and never reaches the tool.
    if tool == "hoi4_army_split" && args["over_limit"] == json!(true) {
        if let Some(o) = args.as_object_mut() {
            o.remove("over_limit");
        }
        return None;
    }
    if owned.is_empty() {
        return None;
    }
    let refuse = |name: &str| {
        owned.get(name).map(|op| {
            format!(
                "owned_by_operation: {name} belongs to operation {op} from its prepare to the \
                 enemy's capitulation; no other step orders it"
            )
        })
    };
    match tool {
        "hoi4_army_exercise" => {
            if args["on"] != json!(true) {
                return None;
            }
            let all = strings(args, "armies");
            let kept: Vec<String> = all
                .iter()
                .filter(|a| !owned.contains_key(*a))
                .cloned()
                .collect();
            if kept.is_empty() {
                return all.first().and_then(|a| refuse(a));
            }
            if kept.len() < all.len() {
                args["armies"] = json!(kept);
            }
            None
        }
        "hoi4_army_commander" => {
            if args["reassign"] == json!(true) {
                refuse(text(&args["army"]))
            } else {
                None
            }
        }
        "hoi4_army_merge" => refuse(text(&args["source"])),
        "hoi4_army_detach" => refuse(text(&args["army"])),
        "hoi4_army_group_create" => strings(args, "armies").iter().find_map(|a| refuse(a)),
        t if LAND_ORDERS.contains(&t) => refuse(text(&args["army"])),
        _ => None,
    }
}

/// Refuses any step's order on a landing army its invasion holds (None lets it pass): the land
/// orders, a merge into or out of it, a detach from it, a group that would take it, a second
/// invasion order.
pub(super) fn guard_landing(
    held: &HashMap<String, String>,
    tool: &str,
    args: &Value,
) -> Option<String> {
    if held.is_empty() {
        return None;
    }
    let refuse = |name: &str| {
        held.get(name).map(|inv| {
            format!(
                "held_by_landing: {name} is the landing army of invasion {inv} until a division \
                 is ashore; no other step orders it"
            )
        })
    };
    match tool {
        "hoi4_army_merge" => {
            refuse(text(&args["source"])).or_else(|| refuse(text(&args["target"])))
        }
        "hoi4_army_detach" | "hoi4_naval_invasion" | "hoi4_army_split" => {
            refuse(text(&args["army"]))
        }
        "hoi4_army_group_create" | "hoi4_army_exercise" => {
            strings(args, "armies").iter().find_map(|a| refuse(a))
        }
        "hoi4_army_commander" if args["reassign"] == json!(true) => refuse(text(&args["army"])),
        t if LAND_ORDERS.contains(&t) => refuse(text(&args["army"])),
        _ => None,
    }
}

/// Drops the owned armies from a `hoi4_armies` read (the war and layout steps never see them).
pub(super) fn hide_owned(state: &State, roster: &mut Value) {
    if state.op_owned.is_empty() {
        return;
    }
    if let Some(rows) = roster["armies"].as_array_mut() {
        rows.retain(|a| !state.op_owned.contains_key(text(&a["army"])));
    }
}

/// The units of an operation by role, with the game name of its group (None when the line
/// armies stand in no group yet).
fn units(state: &State, id: &str, op: &Value, roster: &Value) -> (Vec<Unit>, Option<String>) {
    let mut out = Vec::new();
    let mut group: Option<String> = None;
    let mut lines_in_group = 0;
    let mut line_names: Vec<String> = Vec::new();
    let (_, op_line) = current_line(state, id, op);
    for f in list(op, "formations") {
        let name = name_of(state, roster, text(&f["army"]));
        // released by an obliged duty (c8): not the operation's for the hold
        if name.is_empty() || state.oblige.released(&name, state.clock) {
            continue;
        }
        let role = match text(&f["role"]) {
            "mobile" if text(&f["drive"]) == "strike" => Role::Strike,
            "mobile" => Role::Mobile,
            "wing" => Role::Wing,
            _ => Role::Line,
        };
        // a line army that stood still behind an executing front is driven by objectives as
        // one stack (see `solo_watch`)
        if matches!(role, Role::Line | Role::Wing)
            && state.done.contains_key(&key(id, &format!("drive:{name}")))
        {
            // its own objectives when the plan gives them (a wing: Torun, Plock, then Warsaw
            // from the north), else the operation's line states nearest it
            let own: Vec<i64> = ints(&f["line"]);
            let line = if own.is_empty() {
                solo_line(state, roster, &name, &op_line)
            } else {
                own
            };
            out.push(Unit {
                name,
                role: Role::Strike,
                members: Vec::new(),
                enemy: op["front"]["enemy"].as_str().unwrap_or("").to_string(),
                own_states: Vec::new(),
                click: None,
                anchor: None,
                line,
                spear: false,
                side: None,
                own_enemy: false,
                ring: false,
                path: Vec::new(),
                enemies: Vec::new(),
            });
            continue;
        }
        // a line army the group's front left without an executing order fights on its own
        // front (see `solo_line`)
        if role == Role::Line && state.done.contains_key(&key(id, &format!("solo:{name}"))) {
            let enemy = op["front"]["enemy"]
                .as_str()
                .map(str::to_string)
                .or_else(|| strings(op, "enemies").first().cloned())
                .unwrap_or_default();
            let line = solo_line(state, roster, &name, &op_line);
            out.push(Unit {
                own_states: army_row(roster, &name)
                    .and_then(|r| r["main_state"].as_i64())
                    .into_iter()
                    .collect(),
                name,
                role: Role::Wing,
                members: Vec::new(),
                enemy,
                click: None,
                anchor: line.first().copied(),
                line,
                spear: false,
                side: None,
                own_enemy: false,
                ring: false,
                path: Vec::new(),
                enemies: Vec::new(),
            });
            continue;
        }
        if role == Role::Line {
            lines_in_group += 1;
            line_names.push(name.clone());
            if group.is_none() {
                group = army_row(roster, &name)
                    .and_then(|r| r["army_group"].as_str())
                    .map(str::to_string);
            }
        }
        if role == Role::Strike && spearheads(op) && f["front"].is_object() {
            let mut u = unit(name, Role::Mobile, &f["front"], &f["offensive"]);
            u.line = spear_path(f);
            // THE AXIS BY TERRAIN: the path the ground model chose, stated once in peace
            if let Some(path) = stored_axis(state, id, f, op) {
                u.line = path;
                u.path = stored_axis_provinces(state, id, f);
            }
            u.anchor = u.line.last().copied();
            // a spearhead that did not read back where it was painted gives way to the armour's
            // own offensive line (the owner's other choice: "its own narrow front and offensive")
            u.spear = !state
                .done
                .contains_key(&key(id, &format!("nospear:{}", u.name)));
            out.push(u);
            continue;
        }
        let (front, offensive) = if role == Role::Line {
            (&Value::Null, &Value::Null)
        } else {
            (&f["front"], &f["offensive"])
        };
        let mut u = unit(name, role, front, offensive);
        if matches!(role, Role::Mobile | Role::Wing) {
            if let Some(path) = stored_axis(state, id, f, op) {
                u.anchor = path.last().copied();
                u.line = path;
                u.path = stored_axis_provinces(state, id, f);
            }
        }
        out.push(u);
    }
    // THE GROUP COMMITS WHOLE: the group's other armies fight on its front as line armies
    if lines_in_group > 0 {
        for name in group_extras(state, id, op, roster) {
            if out.iter().any(|u| u.name == name) {
                continue;
            }
            lines_in_group += 1;
            line_names.push(name.clone());
            out.push(unit(name, Role::Line, &Value::Null, &Value::Null));
        }
    }
    if lines_in_group == 0 {
        // every line army fights on its own front: the group has no divisions left to order
        group = None;
    }
    let two = if lines_in_group == 0 {
        Vec::new()
    } else {
        split_groups(state, id, op, roster, &line_names)
    };
    if !two.is_empty() {
        group = two.first().map(|u| u.name.clone());
        out.extend(two);
    } else if let Some(g) = &group {
        let mut u = unit(g.clone(), Role::Group, &op["front"], &op["offensive"]);
        let far = deep(state, id);
        if !far.is_empty() {
            u.anchor = None;
            u.line = far;
        }
        out.push(u);
    } else if let [only] = line_names
        .iter()
        .filter(|n| army_row(roster, n).is_some())
        .collect::<Vec<_>>()
        .as_slice()
    {
        // ONE LINE ARMY ON THE MAP AND NO GROUP (a group needs two): it carries the
        // operation's front and offensive itself until a second line army is there to form the
        // group with. w150a (29 Nov 2026): Armee West Süd was op_france's only line army on the
        // map (Rhein, Garnison West, Weißrussland never formed), no group could form, no unit
        // faced Luxembourg ("0 divisions facing it ... ()") and its war lasted to W+30.
        if let Some(pos) = out
            .iter()
            .position(|u| u.name == **only && u.role == Role::Line)
        {
            let mut u = unit((*only).clone(), Role::Wing, &op["front"], &op["offensive"]);
            let far = deep(state, id);
            if !far.is_empty() {
                u.anchor = None;
                u.line = far;
            }
            out[pos] = u;
        }
    }
    // THE FORCE FOLLOWS THE NEXT ENEMY: the armies a finished operation handed on fight here
    let mut taken: HashSet<String> = out.iter().map(|u| u.name.clone()).collect();
    for hold in list(op, "holds") {
        for a in list(hold, "armies") {
            taken.insert(name_of(state, roster, text(&a["army"])));
        }
    }
    out.extend(joined_units(
        state,
        id,
        op,
        roster,
        &op_line,
        &taken,
        group.as_deref(),
    ));
    for hold in list(op, "holds") {
        let armies: Vec<String> = list(hold, "armies")
            .iter()
            .map(|a| name_of(state, roster, text(&a["army"])))
            .filter(|a| !a.is_empty())
            .collect();
        // an army of the hold that is not on the map leaves the hold to the others (g17m, 19 Nov
        // 2026: Armee West Süd was never formed, the hold waited for a group of two and the
        // West stood without a front while France took nineteen states)
        let present: Vec<String> = armies
            .iter()
            .filter(|a| army_row(roster, a).is_some())
            .cloned()
            .collect();
        let armies = if present.is_empty() { armies } else { present };
        // a hold of one army fronts with that army; of several, with their group
        let name = if armies.len() == 1 {
            armies.first().cloned()
        } else {
            armies.iter().find_map(|a| {
                army_row(roster, a)?["army_group"]
                    .as_str()
                    .map(str::to_string)
            })
        };
        // several armies in no group yet: the largest fronts for the hold until they are grouped
        // (g17m: West Süd was bound to a one-division army and the hold waited for a group that
        // nothing formed, while France took the Rhineland)
        let name = name.or_else(|| {
            armies
                .iter()
                .filter_map(|a| Some((a, army_row(roster, a)?["division_count"].as_i64()?)))
                .max_by_key(|(_, n)| *n)
                .map(|(a, _)| a.clone())
        });
        let grouped = name
            .as_deref()
            .is_some_and(|n| group_row(roster, n).is_some());
        let Some(name) = name else { continue };
        let facing = strings(hold, "facing");
        let front = json!({"enemy": facing.first().cloned().unwrap_or_default(),
                           "own_states": hold["states"], "click_state": hold["click_state"]});
        let mut hold = unit(name, Role::Hold, &front, &Value::Null);
        if armies.len() > 1 && grouped {
            hold.members = armies;
        }
        out.push(hold);
    }
    (out, group)
}

/// TWO ARMY GROUPS (`group_cap`, the armies one field marshal commands: 5 in the game's defines):
/// an operation with more line armies than that splits them in two groups by geography. The
/// split axis runs between the two front states (`front.own_states`) farthest apart; the cut lies
/// between the middle two of them, so each group has half of the front's states. Each group draws
/// ONE front on its own piece of the border (a drag along its own states) and carries its one
/// offensive through its side of the line (and of the far line, and of every later line).
#[derive(Clone, Copy, Debug)]
struct Split {
    a: (f64, f64),
    dir: (f64, f64),
    cut: f64,
}

impl Split {
    fn at(&self, p: (f64, f64)) -> f64 {
        (p.0 - self.a.0) * self.dir.0 + (p.1 - self.a.1) * self.dir.1
    }
    fn low(&self, p: (f64, f64)) -> bool {
        self.at(p) < self.cut
    }
}

/// The split axis of an operation with `group_cap` (None without the key or without two front
/// states whose map centres are known).
fn split_axis(state: &State, op: &Value) -> Option<Split> {
    op["group_cap"].as_i64()?;
    let pts: Vec<(f64, f64)> = ints(&op["front"]["own_states"])
        .iter()
        .filter_map(|s| state.centers.get(&(*s as i32)).copied())
        .collect();
    type Pair = (f64, (f64, f64), (f64, f64));
    let mut best: Option<Pair> = None;
    for (i, p) in pts.iter().enumerate() {
        for q in &pts[i + 1..] {
            let d = (q.0 - p.0).hypot(q.1 - p.1);
            if best.is_none_or(|b| d > b.0) {
                best = Some((d, *p, *q));
            }
        }
    }
    let (len, a, b) = best.filter(|b| b.0 > 1e-6)?;
    let dir = ((b.0 - a.0) / len, (b.1 - a.1) / len);
    let mut split = Split { a, dir, cut: 0.0 };
    let mut proj: Vec<f64> = pts.iter().map(|p| split.at(*p)).collect();
    proj.sort_by(f64::total_cmp);
    let m = proj.len() / 2;
    split.cut = (proj[m - 1] + proj[m]) / 2.0;
    Some(split)
}

/// The states of `line` on one side of the split (the whole line when none lies there or a
/// centre is unknown for all).
fn side_line(state: &State, split: &Split, low: bool, line: &[i64]) -> Vec<i64> {
    let out: Vec<i64> = line
        .iter()
        .copied()
        .filter(|s| {
            state
                .centers
                .get(&(*s as i32))
                .is_some_and(|p| split.low(*p) == low)
        })
        .collect();
    if out.is_empty() {
        line.to_vec()
    } else {
        out
    }
}

/// Where an army stands on the map: the centre of its states weighted by its divisions there.
fn army_point(state: &State, roster: &Value, name: &str) -> Option<(f64, f64)> {
    let at = army_row(roster, name)?["states"].as_object()?;
    let (mut x, mut z, mut n) = (0.0, 0.0, 0.0);
    for (sid, count) in at {
        let Some(p) = sid
            .parse::<i32>()
            .ok()
            .and_then(|s| state.centers.get(&s).copied())
        else {
            continue;
        };
        let c = count.as_f64().unwrap_or(0.0);
        x += p.0 * c;
        z += p.1 * c;
        n += c;
    }
    (n > 0.0).then(|| (x / n, z / n))
}

/// The line armies in two parts (the low side's first, each sorted along the axis) when there
/// are more than `group_cap` of them: the half nearer the axis's start to the low side.
fn split_parts(
    state: &State,
    op: &Value,
    roster: &Value,
    lines: &[String],
) -> Option<(Split, Vec<String>, Vec<String>)> {
    let cap = op["group_cap"].as_i64()?.max(1);
    if lines.len() as i64 <= cap {
        return None;
    }
    let split = split_axis(state, op)?;
    // the sides once chosen stay (`side:<army>` 1 low, 2 high, recorded when the first group is
    // formed): sorted afresh by where the armies stand, the halves changed as the armies walked
    // west and every group was formed again four times, its front lost each time (w42t, 23 Nov 2026)
    let id = text(&op["id"]);
    let kept: Vec<Option<i64>> = lines
        .iter()
        .map(|n| state.done.get(&key(id, &format!("side:{n}"))).copied())
        .collect();
    if kept.iter().all(Option::is_some) {
        let pick = |want: i64| -> Vec<String> {
            lines
                .iter()
                .zip(&kept)
                .filter(|(_, k)| **k == Some(want))
                .map(|(n, _)| n.clone())
                .collect()
        };
        let (low, high) = (pick(1), pick(2));
        if !low.is_empty() && !high.is_empty() {
            return Some((split, low, high));
        }
    }
    let mut by: Vec<(f64, String)> = lines
        .iter()
        .map(|n| {
            let at = army_point(state, roster, n).map_or(split.cut, |p| split.at(p));
            (at, n.clone())
        })
        .collect();
    by.sort_by(|a, b| a.0.total_cmp(&b.0));
    let half = by.len().div_ceil(2);
    let high: Vec<String> = by.split_off(half).into_iter().map(|p| p.1).collect();
    let low: Vec<String> = by.into_iter().map(|p| p.1).collect();
    Some((split, low, high))
}

fn group_of(roster: &Value, name: &str) -> Option<String> {
    army_row(roster, name)?["army_group"]
        .as_str()
        .map(str::to_string)
}

/// Whether `part` stands in one game group that holds no other line army (its group is formed).
fn part_formed(roster: &Value, part: &[String], lines: &[String]) -> Option<String> {
    let g = group_of(roster, part.first()?)?;
    let all = part
        .iter()
        .all(|n| group_of(roster, n).as_deref() == Some(&g));
    let alone = lines
        .iter()
        .filter(|n| !part.contains(n))
        .all(|n| group_of(roster, n).as_deref() != Some(&g));
    (all && alone).then_some(g)
}

/// The two group units of a split operation once both groups are formed (else none: the
/// operation runs as one group until they are).
fn split_groups(
    state: &State,
    id: &str,
    op: &Value,
    roster: &Value,
    lines: &[String],
) -> Vec<Unit> {
    let Some((split, low, high)) = split_parts(state, op, roster, lines) else {
        return Vec::new();
    };
    // each side whose group is formed fights on its own piece at once (with one side formed the
    // operation ran as ONE group on the first line army's game group, the other side's formed
    // group stood without a front: w42u, 23 Nov 2026)
    let formed: Vec<(String, Vec<String>, bool)> = [(low, true), (high, false)]
        .into_iter()
        .filter_map(|(part, is_low)| Some((part_formed(roster, &part, lines)?, part, is_low)))
        .collect();
    let far = deep(state, id);
    formed
        .into_iter()
        .map(|(g, part, is_low)| {
            let mut u = unit(g, Role::Group, &op["front"], &op["offensive"]);
            u.click = None;
            u.own_states = side_line(state, &split, is_low, &u.own_states);
            let whole = if far.is_empty() {
                u.line.clone()
            } else {
                far.clone()
            };
            u.line = side_line(state, &split, is_low, &whole);
            u.anchor = u
                .anchor
                .filter(|a| u.line.contains(a) && far.is_empty())
                .or_else(|| {
                    u.line
                        .get(u.line.len() / 2)
                        .copied()
                        .filter(|_| far.is_empty())
                });
            u.members = part;
            u.side = Some(is_low);
            // `front.low` / `front.high`: the side's own enemy, click, own states and line (two
            // groups by geography on two countries' border pieces: the Dutch piece and the Belgian
            // one in May 1940; one enemy for both put 63 divisions on four Belgian provinces in g17n)
            let side = &op["front"][if is_low { "low" } else { "high" }];
            if let Some(e) = side["enemy"].as_str().filter(|e| !e.is_empty()) {
                u.enemy = e.to_string();
                u.own_enemy = true;
            }
            if let Some(c) = side["click_state"].as_i64() {
                u.click = Some(c);
            }
            let own = ints(&side["own_states"]);
            if !own.is_empty() {
                u.own_states = own;
            }
            let line = ints(&side["target_line"]);
            if !line.is_empty() {
                u.anchor = ints(&side["axis"])
                    .iter()
                    .rev()
                    .find(|s| line.contains(s))
                    .copied()
                    .or_else(|| line.get(line.len() / 2).copied());
                u.line = line;
            }
            u
        })
        .collect()
}

/// Objectives of a line army on its own front: the SOLO_STATES states of the operation's line
/// nearest the army (map centres of its states, weighted by its divisions there); the line's
/// first states when no centre is known. Computed afresh each call: a state taken drops out and
/// the next nearest comes in, so the army always has a next objective.
fn solo_line(state: &State, roster: &Value, name: &str, op_line: &[i64]) -> Vec<i64> {
    let Some(row) = army_row(roster, name) else {
        return op_line.iter().take(SOLO_STATES).copied().collect();
    };
    let mut x = 0.0;
    let mut z = 0.0;
    let mut n = 0.0;
    if let Some(at) = row["states"].as_object() {
        for (sid, count) in at {
            let (Ok(sid), Some(count)) = (sid.parse::<i32>(), count.as_f64()) else {
                continue;
            };
            if let Some(p) = state.centers.get(&sid) {
                x += p.0 * count;
                z += p.1 * count;
                n += count;
            }
        }
    }
    if n == 0.0 {
        if let Some(p) = row["main_state"]
            .as_i64()
            .and_then(|s| state.centers.get(&(s as i32)))
        {
            (x, z, n) = (p.0, p.1, 1.0);
        }
    }
    let mut line: Vec<i64> = op_line.to_vec();
    if n > 0.0 {
        let (x, z) = (x / n, z / n);
        let d = |s: &i64| {
            state
                .centers
                .get(&(*s as i32))
                .map_or(f64::MAX, |p| (p.0 - x).powi(2) + (p.1 - z).powi(2))
        };
        line.sort_by(|a, b| d(a).total_cmp(&d(b)));
    }
    line.truncate(SOLO_STATES);
    line
}

fn unit(name: String, role: Role, front: &Value, offensive: &Value) -> Unit {
    let line = ints(&offensive["target_line"]);
    let axis = ints(&offensive["axis"]);
    let anchor = axis
        .iter()
        .rev()
        .find(|s| line.contains(s))
        .copied()
        .or_else(|| line.get(line.len() / 2).copied());
    Unit {
        name,
        role,
        members: Vec::new(),
        enemy: text(&front["enemy"]).to_string(),
        own_states: ints(&front["own_states"]),
        click: front["click_state"].as_i64(),
        line,
        anchor,
        spear: false,
        side: None,
        own_enemy: false,
        ring: false,
        path: Vec::new(),
        enemies: strings(front, "enemies")
            .into_iter()
            .filter(|t| *t != text(&front["enemy"]))
            .collect(),
    }
}

/// Whether the operation's armour fights on its own narrow front and the game's spearhead order
/// (`armour: "spearhead"`) or on the strike engine's direct moves (the default). On the Poland bed
/// (19 Nov 2026) the spearheads took Lodz and Krakow by day 14 but then stood or were redrawn, and
/// reached 51-71 victory points on day 49 against 71-112 on the direct moves.
/// The armour fights on the game's spearhead order (a battle plan, with its planning bonus) unless
/// the operation says `armour: "strike"` (direct whole-army moves). The direct moves as the
/// default left both Panzergruppen without any order on the war's first day, their planning at 0
/// (s7n, 24 Nov 2026); the owner's war model is battle plans with planning, direct orders only
/// for encirclements.
fn spearheads(op: &Value) -> bool {
    op["armour"].as_str() != Some("strike")
}

/// The states of a strike formation's thrust, deepest last: its axis without its own start
/// states (Panzergruppe Ost: axis 67-87-10 -> 87, 10), else its target line. The spearhead is
/// painted in one stroke from the front to the deepest of them and takes the states on its way.
fn spear_path(f: &Value) -> Vec<i64> {
    let own: Vec<i64> = ints(&f["front"]["own_states"]);
    let path: Vec<i64> = ints(&f["offensive"]["axis"])
        .into_iter()
        .filter(|s| !own.contains(s))
        .collect();
    if path.is_empty() {
        ints(&f["offensive"]["target_line"])
    } else {
        path
    }
}

fn attacker(u: &Unit) -> bool {
    matches!(u.role, Role::Group | Role::Mobile | Role::Wing)
}

fn has_front(roster: &Value, name: &str) -> bool {
    orders(roster, name)
        .iter()
        .any(|o| text(&o["kind"]) == "front")
}

/// Whether the front order `front` of `name` is one of its other borders' fronts (BORDER FRONTS):
/// its offensive is its own, never repathed or deleted for the unit's line.
fn border_front(state: &State, id: &str, name: &str, front: &Value) -> bool {
    front["id"].as_i64().is_some_and(|f| {
        state
            .done
            .contains_key(&key(id, &format!("bfront:{name}:{f}")))
    })
}

/// The offensives of the unit's own line: those of its fronts that are not border fronts.
fn line_offensives<'a>(state: &State, id: &str, roster: &'a Value, name: &str) -> Vec<&'a Value> {
    orders(roster, name)
        .iter()
        .filter(|o| !border_front(state, id, name, o))
        .flat_map(|o| list(o, "offensives").iter())
        .collect()
}

/// The offensives of a unit's fronts.
fn offensives<'a>(roster: &'a Value, name: &str) -> Vec<&'a Value> {
    orders(roster, name)
        .iter()
        .flat_map(|o| list(o, "offensives").iter())
        .collect()
}

/// Whether an offensive of the unit aims at `line` (its target covers COVER of the line's
/// states; a one-state line must be in the target).
fn covers(roster: &Value, u: &Unit, line: &[i64]) -> bool {
    arrow_executing(roster, u, line).is_some()
}

/// States of `line` an offensive's target must hold: COVER of the line for the group (its one
/// country-wide line), one for a mobile or wing army (its stroke lands where the game draws it:
/// Armee Nord's line through 807-98-97-95 reads back in 97/95/96, e1b3 and o1a).
fn need(u: &Unit, line: &[i64]) -> usize {
    if u.role == Role::Group {
        (line.len() as f64 * COVER).ceil().max(1.0) as usize
    } else {
        1
    }
}

/// Whether one offensive `off` of the unit aims at `line` (see `arrow_executing`).
fn aims(u: &Unit, off: &Value, line: &[i64]) -> bool {
    if u.spear {
        // a spearhead reads back as painted: its path and target reach the line's deepest state
        let reach: HashSet<i64> = ints(&off["path_states"])
            .into_iter()
            .chain(ints(&off["target"]["states"]))
            .collect();
        return line.last().is_none_or(|s| reach.contains(s));
    }
    let target: HashSet<i64> = ints(&off["target"]["states"]).into_iter().collect();
    line.is_empty() || line.iter().filter(|s| target.contains(s)).count() >= need(u, line)
}

/// The executing flag of the unit's offensive that covers `line` (None when none covers it).
fn arrow_executing(roster: &Value, u: &Unit, line: &[i64]) -> Option<bool> {
    let mut found = None;
    for off in offensives(roster, &u.name) {
        if aims(u, off, line) {
            if off["executing"] == json!(true) {
                return Some(true);
            }
            found = Some(false);
        }
    }
    found
}

/// The enemies the player is at war with (hoi4_wars `wars.enemies`).
/// The enemies still fighting: hoi4_wars `enemies` without `wars_won` (a country that controls
/// none of its states has capitulated, also when it fights on as a government in exile; the
/// game keeps its war relation for good). g17j3 (19 Nov 2026): Poland in exile kept op_poland
/// and every army for 282 days and held back every row behind its capitulation.
fn war_tags(wars: &Value) -> Vec<String> {
    let won: Vec<&str> = list(&wars["wars"], "wars_won")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    list(&wars["wars"], "enemies")
        .iter()
        .filter_map(|t| t.as_str().or_else(|| t["tag"].as_str()).map(str::to_string))
        .filter(|t| !won.contains(&t.as_str()))
        .collect()
}

/// Whether another running operation owns the army or army group `name`.
fn owned_elsewhere(state: &State, id: &str, name: &str) -> bool {
    state.op_owned.get(name).is_some_and(|op| op != id)
}

/// The states where an own army meets a country at war with us: both sides of every border with
/// such a country (hoi4_wars borders).
fn contact_states(wars: &Value) -> HashSet<i64> {
    let fighting = war_tags(wars);
    list(wars, "borders")
        .iter()
        .filter(|b| fighting.iter().any(|t| t == text(&b["neighbour_tag"])))
        .flat_map(|b| {
            ints(&b["own_border_states"])
                .into_iter()
                .chain(ints(&b["neighbour_states"]))
        })
        .collect()
}

/// Whether the borders read (hoi4_wars `borders`, every neighbour) names no state of `enemy`: no
/// land front can be drawn against it. An unread or empty borders list says nothing (false).
fn no_land_border(wars: &Value, enemy: &str) -> bool {
    let borders = list(wars, "borders");
    !enemy.is_empty()
        && !borders.is_empty()
        && !borders.iter().any(|b| text(&b["neighbour_tag"]) == enemy)
}

/// The countries at war with us whose border states (either side) the army stands in.
fn contact_tags(roster: &Value, wars: &Value, name: &str) -> Vec<String> {
    let Some(at) = army_row(roster, name).and_then(|r| r["states"].as_object()) else {
        return Vec::new();
    };
    let fighting = war_tags(wars);
    list(wars, "borders")
        .iter()
        .filter(|b| fighting.iter().any(|t| t == text(&b["neighbour_tag"])))
        .filter(|b| {
            ints(&b["own_border_states"])
                .into_iter()
                .chain(ints(&b["neighbour_states"]))
                .any(|s| at.get(&s.to_string()).and_then(Value::as_i64).unwrap_or(0) > 0)
        })
        .map(|b| text(&b["neighbour_tag"]).to_string())
        .collect()
}

/// Whether an army stands in contact with an enemy (a division in a contact state) or executes a
/// battle plan: such an army is never taken out of its place by a regroup or a redeployment.
fn in_contact(roster: &Value, wars: &Value, name: &str) -> bool {
    let Some(row) = army_row(roster, name) else {
        return false;
    };
    let contact = contact_states(wars);
    let standing = row["states"].as_object().is_some_and(|at| {
        at.iter().any(|(s, n)| {
            n.as_i64().unwrap_or(0) > 0 && s.parse::<i64>().is_ok_and(|s| contact.contains(&s))
        })
    });
    standing || executing(roster, name)
}

/// Whether a line's draws are spent: `n` draws in all, `wn` of them at war. The draws spent in
/// peace do not hold the war: the game binds a front and its arrows to the border section of a
/// country at war, so a line that would not draw against a country at peace gets REDRAWS draws
/// of its own once that war is on (w101a, 28 Nov 2026: Panzergruppe Ost's line into Luxembourg
/// read back NotApplied four times in peace, "does not read back after 4 draws" held it at war,
/// and Luxembourg stood untaken with 8 divisions holding against 13-15 French).
fn draws_spent(n: i64, wn: i64, peace: bool) -> bool {
    if peace || n - wn < 2 * REDRAWS {
        n >= 2 * REDRAWS
    } else {
        wn >= REDRAWS
    }
}

/// Whether the unit's offensive draws ran out at war (for its line or its one-state line).
fn drawn_out(state: &State, id: &str, u: &Unit) -> bool {
    let prefix = key(id, &format!("draw:{}:", u.name));
    state.done.iter().any(|(k, n)| {
        let Some(tag) = k.strip_prefix(&prefix) else {
            return false;
        };
        let wn = state
            .done
            .get(&key(id, &format!("wdraw:{}:{tag}", u.name)))
            .copied()
            .unwrap_or(0);
        draws_spent(*n, wn, false)
    })
}

/// What the supply pace did for an attacker.
#[derive(Debug, PartialEq)]
enum Paced {
    /// supplied (or no supply read): the advance goes on
    Go,
    /// waiting for its supply: no execute this call
    Held,
    /// an order went out (the stop, or a relief lever)
    Acted(String),
}

/// The divisions-weighted supply percent of a unit (an army, or every army of a group) from a
/// full hoi4_supply read; None when no division of it reads a supply figure.
fn unit_supply(read: &Value, roster: &Value, u: &Unit) -> Option<f64> {
    let members: HashSet<String> = if u.role == Role::Group || joined_group(u) {
        list(roster, "armies")
            .iter()
            .filter(|r| r["army_group"].as_str() == Some(u.name.as_str()))
            .map(|r| text(&r["army"]).to_string())
            .collect()
    } else {
        HashSet::from([u.name.clone()])
    };
    let pcts: Vec<f64> = list(read, "divisions")
        .iter()
        .filter(|d| members.contains(text(&d["army"])))
        .filter_map(|d| d["supply_percent"].as_f64())
        .collect();
    (!pcts.is_empty()).then(|| pcts.iter().sum::<f64>() / pcts.len() as f64)
}

/// The war step's supply limits with the operation's own `supply.floor` over `war.supply_floor`
/// (the same keys and the same meaning: floor, hard hold, resume; rest_max_days).
fn op_limits(plan: &Value, op: &Value) -> (super::plan_war::Limits, GameHour) {
    let mut war = if plan["war"].is_object() {
        plan["war"].clone()
    } else {
        json!({})
    };
    if let Some(f) = op["supply"]["floor"].as_f64() {
        war["supply_floor"] = json!(f);
    }
    let rest_max = war["rest_max_days"].as_i64().unwrap_or(20) * DAY;
    (
        super::plan_war::Limits::of(&json!({ "war": war })),
        rest_max,
    )
}

/// THE ADVANCE WAITS FOR ITS SUPPLY (`supply.pace`, on unless false): an attacker at war whose
/// divisions' supply has fallen below the floor (`supply.floor`, else `war.supply_floor`) stops
/// its arrow and keeps its front and its line: starving divisions pressed on lose more than the
/// ground is worth, and an advance that outruns its railways only adds divisions to the starving
/// stack. While it waits the war step's relief levers act for each of its armies (a railway to
/// the node nearest the worst-fed province, toward the axis as the land is taken; one more level
/// of trucks; the out-of-supply report). It executes again at the resume level, or after
/// `rest_max_days` above the hard hold (the supply where it stands may never come back). t1939n
/// (27 Nov 2026): 45 divisions stood in Dutch Brabant on local supply of 1-2 against a demand of
/// 8-9, every arrow pressed on and the group took nothing for ten days.
#[allow(clippy::too_many_arguments)]
fn supply_pace(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    id: &str,
    op: &Value,
    u: &Unit,
    roster: &Value,
    at_war: &[String],
    lease: &str,
    now: GameHour,
) -> Result<Paced> {
    if op["supply"]["pace"] == json!(false) || !at_war.contains(&u.enemy) {
        return Ok(Paced::Go);
    }
    let hk = key(id, &format!("supplyheld:{}", u.name));
    // A HOLD THE GAME DOES NOT KEEP IS VOID: an attacker held for its supply whose stop never
    // went out (it was not executing when the hold began) and that the game reads executing (an
    // execute of the declaration's burst came after the hold) attacks all the same; kept as held, it only shut out its own repairs. It is judged
    // afresh (a due stop goes out then). w155a (29 Nov 2026): Army Group 3 read "waits for its
    // supply" from W-0.2 to W+27.1 while its front executed; two new arrows with 20 divisions
    // stood unexecuted W+16 to W+27 because the repair after the hold never ran
    let sk = key(id, &format!("supplystop:{}", u.name));
    if state.done.contains_key(&hk) && !state.done.contains_key(&sk) && executing(roster, &u.name) {
        state.done.remove(&hk);
        state.bad.remove(&super::skip_key("opsupply", &u.name));
        state.op_notes.insert(
            format!("{id}:supply:{}", u.name),
            format!(
                "{}: held for its supply but executing in the game: the hold is void, judged afresh",
                u.name
            ),
        );
    }
    let held_since = state.done.get(&hk).copied();
    // a quarter day between reads (held or not); a held one stays held meanwhile
    if state.skipped(now, "opsupply", &u.name) {
        return Ok(if held_since.is_some() {
            Paced::Held
        } else {
            Paced::Go
        });
    }
    let Ok(read) = tools.call("hoi4_supply", &json!({})) else {
        return Ok(Paced::Go);
    };
    let Some(mean) = unit_supply(&read, roster, u) else {
        return Ok(Paced::Go);
    };
    let (limits, rest_max) = op_limits(plan, op);
    let nk = format!("{id}:supply:{}", u.name);
    let Some(since) = held_since else {
        if !limits.starving(mean) {
            // a supplied attacker is looked at again in a quarter day
            state.skip(now, "opsupply", &u.name, DAY / 4);
            return Ok(Paced::Go);
        }
        // A WINNING ATTACK GOES ON: an attacker whose losses cost the enemy at least as much
        // (the mode rule's last reading, `war_modes`) is not stopped for its supply; a stop gives
        // up the ground the enemy is losing and restores nothing where it stands. The relief
        // levers act for it all the same, one per call.
        if winning(state, id, op, &u.name, now) {
            state.op_notes.insert(
                nk.clone(),
                format!(
                    "{}: supply {mean:.0}% below the floor {:.0}%, but the attack wins on its losses: \
                     it goes on (railway and trucks meanwhile)",
                    u.name,
                    limits.floor()
                ),
            );
            state.skip(now, "opsupply", &u.name, DAY / 4);
            if let Some(line) = relief_levers(
                state, tools, plan, id, u, roster, &read, &limits, lease, now,
            )? {
                return Ok(Paced::Acted(line));
            }
            return Ok(Paced::Go);
        }
        // a supply stop is a refinement: at most once per refine_days per army (an army that
        // goes on after one does not stop again at once)
        if !refine_due(state, id, op, &u.name, now) {
            state.skip(now, "opsupply", &u.name, DAY / 4);
            return Ok(Paced::Go);
        }
        refined(state, id, &u.name, now);
        state.done.insert(hk, now);
        org_stall_clear(state, id, "supply", &u.name);
        let why = format!(
            "{}: supply {mean:.0}% below the floor {:.0}%: the advance waits for its supply \
             (its front and line stay; railway and trucks first), it executes again at {:.0}%",
            u.name,
            limits.floor(),
            limits.resume()
        );
        state.op_notes.insert(nk, why.clone());
        state.done.remove(&sk);
        if executing(roster, &u.name) {
            let line = order(
                state,
                tools,
                lease,
                id,
                &why,
                "hoi4_army_plan",
                json!({"army": u.name, "execute": false}),
            )?;
            // the stop the game took: a read that still shows the attack is a stale one
            if state.last_ok == Some(true) {
                state.done.insert(sk, now);
            }
            return Ok(Paced::Acted(line));
        }
        return Ok(Paced::Held);
    };
    let waited = now.saturating_sub(since);
    // WHAT THE AXIS CAN DELIVER: supply that stood a game day without rising is what the
    // railways bring where the attacker stands; above the hard hold, waiting for the plan's resume
    // level gains nothing more (w189a, 4 Dec 2026: Army Group 1 rose 35, 41, 59, 69, 71% in 3.8
    // days and was rightly waited for; a stack whose supply stands still is not)
    let flat = org_stall_read(state, id, "supply", &u.name, mean, now);
    if limits.supplied(mean) || (!limits.held(mean) && (waited >= rest_max || flat)) {
        state.done.remove(&hk);
        state.done.remove(&sk);
        org_stall_clear(state, id, "supply", &u.name);
        state.op_notes.insert(
            nk,
            format!(
                "{}: supply {mean:.0}% after {:.1} days of waiting{}: the advance goes on",
                u.name,
                waited as f64 / DAY as f64,
                if limits.supplied(mean) || waited >= rest_max {
                    ""
                } else {
                    ", standing a day without rising (what its railways bring there)"
                }
            ),
        );
        return Ok(Paced::Go);
    }
    // the relief levers, one per call, for the armies of the unit that starve
    if let Some(line) = relief_levers(
        state, tools, plan, id, u, roster, &read, &limits, lease, now,
    )? {
        return Ok(Paced::Acted(line));
    }
    state.op_notes.insert(
        nk,
        format!(
            "{}: waits for its supply {:.1} days ({mean:.0}% of {:.0}% to resume)",
            u.name,
            waited as f64 / DAY as f64,
            limits.resume()
        ),
    );
    state.skip(now, "opsupply", &u.name, DAY / 4);
    Ok(Paced::Held)
}

/// The game's battle plan attack defines (`ready::Defines`, from `hoi4_army_hq`), read once a
/// server life; None while unreadable (asked again a game day later).
fn attack_defines(state: &mut State, tools: &dyn Tools, now: GameHour) -> Option<ready::Defines> {
    if state.attack_defines.is_none() && !state.skipped(now, "opdefines", "x") {
        match tools.call("hoi4_army_hq", &json!({})) {
            Ok(read) if ready::Defines::of(&read).is_some() => {
                state.attack_defines = Some(read["defines"].clone());
            }
            _ => state.skip(now, "opdefines", "x", DAY),
        }
    }
    state
        .attack_defines
        .as_ref()
        .and_then(|d| ready::Defines::of(&json!({ "defines": d })))
}

/// Whether `ready_pace` holds the attacker resting or names it attacking exhausted.
fn worn(state: &State, id: &str, name: &str) -> bool {
    state
        .done
        .contains_key(&key(id, &format!("readyheld:{name}")))
        || state
            .done
            .contains_key(&key(id, &format!("exhausted:{name}")))
}

/// The armies of a unit: a group's member armies, else the army itself.
fn unit_members(roster: &Value, u: &Unit) -> HashSet<String> {
    if u.role == Role::Group || joined_group(u) {
        list(roster, "armies")
            .iter()
            .filter(|r| r["army_group"].as_str() == Some(u.name.as_str()))
            .map(|r| text(&r["army"]).to_string())
            .collect()
    } else {
        HashSet::from([u.name.clone()])
    }
}

/// What one attacker reads now for the attack rule (`ready::Reading`): organisation from
/// hoi4_supply, planning from the roster, its battles from hoi4_battles (`with_battles`); None
/// when its divisions read no organisation.
fn ready_reading(
    tools: &dyn Tools,
    u: &Unit,
    roster: &Value,
    with_battles: bool,
) -> Option<ready::Reading> {
    let members = unit_members(roster, u);
    let supply = tools.call("hoi4_supply", &json!({})).ok()?;
    let (org_mean, org_fighting) = ready::organisation(&supply, &members)?;
    let mut r = ready::Reading {
        org_mean,
        org_fighting,
        planning: ready::planning(roster, &members),
        ..Default::default()
    };
    if with_battles {
        if let Ok(battles) = tools.call("hoi4_battles", &json!({"divisions": true})) {
            let army_of: HashMap<String, String> = list(&supply, "divisions")
                .iter()
                .filter_map(|d| {
                    let id = d["id"]
                        .as_str()
                        .map(String::from)
                        .or_else(|| d["id"].as_i64().map(|n| n.to_string()))?;
                    Some((id, text(&d["army"]).to_string()))
                })
                .collect();
            let odds = pace::battle_odds(&battles, &members, &army_of);
            r.battles = odds.battles;
            r.lost = odds.lost;
        }
    }
    Some(r)
}

/// The attacker's rested organisation (the highest mean its divisions were read at,
/// `op:<id>:orgpeak:<unit>` in hundredths) and its planning cap with whether its planning stood
/// still for a game day (`planpeak`, `planrise`), updated with this reading.
fn ready_peaks(
    state: &mut State,
    id: &str,
    u: &Unit,
    r: &ready::Reading,
    defs: &ready::Defines,
    now: GameHour,
) -> (f64, f64, bool) {
    let ok = key(id, &format!("orgpeak:{}", u.name));
    let org = (r.org_mean * 100.0).round() as i64;
    let peak = state.done.get(&ok).copied().unwrap_or(0).max(org);
    state.done.insert(ok, peak);
    let (pk, rk, lk) = (
        key(id, &format!("planpeak:{}", u.name)),
        key(id, &format!("planrise:{}", u.name)),
        key(id, &format!("planlast:{}", u.name)),
    );
    let mut flat = false;
    if let Some(p) = r.planning {
        let milli = (p * 1000.0).round() as i64;
        let top = state.done.get(&pk).copied().unwrap_or(0).max(milli);
        state.done.insert(pk.clone(), top);
        if state.done.get(&lk).is_none_or(|l| milli > *l) {
            state.done.insert(rk.clone(), now);
        }
        state.done.insert(lk, milli);
        flat = p > 0.0
            && state
                .done
                .get(&rk)
                .is_some_and(|t| now.saturating_sub(*t) >= DAY);
    }
    let cap = ready::planning_cap(defs, state.done.get(&pk).map(|m| *m as f64 / 1000.0));
    (peak as f64 / 100.0, cap, flat)
}

/// THE ATTACK RESTS WHEN IT IS WORN AND LOSING (`ready.pace`, on unless false; war engineer 146):
/// an executing attacker whose battles the game marks mostly lost while its fighting divisions
/// stand below the balanced mode's organisation share of their rested organisation stops its
/// arrow (front and line kept), while another of the operation's attackers carries the attack or
/// at once below the rush mode's share (the game's plan would not attack with them in any mode).
/// It executes again when its fighting divisions hold the careful mode's share and its planning
/// is within a day's gain of its cap (or stood still for a day), or after `rest_max_days`. A worn
/// attacker that may not rest is named "attacking exhausted" in the notes and the done-memory
/// (`op:<id>:exhausted:<unit>`, the monitor's attacking_exhausted). Every share is the game's own
/// (`ready::Defines`); see ready.rs for the w129a numbers it answers.
#[allow(clippy::too_many_arguments)]
fn ready_pace(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    id: &str,
    op: &Value,
    u: &Unit,
    units: &[Unit],
    roster: &Value,
    at_war: &[String],
    lease: &str,
    now: GameHour,
) -> Result<Paced> {
    if op["ready"]["pace"] == json!(false) || !at_war.contains(&u.enemy) {
        return Ok(Paced::Go);
    }
    let hk = key(id, &format!("readyheld:{}", u.name));
    let ek = key(id, &format!("exhausted:{}", u.name));
    let held_since = state.done.get(&hk).copied();
    if state.skipped(now, "opready", &u.name) {
        return Ok(if held_since.is_some() {
            Paced::Held
        } else {
            Paced::Go
        });
    }
    state.skip(now, "opready", &u.name, DAY / 4);
    let Some(defs) = attack_defines(state, tools, now) else {
        return Ok(Paced::Go);
    };
    let Some(r) = ready_reading(tools, u, roster, held_since.is_none()) else {
        return Ok(Paced::Go);
    };
    let (peak, _, _) = ready_peaks(state, id, u, &r, &defs, now);
    let nk = format!("{id}:ready:{}", u.name);
    let Some(since) = held_since else {
        let carry = units.iter().any(|v| {
            attacker(v)
                && v.name != u.name
                && executing(roster, &v.name)
                && !state
                    .done
                    .contains_key(&key(id, &format!("readyheld:{}", v.name)))
        });
        match ready::running(&defs, &r, peak, carry) {
            ready::Running::Go => {
                state.done.remove(&ek);
                if state
                    .op_notes
                    .get(&nk)
                    .is_some_and(|n| n.contains("exhausted"))
                {
                    state.op_notes.remove(&nk);
                }
                return Ok(Paced::Go);
            }
            ready::Running::Exhausted(why) => {
                state.done.entry(ek).or_insert(now);
                state.op_notes.insert(nk, format!("{}: {why}", u.name));
                return Ok(Paced::Go);
            }
            ready::Running::Rest(why) if u.role == Role::Group => {
                // THE GROUP NEVER STOPS WHOLE: it holds the operation's front; a stop of its arrow
                // gives the enemy a quiet front everywhere, while the attack mode (balanced for an
                // attacker named exhausted) keeps its worn divisions out of the attack, division by
                // division. c11w (6 Dec 2026): Army Group 3 stopped to rest 06.16-06.24, 06.28-07.09
                // and 07.12-07.14 while Panzergruppe Ost bled alone ('rested 7.2 days', 'rested 11.6
                // days'); FRA's surrender stood at 0.075 at 07.15.
                state.done.entry(ek).or_insert(now);
                state.op_notes.insert(
                    nk,
                    format!(
                        "{}: {why}; a group never stops its whole arrow: it attacks on, balanced keeps its worn divisions out",
                        u.name
                    ),
                );
                return Ok(Paced::Go);
            }
            ready::Running::Rest(why) => {
                // a rest is a refinement: at most once per refine_days per army
                if !refine_due(state, id, op, &u.name, now) {
                    state.done.entry(ek).or_insert(now);
                    state.op_notes.insert(
                        nk,
                        format!("{}: {why}; it rested lately: it goes on", u.name),
                    );
                    return Ok(Paced::Go);
                }
                refined(state, id, &u.name, now);
                state.done.insert(hk, now);
                org_stall_clear(state, id, "rsorg", &u.name);
                state.done.remove(&ek);
                let line = format!(
                    "{}: {why}: it stops its arrow and rests (front and line kept) until its \
                     divisions hold {:.0} organisation (the balanced attack's share)",
                    u.name,
                    defs.org_balanced * peak
                );
                state.op_notes.insert(nk, line.clone());
                if executing(roster, &u.name) {
                    return Ok(Paced::Acted(order(
                        state,
                        tools,
                        lease,
                        id,
                        &line,
                        "hoi4_army_plan",
                        json!({"army": u.name, "execute": false}),
                    )?));
                }
                return Ok(Paced::Held);
            }
        }
    };
    let waited = now.saturating_sub(since);
    let (_, rest_max) = op_limits(plan, op);
    // a rest whose organisation stood a game day without rising gains nothing more
    let org_flat = org_stall_read(state, id, "rsorg", &u.name, r.org_fighting, now);
    match ready::rested(&defs, &r, peak) {
        Err(short) if org_flat => {
            state.done.remove(&hk);
            org_stall_clear(state, id, "rsorg", &u.name);
            state.op_notes.insert(
                nk,
                format!(
                    "{}: rested {:.1} days: its organisation stood a day without rising ({short}): \
                     waiting gains none, the attack goes on",
                    u.name,
                    waited as f64 / DAY as f64
                ),
            );
            Ok(Paced::Go)
        }
        Ok(()) => {
            org_stall_clear(state, id, "rsorg", &u.name);
            state.done.remove(&hk);
            state.op_notes.insert(
                nk,
                format!(
                    "{}: rested {:.1} days: organisation {:.0} of {peak:.0}, planning {}: the \
                     attack goes on",
                    u.name,
                    waited as f64 / DAY as f64,
                    r.org_fighting,
                    r.planning
                        .map_or("unread".to_string(), |p| format!("{p:.2}"))
                ),
            );
            Ok(Paced::Go)
        }
        Err(short) if waited >= rest_max => {
            state.done.remove(&hk);
            org_stall_clear(state, id, "rsorg", &u.name);
            state.op_notes.insert(
                nk,
                format!(
                    "{}: rested {:.1} days, the most the plan allows: the attack goes on with {short}",
                    u.name,
                    waited as f64 / DAY as f64
                ),
            );
            Ok(Paced::Go)
        }
        Err(short) => {
            state.op_notes.insert(
                nk,
                format!(
                    "{}: rests {:.1} days: {short}",
                    u.name,
                    waited as f64 / DAY as f64
                ),
            );
            Ok(Paced::Held)
        }
    }
}

/// THE ORGANISATION STANDS STILL (pure): the highest fighting organisation read during a wait (in
/// hundredths, with the hour it was first read) and whether it stood a game day without a new
/// high. A wait for organisation that does not rise gains nothing: what holds it down (supply,
/// attrition, weather) is not cured by waiting, so the bar is no longer waited for. w169b
/// (29 Nov 2026): Panzergruppe Ost waited W+1.9 to W+10.3 for 20 of 24 at 19, 18, 18, 19 on a
/// start line fed at 23-34%; w163b: Army Group 2 rested 7.1 days for a share it never reached.
pub(super) fn org_stalled(
    high: Option<(i64, GameHour)>,
    org: i64,
    now: GameHour,
) -> ((i64, GameHour), bool) {
    match high {
        Some((h, at)) if org <= h => ((h, at), now.saturating_sub(at) >= DAY),
        _ => ((org, now), false),
    }
}

/// `org_stalled` kept in the done-memory under `op:<id>:<what>high:<unit>` / `<what>highat:`.
fn org_stall_read(
    state: &mut State,
    id: &str,
    what: &str,
    unit: &str,
    org: f64,
    now: GameHour,
) -> bool {
    let (hk, ak) = (
        key(id, &format!("{what}high:{unit}")),
        key(id, &format!("{what}highat:{unit}")),
    );
    let high = state
        .done
        .get(&hk)
        .copied()
        .zip(state.done.get(&ak).copied());
    let ((h, at), stalled) = org_stalled(high, (org * 100.0).round() as i64, now);
    state.done.insert(hk, h);
    state.done.insert(ak, at);
    stalled
}

fn org_stall_clear(state: &mut State, id: &str, what: &str, unit: &str) {
    state.done.remove(&key(id, &format!("{what}high:{unit}")));
    state.done.remove(&key(id, &format!("{what}highat:{unit}")));
}

/// The operation's opening blow: it was prepared (ready or primed) by the hour it first met the
/// war of one of its enemies (`war0:`) and has not executed yet. Its attackers execute at once,
/// whichever enemy each faces: an operation whose other enemy has been at war for long (op_france
/// against France since 1939) still opens on the declaration of the new one (Belgium,
/// Luxembourg) with every attacker (builder 283c; cut9w8 asks op_france on HOL's hour).
fn opening_blow(state: &State, id: &str, _enemy: &str) -> bool {
    if state.done.contains_key(&key(id, "exec")) {
        return false;
    }
    let prepared = ["ready", "primed"]
        .iter()
        .filter_map(|k| state.done.get(&key(id, k)).copied())
        .min();
    let Some(prepared) = prepared else {
        return false;
    };
    let war0 = key(id, "war0:");
    state
        .done
        .iter()
        .any(|(k, t)| k.starts_with(&war0) && prepared <= *t)
}

/// THE OPENING, DAY BY DAY (builder 283c): once a game day per enemy the operation fights, from
/// the hour it met the war until the enemy is out: `opening <TAG>: day N, executed k of n,
/// armour objective ..., states taken t of o`. The line goes to the log (`[ops]`) and the notes.
fn opening_day(
    state: &mut State,
    id: &str,
    units: &[Unit],
    roster: &Value,
    wars: &Value,
    enemy: &str,
    now: GameHour,
) -> Option<String> {
    let w0 = state
        .done
        .get(&key(id, &format!("war0:{enemy}")))
        .copied()?;
    // an opening only: the operation was prepared before this war began (c11w: op_france wrote
    // 'opening FRA: day 229, executed 0 of 0' every day, France at war since 1939)
    let prepared = ["ready", "primed"]
        .iter()
        .filter_map(|k| state.done.get(&key(id, k)).copied())
        .min()?;
    if prepared > w0 {
        return None;
    }
    let day = now.saturating_sub(w0) / DAY + 1;
    let dk = key(id, &format!("openday:{enemy}"));
    if state.done.get(&dk).is_some_and(|d| *d >= day) {
        return None;
    }
    state.done.insert(dk, day);
    let line = opening_day_line(units, roster, wars, enemy, day);
    state
        .op_notes
        .insert(format!("{id}:opening_day:{enemy}"), line.clone());
    Some(line)
}

/// The text of `opening_day` (pure: the roster and the wars read).
fn opening_day_line(units: &[Unit], roster: &Value, wars: &Value, enemy: &str, day: i64) -> String {
    let attackers: Vec<&Unit> = units
        .iter()
        .filter(|u| (attacker(u) || u.role == Role::Strike) && u.enemy == enemy)
        .collect();
    let executed = attackers
        .iter()
        .filter(|u| executing(roster, &u.name))
        .count();
    let armour: Vec<String> = units
        .iter()
        .filter(|u| {
            u.enemy == enemy && (u.role == Role::Strike || u.role == Role::Mobile || u.spear)
        })
        .map(|u| {
            let offs = offensives(roster, &u.name);
            let mut target: Vec<i64> = offs
                .iter()
                .flat_map(|o| ints(&o["target"]["states"]))
                .collect();
            target.sort_unstable();
            target.dedup();
            let going = offs.iter().any(|o| o["executing"] == json!(true));
            if target.is_empty() {
                format!("{} no arrow", u.name)
            } else {
                format!(
                    "{} {target:?} {}",
                    u.name,
                    if going { "executing" } else { "NOT executing" }
                )
            }
        })
        .collect();
    let taken = list(&wars["wars"], "wars")
        .iter()
        .find(|w| text(&w["enemy"]["tag"]) == enemy)
        .and_then(|w| {
            let owned = w["enemy_land"]["states_owned"].as_i64()?;
            let held = w["enemy_land"]["states_controlled"].as_i64()?;
            Some(format!("{} of {owned}", (owned - held).max(0)))
        })
        .unwrap_or_else(|| "unread".to_string());
    format!(
        "opening {enemy}: day {day}, executed {executed} of {}, armour objective {}, states taken {taken}",
        attackers.len(),
        if armour.is_empty() {
            "none".to_string()
        } else {
            armour.join("; ")
        }
    )
}

/// THE PHASE COMMENCES READY (war engineer 146): at war an attacker of the operation that has
/// not executed yet waits until its divisions hold the organisation and the planning the game
/// says they can reach (`ready::ready`), at most `rest_max_days` from the first wait; never
/// before a declaration (the date counts more there, and the planning was built in peace).
/// Some(the note) while it waits. The reads are a quarter day apart; between them the last
/// answer stands.
#[allow(clippy::too_many_arguments)]
fn commence_wait(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    id: &str,
    op: &Value,
    u: &Unit,
    roster: &Value,
    now: GameHour,
) -> Option<String> {
    if op["ready"]["pace"] == json!(false) {
        return None;
    }
    let nk = format!("{id}:commence:{}", u.name);
    // THE OPENING BLOW GOES AT ONCE (builder 283c): an attacker of an operation prepared before
    // its war (ready or primed by the declaration) executes from the declaration's hour, and an
    // execute refused there is retried at once, not after a rest (pr9b, 5 Dec 2026: Poland
    // declared 09.06.16, Panzergruppe Ost's attack was refused in the declaration's burst, then
    // "waits to commence (organisation 20 of 27)" until 09.17 and executed on 09.20)
    if opening_blow(state, id, &u.enemy) {
        state.op_notes.remove(&nk);
        return None;
    }
    let wk = key(id, &format!("commence:{}", u.name));
    // one wait per attacker within rest_max_days: an execute that fails or is put off after the
    // wait ended is retried at once, not preceded by a second wait of the same length
    let ck = key(id, &format!("commenced:{}", u.name));
    let (_, rest_max) = op_limits(plan, op);
    if state
        .done
        .get(&ck)
        .is_some_and(|t| now.saturating_sub(*t) < rest_max)
    {
        return None;
    }
    if state.skipped(now, "opcommence", &u.name) {
        return state
            .done
            .contains_key(&wk)
            .then(|| state.op_notes.get(&nk).cloned().unwrap_or_default());
    }
    state.skip(now, "opcommence", &u.name, DAY / 4);
    let defs = attack_defines(state, tools, now)?;
    let r = ready_reading(tools, u, roster, false)?;
    let (peak, cap, flat) = ready_peaks(state, id, u, &r, &defs, now);
    if !state.done.contains_key(&wk) {
        org_stall_clear(state, id, "cmorg", &u.name);
    }
    let first = *state.done.entry(wk.clone()).or_insert(now);
    let waited = now.saturating_sub(first);
    // organisation that stood a day without rising is not waited for (its cause is not time)
    let org_flat = org_stall_read(state, id, "cmorg", &u.name, r.org_fighting, now);
    match ready::ready(&defs, &r, peak, cap, flat, org_flat) {
        Err(short) if waited < rest_max => {
            let note = format!(
                "operation {id}: {} waits to commence its attack for {short} ({:.1} of at most \
                 {:.0} days)",
                u.name,
                waited as f64 / DAY as f64,
                rest_max as f64 / DAY as f64
            );
            state.op_notes.insert(nk, note.clone());
            Some(note)
        }
        out => {
            state.done.remove(&wk);
            org_stall_clear(state, id, "cmorg", &u.name);
            state.done.insert(ck, now);
            state.op_notes.insert(
                nk,
                match out {
                    Ok(()) => format!(
                        "operation {id}: {} commences ready after {:.1} days (organisation {:.0} \
                         of {peak:.0}{}, planning {})",
                        u.name,
                        waited as f64 / DAY as f64,
                        r.org_fighting,
                        if org_flat && peak > 0.0 && r.org_fighting < defs.org_careful * peak {
                            ": it stood a day without rising, waiting gains none"
                        } else {
                            ""
                        },
                        r.planning
                            .map_or("unread".to_string(), |p| format!("{p:.2}"))
                    ),
                    Err(short) => format!(
                        "operation {id}: {} commences after the most the plan allows with {short}",
                        u.name
                    ),
                },
            );
            None
        }
    }
}

/// The war step's supply relief (a railway toward the worst-fed province, a level of trucks,
/// the report), one lever per call, for the armies of `u` that read a supply figure.
#[allow(clippy::too_many_arguments)]
fn relief_levers(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    id: &str,
    u: &Unit,
    roster: &Value,
    read: &Value,
    limits: &super::plan_war::Limits,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let members: Vec<Value> = list(roster, "armies")
        .iter()
        .filter(|r| text(&r["army"]) == u.name || r["army_group"].as_str() == Some(u.name.as_str()))
        .cloned()
        .collect();
    for army in &members {
        let one = Unit {
            name: text(&army["army"]).to_string(),
            role: Role::Line,
            ..u.clone()
        };
        let Some(supply) = unit_supply(read, roster, &one) else {
            continue;
        };
        if let Some(line) = super::plan_war::supply_relief(
            state,
            tools,
            lease,
            plan,
            army,
            Some(read),
            supply,
            limits,
            now,
        )? {
            return Ok(Some(format!("operation {id}: {line}")));
        }
    }
    Ok(None)
}

/// Whether the mode rule's last reading of `name` (within three of its periods) said the attack
/// wins on its losses (`op:<id>:modewin:<name>`, set by `war_modes`).
fn winning(state: &State, id: &str, op: &Value, name: &str, now: GameHour) -> bool {
    let fresh = 3 * pace::Rule::of(op).days * DAY;
    state
        .done
        .get(&key(id, &format!("modewin:{name}")))
        .is_some_and(|t| now.saturating_sub(*t) <= fresh)
}

/// Whether a unit has an offensive arrow that holds divisions (or reads no count) and does not
/// execute.
fn idle_arrows(roster: &Value, name: &str) -> bool {
    offensives(roster, name).iter().any(|off| {
        off["executing"] != json!(true) && off["divisions"].as_i64().is_none_or(|d| d > 0)
    }) || idle_fronts(roster, name)
}

/// A FRONT OF AN ATTACKER THAT HOLDS DIVISIONS AND DOES NOT EXECUTE while another of its orders
/// does (pure): a front drawn or given divisions after the execute (a spread onto a new border
/// front) starts unexecuted and carries no arrow, so the arrow checks never saw it. p141b (29 Nov
/// 2026): Panzergruppe Nord's second front (3 of 11 divisions) stood unexecuted from W+1.4, when
/// the spread drew it, to W+8.5, when a stalled line finally sent an execute.
fn idle_fronts(roster: &Value, name: &str) -> bool {
    let fronts: Vec<&Value> = orders(roster, name)
        .iter()
        .filter(|o| o["kind"] == json!("front"))
        .collect();
    fronts.iter().any(|o| o["executing"] == json!(true))
        && fronts.iter().any(|o| {
            o["executing"] != json!(true) && o["divisions"].as_i64().is_some_and(|d| d > 0)
        })
}

/// The read-back of the commitment: an attacker at war that does not execute (an arrow of its
/// standing still, or its line's arrow unexecuted) is noted with the hour it was first seen so,
/// `op:<id>:notexec:<army>`; a day on, the operation's notes say so in words the monitor and the
/// West reading look for ("NOT EXECUTING"). Executing again clears both.
fn note_not_executing(
    state: &mut State,
    id: &str,
    u: &Unit,
    stands: bool,
    at_war: &[String],
    now: GameHour,
) {
    let k = key(id, &format!("notexec:{}", u.name));
    let tk = key(id, &format!("notexectry:{}", u.name));
    let nk = format!("{id}:notexec:{}", u.name);
    if !stands || !at_war.contains(&u.enemy) {
        state.done.remove(&k);
        state.done.remove(&tk);
        state.op_notes.remove(&nk);
        return;
    }
    let since = *state.done.entry(k).or_insert(now);
    if now - since >= DAY {
        // what was sent, never "executed again": w126a (28 Nov 2026) said so for 17.6 days while
        // every execute read back on the army's fronts and its arrow stayed unexecuted
        let tries = state.done.get(&tk).copied().unwrap_or(0);
        state.op_notes.insert(
            nk,
            format!(
                "{}: NOT EXECUTING for {:.1} days at war against {} (an arrow stands unexecuted): {tries} execute order(s) taken since, the arrow still reads unexecuted",
                u.name,
                (now - since) as f64 / DAY as f64,
                u.enemy
            ),
        );
    }
}

/// Whether an execute's answer says the plan already executes while some of its orders do not
/// (the tool's `plan_partly_executing`, or a receipt that lists unexecuted orders); pure.
fn partly_executing(answer: &str) -> bool {
    if answer.contains("plan_partly_executing") {
        return true;
    }
    // the receipt's detail: an unexecuted order WITH divisions (one without is started by no
    // restart: it needs divisions)
    let Some(at) = answer.find("\"unexecuted\":[") else {
        return false;
    };
    let rest = &answer[at..];
    let rest = &rest[..rest.find(']').unwrap_or(rest.len())];
    rest.split("\"divisions\":").skip(1).any(|d| {
        d.trim_start()
            .chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse::<u64>()
            .is_ok_and(|n| n > 0)
    })
}

/// Tries of one answer (an assign or a delete) to an order without divisions.
const EMPTY_TRIES: i64 = 2;

/// The answer to an order of the plan that holds no divisions and does not execute.
#[derive(Clone, Copy, Debug, PartialEq)]
enum EmptyAnswer {
    /// delete the order (its id)
    Delete(i64),
    /// give the order (its id) this many of the army's divisions (the bar's assign)
    Assign(i64, i64),
}

/// The answers to the orders of `army`'s plan that hold no divisions and do not execute (what the
/// tool's `plan_order_without_divisions` names; no execute or stop starts them); pure.
/// - an offensive beside another of its front that holds divisions is a second arrow: deleted;
/// - a front's only offensive takes the front's divisions when orders go by command (the bar's
///   assign is in-process only), else it is deleted and the line's own redraw paints it again;
/// - a front without divisions, with no offensive that holds any, beside another front of the army
///   that holds divisions, is deleted: the capacity spread gives a front facing no enemy none.
///
/// p129a (28 Nov 2026): arrow 386 (0 divisions) stood beside Army 7's executing spearhead for 5.3
/// days, and six executes could not start it.
fn empty_answers(roster: &Value, army: &str, by_command: bool) -> Vec<EmptyAnswer> {
    let fronts: Vec<&Value> = orders(roster, army)
        .iter()
        .filter(|o| text(&o["kind"]) == "front")
        .collect();
    let holds = |o: &Value| o["divisions"].as_i64().is_some_and(|d| d > 0);
    let empty = |o: &Value| o["divisions"].as_i64() == Some(0) && o["executing"] != json!(true);
    let mut out = Vec::new();
    for f in &fronts {
        let offs = list(f, "offensives");
        for off in offs.iter().filter(|o| empty(o)) {
            let Some(oid) = off["id"].as_i64() else {
                continue;
            };
            let beside = offs
                .iter()
                .any(|o| o["id"].as_i64() != Some(oid) && holds(o));
            let front_n = f["divisions"].as_i64().unwrap_or(0);
            out.push(if !beside && by_command && front_n > 0 {
                EmptyAnswer::Assign(oid, front_n)
            } else {
                EmptyAnswer::Delete(oid)
            });
        }
        let other_holds = fronts.iter().any(|g| g["id"] != f["id"] && holds(g));
        if empty(f) && !offs.iter().any(holds) && other_holds {
            if let Some(fid) = f["id"].as_i64() {
                out.push(EmptyAnswer::Delete(fid));
            }
        }
    }
    out
}

/// THE ANSWER TO AN ORDER WITHOUT DIVISIONS (after the tool's `plan_order_without_divisions`,
/// `op:<id>:empty:<army>`): one order per call by `empty_answers`, each answer at most
/// EMPTY_TRIES times; an assign that would not take falls back to the delete. The mark is spent
/// once nothing is left to answer.
fn empty_orders(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    u: &Unit,
    roster: &Value,
    lease: &str,
) -> Result<Option<String>> {
    let ek = key(id, &format!("empty:{}", u.name));
    if !state.done.contains_key(&ek) {
        return Ok(None);
    }
    for answer in empty_answers(roster, &u.name, by_cmd(state, id)) {
        let tries_of = |state: &State, a: EmptyAnswer| {
            let k = match a {
                EmptyAnswer::Delete(o) => key(id, &format!("emptydel:{}:{o}", u.name)),
                EmptyAnswer::Assign(o, _) => key(id, &format!("emptyasg:{}:{o}", u.name)),
            };
            let n = state.done.get(&k).copied().unwrap_or(0);
            (k, n)
        };
        let mut a = answer;
        if let EmptyAnswer::Assign(o, _) = a {
            if tries_of(state, a).1 >= EMPTY_TRIES {
                a = EmptyAnswer::Delete(o);
            }
        }
        let (tk, tries) = tries_of(state, a);
        if tries >= EMPTY_TRIES {
            continue;
        }
        state.done.insert(tk, tries + 1);
        let (what, args) = match a {
            EmptyAnswer::Delete(o) => (
                format!(
                    "{}: order {o} holds no divisions and no execute starts it: delete it",
                    u.name
                ),
                json!({"army": u.name, "delete_order": o}),
            ),
            EmptyAnswer::Assign(o, n) => (
                format!(
                    "{}: order {o} holds no divisions: it takes its front's {n}",
                    u.name
                ),
                json!({"army": u.name, "assign": {"order": o, "count": n}}),
            ),
        };
        return Ok(Some(order(
            state,
            tools,
            lease,
            id,
            &what,
            "hoi4_army_plan",
            args,
        )?));
    }
    state.done.remove(&ek);
    Ok(None)
}

/// The divisions of an army or army group by name: the army row's count, else the sum of the
/// armies whose group it is (a group's own row holds none); pure.
fn named_divisions(roster: &Value, name: &str) -> i64 {
    army_row(roster, name)
        .and_then(|r| r["division_count"].as_i64())
        .unwrap_or_else(|| {
            list(roster, "armies")
                .iter()
                .filter(|r| r["army_group"].as_str() == Some(name))
                .filter_map(|r| r["division_count"].as_i64())
                .sum()
        })
}

/// A unit's divisions: its army row's count, for a group the sum of its member armies'; pure.
fn unit_division_count(roster: &Value, u: &Unit) -> i64 {
    if u.role != Role::Group {
        return army_row(roster, &u.name)
            .and_then(|r| r["division_count"].as_i64())
            .unwrap_or(0);
    }
    list(roster, "armies")
        .iter()
        .filter(|r| {
            r["army_group"].as_str() == Some(u.name.as_str())
                || u.members.iter().any(|m| m == text(&r["army"]))
        })
        .filter_map(|r| r["division_count"].as_i64())
        .sum()
}

/// The member army of group `u` with most divisions standing on the front `ours` (its line's
/// provinces; ties by name), else the member with most divisions; None without members. Pure.
fn choke_donor(supply: &Value, roster: &Value, u: &Unit, ours: &HashSet<i64>) -> Option<String> {
    let members: Vec<(String, i64)> = list(roster, "armies")
        .iter()
        .filter(|r| {
            r["army_group"].as_str() == Some(u.name.as_str())
                || u.members.iter().any(|m| m == text(&r["army"]))
        })
        .map(|r| {
            (
                text(&r["army"]).to_string(),
                r["division_count"].as_i64().unwrap_or(0),
            )
        })
        .collect();
    let on_front = |army: &str| {
        list(supply, "divisions")
            .iter()
            .filter(|d| {
                text(&d["army"]) == army
                    && d["province_id"].as_i64().is_some_and(|p| ours.contains(&p))
            })
            .count()
    };
    members
        .iter()
        .max_by(|a, b| {
            on_front(&a.0)
                .cmp(&on_front(&b.0))
                .then(a.1.cmp(&b.1))
                .then(b.0.cmp(&a.0))
        })
        .map(|(n, _)| n.clone())
}

/// Whether an army whose line's restarts (REDRAWS) are spent may be stopped and executed once
/// more: its arrow has read unexecuted a game day since the last restart (or since it was first
/// seen so, when no restart of this line is recorded). A plain execute leaves an arrow drawn on
/// an executing front unexecuted, so without a renewed restart the arrow stood for the rest of
/// the war; once a day at most keeps the planning a stop costs bounded. Pure but for the reads.
fn restart_renewed(state: &State, id: &str, army: &str, line: i64, now: GameHour) -> bool {
    let last = state
        .done
        .get(&key(id, &format!("restartat:{army}:{line}")))
        .copied();
    let since = state
        .done
        .get(&key(id, &format!("notexec:{army}")))
        .copied();
    let from = match (last, since) {
        (Some(a), Some(b)) => a.max(b),
        (a, b) => match a.or(b) {
            Some(t) => t,
            None => return false,
        },
    };
    now.saturating_sub(from) >= DAY
}

fn executing(roster: &Value, name: &str) -> bool {
    if army_row(roster, name).is_some_and(|r| r["plan_executing"] == json!(true)) {
        return true;
    }
    orders(roster, name).iter().any(|o| {
        o["executing"] == json!(true)
            || list(o, "offensives")
                .iter()
                .any(|off| off["executing"] == json!(true))
    })
}

/// The state a front order clicks near: the plan's `click_state`, else the enemy's border state
/// nearest the middle of the own states (map centres when known), else the first own state.
fn click_state(state: &State, wars: &Value, u: &Unit) -> Option<i64> {
    let theirs: Vec<i64> = list(wars, "borders")
        .iter()
        .filter(|b| text(&b["neighbour_tag"]) == u.enemy)
        .flat_map(|b| ints(&b["neighbour_states"]))
        .collect();
    // the plan's click when it is a state on the border with the enemy (or no border is read); a
    // click at a state that touches no own land finds no highlighted front (g17n, 23 Nov 2026:
    // the Ardennes 980 does not touch Germany, the group's front was refused for five months)
    if let Some(c) = u.click {
        if theirs.is_empty() || theirs.contains(&c) {
            return Some(c);
        }
    }
    let centre = |ids: &[i64]| -> Option<(f64, f64)> {
        let pts: Vec<(f64, f64)> = ids
            .iter()
            .filter_map(|s| state.centers.get(&(*s as i32)).copied())
            .collect();
        (!pts.is_empty()).then(|| {
            let n = pts.len() as f64;
            (
                pts.iter().map(|p| p.0).sum::<f64>() / n,
                pts.iter().map(|p| p.1).sum::<f64>() / n,
            )
        })
    };
    if let Some((x, z)) = centre(&u.own_states) {
        if let Some(best) = theirs
            .iter()
            .filter_map(|s| state.centers.get(&(*s as i32)).map(|p| (*s, *p)))
            .min_by(|a, b| {
                let d = |p: (f64, f64)| (p.0 - x).powi(2) + (p.1 - z).powi(2);
                d(a.1).total_cmp(&d(b.1))
            })
        {
            return Some(best.0);
        }
    }
    theirs
        .first()
        .copied()
        .or_else(|| u.own_states.first().copied())
        .or_else(|| u.line.first().copied())
}

/// The own border state facing `enemy` (hoi4_wars borders) where the army stands with the most
/// divisions; None when it stands in none of them.
fn standing_border_state(roster: &Value, wars: &Value, enemy: &str, name: &str) -> Option<i64> {
    let ours: HashSet<i64> = list(wars, "borders")
        .iter()
        .filter(|b| text(&b["neighbour_tag"]) == enemy)
        .flat_map(|b| ints(&b["own_border_states"]))
        .collect();
    let row = army_row(roster, name)?;
    row["states"]
        .as_object()?
        .iter()
        .filter_map(|(s, n)| Some((s.parse::<i64>().ok()?, n.as_i64().unwrap_or(0))))
        .filter(|(s, n)| *n > 0 && ours.contains(s))
        .max_by_key(|(s, n)| (*n, -*s))
        .map(|(s, _)| s)
}

/// At war: the enemy state across the contact line (hoi4_wars borders) nearest the middle of
/// `line`; a front clicked there finds the contact line.
fn contact_state(state: &State, wars: &Value, enemy: &str, line: &[i64]) -> Option<i64> {
    let theirs: Vec<i64> = list(wars, "borders")
        .iter()
        .filter(|b| enemy.is_empty() || text(&b["neighbour_tag"]) == enemy)
        .flat_map(|b| ints(&b["neighbour_states"]))
        .collect();
    let pts: Vec<(f64, f64)> = line
        .iter()
        .filter_map(|s| state.centers.get(&(*s as i32)).copied())
        .collect();
    if pts.is_empty() {
        return theirs.first().copied();
    }
    let n = pts.len() as f64;
    let (x, z) = (
        pts.iter().map(|p| p.0).sum::<f64>() / n,
        pts.iter().map(|p| p.1).sum::<f64>() / n,
    );
    theirs
        .iter()
        .filter_map(|s| state.centers.get(&(*s as i32)).map(|p| (*s, *p)))
        .min_by(|a, b| {
            let d = |p: (f64, f64)| (p.0 - x).powi(2) + (p.1 - z).powi(2);
            d(a.1).total_cmp(&d(b.1))
        })
        .map(|(s, _)| s)
        .or_else(|| theirs.first().copied())
}

fn line_tag(line: &[i64]) -> String {
    line.iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join("-")
}

/// FORCE BY NEED, ON TO THE NEXT WAR: when an enemy of the operation is out, the formations that
/// fought it on fronts of their own (wings, armour; never the group or its line armies, which
/// follow the operation's next enemy) are handed to the operation's `on_capitulation.next` when
/// that operation names them, one of its enemies is at war with us and a border with it can be
/// reached (hoi4_wars own border states). The armour still joins the operation's main weight
/// while that fights (THE ARMOUR JOINS THE MAIN WEIGHT). The hand-over is kept
/// (`op:<id>:released:<army>`): the next operation starts with it (free start) and owns it.
#[allow(clippy::too_many_arguments)]
fn release_to_next(
    state: &mut State,
    plan: &Value,
    id: &str,
    op: &Value,
    units: &mut Vec<Unit>,
    roster: &Value,
    wars: &Value,
    out: &[String],
    at_war: &[String],
    now: GameHour,
) {
    if out.is_empty() {
        return;
    }
    let next_id = text(&op["on_capitulation"]["next"]);
    let Some(next) = list(plan, "operations")
        .iter()
        .find(|o| text(&o["id"]) == next_id && !next_id.is_empty())
    else {
        return;
    };
    if next["start"] == json!("trigger") {
        return;
    }
    let fighting = war_tags(wars);
    let reachable = strings(next, "enemies").into_iter().find(|e| {
        fighting.contains(e)
            && list(wars, "borders").iter().any(|b| {
                text(&b["neighbour_tag"]) == e.as_str() && !ints(&b["own_border_states"]).is_empty()
            })
    });
    let Some(enemy) = reachable else {
        return;
    };
    let main_fights = units
        .iter()
        .find(|u| u.role == Role::Group)
        .is_some_and(|g| at_war.contains(&g.enemy) && !out.contains(&g.enemy));
    let theirs: HashSet<String> = army_hints(next)
        .iter()
        .map(|h| name_of(state, roster, h))
        .collect();
    let mut gone = Vec::new();
    for u in units.iter() {
        let armour = u.role == Role::Strike || u.spear || u.role == Role::Mobile;
        if !out.contains(&u.enemy)
            || matches!(u.role, Role::Group | Role::Line | Role::Hold)
            || (armour && main_fights)
            || !theirs.contains(&u.name)
        {
            continue;
        }
        state
            .done
            .insert(key(id, &format!("released:{}", u.name)), now);
        gone.push(u.name.clone());
    }
    if gone.is_empty() {
        return;
    }
    units.retain(|u| !gone.contains(&u.name));
    state.op_notes.insert(
        format!("{id}:handover"),
        format!(
            "operation {id}: {} handed on to {next_id} (at war with {enemy}, its border reached): \
             the enemy {} is out",
            gone.join(", "),
            out.join(", ")
        ),
    );
}

/// An enemy out of the operation hands its units to `next` (the first enemy at war, in list
/// order). THE ARMOUR JOINS THE MAIN WEIGHT: an armoured formation goes instead to the enemy the
/// operation's group (its main weight) still fights (w53a, 23 Nov 2026: Panzergruppe Ost took
/// Luxembourg on day 4 and then went alone through the Ardennes at Belgium, 0 of 86 points in
/// 28 days, while the group's attack on Holland stalled at 14 of 91 without it; the fast w46a1
/// had it in the Dutch core on day 15). Pure.
fn hand_over_out(
    units: &mut [Unit],
    out: &[String],
    beaten: &[String],
    at_war: &[String],
    next: &str,
) {
    let main = units
        .iter()
        .find(|u| u.role == Role::Group)
        .map(|g| g.enemy.clone())
        .filter(|e| at_war.contains(e) && !beaten.contains(e) && !out.contains(e));
    for u in units.iter_mut() {
        if out.contains(&u.enemy) {
            let armour = u.role == Role::Strike || u.spear || u.role == Role::Mobile;
            u.enemy = match &main {
                Some(m) if armour => m.clone(),
                _ => next.to_string(),
            };
        }
    }
}

/// Map centres of the operation's enemies' states (read once per enemy).
pub(super) fn learn_centres(state: &mut State, tools: &dyn Tools, tags: &[String]) {
    for tag in tags {
        // the centres live in this server life: a tag is read once per life (the done key a
        // continued campaign carries in plan_state said "read" while this life had read only the
        // enemy's states, so the own front states had no centre and group_cap never split: w42s)
        if tag.is_empty() || state.centre_tags.contains(tag) {
            continue;
        }
        if let Ok(read) = tools.call("hoi4_states", &json!({"query": tag})) {
            for row in list(&read, "states") {
                if let (Some(id), Some(x), Some(z)) = (
                    row["state_id"].as_i64(),
                    row["x"].as_f64(),
                    row["z"].as_f64(),
                ) {
                    state.centers.insert(id as i32, (x, z));
                }
                if let (Some(id), Some(region)) = (row["state_id"].as_i64(), row["region"].as_i64())
                {
                    state.regions.insert(id as i32, region);
                }
            }
            state.centre_tags.insert(tag.clone());
        }
    }
}

/// One operation order through the ledger; the line names the operation and the unit.
/// F47 (bridge 61c3354c; live w21c: Army 8 and Army 5): an offensive for an army whose only
/// front is its group's is refused `army_has_no_front`; the route that works is the army's own
/// front first (toward the same state the offensive names), then the offensive. `front_first`:
/// the group refusal's `army_fronts` already said it has none. (ok, said)
/// Every operation order to an army goes here: the step's class (WAR_STEP, PEACE_STEP) is
/// recorded from its tool, its arguments and the refusal's code for `order` to keep per operation.
fn army_order(
    state: &mut State,
    tools: &dyn Tools,
    lease: &str,
    tool: &str,
    args: Value,
    front_first: bool,
) -> Result<(bool, String)> {
    let refused_before = state
        .oblige
        .op_refused
        .get(&(text(&args["army"]).to_string(), tool.to_string()))
        .map(|r| r.0.clone());
    let a = args.clone();
    let (ok, why) = army_order_inner(state, tools, lease, tool, args, front_first)?;
    let code = if why.starts_with("waits: ") {
        refused_before
    } else if ok || why.starts_with("deferred") || why.starts_with("skipped") {
        None
    } else {
        Some(text(&state.last_answer["code"]).to_string())
    };
    if !ok && waited_for_input(&why) {
        state.done.insert(INPUT_WAIT.to_string(), state.last_hour);
    }
    if ok {
        state.done.insert(PEACE_STEP.to_string(), state.last_hour);
        state.done.insert(TOOK.to_string(), state.last_hour);
    } else if let Some(code) = code {
        let class = if war_only_step(tool, &a, &code) {
            WAR_STEP
        } else {
            PEACE_STEP
        };
        state.done.insert(class.to_string(), state.last_hour);
    }
    Ok((ok, why))
}

/// THE ONE PREDICATE (R-q18, coordinator 9, 11 Dec 2026): a step the game accepts only once the
/// war exists: the execute of a battle plan refused for want of one (invalid_target: 'This army
/// has no battle plan; draw a front line first', the front stands on a border only the war
/// makes), or any order refused for want of a border or a front with the enemy. From the step's
/// tool, arguments and the game's refusal code, never from note text. Pure.
pub(super) fn war_only_step(tool: &str, args: &Value, code: &str) -> bool {
    matches!(
        code,
        "no_border" | "army_has_no_front" | "army_without_border"
    ) || (tool == "hoi4_army_plan" && args["execute"] == json!(true) && code == "invalid_target")
}

/// Scratch keys: the class of the last army order `army_order` saw (taken by `order`).
const WAR_STEP: &str = "opstep:war";
const PEACE_STEP: &str = "opstep:peace";

fn army_order_inner(
    state: &mut State,
    tools: &dyn Tools,
    lease: &str,
    tool: &str,
    args: Value,
    front_first: bool,
) -> Result<(bool, String)> {
    // F54 (w24a: every army's own front toward the operation's target was refused
    // army_cannot_reach, 42 refusal lines, no offensive): an army's own front is drawn on the
    // border it STANDS on: across from the own states its divisions are in, onto the hostile
    // state there (the operation's target when it borders them, else the one most of its
    // states touch); the offensive then goes from it toward the target. A front refused once
    // is not asked again for that army (one typed finding).
    // F57 (w26a: the armies' own fronts were refused detachment_in_force by the own-soil guard,
    // their divisions being out on a strike or screen): an army with divisions out gets its
    // front for the divisions it has free (`hoi4_army_front divisions`, at most 48), which
    // leaves those out where they are
    let scoped = |state: &State, a: &mut Value| -> Option<String> {
        let army = text(&a["army"]).to_string();
        if !state.oblige.detached.values().any(|d| d.0 == army) {
            return None;
        }
        let supply = tools
            .call("hoi4_supply", &json!({"summary": false}))
            .unwrap_or(Value::Null);
        let free: Vec<String> = list(&supply, "divisions")
            .iter()
            .filter(|d| text(&d["army"]) == army.as_str())
            .filter_map(|d| d["id"].as_str())
            .filter(|d| !state.oblige.detached.contains_key(*d))
            .take(48)
            .map(str::to_string)
            .collect();
        if free.is_empty() {
            return Some(format!(
                "army_all_detached: every division of {army} is out on own-soil orders; no front of its own until they are back"
            ));
        }
        a["divisions"] = json!(free);
        None
    };
    // J3b (11 Dec 2026: Armee Pommern's 'no border with a hostile state' learned before the
    // declaration on Holland was kept after it, 'not asked again', and Army Group 2 never got an
    // offensive): a refusal is kept only while the world it read holds: the war, the states the
    // army stands in and the hostile border. A war declared, an army moved or a neighbour turned
    // hostile asks again.
    let world = |state: &State, army: &str| -> String {
        let roster = tools
            .call("hoi4_armies", &json!({"threat": false}))
            .unwrap_or(Value::Null);
        let mut stands: Vec<i64> = army_row(&roster, army)
            .and_then(|r| r["states"].as_object().cloned())
            .map(|o| o.keys().filter_map(|k| k.parse::<i64>().ok()).collect())
            .unwrap_or_default();
        stands.sort_unstable();
        let wars = tools.call("hoi4_wars", &json!({})).unwrap_or(Value::Null);
        let mut hostile: Vec<i64> = list(&wars, "borders")
            .iter()
            .filter(|b| b["hostile"] == json!(true))
            .flat_map(|b| {
                b["neighbour_states"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_i64)
                    .collect::<Vec<_>>()
            })
            .collect();
        hostile.sort_unstable();
        hostile.dedup();
        format!("{}|{stands:?}|{hostile:?}", state.war_active)
    };
    let front = |state: &mut State| -> Result<(bool, String)> {
        let army = text(&args["army"]).to_string();
        if let Some((why, was)) = state.oblige.front_refused.get(&army).cloned() {
            if world(state, &army) == was {
                return Ok((
                    false,
                    format!("own_front_refused_before: {why}; not asked again while the war, its states and the hostile border read as then"),
                ));
            }
            state.oblige.front_refused.remove(&army);
        }
        let target = args["state_id"].as_i64();
        // the server's own front_states first (the operation's target when it is one of them)
        if let Some(fs) = state.oblige.front_states.get(&army).cloned() {
            let pick = fs
                .iter()
                .find(|f| f["state_id"].as_i64().is_some() && f["state_id"].as_i64() == target)
                .or_else(|| fs.iter().find(|f| f["state_id"].as_i64().is_some()));
            if let Some(f) = pick {
                let mut a = json!({"army": army, "state_id": f["state_id"]});
                if let Some(o) = f["borders"].as_i64() {
                    a["from_states"] = json!([o]);
                }
                if let Some(why) = scoped(state, &mut a) {
                    return Ok((false, why));
                }
                let (ok, w) = state.act(tools, lease, "hoi4_army_front", a, "of")?;
                if !ok && !w.starts_with("deferred") {
                    let was = world(state, &army);
                    state.oblige.front_refused.insert(army, (w.clone(), was));
                }
                return Ok((ok, w));
            }
        }
        let (stands, pick) = own_front_pick(tools, &army, target);
        let Some((across_state, from)) = pick else {
            let why = format!(
                "{army} stands on no border with a hostile state (its states {stands:?}): no front of its own"
            );
            let was = world(state, &army);
            state.oblige.front_refused.insert(army, (why.clone(), was));
            return Ok((false, format!("army_without_border: {why}")));
        };
        let mut f = front_from(&army, across_state, &from);
        if let Some(why) = scoped(state, &mut f) {
            return Ok((false, why));
        }
        let (ok, w) = state.act(tools, lease, "hoi4_army_front", f, "of")?;
        if !ok && !w.starts_with("deferred") {
            let was = world(state, &army);
            state.oblige.front_refused.insert(army, (w.clone(), was));
        }
        Ok((ok, w))
    };
    let mut said = Vec::new();
    let army = text(&args["army"]).to_string();
    // F57 (w26a: Armee Mitte, Armee Sued and Panzergruppe Ost refused army_has_no_front 13 times
    // in about 60 s; their own fronts never went): after a typed refusal the next call for that
    // army and tool differs or waits: it is not sent again while the army's orders read as they
    // did (a game day at most), the war, its states and the hostile border included; an order
    // of ours that took for the army clears it
    let orders_now = |state: &State| -> String {
        let roster = tools
            .call("hoi4_armies", &json!({"threat": false}))
            .unwrap_or(Value::Null);
        let mut ids: Vec<i64> = army_row(&roster, &army)
            .map(|r| {
                list(r, "plan")
                    .iter()
                    .filter_map(|o| o["id"].as_i64())
                    .collect()
            })
            .unwrap_or_default();
        ids.sort_unstable();
        let out = state
            .oblige
            .detached
            .values()
            .filter(|d| d.0 == army)
            .count();
        // (J3b: the world too: a refusal for want of a front or border waited out the day after
        // the declaration that made the border)
        format!("{ids:?}/{out}/{}", world(state, &army))
    };
    let key = (army.clone(), tool.to_string());
    if let Some((code, was, at)) = state.oblige.op_refused.get(&key).cloned() {
        // (the refusal's own answer, e.g. its front for army_has_no_front, went with it)
        // at war a refusal of the input route (inproc_refused, input_*) is not a reason to wait
        // (DRESS-q26: Army Group 1's offensive through 35 waited "refused inproc_refused and
        // nothing changed since")
        let route = code.starts_with("inproc_") || code.starts_with("input_");
        if !(state.war_active && route)
            && was == orders_now(state)
            && state.last_hour.saturating_sub(at) < DAY
        {
            return Ok((
                false,
                format!("waits: {tool} for {army} was refused {code} and nothing changed since"),
            ));
        }
    }
    if front_first && tool == "hoi4_army_offensive" {
        let (k, w) = front(state)?;
        said.push(format!("its own front first: {k} {w}"));
    }
    let (mut ok, mut why) = state.act(tools, lease, tool, args.clone(), "op")?;
    if !ok
        && tool == "hoi4_army_offensive"
        && state.last_answer["code"] == json!("army_has_no_front")
    {
        let (k, w) = front(state)?;
        said.push(format!("army_has_no_front: its own front: {k} {w}"));
        if k {
            // the front is what the refusal waited for: the offensive goes once more
            state.ledger_forget(tool, &args);
            (ok, why) = state.act(tools, lease, tool, args, "op")?;
        }
    }
    let code = text(&state.last_answer["code"]).to_string();
    if ok {
        state.oblige.op_refused.remove(&key);
    } else if !code.is_empty() && !why.starts_with("deferred") {
        let fp = orders_now(state);
        state
            .oblige
            .op_refused
            .insert(key, (code, fp, state.last_hour));
    }
    if said.is_empty() {
        Ok((ok, why))
    } else {
        Ok((ok, format!("{}; {why}", said.join("; "))))
    }
}

/// An operation's order: after it the operation's `warstep` mark says whether its last step
/// was one only the war lets the game take (some army's order: WAR_STEP), and any order clears
/// the 'prepared, waits for execute_on' mark (`awaitwar`).
fn order(
    state: &mut State,
    tools: &dyn Tools,
    lease: &str,
    id: &str,
    what: &str,
    tool: &str,
    args: Value,
) -> Result<String> {
    state.done.remove(WAR_STEP);
    state.done.remove(PEACE_STEP);
    state.done.remove(TOOK);
    state.done.remove(INPUT_WAIT);
    let out = order_inner(state, tools, lease, id, what, tool, args)?;
    let war = state.done.remove(WAR_STEP);
    let peace = state.done.remove(PEACE_STEP);
    if let Some(at) = war {
        state.done.insert(key(id, "warstep"), at);
    } else if peace.is_some() {
        state.done.remove(&key(id, "warstep"));
    }
    if war.is_some() || peace.is_some() {
        state.done.remove(&key(id, "awaitwar"));
    }
    // THE INPUT OWED (coordinator 9, 11 Dec 2026): an order of the operation that waited for the
    // input (the war's turn by command alone) or for the tick's budget keeps its first hour until
    // an order of it reaches the game; the operation goes first in the next turn and the war takes
    // the input once it is owed half a game day (see `input_owed_since`)
    let waited = state.done.remove(INPUT_WAIT).is_some();
    if war.is_some() || peace.is_some() {
        state.done.remove(&key(id, "inputowed"));
    } else if waited {
        state
            .done
            .entry(key(id, "inputowed"))
            .or_insert(state.last_hour);
    }
    // A HOLD MUST BE WORTH ITS WAIT: a step the game took is progress; a peace step refused or
    // unverified opens the 'undone' clock (kept while nothing is taken), named in the notes
    if state.done.remove(TOOK).is_some() {
        state.done.remove(&key(id, "undone"));
        state.op_notes.remove(&format!("{id}:undone"));
    } else if peace.is_some() {
        state
            .done
            .entry(key(id, "undone"))
            .or_insert(state.last_hour);
        state
            .op_notes
            .insert(format!("{id}:undone"), format!("{what}: {out}"));
    }
    Ok(out)
}

/// Scratch key: an army order of the operation's last order waited for the input or the budget.
const INPUT_WAIT: &str = "opstep:inputwait";

/// An order deferred for the input (the war's turn by command alone) or for the tick's budget:
/// it never reached the game.
fn waited_for_input(why: &str) -> bool {
    why.starts_with("deferred: the lanes have this tick's input")
        || why.starts_with("deferred: the tick reached its budget")
}

/// The first hour an operation's order has waited for the input, the longest waiting of all
/// operations (None: none waits). J2n: op_france's 'clear Army Group 1' waited from 04.15 to
/// 04.24 and 'front of Armee West Nord near state 28' from 04.26 to 05.16.
pub(super) fn input_owed_since(state: &State) -> Option<GameHour> {
    state
        .done
        .iter()
        .filter(|(k, _)| k.starts_with("op:") && k.ends_with(":inputowed"))
        .map(|(_, t)| *t)
        .min()
}

/// Game hours an operation's order may wait for the input before the war's turn takes it.
pub(super) const INPUT_OWED_LIMIT: GameHour = DAY / 2;

/// Scratch key: an army order of the operation's last order was taken by the game.
const TOOK: &str = "opstep:took";

/// The operation's peace steps have been refused or unverified, nothing taken, for a game day:
/// waiting on it buys nothing (J2n: 'front of Army 5 near state 8: false
/// input_geometry_unverified' from 05.17). The step left undone, when stalled.
pub(super) fn stalled(state: &State, id: &str) -> Option<String> {
    let since = *state.done.get(&key(id, "undone"))?;
    (state.last_hour.saturating_sub(since) >= DAY).then(|| {
        state
            .op_notes
            .get(&format!("{id}:undone"))
            .cloned()
            .unwrap_or_default()
    })
}

/// `hoi4_army_front` arguments for an own front onto `across` from the own states `from`: one
/// state goes as `from_state`, 2 to 12 as `from_states` (the server's argument rules).
fn front_from(army: &str, across: i64, from: &[i64]) -> Value {
    match from {
        [one] => json!({"army": army, "state_id": across, "from_state": one}),
        [] => json!({"army": army, "state_id": across}),
        many => json!({"army": army, "state_id": across,
            "from_states": many.iter().take(12).collect::<Vec<_>>()}),
    }
}

/// The army's own front (F54): the hostile state across the border its states touch (the
/// operation's `target` when it is one of them, else the one most of its states touch), and the
/// own states it is drawn from. Returns the states the army stands in, and None when it touches
/// no hostile state.
fn own_front_pick(
    tools: &dyn Tools,
    army: &str,
    target: Option<i64>,
) -> (Vec<i64>, Option<(i64, Vec<i64>)>) {
    let roster = tools
        .call("hoi4_armies", &json!({"threat": false}))
        .unwrap_or(Value::Null);
    let stands: Vec<i64> = army_row(&roster, army)
        .and_then(|r| r["states"].as_object().cloned())
        .map(|o| {
            o.iter()
                .filter(|(_, n)| n.as_i64().unwrap_or(1) > 0)
                .filter_map(|(k, _)| k.parse::<i64>().ok())
                .collect()
        })
        .unwrap_or_default();
    let wars = tools.call("hoi4_wars", &json!({})).unwrap_or(Value::Null);
    let hostile: HashSet<i64> = list(&wars, "borders")
        .iter()
        .filter(|b| b["hostile"] == json!(true))
        .flat_map(|b| {
            b["neighbour_states"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_i64)
                .collect::<Vec<_>>()
        })
        .collect();
    // J3c (11 Dec 2026, 05.12.20: 'Armee Pommern stands on no border with a hostile state (its
    // states [51, 56])' two days into the war with Holland, whose border row read own states
    // [51, 56, 57] against [35, 36]): the graph lists the provinces of the states it is asked
    // for only, and a border province of another state has no state there; asked for the
    // army's own states alone, no border to any other state could be found. The graph is
    // asked for the army's states and the hostile states across, and the hostile border rows'
    // own states answer when it does not read.
    let mut ask: Vec<i64> = stands.iter().chain(hostile.iter()).copied().collect();
    ask.sort_unstable();
    ask.dedup();
    let graph = tools
        .call("hoi4_province_graph", &json!({"states": ask}))
        .unwrap_or(Value::Null);
    let adj = super::plan_oblige::state_adjacency(&graph);
    let mut across: HashMap<i64, Vec<i64>> = HashMap::new();
    for s in &stands {
        for n in adj.get(s).into_iter().flatten() {
            if hostile.contains(n) {
                across.entry(*n).or_default().push(*s);
            }
        }
    }
    if across.is_empty() {
        for b in list(&wars, "borders")
            .iter()
            .filter(|b| b["hostile"] == json!(true))
        {
            let own: Vec<i64> = b["own_border_states"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_i64)
                .filter(|s| stands.contains(s))
                .collect();
            if own.is_empty() {
                continue;
            }
            for n in b["neighbour_states"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_i64)
            {
                across.entry(n).or_default().extend(own.iter().copied());
            }
        }
    }
    let pick = target.filter(|t| across.contains_key(t)).or_else(|| {
        across
            .iter()
            .max_by(|a, b| a.1.len().cmp(&b.1.len()).then(b.0.cmp(a.0)))
            .map(|(s, _)| *s)
    });
    let Some(across_state) = pick else {
        return (stands, None);
    };
    let mut from = across[&across_state].clone();
    from.sort_unstable();
    from.dedup();
    (stands, Some((across_state, from)))
}

/// AN ATTACK THAT CANNOT BE GIVEN IS A FAILING OPERATION AT ONCE (coordinator 9, J3c: the group's
/// offensive went to its armies, none had or got a front of its own, lines_drawn 0, and the
/// operational judge raised the operation failing on day 9.7): at war, a group's offensive that
/// no army took, every army refused for want of a front or a border, raises `operation_failing`
/// (verdict `attack_not_given`, critical) on the feed the same game day, once a day per
/// operation; the planner takes it as a critical trigger.
fn attack_not_given(state: &mut State, id: &str, tool: &str, any: bool, said: &[String]) {
    if any || tool != "hoi4_army_offensive" || !state.war_active || said.is_empty() {
        return;
    }
    let frontless = |w: &String| {
        [
            "army_has_no_front",
            "army_without_border",
            "own_front_refused_before",
            "no_border",
        ]
        .iter()
        .any(|c| w.contains(c))
    };
    if !said.iter().all(frontless) {
        return;
    }
    raise_not_given(state, id, said);
}

/// `operation_failing` (verdict `attack_not_given`) for operation `id`, once a game day.
fn raise_not_given(state: &mut State, id: &str, said: &[String]) {
    let k = key(id, "notgiven");
    if state
        .done
        .get(&k)
        .is_some_and(|at| state.last_hour.saturating_sub(*at) < DAY)
    {
        return;
    }
    state.done.insert(k, state.last_hour);
    let detail = json!({"kind": crate::watch::OPERATION_FAILING, "state": "raised",
        "operation": id, "verdict": "attack_not_given", "severity": "critical",
        "source": "operation", "game_hour": state.last_hour,
        "summary": format!("operation {id}: the offensive could not be given to any army: {}",
            said.join("; ")),
        "armies": said});
    crate::watch::feed().note(crate::watch::OPERATION_FAILING, true, detail);
    state.op_notes.insert(
        format!("{id}:notgiven"),
        format!("attack not given: {}", said.join("; ")),
    );
}

/// Scratch key: the game hour the attack outcome was last read (`outcome_step`).
const OUTCOME_READ: &str = "opoutcome:read";
/// Scratch key prefix: an army the outcome rule last ordered, and when.
const OUTCOME_TRIED: &str = "opoutcome:tried:";
/// Scratch key prefix: an army the last outcome read found not attacking.
const OUTCOME_IDLE: &str = "opoutcome:idle:";
/// Scratch key prefix: the enemies at war the outcome rule last saw (a new one is a new war).
const OUTCOME_WAR: &str = "opoutcome:war:";
/// Scratch key: the game hour a new war began for the outcome rule (its first day's burst).
const OUTCOME_BURST: &str = "opoutcome:burst";
/// Formation roles that do not attack (they hold, wait or stand second).
const NOT_ATTACKING: [&str; 5] = ["hold", "reserve", "garrison", "screen", "second_echelon"];

/// Whether the army attacks by the game's own read: an order of its own that executes, or its
/// divisions on its group's front order that executes.
fn attacks(roster: &Value, row: &Value) -> bool {
    if row["plan_executing"] == json!(true)
        || list(row, "plan")
            .iter()
            .any(|o| o["executing"] == json!(true) && o["divisions"].as_i64().unwrap_or(0) > 0)
    {
        return true;
    }
    let mine: HashSet<&str> = list(row, "divisions")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    row["army_group"]
        .as_str()
        .and_then(|g| group_row(roster, g))
        .is_some_and(|g| {
            list(g, "plan").iter().any(|o| {
                o["executing"] == json!(true)
                    && list(o, "division_ids")
                        .iter()
                        .filter_map(Value::as_str)
                        .any(|d| mine.contains(d))
            })
        })
}

/// THE OUTCOME RULE (coordinator 9, J3d, 11 Dec 2026: on war day 6 seven attacking armies held
/// no order at all; the war chain's steps each read Verified or a refusal, none read whether the
/// army attacks). At war, once a game day, every attacking formation of an operation whose
/// enemy is at war is read for an order that executes (`attacks`). An army that does not attack
/// gets the simplest order known to work, past every remembered refusal (the own-front memory,
/// the unchanged-refusal wait and the ledger's rests are dropped for it): its own front on the
/// hostile border its states touch, then execute; else its group's front executed. Failing that
/// the operation is raised failing (`attack_not_given`). One army a call, each at most once a
/// game day; the line says which remembered rule it went past.
pub(super) fn outcome_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if !state.war_active {
        return Ok(None);
    }
    let tried_today = |state: &State, a: &str| {
        state
            .done
            .get(&format!("{OUTCOME_TRIED}{a}"))
            .is_some_and(|t| now >= *t && now - t < DAY)
    };
    let pending = state
        .done
        .keys()
        .filter_map(|k| k.strip_prefix(OUTCOME_IDLE))
        .any(|a| !tried_today(state, a));
    let read_due = state
        .done
        .get(OUTCOME_READ)
        .is_none_or(|t| now < *t || now - t >= DAY);
    let wars = tools.call("hoi4_wars", &json!({})).unwrap_or(Value::Null);
    if wars.is_null() {
        return Ok(None);
    }
    let mut fighting = war_tags(&wars);
    fighting.sort();
    let mut lines_first: Vec<String> = Vec::new();
    // A WAR BEGUN IS READ AT ONCE (coordinator 9, J3d: the declaration tick ran 120 s, the
    // operations' orders in it refused or unread, and the war block's next turn came two game
    // days later): a new enemy makes the read due now, and for the first game day of it every
    // attacking army not attacking is offered its order in the same call, each once
    let war_sig = format!("{OUTCOME_WAR}{}", fighting.join(","));
    let new_war = !state.done.contains_key(&war_sig);
    if new_war {
        state
            .done
            .retain(|k, _| !k.starts_with(OUTCOME_WAR) && !k.starts_with(OUTCOME_TRIED));
        state.done.insert(war_sig, now);
        state.done.insert(OUTCOME_BURST.to_string(), now);
    }
    // A CAPITULATION IS READ AT ONCE: the pockets a newly capitulated enemy leaves inside our
    // land are looked for in the same call, whatever the day's read
    let mut fallen: Vec<&String> = fighting
        .iter()
        .filter(|t| crate::plan_predicate::game_capitulated(&wars, t) == Some(true))
        .collect();
    fallen.sort();
    let cap_sig = format!(
        "{POCKET_CAP}{}",
        fallen
            .iter()
            .map(|t| t.as_str())
            .collect::<Vec<_>>()
            .join(",")
    );
    let new_cap = !fallen.is_empty() && !state.done.contains_key(&cap_sig);
    if new_cap {
        state.done.retain(|k, _| !k.starts_with(POCKET_CAP));
        state.done.insert(cap_sig, now);
    }
    if !new_war && !pending && !read_due && !new_cap {
        return Ok(None);
    }
    let roster = tools
        .call("hoi4_armies", &json!({"threat": false}))
        .unwrap_or(Value::Null);
    if roster.is_null() {
        return Ok(None);
    }
    lines_first.extend(pocket_watch(
        state, tools, plan, lease, now, &roster, &wars, &fighting, new_cap,
    )?);
    let burst = state
        .done
        .get(OUTCOME_BURST)
        .is_some_and(|t| now >= *t && now - t < DAY);
    state.done.insert(OUTCOME_READ.to_string(), now);
    state.done.retain(|k, _| !k.starts_with(OUTCOME_IDLE));
    let idle = not_attacking(state, plan, &roster, &wars, &fighting);
    for (a, _) in &idle {
        state.done.insert(format!("{OUTCOME_IDLE}{a}"), now);
    }
    let offer: Vec<(String, String)> = idle
        .iter()
        .filter(|(a, _)| !tried_today(state, a))
        .take(if burst { usize::MAX } else { 1 })
        .cloned()
        .collect();
    let mut lines = std::mem::take(&mut lines_first);
    lines.extend(stall_watch(state, tools, plan, now, &roster, &wars));
    lines.extend(arrow_watch(state, tools, plan, lease, now, &roster, &wars)?);
    lines.extend(overdraw_watch(state, tools, lease, now, &roster, &wars)?);
    for (army, id) in offer {
        lines.push(offer_attack(state, tools, lease, now, &roster, &army, &id)?);
    }
    Ok((!lines.is_empty()).then(|| lines.join("; ")))
}

/// Scratch key prefixes of the arrow watch: a group front's line and target as read last (a
/// hash) and since when, and a front's arrow drawn by the watch (once per line).
const ARROW_FP: &str = "oparrow:fp:";
const ARROW_SINCE: &str = "oparrow:since:";
const ARROW_DRAWN: &str = "oparrow:drawn:";

/// The days a group's arrow may show no progress before it is redrawn, from the plan's own
/// checkpoint lead: the first checkpoint still ahead whose `must` names states or capitulations
/// gives (its date minus the war's first day) over its items, at least a game day; without one,
/// the shortest `stall_days` of the operations. None: the plan says nothing.
fn arrow_patience(plan: &Value, war_from: GameHour, now: GameHour) -> Option<GameHour> {
    let lead = list(plan, "checkpoints")
        .iter()
        .filter_map(|c| {
            let by = super::date_hour(text(&c["by"]))?;
            let items = strings(c, "must")
                .iter()
                .filter(|m| m.starts_with("controls_state:") || m.starts_with("capitulated:"))
                .count() as i64;
            (by > now && items > 0).then_some((by, items))
        })
        .min_by_key(|(by, _)| *by)
        .map(|(by, items)| (by - war_from).max(DAY) / items);
    lead.or_else(|| {
        list(plan, "operations")
            .iter()
            .filter_map(|o| o["stall_days"].as_i64())
            .min()
            .map(|d| d * DAY)
    })
    .map(|d| d.max(DAY))
}

/// THE FORTIFIED LINE HOLDS (the owner, 11 Dec 2026: "just make sure maginot will not be
/// attacked from day one on full force"): the target a front's new arrow goes to, best odds first
/// among the states not yet aimed at, never a fortified state (a bunker on it in the province
/// graph read) whose odds after its hardest crossing are below parity; with none left the front
/// holds as it is. Pure.
fn arrow_target(
    wars: &Value,
    graph: &Value,
    line: &[i64],
    arrows: &[i64],
) -> Option<(i64, f64, String)> {
    across_by_odds(wars, graph, line)
        .into_iter()
        .filter(|(t, odds, _)| !(*odds < 1.0 && fortified(graph, *t)))
        .find(|(t, _, _)| !arrows.contains(t))
}

/// Whether a state has a bunker standing on it in a province graph read. Pure.
fn fortified(graph: &Value, t: i64) -> bool {
    list(graph, "provinces").iter().any(|p| {
        p["state_id"].as_i64() == Some(t)
            && list(p, "forts_in_history").iter().any(|f| {
                text(&f["building"]) == "bunker" && ground::fort_level(&f["level"]).unwrap_or(0) > 0
            })
    })
}

/// THE FORTIFIED LINE HOLDS for the outcome rule's offer: the front an idle army would draw on
/// `across` from `from` is not drawn when `across` is fortified and its odds after its hardest
/// crossing are below parity (the reads `arrow_target` scores). Some(why) when it holds. Pure.
fn fortified_hold(wars: &Value, graph: &Value, across: i64, from: &[i64]) -> Option<String> {
    across_by_odds(wars, graph, from)
        .into_iter()
        .find(|(t, _, _)| *t == across)
        .filter(|(t, odds, _)| *odds < 1.0 && fortified(graph, *t))
        .map(|(_, odds, why)| format!("holds before fortified {across} ({why}; odds {odds:.2})"))
}

/// The hostile states across `line` (a front's states) with their odds, best first: the
/// border's own to hostile divisions, less the hardest crossing's penalty from the province
/// graph read when one is given. Pure.
fn across_by_odds(wars: &Value, graph: &Value, line: &[i64]) -> Vec<(i64, f64, String)> {
    let borders = if wars["borders"].is_array() {
        list(wars, "borders")
    } else {
        list(&wars["wars"], "borders")
    };
    let mut out: Vec<(i64, f64, String)> = Vec::new();
    for b in borders.iter().filter(|b| b["hostile"] == json!(true)) {
        let own: Vec<i64> = list(b, "own_border_states")
            .iter()
            .filter_map(Value::as_i64)
            .collect();
        if !own.iter().any(|s| line.contains(s)) {
            continue;
        }
        let mine = b["own_divisions_in_border_states"].as_f64().unwrap_or(0.0);
        let foe = b["hostile_divisions_in_border_states"]
            .as_f64()
            .unwrap_or(0.0);
        let ratio = mine / foe.max(1.0);
        for t in list(b, "neighbour_states").iter().filter_map(Value::as_i64) {
            let pen = crossings(graph, &[t], line)
                .into_iter()
                .map(|c| c.2)
                .fold(0.0_f64, f64::min);
            let why = format!(
                "{} {t}: {mine:.0} own to {foe:.0} on the border{}",
                text(&b["neighbour_tag"]),
                if pen < 0.0 {
                    format!(", crossing {pen:.2}")
                } else {
                    String::new()
                }
            );
            if !out.iter().any(|(s, _, _)| *s == t) {
                out.push((t, ratio + 2.0 * pen, why));
            }
        }
    }
    out.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    out
}

/// THE ARROW WATCH (coordinator 9, 11 Dec 2026, DRESS-q26: 05.10-05.28 each group held one
/// arrow to one state with progress 0 of 1 (Army Group 2 to 7, Army Group 1 to 35) while Army
/// Group 1's fronts on [42] and [42, 51] had no offensive at all; 29-47 of about 190 divisions
/// fought). At war, on the outcome rule's daily read, for every army group whose front
/// executes: a front without an offensive gets one to the hostile state across it with the best
/// odds; a front whose line and arrow target read the same for `arrow_patience` days is given a
/// new arrow to the best other state across it. One order a group a day, each line once.
fn arrow_watch(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
    roster: &Value,
    wars: &Value,
) -> Result<Vec<String>> {
    let war_from = state
        .done
        .iter()
        .filter(|(k, _)| k.starts_with(OUTCOME_WAR))
        .map(|(_, v)| *v)
        .min()
        .unwrap_or(now);
    let Some(patience) = arrow_patience(plan, war_from, now) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for g in list(roster, "army_groups") {
        let group = text(&g["army_group"]).to_string();
        let fronts: Vec<&Value> = list(g, "plan")
            .iter()
            .filter(|o| text(&o["kind"]) == "front" && o["executing"] == json!(true))
            .collect();
        for f in fronts {
            let fid = f["id"].as_i64().unwrap_or(0);
            let line: Vec<i64> = list(&f["line"], "states")
                .iter()
                .filter_map(Value::as_i64)
                .collect();
            let arrows: Vec<i64> = list(f, "offensives")
                .iter()
                .flat_map(|o| list(&o["target"], "states").to_vec())
                .filter_map(|v| v.as_i64())
                .collect();
            let progress: i64 = list(f, "offensives")
                .iter()
                .filter_map(|o| o["progress"]["controlled"].as_i64())
                .sum();
            let fp = {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                (&line, &arrows, progress).hash(&mut h);
                (h.finish() >> 1) as i64
            };
            let (kf, ks) = (
                format!("{ARROW_FP}{group}:{fid}"),
                format!("{ARROW_SINCE}{group}:{fid}"),
            );
            if state.done.get(&kf) != Some(&fp) {
                state.done.insert(kf, fp);
                state.done.insert(ks.clone(), now);
            }
            let since = state.done.get(&ks).copied().unwrap_or(now);
            let stale = !arrows.is_empty() && now - since >= patience;
            if !arrows.is_empty() && !stale {
                continue;
            }
            let drawn = format!("{ARROW_DRAWN}{group}:{fid}:{line:?}:{arrows:?}");
            if state.done.contains_key(&drawn) {
                continue;
            }
            let mut asked = line.clone();
            let odds0 = across_by_odds(wars, &Value::Null, &line);
            asked.extend(odds0.iter().map(|o| o.0));
            let graph = tools
                .call("hoi4_province_graph", &json!({"states": asked}))
                .unwrap_or(Value::Null);
            let Some((target, _, why)) = arrow_target(wars, &graph, &line, &arrows) else {
                continue;
            };
            state.done.insert(drawn, now);
            let id = state.op_owned.get(&group).cloned().unwrap_or_else(|| {
                let tag = why.split(' ').next().unwrap_or_default().to_string();
                list(plan, "operations")
                    .iter()
                    .enumerate()
                    .find(|(_, o)| strings(o, "enemies").contains(&tag))
                    .map(|(i, o)| op_id(o, i))
                    .unwrap_or_default()
            });
            let mut args = offensive_order(&group, &[target], None, false);
            args["parent_order"] = json!(fid);
            let what = if arrows.is_empty() {
                format!(
                    "arrow watch: {group}'s front {fid} on {line:?} had no offensive at war: offensive to {target} ({why})"
                )
            } else {
                format!(
                    "arrow watch: {group}'s arrow to {arrows:?} from its front {fid} on {line:?} read the same for {} days (patience {} from the plan's checkpoint lead): offensive to {target} ({why})",
                    (now - since) / DAY,
                    patience / DAY
                )
            };
            let was = state.op_acting;
            state.op_acting = true;
            let line_out = order(state, tools, lease, &id, &what, "hoi4_army_offensive", args)?;
            state.op_acting = was;
            out.push(line_out);
            // one order a group a day
            break;
        }
    }
    Ok(out)
}

/// THE OVERDRAWN STACK (coordinator 9, DRESS-q26 05.20-05.28: 10-14 divisions in province 3488
/// at 10-11 supply against 27-30 demand, Panzergruppe Ost's attack bleeding there): at war, once
/// a game day, the most overdrawn province keeps the divisions its supply carries (those in
/// combat first, then the most organised); each army's other divisions there that are out of
/// combat step back to a state of their army behind the line, the second line inside the same
/// army. One province a day.
fn overdraw_watch(
    state: &mut State,
    tools: &dyn Tools,
    lease: &str,
    now: GameHour,
    roster: &Value,
    wars: &Value,
) -> Result<Vec<String>> {
    if state.skipped(now, "opoverdraw", "x") {
        return Ok(Vec::new());
    }
    state.skip(now, "opoverdraw", "x", DAY);
    let supply = tools
        .call("hoi4_supply", &json!({"summary": false}))
        .unwrap_or(Value::Null);
    let by: HashMap<&str, &Value> = list(&supply, "divisions")
        .iter()
        .filter_map(|d| Some((d["id"].as_str()?, d)))
        .collect();
    let border: HashSet<i64> = {
        let borders = if wars["borders"].is_array() {
            list(wars, "borders")
        } else {
            list(&wars["wars"], "borders")
        };
        borders
            .iter()
            .filter(|b| b["hostile"] == json!(true))
            .flat_map(|b| list(b, "own_border_states").to_vec())
            .filter_map(|v| v.as_i64())
            .collect()
    };
    let mut worst: Option<(f64, &Value)> = None;
    for p in list(&supply, "overdrawn_provinces") {
        let (sup, dem) = (
            p["supply"].as_f64().unwrap_or(0.0),
            p["demand"].as_f64().unwrap_or(0.0),
        );
        if sup <= 0.0 || dem <= sup {
            continue;
        }
        let r = dem / sup;
        if worst.is_none_or(|(w, _)| r > w) {
            worst = Some((r, p));
        }
    }
    let Some((_, p)) = worst else {
        return Ok(Vec::new());
    };
    let prov = p["province_id"].as_i64().unwrap_or(0);
    let sup = p["supply"].as_f64().unwrap_or(0.0);
    let mut here: Vec<&Value> = list(p, "division_ids")
        .iter()
        .filter_map(|i| by.get(i.as_str()?).copied())
        .collect();
    if here.is_empty() {
        return Ok(Vec::new());
    }
    let need = here
        .iter()
        .filter_map(|d| d["supply_need"].as_f64())
        .sum::<f64>()
        / here.len() as f64;
    let carried = if need > 0.0 {
        ((sup / need).floor() as usize).max(1)
    } else {
        here.len()
    };
    if here.len() <= carried {
        return Ok(Vec::new());
    }
    // those in combat stay first, then the most organised
    here.sort_by(|a, b| {
        (b["in_combat"] == json!(true))
            .cmp(&(a["in_combat"] == json!(true)))
            .then(
                b["organisation_ratio"]
                    .as_f64()
                    .unwrap_or(0.0)
                    .total_cmp(&a["organisation_ratio"].as_f64().unwrap_or(0.0)),
            )
    });
    let back: Vec<&Value> = here[carried..]
        .iter()
        .filter(|d| d["in_combat"] != json!(true))
        .copied()
        .collect();
    let mut armies: Vec<String> = back.iter().map(|d| text(&d["army"]).to_string()).collect();
    armies.sort();
    armies.dedup();
    let mut out = Vec::new();
    for army in armies.into_iter().filter(|a| !a.is_empty()) {
        let ids: Vec<String> = back
            .iter()
            .filter(|d| text(&d["army"]) == army)
            .map(|d| text(&d["id"]).to_string())
            .collect();
        let at = here[0]["state_id"].as_i64().unwrap_or(0);
        // behind the line: a state of the army off the hostile border, else one on it that is
        // not the stack's own state
        let Some(rear) = army_row(roster, &army).and_then(|r| {
            let states: Vec<(i64, i64)> = r["states"]
                .as_object()?
                .iter()
                .filter_map(|(k, v)| Some((k.parse().ok()?, v.as_i64().unwrap_or(0))))
                .filter(|(s, _)| *s != at)
                .collect();
            states
                .iter()
                .max_by_key(|(s, n)| (!border.contains(s), *n))
                .map(|(s, _)| *s)
        }) else {
            continue;
        };
        let (ok, w) = state.act(
            tools,
            lease,
            "hoi4_army_move",
            json!({"army": army, "divisions": ids, "state_id": rear}),
            "ov",
        )?;
        out.push(format!(
            "overdrawn stack: province {prov} carries {carried} of its {} divisions ({sup:.1} supply against {:.1} demand): {} of {army}'s out of combat step back to state {rear} as its second line: {ok} {w}",
            here.len(),
            p["demand"].as_f64().unwrap_or(0.0),
            ids.len()
        ));
    }
    Ok(out)
}

/// Scratch keys of the pocket watch: an enemy tag holding a pocket in the last read (`POCKET_OF`),
/// the capitulated tags read last (`POCKET_CAP`), a pocket's order hour (`POCKET_SENT`, by its
/// first state) and the armies already sent on it (`POCKET_TRIED`, `<state>:<army>`).
const POCKET_OF: &str = "oppocket:of:";
const POCKET_CAP: &str = "oppocket:cap:";
const POCKET_SENT: &str = "oppocket:sent:";
const POCKET_TRIED: &str = "oppocket:tried:";
/// A pocket still standing this long after its order is measured and sent on again (the next
/// nearest army joins).
const POCKET_DEADLINE: GameHour = 2 * DAY;
/// Divisions sent on one pocket by one army (out of combat, those standing in the pocket's
/// states first).
const POCKET_DIVISIONS: usize = 6;
/// New pocket orders a read sends at most.
const POCKET_ORDERS: usize = 2;
/// A cut-off area larger than this is a theatre for the operations, not a pocket to clear.
const POCKET_MAX_PROVINCES: usize = 64;

/// THE POCKET DUTY (coordinator 9, 11 Dec 2026; the fault that ended the 6 Dec stream: Poland
/// capitulated, provinces of it stood cut off inside our conquered land with a division in them,
/// no operation or duty faced them, and they re-emerged). At war, daily and at once on every new
/// capitulation: the enemy land cut off from its supply (`hoi4_pockets` over every enemy at
/// war; what the map shows) whose provinces' controllers are read from their states
/// (`hoi4_states`) is a duty that never ends while it stands: the nearest army free of a
/// landing, volunteers or a temporary army's state is released from its operation and moves a
/// detachment onto the pocket's province (a move into an enemy-held province attacks it); each
/// `POCKET_DEADLINE` the pocket is measured again and, still standing, the next nearest army is
/// sent too. Every enemy holding a pocket is recorded (`POCKET_OF`) so its operation never
/// counts it out (`enemy_out`). Any country, any mod.
#[allow(clippy::too_many_arguments)]
fn pocket_watch(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
    roster: &Value,
    wars: &Value,
    fighting: &[String],
    new_cap: bool,
) -> Result<Vec<String>> {
    if fighting.is_empty() || (!new_cap && state.skipped(now, "oppocket", "x")) {
        return Ok(Vec::new());
    }
    state.skip(now, "oppocket", "x", DAY);
    let Ok(read) = tools.call("hoi4_pockets", &json!({"enemy": fighting})) else {
        return Ok(Vec::new());
    };
    let me = player(tools, plan);
    // province -> (state, controller, x, z), from the pockets' states
    let mut prov: HashMap<i64, (i64, String, f64, f64)> = HashMap::new();
    let mut read_states: HashSet<i64> = HashSet::new();
    let mut pockets: Vec<(Vec<i64>, Vec<i64>)> = Vec::new();
    for p in list(&read, "pockets") {
        let ids: Vec<i64> = list(p, "province_ids")
            .iter()
            .filter_map(Value::as_i64)
            .collect();
        let states: Vec<i64> = list(p, "states").iter().filter_map(Value::as_i64).collect();
        if ids.is_empty() || ids.len() > POCKET_MAX_PROVINCES || states.is_empty() {
            continue;
        }
        for s in &states {
            if !read_states.insert(*s) {
                continue;
            }
            let Ok(r) = tools.call("hoi4_states", &json!({"query": s.to_string()})) else {
                continue;
            };
            for row in list(&r, "states") {
                let sid = row["state_id"].as_i64().unwrap_or(*s);
                for q in list(row, "provinces") {
                    if let Some(pid) = q["province"].as_i64() {
                        prov.insert(
                            pid,
                            (
                                sid,
                                text(&q["controller"]).to_string(),
                                q["x"].as_f64().unwrap_or(0.0),
                                q["z"].as_f64().unwrap_or(0.0),
                            ),
                        );
                    }
                }
            }
        }
        pockets.push((ids, states));
    }
    // the tags holding a pocket now (a pocket province's controller, never ours)
    let mut holders: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut duties: Vec<(i64, i64, String, Vec<i64>)> = Vec::new();
    for (ids, states) in &pockets {
        // INSIDE OUR LAND ONLY (coordinator 9, 19:22: the 05.28 read's pockets were Corsica,
        // Madagascar, Guangzhouwan: enemy colonies and islands with no naval base): the provinces
        // of the pocket's states outside it, read from their controllers; one of them ours for a
        // capitulated enemy, all of them ours (the pocket enclosed) for one still fighting, whose
        // other pockets are its operation's
        let around: Vec<&String> = prov
            .iter()
            .filter(|(p, (s, _, _, _))| states.contains(s) && !ids.contains(p))
            .map(|(_, (_, c, _, _))| c)
            .collect();
        let ours = around.iter().any(|c| **c == me);
        let enclosed = ours && around.iter().all(|c| **c == me);
        let mut theirs: Vec<(i64, i64, String)> = ids
            .iter()
            .filter_map(|p| {
                let (s, c, _, _) = prov.get(p)?;
                let fallen = crate::plan_predicate::game_capitulated(wars, c) == Some(true);
                (!c.is_empty()
                    && *c != me
                    && fighting.contains(c)
                    && (enclosed || (ours && fallen)))
                    .then(|| (*p, *s, c.clone()))
            })
            .collect();
        if theirs.is_empty() {
            continue;
        }
        theirs.sort();
        for (_, _, c) in &theirs {
            holders.insert(c.clone());
        }
        let (p, s, c) = theirs[0].clone();
        duties.push((p, s, c, states.clone()));
    }
    state.done.retain(|k, _| {
        k.strip_prefix(POCKET_OF)
            .is_none_or(|t| holders.contains(t))
    });
    for t in &holders {
        state.done.insert(format!("{POCKET_OF}{t}"), now);
    }
    // the pockets gone: their records end
    let standing: HashSet<String> = duties.iter().map(|d| d.3[0].to_string()).collect();
    state.done.retain(|k, _| {
        let rest = k
            .strip_prefix(POCKET_SENT)
            .or_else(|| k.strip_prefix(POCKET_TRIED));
        rest.is_none_or(|r| standing.contains(r.split(':').next().unwrap_or_default()))
    });
    // positions: our states and the holders' (a conquered state is still owned by its enemy)
    let mut pos: HashMap<i64, (f64, f64)> = HashMap::new();
    for tag in std::iter::once(&me).chain(holders.iter()) {
        if let Ok(r) = tools.call("hoi4_states", &json!({"query": tag})) {
            for row in list(&r, "states") {
                if let (Some(id), Some(x), Some(z)) = (
                    row["state_id"].as_i64(),
                    row["x"].as_f64(),
                    row["z"].as_f64(),
                ) {
                    pos.insert(id, (x, z));
                }
            }
        }
    }
    let reserve = strings(&plan["war"], "reserve");
    let supply = tools
        .call("hoi4_supply", &json!({"summary": false}))
        .unwrap_or(Value::Null);
    let mut out = Vec::new();
    let mut sent = 0;
    for (p, s, tag, states) in duties {
        // at most POCKET_ORDERS a read: one read never strips the operations
        if sent >= POCKET_ORDERS {
            break;
        }
        let first = states[0];
        let sent_at = state.done.get(&format!("{POCKET_SENT}{first}")).copied();
        if sent_at.is_some_and(|t| now >= t && now - t < POCKET_DEADLINE) {
            continue;
        }
        if let (false, Some((x, z))) = (pos.contains_key(&s), prov.get(&p).map(|v| (v.2, v.3))) {
            pos.insert(s, (x, z));
        }
        let tried = |a: &str| {
            state
                .done
                .contains_key(&format!("{POCKET_TRIED}{first}:{a}"))
        };
        let skip = |a: &str| {
            reserve.iter().any(|r| r == a)
                || state.inv_owned.contains_key(a)
                || state.oblige.temp_armies.values().any(|t| t.name == a)
                || state
                    .op_owned
                    .get(a)
                    .is_some_and(|op| op.starts_with("volunteers:"))
                || tried(a)
                // never an army holding an executing offensive
                || army_row(roster, a).is_some_and(|r| !executing_targets(roster, r).is_empty())
        };
        let ranked = super::plan_oblige::ranked_armies(roster, &pos, s, &states, &skip);
        let Some((army, _)) = ranked.first().cloned() else {
            state.op_notes.insert(
                format!("pocket:{first}"),
                format!("pocket of {tag} at province {p} (state {s}): no army free to send"),
            );
            continue;
        };
        // a detachment: out of combat, those standing in the pocket's states first
        let mut ids: Vec<(bool, String)> = list(&supply, "divisions")
            .iter()
            .filter(|d| text(&d["army"]) == army && d["in_combat"] != json!(true))
            .filter_map(|d| {
                let near = d["state_id"].as_i64().is_some_and(|x| states.contains(&x));
                Some((!near, d["id"].as_str()?.to_string()))
            })
            .collect();
        ids.sort();
        ids.truncate(POCKET_DIVISIONS);
        let mut args = json!({"army": army, "state_id": s, "province_id": p});
        if !ids.is_empty() {
            args["divisions"] = json!(ids.into_iter().map(|d| d.1).collect::<Vec<_>>());
        }
        super::release_from_operation(state, &army, now);
        let (ok, w) = state.act(tools, lease, "hoi4_army_move", args, "pk")?;
        sent += 1;
        state.done.insert(format!("{POCKET_SENT}{first}"), now);
        state
            .done
            .insert(format!("{POCKET_TRIED}{first}:{army}"), now);
        let line = format!(
            "pocket of {tag} at province {p} (state {s}){}: {army} sent onto it: {ok} {w}",
            match sent_at {
                Some(t) => format!(", still standing {} hours after its order", now - t),
                None => String::new(),
            }
        );
        state
            .op_notes
            .insert(format!("pocket:{first}"), line.clone());
        out.push(line);
    }
    Ok(out)
}

/// Game days an attacking army may stand still and out of combat before it is raised stalled.
const STALL_WATCH_DAYS: GameHour = 3;
/// Scratch key prefixes of the stall watch: the army's positions read last (a hash), since when
/// they stand, and the stand already raised.
const STALL_FP: &str = "opstall:fp:";
const STALL_SINCE: &str = "opstall:since:";
const STALL_RAISED: &str = "opstall:raised:";

/// The target states of the offensives that execute for the army: its own executing orders',
/// else its group's executing orders' that carry its divisions. Empty: the army does not attack
/// (a front without an offensive holds).
pub(super) fn executing_targets(roster: &Value, row: &Value) -> Vec<i64> {
    let targets = |o: &Value| -> Vec<i64> {
        list(o, "offensives")
            .iter()
            .filter(|x| x["executing"] != json!(false))
            .flat_map(|x| list(&x["target"], "states").to_vec())
            .filter_map(|v| v.as_i64())
            .collect()
    };
    let own: Vec<i64> = list(row, "plan")
        .iter()
        .filter(|o| o["executing"] == json!(true) && o["divisions"].as_i64().unwrap_or(0) > 0)
        .flat_map(targets)
        .collect();
    if !own.is_empty() {
        return own;
    }
    let mine: HashSet<&str> = list(row, "divisions")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    row["army_group"]
        .as_str()
        .and_then(|g| group_row(roster, g))
        .map(|g| {
            list(g, "plan")
                .iter()
                .filter(|o| {
                    o["executing"] == json!(true)
                        && list(o, "division_ids")
                            .iter()
                            .filter_map(Value::as_str)
                            .any(|d| mine.contains(d))
                })
                .flat_map(targets)
                .collect()
        })
        .unwrap_or_default()
}

/// THE STALL WATCH (coordinator 9, 11 Dec 2026, J3d item 4; J3b 06.25-07.10: Army 5's offensive
/// into Luxembourg executed with planning 0.58 while its division stood in province 11435 out of
/// combat for 15 days, and nothing said so): an army whose offensive executes and whose
/// divisions neither change province nor fight for STALL_WATCH_DAYS game days is raised
/// `operation_failing` (verdict `attack_stalled`) once a stand, with the causes the game's reads
/// show: supply, organisation, the strength on the target's border, and a hard crossing (river,
/// fort, terrain) from the province graph, so the stage writer can change the line, not only
/// the dates. Read on the outcome rule's daily read.
fn stall_watch(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    now: GameHour,
    roster: &Value,
    wars: &Value,
) -> Vec<String> {
    let attacking: Vec<(String, Vec<i64>, Vec<i64>)> = list(roster, "armies")
        .iter()
        .filter_map(|r| {
            let t = executing_targets(roster, r);
            let own: Vec<i64> = r["states"]
                .as_object()
                .map(|m| m.keys().filter_map(|k| k.parse().ok()).collect())
                .unwrap_or_default();
            (!t.is_empty()).then(|| (text(&r["army"]).to_string(), t, own))
        })
        .collect();
    let names: HashSet<&str> = attacking.iter().map(|(a, _, _)| a.as_str()).collect();
    state.done.retain(|k, _| {
        [STALL_FP, STALL_SINCE, STALL_RAISED]
            .iter()
            .all(|p| k.strip_prefix(p).is_none_or(|a| names.contains(a)))
    });
    if attacking.is_empty() {
        return Vec::new();
    }
    let supply = tools
        .call("hoi4_supply", &json!({"summary": false}))
        .unwrap_or(Value::Null);
    let mut out = Vec::new();
    for (army, targets, own) in attacking {
        let divs: Vec<&Value> = list(&supply, "divisions")
            .iter()
            .filter(|d| text(&d["army"]) == army)
            .collect();
        if divs.is_empty() {
            continue;
        }
        let mut at: Vec<(String, i64)> = divs
            .iter()
            .map(|d| {
                (
                    text(&d["id"]).to_string(),
                    d["province_id"].as_i64().unwrap_or(0),
                )
            })
            .collect();
        at.sort();
        let fp = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            at.hash(&mut h);
            (h.finish() >> 1) as i64
        };
        let fights = divs.iter().any(|d| d["in_combat"] == json!(true));
        let (kf, ks, kr) = (
            format!("{STALL_FP}{army}"),
            format!("{STALL_SINCE}{army}"),
            format!("{STALL_RAISED}{army}"),
        );
        if fights || state.done.get(&kf) != Some(&fp) {
            state.done.insert(kf, fp);
            state.done.insert(ks, now);
            state.done.remove(&kr);
            continue;
        }
        let since = state.done.get(&ks).copied().unwrap_or(now);
        if now - since < STALL_WATCH_DAYS * DAY || state.done.contains_key(&kr) {
            continue;
        }
        state.done.insert(kr, now);
        let causes = stall_causes(tools, wars, &divs, &targets, &own);
        let op = state.op_owned.get(&army).cloned().unwrap_or_else(|| {
            list(plan, "operations")
                .iter()
                .find(|o| {
                    list(o, "formations")
                        .iter()
                        .any(|f| text(&f["army"]) == army)
                })
                .map(|o| text(&o["id"]).to_string())
                .unwrap_or_default()
        });
        let line = format!(
            "attack_stalled: {army} executes its offensive into {targets:?} and has neither moved nor fought for {} days: {}",
            (now - since) / DAY,
            causes.join("; ")
        );
        let detail = json!({"kind": crate::watch::OPERATION_FAILING, "state": "raised",
            "operation": op, "verdict": "attack_stalled", "severity": "critical",
            "source": "operation", "game_hour": now, "army": army, "targets": targets,
            "since_hour": since, "causes": causes, "summary": line});
        crate::watch::feed().note(crate::watch::OPERATION_FAILING, true, detail);
        state
            .op_notes
            .insert(format!("{op}:stalled:{army}"), line.clone());
        out.push(line);
    }
    out
}

/// What the game's reads show holds a stalled attack: the divisions' supply and organisation,
/// the strength on the hostile border its targets lie on (own to hostile divisions in the
/// border states, below ASSAULT_SUPERIORITY), and the hardest crossing into the targets from
/// the army's states (at or below ASSAULT_HARD). Never empty.
fn stall_causes(
    tools: &dyn Tools,
    wars: &Value,
    divs: &[&Value],
    targets: &[i64],
    own: &[i64],
) -> Vec<String> {
    let mut causes = Vec::new();
    let mean = |k: &str| {
        let v: Vec<f64> = divs.iter().filter_map(|d| d[k].as_f64()).collect();
        (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
    };
    if let Some(s) = mean("supply_percent").filter(|s| *s < 50.0) {
        causes.push(format!("supply {s:.0}%"));
    }
    if let Some(o) = mean("organisation_ratio").filter(|o| *o < 0.5) {
        causes.push(format!("organisation {:.0}% of the template's", o * 100.0));
    }
    let borders = if wars["borders"].is_array() {
        list(wars, "borders")
    } else {
        list(&wars["wars"], "borders")
    };
    for b in borders.iter().filter(|b| b["hostile"] == json!(true)) {
        let theirs: Vec<i64> = list(b, "neighbour_states")
            .iter()
            .filter_map(Value::as_i64)
            .collect();
        if !theirs.iter().any(|s| targets.contains(s)) {
            continue;
        }
        let mine = b["own_divisions_in_border_states"].as_i64().unwrap_or(0);
        let foe = b["hostile_divisions_in_border_states"]
            .as_i64()
            .unwrap_or(0);
        if foe > 0 && mine < ASSAULT_SUPERIORITY * foe {
            causes.push(format!(
                "strength {mine} own to {foe} {} divisions on the border (below {ASSAULT_SUPERIORITY} to 1)",
                text(&b["neighbour_tag"])
            ));
        }
    }
    let mut asked: Vec<i64> = own.iter().chain(targets).copied().collect();
    asked.sort();
    asked.dedup();
    if let Ok(graph) = tools.call("hoi4_province_graph", &json!({"states": asked})) {
        if let Some((_, _, pen, what)) = crossings(&graph, targets, own)
            .into_iter()
            .min_by(|a, b| a.2.total_cmp(&b.2))
            .filter(|c| c.2 <= ASSAULT_HARD)
        {
            causes.push(format!("hard crossing {what} ({pen:.2})"));
        }
    }
    if causes.is_empty() {
        causes.push(
            "no cause the reads show (supply, organisation, border strength and crossings are fine)"
                .to_string(),
        );
    }
    causes
}

/// The armies at war that do not attack, each with the operation it is judged for: every
/// attacking formation of an operation whose enemy is at war that has no executing order (see
/// `attacks`); every other army of an attacking formation's group that does not attack; and
/// (J3d: Army 3, 8, 14, 16, named by no formation) every army standing in an own state on the
/// hostile border of an operation at war with no order at all. An army an invasion holds is its
/// invasion's.
fn not_attacking(
    state: &State,
    plan: &Value,
    roster: &Value,
    wars: &Value,
    fighting: &[String],
) -> Vec<(String, String)> {
    let mut idle: Vec<(String, String)> = Vec::new();
    let push = |idle: &mut Vec<(String, String)>, name: String, id: &str| {
        if !idle.iter().any(|(a, _)| *a == name) {
            idle.push((name, id.to_string()));
        }
    };
    // an army the obliged responder stopped (a losing attack) rests until its hold ends: the
    // outcome rule does not execute it again (DRESS-q26, 05.13-05.29: Army 16 stopped 14 times
    // by the oblige and executed 11 times by this rule, a stop and an execute a day)
    let skip = |row: &Value, name: &str| {
        row["division_count"].as_i64().unwrap_or(0) == 0
            || state.inv_owned.contains_key(name)
            || state
                .war_cool
                .get(name)
                .is_some_and(|until| state.last_hour < *until)
    };
    let mut at_war: Vec<(String, Vec<String>)> = Vec::new();
    for (i, op) in list(plan, "operations").iter().enumerate() {
        let id = op_id(op, i);
        let enemies: Vec<String> = strings(op, "enemies")
            .into_iter()
            .filter(|e| fighting.contains(e))
            .collect();
        if enemies.is_empty() {
            continue;
        }
        at_war.push((id.clone(), enemies));
        let mut groups: Vec<String> = Vec::new();
        for f in list(op, "formations") {
            if NOT_ATTACKING.contains(&text(&f["role"])) {
                continue;
            }
            let name = name_of(state, roster, text(&f["army"]));
            let Some(row) = army_row(roster, &name) else {
                continue;
            };
            if let Some(g) = row["army_group"].as_str() {
                if !groups.iter().any(|x| x == g) {
                    groups.push(g.to_string());
                }
            }
            if !skip(row, &name) && !attacks(roster, row) {
                push(&mut idle, name, &id);
            }
        }
        // the other armies of an attacking group attack with it
        for row in list(roster, "armies") {
            let name = text(&row["army"]).to_string();
            if row["army_group"]
                .as_str()
                .is_some_and(|g| groups.iter().any(|x| x == g))
                && !skip(row, &name)
                && !attacks(roster, row)
            {
                push(&mut idle, name, &id);
            }
        }
    }
    // an army on the hostile border of an operation at war with no order at all, whoever it is
    for b in list(wars, "borders")
        .iter()
        .filter(|b| b["hostile"] == json!(true))
    {
        let tag = text(&b["neighbour_tag"]);
        let Some((id, _)) = at_war.iter().find(|(_, e)| e.iter().any(|t| t == tag)) else {
            continue;
        };
        let own: Vec<String> = b["own_border_states"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_i64)
            .map(|s| s.to_string())
            .collect();
        for row in list(roster, "armies") {
            let name = text(&row["army"]).to_string();
            let on_border = row["states"]
                .as_object()
                .is_some_and(|m| m.keys().any(|k| own.contains(k)));
            if on_border
                && !skip(row, &name)
                && list(row, "plan").is_empty()
                && !attacks(roster, row)
            {
                push(&mut idle, name, id);
            }
        }
    }
    idle
}

/// The simplest order known to work for an army that does not attack, past every remembered
/// refusal for it: its own front on the hostile border its states touch and an execute, else its
/// group's front executed; failing both, operation `id` is raised `attack_not_given`.
fn offer_attack(
    state: &mut State,
    tools: &dyn Tools,
    lease: &str,
    now: GameHour,
    roster: &Value,
    army: &str,
    id: &str,
) -> Result<String> {
    let army = army.to_string();
    state.done.insert(format!("{OUTCOME_TRIED}{army}"), now);
    let mut bypassed: Vec<String> = Vec::new();
    if let Some((why, _)) = state.oblige.front_refused.remove(&army) {
        bypassed.push(format!("own_front_refused_before ({why})"));
    }
    let held: Vec<(String, String)> = state
        .oblige
        .op_refused
        .keys()
        .filter(|(a, _)| *a == army)
        .cloned()
        .collect();
    for k in held {
        if let Some((code, _, _)) = state.oblige.op_refused.remove(&k) {
            bypassed.push(format!("{} waits ({code})", k.1));
        }
    }
    let was = state.op_acting;
    state.op_acting = true;
    let mut said: Vec<String> = Vec::new();
    let (_, pick) = own_front_pick(tools, &army, None);
    let mut attacking = false;
    // the owner (11 Dec 2026): no full attack on a fortified line from day one: an army whose
    // own front would face a fortified state below parity holds (no front, no execute, nor its
    // group's execute through it); it is doing its job, not raised as not given
    let hold = pick.as_ref().and_then(|(across, from)| {
        let wars = tools.call("hoi4_wars", &json!({})).ok()?;
        let mut asked = from.clone();
        asked.push(*across);
        let graph = tools
            .call("hoi4_province_graph", &json!({"states": asked}))
            .ok()?;
        fortified_hold(&wars, &graph, *across, from)
    });
    if let Some(why) = hold {
        state.op_acting = was;
        return Ok(format!(
            "outcome rule: {army} ({id}) held no executing order at war: {why}"
        ));
    }
    if let Some((across, from)) = pick {
        let f = front_from(&army, across, &from);
        state.ledger_forget("hoi4_army_front", &f);
        let (ok, w) = state.act(tools, lease, "hoi4_army_front", f, "of")?;
        said.push(format!("own front on {across} from {from:?}: {ok} {w}"));
        if ok {
            let x = json!({"army": army, "execute": true});
            state.ledger_forget("hoi4_army_plan", &x);
            let (ok, w) = state.act(tools, lease, "hoi4_army_plan", x, "op")?;
            said.push(format!("execute: {ok} {w}"));
            attacking = ok;
        }
    } else {
        said.push("no hostile border its states touch".into());
    }
    if !attacking {
        let group = army_row(roster, &army)
            .and_then(|r| r["army_group"].as_str())
            .filter(|g| {
                group_row(roster, g)
                    .is_some_and(|r| list(r, "plan").iter().any(|o| text(&o["kind"]) == "front"))
            })
            .map(str::to_string);
        if let Some(g) = group {
            let x = json!({"army": g, "execute": true});
            state.ledger_forget("hoi4_army_plan", &x);
            let (ok, w) = state.act(tools, lease, "hoi4_army_plan", x, "op")?;
            said.push(format!("execute its group {g}: {ok} {w}"));
            attacking = ok;
        }
    }
    state.op_acting = was;
    if !attacking {
        raise_not_given(state, id, &[format!("{army}: {}", said.join("; "))]);
    }
    Ok(format!(
        "outcome rule: {army} ({id}) held no executing order at war; past {}: {}",
        if bypassed.is_empty() {
            "no remembered refusal".to_string()
        } else {
            bypassed.join(", ")
        },
        said.join("; ")
    ))
}

/// Scratch key prefix: the armies of a group an offensive fanned out to that did not take it
/// (`op:<id>:owed:<group>:<army>`, the order's objective in `op_notes` under the same key).
fn owed_prefix(id: &str, group: &str) -> String {
    key(id, &format!("owed:{group}:"))
}

/// The armies of `group` still owed the operation's offensive (see [`to_armies`]).
fn owed_armies(state: &State, id: &str, group: &str) -> Vec<String> {
    let prefix = owed_prefix(id, group);
    state
        .done
        .keys()
        .filter_map(|k| k.strip_prefix(&prefix))
        .map(str::to_string)
        .collect()
}

/// A group's order sent to its armies one by one (the tool takes armies). J3b (11 Dec 2026:
/// Army Group 1's offensive took for one army and read 'true'; Army 1's stroke was refused
/// input_readback_failed and its line was not asked again for 27 days, the group's arrow
/// covering the line): an army that did not take the order stays OWED it, the group's line is
/// not covered while one is (`reconcile`), and the next fan-out of the same order goes to the
/// owed armies only (the others hold it), through `army_order`'s own waits and rests. A new
/// order (another objective) starts afresh.
#[allow(clippy::too_many_arguments)]
fn to_armies(
    state: &mut State,
    tools: &dyn Tools,
    lease: &str,
    id: &str,
    tool: &str,
    args: &Value,
    armies: &[String],
    frontless: &[String],
) -> Result<(bool, Vec<String>)> {
    let group = text(&args["army"]).to_string();
    // (the order's objective: the group's states list and its one-objective form share it)
    let sig = format!("state {}", args["state_id"]);
    let prefix = owed_prefix(id, &group);
    let owed: Vec<String> = owed_armies(state, id, &group)
        .into_iter()
        .filter(|a| state.op_notes.get(&format!("{prefix}{a}")) == Some(&sig))
        .collect();
    if owed.is_empty() {
        let stale: Vec<String> = state
            .done
            .keys()
            .filter(|k| k.starts_with(&prefix))
            .cloned()
            .collect();
        for k in stale {
            state.done.remove(&k);
            state.op_notes.remove(&k);
        }
    }
    let offensive = tool == "hoi4_army_offensive";
    let mut said = Vec::new();
    let mut any = false;
    for a in armies {
        if !owed.is_empty() && !owed.contains(a) {
            continue;
        }
        let mut one = args.clone();
        one["army"] = json!(a);
        let (k, w) = army_order(state, tools, lease, tool, one, frontless.contains(a))?;
        any |= k;
        let ok_key = format!("{prefix}{a}");
        if k || !offensive {
            state.done.remove(&ok_key);
            state.op_notes.remove(&ok_key);
        } else if !w.starts_with("deferred") {
            state.done.entry(ok_key.clone()).or_insert(state.last_hour);
            state.op_notes.insert(ok_key, sig.clone());
        }
        said.push(format!("{a}: {k} {w}"));
    }
    Ok((any, said))
}

fn order_inner(
    state: &mut State,
    tools: &dyn Tools,
    lease: &str,
    id: &str,
    what: &str,
    tool: &str,
    args: Value,
) -> Result<String> {
    let moved = refinement(what, tool, &args);
    // coordinator 9 (03:42): the group stays the unit of commitment, but a tool that takes one
    // army (the server refuses a group there: `army_group_not_army`) is addressed to the group's
    // armies directly, so no call known to be refused is sent
    let group_offensive_ok = tool == "hoi4_army_offensive" && !state.group_one_refused;
    if state.army_only.iter().any(|t| t == tool) && !group_offensive_ok {
        let roster = tools
            .call("hoi4_armies", &json!({"threat": false}))
            .unwrap_or(Value::Null);
        let name = text(&args["army"]);
        if army_row(&roster, name).is_none() && group_row(&roster, name).is_some() {
            let armies: Vec<String> = list(&roster, "armies")
                .iter()
                .filter(|r| r["army_group"].as_str() == Some(name))
                .filter(|r| r["division_count"].as_i64().unwrap_or(1) > 0)
                .map(|r| text(&r["army"]).to_string())
                .collect();
            if !armies.is_empty() {
                let (any, said) = to_armies(state, tools, lease, id, tool, &args, &armies, &[])?;
                attack_not_given(state, id, tool, any, &said);
                return Ok(format!(
                    "{what}: {any} to {name}'s armies: {}",
                    said.join("; ")
                ));
            }
        }
    }
    let (mut ok, mut why) = army_order(state, tools, lease, tool, args.clone(), false)?;
    // J2e (11 Dec 2026): a group's offensive takes ONE objective (the server: "its offensive goes
    // only in process under its split-0 front (one objective, no states list ...)"); the line's
    // states list went to Army Group 3, was refused army_group_not_army, and every later offensive
    // of the group went to its armies, which have no front of their own (army_has_no_front x2,
    // then 'waits' for the rest of the leg). Refused with a states list, the group's offensive
    // goes once more as one objective (the line's last state, or its state_id) before its armies
    // take it.
    let mut args = args;
    if !ok
        && state.last_answer["code"] == json!("army_group_not_army")
        && tool == "hoi4_army_offensive"
        && args["states"].is_array()
        && !state.group_one_refused
    {
        let mut one = args.clone();
        if one["state_id"].is_null() {
            one["state_id"] = ints(&args["states"])
                .last()
                .map_or(Value::Null, |s| json!(s));
        }
        if let Some(o) = one.as_object_mut() {
            o.remove("states");
        }
        let first = why.clone();
        // the refusal just kept for the group was the states list's, not this order's
        state
            .oblige
            .op_refused
            .remove(&(text(&args["army"]).to_string(), tool.to_string()));
        (ok, why) = army_order(state, tools, lease, tool, one.clone(), false)?;
        why = format!("{why} (one objective, after: {first})");
        if !ok && state.last_answer["code"] == json!("army_group_not_army") {
            state.group_one_refused = true;
        }
        args = one;
    }
    // an order addressed to an army group where the tool takes armies (the server's
    // `army_group_not_army` names the group's armies): each army of the group takes it
    if !ok
        && state.last_answer["code"] == json!("army_group_not_army")
        && tool == "hoi4_army_offensive"
        && !args["states"].is_array()
    {
        // a one-objective offensive refused too: no in-process path, the armies take it
        state.group_one_refused = true;
    }
    if !ok && state.last_answer["code"] == json!("army_group_not_army") {
        if !state.army_only.iter().any(|t| t == tool)
            && (tool != "hoi4_army_offensive" || state.group_one_refused)
        {
            state.army_only.push(tool.to_string());
        }
        let data = state.last_answer["data"].clone();
        let armies: Vec<String> = strings(&data, "armies");
        // F47 (bridge 61c3354c): an army whose only front is its group's gets its own first
        // (bridge 13597159: each army's front_states name the state to draw its front on)
        for r in list(&data, "army_fronts") {
            let fs = list(r, "front_states");
            if !fs.is_empty() {
                state
                    .oblige
                    .front_states
                    .insert(text(&r["army"]).to_string(), fs.to_vec());
            }
        }
        let frontless: Vec<String> = list(&data, "army_fronts")
            .iter()
            .filter(|r| r["fronts"].as_array().is_some_and(Vec::is_empty))
            .map(|r| text(&r["army"]).to_string())
            .collect();
        let (any, said) = to_armies(state, tools, lease, id, tool, &args, &armies, &frontless)?;
        attack_not_given(state, id, tool, any, &said);
        if !said.is_empty() {
            ok = any;
            why = format!("{why}; to the group's armies: {}", said.join("; "));
        }
    }
    if !ok && why.contains("events_open") {
        // an open event holds every order of the operation: the next tick's event pass answers
        // it at once (o1g: germany_mefo_bills.1 in the declaration tick held the attack 7 days)
        state.op_events_now = true;
    }
    // a deferred order was not sent: it is no refinement and no refusal (p126a, 28 Nov 2026: the
    // ledger's "detach 14 orders, 12 refused" were deferrals for want of the input)
    if let Some((kind, army, n)) = moved.filter(|_| !why.starts_with("deferred")) {
        ledger(state, id, kind, &army, n, ok, what, &why);
    }
    let line = format!("operation {id}: {what}: {ok} {why}");
    state.op_notes.insert(id.to_string(), line.clone());
    Ok(line)
}

/// Game hours of a war in which the refinements wait for every attacker to read executing (the
/// opening's own orders first); after them a refinement runs even if an attacker never executes.
const OPENING_FIRST: GameHour = 2 * DAY;

/// Whether the refinements wait: the operation's war is younger than OPENING_FIRST and an
/// attacker at war does not read executing yet, or its execution mode (when chosen by value)
/// has not been read in this war. Pure but for the state's timers.
fn opening_orders_first(
    state: &State,
    id: &str,
    op: &Value,
    units: &[Unit],
    roster: &Value,
    at_war: &[String],
    now: GameHour,
) -> bool {
    let young = at_war.iter().any(|e| {
        state
            .done
            .get(&key(id, &format!("war0:{e}")))
            .is_some_and(|t| now.saturating_sub(*t) < OPENING_FIRST)
    });
    young
        && units
            .iter()
            .filter(|u| attacker(u) && at_war.contains(&u.enemy))
            .any(|u| {
                !executing(roster, &u.name)
                    || (pace::auto(op) && !state.skipped(now, "opmodeauto", &u.name))
            })
}

/// What a refinement order moves (kind, army, divisions; 0 = the whole army or a weight change):
/// the orders that take divisions out of, between or into the battle plan's own distribution
/// (a direct move, an assignment, a spread, a detach or merge, a cleared plan). The orders that
/// start or steer the attack itself (execute, mode, front, offensive) are not refinements. Pure.
fn refinement(what: &str, tool: &str, args: &Value) -> Option<(&'static str, String, usize)> {
    let army = text(&args["army"]).to_string();
    let count = |v: &Value| v.as_array().map_or(0, Vec::len);
    let (by_tool, n) = match tool {
        "hoi4_army_move" if args["divisions"].is_array() => ("move", count(&args["divisions"])),
        "hoi4_army_plan" if args["assign"].is_object() => {
            ("assign", count(&args["assign"]["divisions"]))
        }
        "hoi4_army_plan" if args["distribute"].is_object() => ("spread", 0),
        "hoi4_army_plan" if args["clear_orders"] == json!(true) => ("clear", 0),
        "hoi4_army_detach" => ("detach", count(&args["divisions"])),
        "hoi4_army_merge" => ("merge", 0),
        _ => return None,
    };
    let army = if army.is_empty() {
        text(&args["source"]).to_string()
    } else {
        army
    };
    let w = what.to_ascii_lowercase();
    let kind = if w.starts_with("shed") {
        "shed"
    } else if w.starts_with("stuck point") {
        "push"
    } else if w.contains("sideways") {
        "sideways"
    } else if w.starts_with("opening") {
        "opening"
    } else if w.contains("echelon") {
        "echelon"
    } else if w.contains("relief") || w.contains("overdrawn") {
        "relief"
    } else if w.contains("hand") {
        "handover"
    } else {
        by_tool
    };
    Some((kind, army, n))
}

/// One ledger line: what was ordered (cut to a few words) and, for a refused order, the game's or
/// the tool's answer in front, so the reason survives the cut (w126a: "peace opening Army 1 16
/// refused: opening: 16 of echelon Army 1 join Army 7 (before the war: 10 against " every step,
/// the refusal itself never shown); pure.
fn ledger_entry(
    day: &str,
    kind: &str,
    army: &str,
    n: usize,
    ok: bool,
    what: &str,
    why: &str,
) -> String {
    let count = if n > 0 {
        format!(" {n}")
    } else {
        String::new()
    };
    let short = |text: &str, max: usize| -> String {
        let t: String = text.chars().take(max).collect();
        if text.chars().count() > max {
            format!("{t}...")
        } else {
            t
        }
    };
    if ok {
        return format!("{day} {kind} {army}{count} ok: {}", short(what, 70));
    }
    let answer = why.trim().trim_start_matches("false").trim();
    format!(
        "{day} {kind} {army}{count} refused [{}]: {}",
        short(
            if answer.is_empty() {
                "no answer given"
            } else {
                answer
            },
            160
        ),
        short(what, 50)
    )
}

/// How many recent refinements the ledger note lists.
const LEDGER_RECENT: usize = 8;

/// THE REFINEMENT LEDGER (engineer 104, 28 Nov 2026): every refinement the operation sends is
/// counted per kind (orders, divisions, refused) and the last few are listed with their war day,
/// in the note `<id>:ledger` that the [ops] line prints: a refinement that moved divisions out of
/// the attack at the wrong hour is visible in one read (w101c: three sheds by the mouse in the
/// declaration's burst took Holland's opening; nothing in the notes said so).
#[allow(clippy::too_many_arguments)]
fn ledger(
    state: &mut State,
    id: &str,
    kind: &str,
    army: &str,
    n: usize,
    ok: bool,
    what: &str,
    why: &str,
) {
    let now = state.clock;
    let bump = |state: &mut State, what: String, by: i64| {
        *state.done.entry(key(id, &what)).or_insert(0) += by;
    };
    bump(state, format!("ledger:k:{kind}"), 1);
    bump(state, format!("ledger:n:{kind}"), n as i64);
    if !ok {
        bump(state, format!("ledger:x:{kind}"), 1);
    }
    let w0 = state
        .done
        .iter()
        .filter(|(k, _)| k.starts_with(&key(id, "war0:")))
        .map(|(_, v)| *v)
        .min();
    let day = match w0 {
        Some(t) => format!("W{:+.1}", (now - t) as f64 / DAY as f64),
        None => "peace".to_string(),
    };
    let entry = ledger_entry(&day, kind, army, n, ok, what, why);
    let nk = format!("{id}:ledger");
    let mut recent: Vec<String> = state
        .op_notes
        .get(&nk)
        .and_then(|s| s.split_once(" | last: "))
        .map(|(_, r)| r.split(" || ").map(String::from).collect())
        .unwrap_or_default();
    recent.push(entry);
    let skip = recent.len().saturating_sub(LEDGER_RECENT);
    let recent: Vec<String> = recent.into_iter().skip(skip).collect();
    let prefix = key(id, "ledger:k:");
    let mut totals: Vec<String> = state
        .done
        .iter()
        .filter_map(|(k, v)| {
            let kind = k.strip_prefix(&prefix)?;
            let divs = state
                .done
                .get(&key(id, &format!("ledger:n:{kind}")))
                .copied()
                .unwrap_or(0);
            let refused = state
                .done
                .get(&key(id, &format!("ledger:x:{kind}")))
                .copied()
                .unwrap_or(0);
            Some(format!(
                "{kind} {v} order(s), {divs} division(s){}",
                if refused > 0 {
                    format!(", {refused} refused")
                } else {
                    String::new()
                }
            ))
        })
        .collect();
    totals.sort();
    state.op_notes.insert(
        nk,
        format!(
            "operation {id}: refinements: {} | last: {}",
            totals.join("; "),
            recent.join(" || ")
        ),
    );
}

/// A mobile army's front in peace is a narrow segment: the border between its one own state and
/// the click state only (o1f/o1g: on the whole 26-province border its arrow started over Gdynia
/// whatever the target); every other front takes the whole highlighted border.
fn front_args(u: &Unit, click: i64, peace: bool) -> Value {
    match (u.role, u.own_states.as_slice()) {
        // a mobile or wing army on one own state: the segment of that state's border only (a wing's
        // plain-click front against Belgium grew at war along the whole French border, 23 divisions
        // on [978,42,51,36], w42z1, 23 Nov 2026)
        (Role::Mobile | Role::Wing, [own]) if peace => {
            json!({"army": u.name, "state_id": click, "from_state": own})
        }
        // a side on its own country's border: the plain click takes that country's whole piece
        // (the drag along the own states did not read back at the map zoom: w42t, 23 Nov 2026)
        (Role::Group, _) if u.own_enemy => json!({"army": u.name, "state_id": click}),
        // one of two groups: its own piece of the border (a drag along its own states only)
        (Role::Group, [own]) if peace && u.side.is_some() => {
            json!({"army": u.name, "state_id": click, "from_state": own})
        }
        (Role::Group, owns) if peace && u.side.is_some() && owns.len() >= 2 => {
            json!({"army": u.name, "state_id": click, "from_states": owns})
        }
        _ => json!({"army": u.name, "state_id": click}),
    }
}

/// An offensive line (across the line's states), or with `spear` the game's spearhead order
/// painted from the army through the states in order.
fn offensive_order(name: &str, line: &[i64], anchor: Option<i64>, spear: bool) -> Value {
    let mut args = offensive_line_args(name, line, anchor);
    if spear {
        args["spearhead"] = json!(true);
    }
    args
}

fn offensive_line_args(name: &str, line: &[i64], anchor: Option<i64>) -> Value {
    if line.len() >= 2 {
        let states: Vec<i64> = line.iter().take(12).copied().collect();
        json!({"army": name, "state_id": anchor.filter(|a| line.contains(a)).unwrap_or(states[states.len() / 2]),
               "states": states})
    } else {
        json!({"army": name, "state_id": line[0]})
    }
}

/// The operation step: at most one order per call (the war burst calls it again), None when no
/// operation has anything to do.
pub(super) fn step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let ops = list(plan, "operations");
    if ops.is_empty() || state.skipped(now, "opstep", "x") {
        return Ok(None);
    }
    refresh(state, tools, plan, now);
    if let Some(pending) = layout_pending(state, plan, now) {
        state.op_notes.insert(
            "layout".to_string(),
            format!(
                "operations wait for the army layout to form: {}",
                pending.join(", ")
            ),
        );
        return Ok(None);
    }
    state.op_notes.remove("layout");
    let active: Vec<(String, Value)> = ops
        .iter()
        .enumerate()
        .map(|(i, op)| (op_id(op, i), op.clone()))
        .filter(|(id, _)| started(state, id))
        .collect();
    if active.is_empty() {
        return Ok(None);
    }
    let roster = tools.call("hoi4_armies", &json!({"threat": false}))?;
    let wars = tools.call("hoi4_wars", &json!({}))?;
    judge::check(state, tools, plan, &roster, &wars, now);
    lend_idle(state, plan, ops, &active, &roster, &wars, now);
    // THE DECLARATION'S BURST IS ITS OPERATIONS' ALONE (J2e, 11 Dec 2026: Denmark's
    // pre-declaration burst detached op_lowlands' second echelon, 19 s, before the declaration):
    // while it runs, the idle holds and every other operation wait for the next turn
    let burst = pre_executing(state, now);
    if !burst {
        if let Some(line) = idle_holds(state, tools, plan, &active, &roster, &wars, lease, now)? {
            return Ok(Some(line));
        }
    }
    let order = turn_order(state, plan, &active, now);
    for (id, op) in order.iter().map(|&i| &active[i]) {
        if burst && !pre_executing_op(state, op, now) {
            continue;
        }
        state.done.insert(key(id, "turn"), now);
        // AN OPERATION THAT PREPARES YIELDS TO OWN SOIL (c8, GATE T3; live1206b 1939.10.15-19:
        // op_lowlands marched Heeresgruppe Ost west while Memel and Königsberg were held): while
        // an obliged own-soil duty holds, no prepare order goes out; it resumes when the hold
        // ends. An executing operation goes on with the armies the duty did not release.
        // (an aborted operation does not prepare: it finishes, own soil or not)
        if state.oblige.soil(now)
            && !state.done.contains_key(&key(id, "exec"))
            && !state.done.contains_key(&key(id, "aborted"))
        {
            state.op_notes.insert(
                format!("{id}:yield"),
                format!("operation {id}: prepare suspended while own soil is held (obliged)"),
            );
            continue;
        }
        state.op_notes.remove(&format!("{id}:yield"));
        state.op_acting = true;
        let out = one(state, tools, plan, id, op, &roster, &wars, lease, now);
        state.op_acting = false;
        if let Some(line) = out? {
            return Ok(Some(line));
        }
    }
    // nothing differs: look again in six game hours (a declaration or a loss wakes it sooner
    // through `wake`); every game hour while an attacker the declaration waits for is not read
    // executing (its execute is sent again once its own rest is over)
    let again = if pre_pending(state, now).is_empty() {
        6
    } else {
        1
    };
    state.skip(now, "opstep", "x", again);
    Ok(None)
}

/// THE OPERATIONS' TURNS (coordinator 9, 11 Dec 2026, J2n: op_france, prepare_from
/// capitulated:POL true from 04.01, had no turn to 04.15 and its first order taken on 05.13: the
/// war step stepped the operations in the plan's order and ended at the first that acted, and
/// op_weser_den, op_weser_nor and op_lowlands acted every turn, while the tick's budget cut the
/// step itself on 25 days; each next turn began again at the top). An operation that has had no
/// turn for a game day goes first, the longest waiting first (a turn the budget cut resumes with
/// the operations it did not reach); then the executing ones; then the nearest dated
/// declaration against an enemy; then the plan's order. Pure.
fn turn_order(
    state: &State,
    plan: &Value,
    active: &[(String, Value)],
    now: GameHour,
) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..active.len()).collect();
    idx.sort_by_key(|&i| {
        let (id, op) = &active[i];
        let last = state.done.get(&key(id, "turn")).copied();
        let starved = last.is_none_or(|t| now.saturating_sub(t) >= DAY);
        let owed = state.done.get(&key(id, "inputowed")).copied();
        let day = strings(op, "enemies")
            .iter()
            .filter_map(|e| super::plan_affairs::declaration_day(plan, e))
            .filter(|d| *d + DAY >= now)
            .min()
            .unwrap_or(GameHour::MAX);
        (
            owed.is_none(),
            owed.unwrap_or(0),
            !starved,
            if starved { last.unwrap_or(0) } else { 0 },
            !state.done.contains_key(&key(id, "exec")),
            day,
            i,
        )
    });
    idx
}

/// Game hours a borrowing operation's width reading stays good for a loan.
const LEND_FRESH: GameHour = 3 * DAY;

/// LEND THE IDLE (engineer 102, 28 Nov 2026). w96a, w96c and w96d (the West from 1939.12): Army 1
/// (24 divisions) and Army 10 had no plan formation, Army 6 (16-20) belonged to op_weser, which
/// waits for op_lowlands, and op_france named no Armee West Süd (18): 58 divisions stood at home
/// on area defences the whole war while op_france's battles took 103 line divisions and 50 stood
/// there. The plan's formations are a minimum, not the whole force.
///
/// At war, while operations carry the land war, an army with divisions that no running operation
/// owns, that meets no enemy and that the plan does not keep is lent to the executing operation
/// whose front has the most room (its last width reading, `stacking.by_width`: what the battles
/// take beyond what stands there, less the borrower's echelons still behind). It becomes the
/// echelon of one of the borrower's line armies (the one with the fewest divisions and no echelon
/// yet) and the operation's own feed-forward sends its divisions to the line. An army that a
/// later operation names is lent until that operation's prepare starts; the loan also ends when
/// the borrower ends. Kept: `lend.keep` [{army, why}] (a named reserve or garrison) and the
/// armies of the plan's `defense_lines` entries. `lend.off: true` (with `lend.why`) lends nothing.
/// Bookkeeping only (no game order): the loans are `op:<borrower>:lent:<army>` in the
/// done-memory, and `op_notes["lend"]` names every idle army with what it does and why.
pub(super) fn lend_idle(
    state: &mut State,
    plan: &Value,
    ops: &[Value],
    active: &[(String, Value)],
    roster: &Value,
    wars: &Value,
    now: GameHour,
) {
    let cfg = &plan["lend"];
    if super::land_orders(plan) {
        return;
    }
    // the later operation that names an army (its own formations or holds), not yet started
    let named_by = |state: &State, name: &str, not: &str| -> Option<String> {
        ops.iter().enumerate().find_map(|(i, op)| {
            let oid = op_id(op, i);
            (oid != not
                && army_hints(op)
                    .iter()
                    .any(|h| name_of(state, roster, h) == name))
            .then_some(oid)
        })
    };
    // 1. loans that end: the borrower ended, or the army's own operation started
    let loans: Vec<(String, String)> = state
        .done
        .keys()
        .filter_map(|k| {
            let rest = k.strip_prefix("op:")?;
            let (b, army) = rest.split_once(":lent:")?;
            Some((b.to_string(), army.to_string()))
        })
        .collect();
    let mut lines: Vec<String> = Vec::new();
    for (b, army) in &loans {
        let owner = named_by(&*state, army, b);
        let back = !started(state, b) || owner.as_deref().is_some_and(|o| started(state, o));
        if !back {
            continue;
        }
        state.done.remove(&key(b, &format!("lent:{army}")));
        let prefix = format!("echelon:{b}:");
        state
            .layout
            .retain(|k, v| !(k.starts_with(&prefix) && v == army));
        if state.op_owned.get(army).is_some_and(|o| o == b) {
            state.op_owned.remove(army);
        }
        lines.push(match owner.filter(|o| started(state, o)) {
            Some(o) => format!("{army}: the loan to {b} ends, its own operation {o} has started"),
            None => format!("{army}: the loan to {b} ends with the operation"),
        });
    }
    if war_tags(wars).is_empty() {
        if !lines.is_empty() {
            state.op_notes.insert("lend".into(), lines.join("; "));
        }
        return;
    }
    if cfg["off"] == json!(true) {
        let why = text(&cfg["why"]).trim().to_string();
        state.op_notes.insert(
            "lend".into(),
            format!(
                "no army is lent: {}",
                if why.is_empty() {
                    "lend.off without a reason"
                } else {
                    why.as_str()
                }
            ),
        );
        return;
    }
    let kept: Vec<(String, String)> = list(cfg, "keep")
        .iter()
        .map(|k| {
            (
                name_of(state, roster, text(&k["army"])),
                text(&k["why"]).trim().to_string(),
            )
        })
        .chain(list(plan, "defense_lines").iter().map(|h| {
            (
                name_of(state, roster, text(&h["army"])),
                format!(
                    "the plan's defence line {}",
                    item_id(h).unwrap_or_else(|| "entry".into())
                ),
            )
        }))
        .filter(|(n, _)| !n.is_empty())
        .collect();
    // 2. the borrowers: executing, with a fresh width reading and room left
    // a preparing operation borrows only for its opening's need (a small enemy short before
    // the declaration), never for width
    let need_of = |state: &State, id: &str| {
        state
            .done
            .get(&key(id, "need_at"))
            .filter(|t| now - **t <= LEND_FRESH)
            .and_then(|_| state.done.get(&key(id, "need")).copied())
            .filter(|n| *n > 0)
    };
    let mut rooms: Vec<(String, i64)> = active
        .iter()
        .filter(|(id, op)| {
            by_width(op)
                && (state.done.contains_key(&key(id, "exec")) || need_of(state, id).is_some())
        })
        .filter(|(id, _)| {
            !state.done.contains_key(&key(id, "exec"))
                || state
                    .done
                    .get(&key(id, "room_at"))
                    .is_some_and(|t| now - *t <= LEND_FRESH)
        })
        .map(|(id, _)| {
            let behind: i64 = echelons(state, id)
                .iter()
                .filter_map(|(_, e)| army_row(roster, e)?["division_count"].as_i64())
                .sum();
            let room = if state.done.contains_key(&key(id, "exec")) {
                state.done.get(&key(id, "room")).copied().unwrap_or(0) - behind
            } else {
                0
            };
            // THE OPENING'S NEED: a small enemy the opening is short against (fewer facing it
            // than `opening.ratio` times the hostile divisions seen) is room whatever the width
            // of the other fronts reads. w101a (28 Nov 2026): the battles took 51 divisions and 75
            // stood there (room -24) while Luxembourg had 8 against 13-15 French; Army 1 (24) and
            // Army 10 (4) stood at home all war
            let need = state
                .done
                .get(&key(id, "need_at"))
                .filter(|t| now - **t <= LEND_FRESH)
                .and_then(|_| state.done.get(&key(id, "need")).copied())
                .filter(|n| *n > 0)
                .map(|n| n - behind);
            (id.clone(), need.map_or(room, |n| room.max(n)))
        })
        .collect();
    let mut idle: Vec<&Value> = list(roster, "armies")
        .iter()
        .filter(|r| r["division_count"].as_i64().unwrap_or(0) > 0)
        .filter(|r| {
            let n = text(&r["army"]);
            // a landing army an invasion detached from an operation's formation stays its own
            // (cut9w6: the hold that gave the divisions up would have taken them back)
            !n.is_empty()
                && !state.op_owned.contains_key(n)
                && !super::plan_military::invading(state, plan, n)
        })
        .collect();
    idle.sort_by_key(|r| -r["division_count"].as_i64().unwrap_or(0));
    for row in idle {
        let name = text(&row["army"]).to_string();
        let n = row["division_count"].as_i64().unwrap_or(0);
        // its own operation has started: that operation owns it from the next refresh
        if named_by(&*state, &name, "").is_some_and(|o| started(state, &o)) {
            continue;
        }
        if let Some((_, why)) = kept.iter().find(|(k, _)| *k == name) {
            lines.push(format!(
                "{name} ({n}): kept, {}",
                if why.is_empty() {
                    "lend.keep without a reason"
                } else {
                    why.as_str()
                }
            ));
            continue;
        }
        // A SECTOR ALREADY HELD: an army meeting the enemy only where a borrower's own hold
        // stands (the hold's army in the same states) is surplus there and is lent to that
        // borrower. w101b (28 Nov 2026): Armee West Süd (18), handed on by nobody after the Low
        // Countries, joined the Westwall hold beside Armee West Nord (20-24) from W+21 to W+35
        // while op_france's battles had room for 56-60 more divisions
        let surplus_at = in_contact(roster, wars, &name)
            .then(|| held_sector_of(state, roster, wars, active, &rooms, &name))
            .flatten();
        if in_contact(roster, wars, &name) && surplus_at.is_none() {
            lines.push(format!(
                "{name} ({n}): meets an enemy, holds where it stands"
            ));
            continue;
        }
        let Some((b, room)) = rooms
            .iter_mut()
            .filter(|(b, r)| *r > 0 && surplus_at.as_ref().is_none_or(|(o, _)| o == b))
            .max_by_key(|(_, r)| *r)
        else {
            let seen: Vec<String> = rooms.iter().map(|(b, r)| format!("{b} {r}")).collect();
            lines.push(format!(
                "{name} ({n}): idle, no executing operation has room on its front ({})",
                if seen.is_empty() {
                    "no width reading".to_string()
                } else {
                    seen.join(", ")
                }
            ));
            continue;
        };
        let op = active
            .iter()
            .find(|(id, _)| id.as_str() == b.as_str())
            .map(|(_, op)| op)
            .expect("a borrower is active");
        let taken: HashSet<String> = echelons(state, b).into_iter().map(|(s, _)| s).collect();
        let src = list(op, "formations")
            .iter()
            .filter(|f| !matches!(text(&f["role"]), "mobile" | "wing"))
            .map(|f| name_of(state, roster, text(&f["army"])))
            .filter(|s| !s.is_empty() && !taken.contains(s))
            .filter_map(|s| {
                let d = army_row(roster, &s)?["division_count"].as_i64()?;
                Some((s, d))
            })
            .min_by_key(|(_, d)| *d)
            .map(|(s, _)| s);
        let Some(src) = src else {
            lines.push(format!(
                "{name} ({n}): idle, every line army of {b} has an echelon already"
            ));
            continue;
        };
        let later = named_by(&*state, &name, b);
        state
            .layout
            .insert(format!("echelon:{b}:{src}"), name.clone());
        state
            .done
            .entry(key(b, &format!("echmade:{name}")))
            .or_insert(now);
        state.done.insert(key(b, &format!("lent:{name}")), now);
        state.op_owned.insert(name.clone(), b.clone());
        lines.push(format!(
            "{name} ({n}): lent to {b} (room {room}) as the echelon of {src}{}{}",
            match &surplus_at {
                Some((_, by)) => format!(" (its sector is held by {by})"),
                None => String::new(),
            },
            match later.filter(|o| !state.done.contains_key(&key(o, "end"))) {
                Some(o) => format!(", until {o} starts its prepare"),
                None => String::new(),
            }
        ));
        *room -= n;
    }
    if !lines.is_empty() {
        state.op_notes.insert("lend".into(), lines.join("; "));
    }
}

/// The borrower (with room) that already covers every contact state the army `name` stands in,
/// and by whom: its own hold whose army has divisions there, or the fronts of the armies and
/// groups it owns. (borrower, who covers it.)
fn held_sector_of(
    state: &State,
    roster: &Value,
    wars: &Value,
    active: &[(String, Value)],
    rooms: &[(String, i64)],
    name: &str,
) -> Option<(String, String)> {
    let contact = contact_states(wars);
    let row = army_row(roster, name)?;
    let standing = |r: &Value| -> Vec<i64> {
        r["states"].as_object().map_or(Vec::new(), |m| {
            m.iter()
                .filter(|(_, n)| n.as_i64().unwrap_or(0) > 0)
                .filter_map(|(s, _)| s.parse::<i64>().ok())
                .collect()
        })
    };
    let at: Vec<i64> = standing(row)
        .into_iter()
        .filter(|s| contact.contains(s))
        .collect();
    if at.is_empty() {
        return None;
    }
    for (b, room) in rooms {
        if *room <= 0 {
            continue;
        }
        let Some((_, op)) = active.iter().find(|(id, _)| id == b) else {
            continue;
        };
        let mut covered: HashSet<i64> = HashSet::new();
        let mut by: Vec<String> = Vec::new();
        for h in list(op, "holds") {
            let states = ints(&h["states"]);
            for a in list(h, "armies") {
                let a = name_of(state, roster, text(&a["army"]));
                if a.is_empty() || a == name {
                    continue;
                }
                let there: Vec<i64> = army_row(roster, &a)
                    .map(standing)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|s| states.contains(s))
                    .collect();
                if !there.is_empty() {
                    covered.extend(states.iter().copied());
                    by.push(a);
                }
            }
        }
        let mut mine: Vec<&String> = state
            .op_owned
            .iter()
            .filter(|(a, o)| *o == b && a.as_str() != name)
            .map(|(a, _)| a)
            .collect();
        mine.sort();
        for a in mine {
            let fronts: Vec<i64> = orders(roster, a)
                .iter()
                .filter(|f| text(&f["kind"]) == "front")
                .flat_map(|f| ints(&f["line"]["states"]))
                .collect();
            if !fronts.is_empty() {
                covered.extend(fronts);
                by.push(a.clone());
            }
        }
        if at.iter().all(|s| covered.contains(s)) {
            by.dedup();
            return Some((b.clone(), by.join(", ")));
        }
    }
    None
}

/// Hold orders an idle army may get before it is left alone.
const IDLE_HOLD_TRIES: i64 = 2;

/// NOTHING WITHOUT AN ORDER: while operations carry the land war (land orders off) every army no
/// operation owns and no march is taking to its role gets a standing order of its own, in the
/// peace days before the declaration and again whenever one is found without (t1939c, 24 Nov
/// 2026: the 1939 bookmark's three western armies, 62 divisions, stood the whole Polish war with
/// no order at all). An army in contact with an enemy at war joins the front of an operation's
/// hold facing that enemy (where one is drawn); every other army holds the states its role names
/// (`guard_states_in_order`) or the state it stands in, by an area defence. One order per call,
/// IDLE_HOLD_TRIES per army.
#[allow(clippy::too_many_arguments)]
pub(super) fn idle_holds(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    active: &[(String, Value)],
    roster: &Value,
    wars: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if super::land_orders(plan) {
        return Ok(None);
    }
    let role_of: HashMap<String, String> = state
        .layout
        .iter()
        .filter(|(_, a)| !a.is_empty())
        .map(|(h, a)| (a.clone(), h.clone()))
        .collect();
    // A HOLD NEVER STORMS THE FORTS: an army that joined an operation's hold front attacks
    // carefully, the game's own mode that never attacks a heavily fortified province (w10f, 5 Dec
    // 2026: single divisions of Armee Süd, Nord and Mitte, idle after the Low Countries, stood on
    // the hold's front at 28 and attacked the Maginot at 549 and 9503 four times at organisation
    // 3-20; no operation ordered it)
    for row in list(roster, "armies") {
        let name = text(&row["army"]).to_string();
        let (held, careful) = (format!("idlefront:{name}"), format!("idlecareful:{name}"));
        if !state.done.contains_key(&held)
            || state.done.contains_key(&careful)
            || state.op_owned.contains_key(&name)
            || state.skipped(now, "idlecareful", &name)
        {
            continue;
        }
        state.skip(now, "idlecareful", &name, DAY);
        let line = order(
            state,
            tools,
            lease,
            "hold",
            &format!("{name} holds a front facing forts: careful, it never attacks them"),
            "hoi4_army_plan",
            json!({"army": name, "mode": "careful"}),
        )?;
        if state.last_ok == Some(true) {
            state.done.insert(careful, now);
        }
        return Ok(Some(line));
    }
    for row in list(roster, "armies") {
        let name = text(&row["army"]).to_string();
        if name.is_empty()
            || row["division_count"].as_i64().unwrap_or(1) == 0
            || state.op_owned.contains_key(&name)
            || super::plan_military::invading(state, plan, &name)
            || has_orders(roster, &name)
            || state.skipped(now, "idlehold", &name)
            // no battle-plan order takes without a general (the command step gives one first)
            || row["commander"].is_null()
        {
            continue;
        }
        let hint = role_of.get(&name).cloned().unwrap_or_default();
        // a formed role on its way to its state is the layout's march, not idle
        if !hint.is_empty() && state.done.contains_key(&format!("layoutformed:{hint}")) {
            continue;
        }
        let tk = format!("idlehold:{name}");
        let tries = state.done.get(&tk).copied().unwrap_or(0);
        if tries >= IDLE_HOLD_TRIES {
            continue;
        }
        let facing = contact_tags(roster, wars, &name);
        let hold = active.iter().find_map(|(id, op)| {
            list(op, "holds")
                .iter()
                .find(|h| {
                    strings(h, "facing").iter().any(|t| facing.contains(t))
                        && h["click_state"].is_i64()
                })
                .map(|h| (id.clone(), h["click_state"].as_i64().unwrap_or(0)))
        });
        let entry = list(plan, "army_layout")
            .iter()
            .find(|e| !hint.is_empty() && text(&e["name_hint"]) == hint);
        let posts: Vec<i64> = entry
            .map(|e| ints(&e["guard_states_in_order"]))
            .unwrap_or_default()
            .into_iter()
            .take(3)
            .collect();
        let to_front = hold.is_some();
        let (what, tool, args) = match hold {
            Some((op_id, click)) => (
                format!(
                    "{name} stands on the border of the hold of {op_id}: joins its front at {click}"
                ),
                "hoi4_army_front",
                json!({"army": name, "state_id": click}),
            ),
            None => {
                // a main state of 0 is the roster's unread state (no division placed), never an
                // area to hold: the server refuses it (1940.03.22.05 bed: six armies sent states [0])
                let states: Vec<i64> = if posts.is_empty() {
                    row["main_state"]
                        .as_i64()
                        .map(|s| vec![s])
                        .unwrap_or_default()
                } else {
                    posts
                }
                .into_iter()
                .filter(|s| *s > 0)
                .collect();
                if states.is_empty() {
                    continue;
                }
                (
                    format!("{name} has no order: it holds {states:?} (area defence)"),
                    "hoi4_army_area_defense",
                    json!({"army": name, "states": states}),
                )
            }
        };
        state.done.insert(tk.clone(), tries + 1);
        state.skip(now, "idlehold", &name, DAY);
        let line = order(state, tools, lease, "hold", &what, tool, args)?;
        if line.contains(": false deferred") {
            // a deferred order was never tried: it keeps its try (w10f: Armee Nord's hold front
            // was deferred and the army stood without any order to the leg's end)
            state.done.insert(tk, tries);
        } else if to_front && state.last_ok == Some(true) {
            state.done.insert(format!("idlefront:{name}"), now);
        }
        return Ok(Some(line));
    }
    Ok(None)
}

/// AN ARMY WITHOUT AN ORDER AT WAR HAS AN OWNER (c9 round 4; live1206b: `army_without_order`
/// rows of the lane `war` in a war-first plan, Army 1 and Army 3 open 1939.11.30-1940.03.22,
/// answered by no lane: the war lane is no lane of a war-first pass and `idle_holds` ran only
/// inside a running operation's turn). Out of turn, as the idle answer: while operations carry
/// the land war (land orders off) every army no operation owns gets its standing order
/// ([`idle_holds`]: the front of an operation's hold facing its enemy, else an area defence of
/// its posts or its state), with or without a started operation. With land orders on the war
/// step draws every army's lines and this answers nothing.
pub(super) fn idle_armies_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if super::land_orders(plan) {
        return Ok(None);
    }
    let active: Vec<(String, Value)> = list(plan, "operations")
        .iter()
        .enumerate()
        .map(|(i, op)| (op_id(op, i), op.clone()))
        .filter(|(id, _)| started(state, id))
        .collect();
    let roster = tools.call("hoi4_armies", &json!({"threat": false}))?;
    let wars = tools.call("hoi4_wars", &json!({}))?;
    idle_holds(state, tools, plan, &active, &roster, &wars, lease, now)
}

/// The most states one area defence takes (the tool's own bound, `hoi4_army_area_defense`).
const STATION_STATES: usize = 8;

/// The states an army garrisons as its station: its layout role's posts (`guard_states_in_order`)
/// first, then the rest of the sector the role covers (`covers`), else the role's `state`; an army
/// with no role holds the states its divisions stand in (its home area), else its main state. At
/// most STATION_STATES, in that order, each once; pure. (fx193b, 1939.02.18: Armee West Süd's
/// posts are 978, 50 and 53; the French border state 42 is only in its `covers` and stood empty.)
pub(super) fn station_states(plan: &Value, hint: &str, row: &Value) -> Vec<i64> {
    let entry = list(plan, "army_layout")
        .iter()
        .find(|e| !hint.is_empty() && text(&e["name_hint"]) == hint);
    let from_role = entry
        .map(|e| {
            let mut v = ints(&e["guard_states_in_order"]);
            v.extend(ints(&e["covers"]));
            if v.is_empty() {
                v.extend(e["state"].as_i64());
            }
            v
        })
        .unwrap_or_default();
    let all = if from_role.is_empty() {
        standing_states(row)
    } else {
        from_role
    };
    let mut out: Vec<i64> = Vec::new();
    // (a division whose state did not read stands in "0": no state, never an order's)
    for s in all.into_iter().filter(|s| *s > 0) {
        if !out.contains(&s) && out.len() < STATION_STATES {
            out.push(s);
        }
    }
    out
}

/// EVERY STANDING ARMY ON ITS STATION IN PEACE (seat A, 4 Dec 2026): at war with no one, an army
/// with divisions, a general and no order (and no group front over it) that no operation owns, no
/// strike drives, no layout march takes to its role, the war step has not taken (a move, a rest, a guard, an encirclement) and
/// that stands in contact with no enemy holds its station (`station_states`) by ONE area defence,
/// the player's garrison order: the game spreads its divisions over the states' provinces, and a
/// division later put into the army (a trainee) takes the army's order and walks there. Without
/// it, in peace before an operation prepares, nothing ordered any army: bu193fd (1938.12.29) had
/// all 7 armies without an order and 20, 20 and 19 divisions in single provinces (6257, 6488,
/// 11505), the deploy province 3545 at headroom -4.3 with 13. A front would face a neighbour in
/// peace and add lines beside the operations' own; a fallback line needs its execution; the area
/// defence is neither. The plan's `war.reserve` is no exception: it keeps the war step from
/// driving an army into an attack or a move, and a station is the hold of the army's own role
/// (fx193b: Armee West Süd, the French border's guard, is the film plan's reserve). Only the
/// armies the player ordered directly (`reserve`: the autopilot's claims) are left alone. One order
/// per call; a refused order is tried again a day later, at most
/// IDLE_HOLD_TRIES times; a deferred one goes in the next input turn. `war.stations: false` turns
/// it off.
#[allow(clippy::too_many_arguments)]
pub(super) fn stations(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    roster: &Value,
    wars: &Value,
    reserve: &[String],
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if plan["war"]["stations"] == json!(false) || super::plan_strike::owns_armies(state, plan) {
        return Ok(None);
    }
    // PEACE ONLY: at war the operations (their holds and `idle_holds`) and the war step own the
    // armies and give their fronts over several ticks; a station taken first would stand in their
    // way. The station drawn in peace stays in force at war for an army none of them takes.
    // Before a declaration the war step's `prepare_against` draws the theatre's lines in peace.
    // Only a validated war list proves peace (as for the war step: without one the plan's enemies
    // stand).
    if wars["wars"]["validated"] != json!(true)
        || !war_tags(wars).is_empty()
        || !strings(&plan["war"], "prepare_against").is_empty()
    {
        // builder 281, round 6: an undersupplied stack of stationed armies is cured in the
        // build-up and at war too (armies an operation owns, the war step moves or in contact
        // with an enemy are left to them); pr9b 1939.07-08 had 2-3 shared overdrawn provinces
        // in the build-up, when the peace gate kept the solve away
        if wars["wars"]["validated"] == json!(true) {
            return feed_stations(state, tools, plan, roster, wars, reserve, lease, now);
        }
        return Ok(None);
    }
    let role_of: HashMap<String, String> = state
        .layout
        .iter()
        .filter(|(_, a)| !a.is_empty())
        .map(|(h, a)| (a.clone(), h.clone()))
        .collect();
    for name in unordered_armies(roster) {
        let Some(row) = army_row(roster, &name) else {
            continue;
        };
        if state.op_owned.contains_key(&name)
            || super::plan_military::invading(state, plan, &name)
            || reserve.contains(&name)
            || row["commander"].is_null()
            || state.skipped(now, "station", &name)
            || state.war_move.contains(&name)
            || state.war_rest.contains_key(&name)
            || state.war_stage.contains_key(&format!("guard:{name}"))
            || super::plan_encircle::committed(state, &name)
            || in_contact(roster, wars, &name)
        {
            continue;
        }
        let hint = role_of.get(&name).cloned().unwrap_or_default();
        if !hint.is_empty() && state.done.contains_key(&format!("layoutformed:{hint}")) {
            continue;
        }
        let tk = format!("station:{name}");
        let refused = state.done.get(&tk).copied().unwrap_or(0);
        if refused >= IDLE_HOLD_TRIES {
            continue;
        }
        let states = station_states(plan, &hint, row);
        if states.is_empty() {
            continue;
        }
        let whence = if hint.is_empty() {
            "where it stands".to_string()
        } else {
            format!("its role {hint}")
        };
        let what = format!(
            "{name} has no order: it holds its station {states:?} ({whence}, area defence over {} division(s))",
            row["division_count"].as_i64().unwrap_or(0)
        );
        state.skip(now, "station", &name, DAY);
        let line = order(
            state,
            tools,
            lease,
            "station",
            &what,
            "hoi4_army_area_defense",
            json!({"army": name, "states": states}),
        )?;
        if state.last_ok == Some(false) && !line.contains(": false deferred") {
            state.done.insert(tk, refused + 1);
        }
        return Ok(Some(line));
    }
    feed_stations(state, tools, plan, roster, wars, reserve, lease, now)
}

/// Game hours an army whose station was widened is left to walk before its station is judged
/// again (seat 240's one sample, pr193b: a division routed on 02.17 stood at its station by 02.25).
const STATION_WALK: GameHour = 7 * DAY;

/// One province's supply as hoi4_supply reads it: (state, headroom).
pub(super) type ProvinceSupply = HashMap<i64, (i64, f64)>;

/// The provinces of a hoi4_supply read (only where own divisions stand), or None when the read
/// carries no supply figures (`supply_available` false, or every province at zero: the game was
/// rebuilding its supply map, pr6b 1939.03.03 read 0.0 in all 40 provinces); pure.
pub(super) fn province_supply(read: &Value) -> Option<ProvinceSupply> {
    if read["supply_available"] == json!(false) {
        return None;
    }
    let rows = list(read, "provinces");
    if rows.is_empty()
        || rows
            .iter()
            .all(|p| p["supply"].as_f64().unwrap_or(0.0) <= 0.0)
    {
        return None;
    }
    Some(
        rows.iter()
            .filter_map(|p| {
                Some((
                    p["province_id"].as_i64()?,
                    (p["state_id"].as_i64()?, p["headroom"].as_f64()?),
                ))
            })
            .collect(),
    )
}

/// The provinces of a hoi4_supply read as `province_supply` gives them, unless the read catches
/// the game rebuilding part of its supply map: a province reading supply 0.0 that was fed at the
/// last read with figures (builder 281, pr7b 1939.03.26: after the March annexation 14 provinces
/// read 0.0 for one read and were fed before and after it; `province_supply` skipped only an
/// all-zero read). A province still at 0.0 at the next read is real (its 0.0 is no longer
/// against a fed reading). Every read updates the fed provinces.
pub(super) fn settled_supply(state: &mut State, read: &Value) -> Option<ProvinceSupply> {
    let provinces = province_supply(read)?;
    let mut rebuilding = Vec::new();
    for p in list(read, "provinces") {
        let Some(pid) = p["province_id"].as_i64() else {
            continue;
        };
        if p["supply"].as_f64().unwrap_or(0.0) > 0.0 {
            state.fed_provinces.insert(pid);
        } else if state.fed_provinces.remove(&pid) {
            rebuilding.push(pid);
        }
    }
    if rebuilding.is_empty() {
        Some(provinces)
    } else {
        rebuilding.sort_unstable();
        plan_manage_note(
            state,
            format!(
                "supply read skipped: provinces {rebuilding:?} read 0.0 after a fed read (the game rebuilds its supply map)"
            ),
        );
        None
    }
}

/// One stationed army as the station solve takes it: its divisions, the supply one of them
/// draws (the mean of its read divisions' need) and the states it would keep first (its area
/// order's states, then its role's), in that order.
#[derive(Clone, Debug)]
pub(super) struct StationArmy {
    pub name: String,
    pub divisions: usize,
    pub need: f64,
    pub prefer: Vec<i64>,
}

/// One read state as the station solve takes it: its read provinces and the LEAST supply one of
/// them has left after what divisions outside the solve draw there. An area order spreads an
/// army's divisions evenly over its states' provinces, so the tightest province bounds the state
/// (builder 281, round 6: pr9b 479, state 67's hub, read -2.1 with Armee Süd's 4-5 and two
/// returned Legion divisions while state 67 as a whole had room; the per-state sum kept Süd's
/// station "solved" four months).
#[derive(Clone, Debug, Default)]
pub(super) struct StateRoom {
    pub provinces: usize,
    pub low: f64,
}

impl StateRoom {
    /// A state from its read provinces' supply left (each after the divisions outside the solve).
    pub(super) fn of(left: &[f64]) -> StateRoom {
        StateRoom {
            provinces: left.len(),
            low: left.iter().copied().fold(f64::INFINITY, f64::min).max(0.0),
        }
    }
}

/// STATIONING AS ONE ASSIGNMENT (builder 281, round 5): the stations of all stationed armies,
/// solved together from the read supply. Only read states are candidates (no reading, no room
/// assumed). Each army takes whole divisions into a state, spread evenly over its read provinces
/// (as the area order spreads them), while its tightest province carries its share and no
/// province holds more than `stack` divisions (round 6); a state no
/// other army holds goes before one already given (armies share a state only where the supply
/// left after the first carries the second), then the army's own states in order, then the
/// nearest to them. Every army first gets one state (largest army first), then the rest of each
/// army's divisions are placed the same way, at most STATION_STATES states an army. Returns each
/// army's states and the divisions no read state carries (a railway or hub is needed for them).
/// Pure and deterministic.
pub(super) fn solve_stations(
    armies: &[StationArmy],
    rooms: &HashMap<i64, StateRoom>,
    centres: &HashMap<i32, (f64, f64)>,
    stack: usize,
) -> HashMap<String, (Vec<i64>, usize)> {
    let mut order: Vec<&StationArmy> = armies.iter().filter(|a| a.divisions > 0).collect();
    order.sort_by(|a, b| b.divisions.cmp(&a.divisions).then(a.name.cmp(&b.name)));
    // per state: the least supply a province has left, and the divisions a province may still
    // take (fractions: an even spread of whole divisions over the provinces)
    let mut supply: HashMap<i64, f64> = rooms.iter().map(|(s, r)| (*s, r.low)).collect();
    let mut slots: HashMap<i64, f64> = rooms.keys().map(|s| (*s, stack as f64)).collect();
    let width: HashMap<i64, f64> = rooms
        .iter()
        .map(|(s, r)| (*s, r.provinces.max(1) as f64))
        .collect();
    // whole divisions of `need` the state still carries
    let cap = |s: i64, need: f64, supply: &HashMap<i64, f64>, slots: &HashMap<i64, f64>| -> usize {
        let per = (supply[&s] / need).min(slots[&s]).max(0.0);
        (per * width[&s] + 1e-9).floor() as usize
    };
    let mut held: HashMap<i64, usize> = HashMap::new();
    let mut out: HashMap<String, (Vec<i64>, usize)> = order
        .iter()
        .map(|a| (a.name.clone(), (Vec::new(), a.divisions)))
        .collect();
    let anchor = |a: &StationArmy| -> Option<(f64, f64)> {
        let at: Vec<(f64, f64)> = a
            .prefer
            .iter()
            .filter_map(|s| centres.get(&(*s as i32)).copied())
            .collect();
        (!at.is_empty()).then(|| {
            (
                at.iter().map(|p| p.0).sum::<f64>() / at.len() as f64,
                at.iter().map(|p| p.1).sum::<f64>() / at.len() as f64,
            )
        })
    };
    let place = |a: &StationArmy,
                 out: &mut HashMap<String, (Vec<i64>, usize)>,
                 supply: &mut HashMap<i64, f64>,
                 slots: &mut HashMap<i64, f64>,
                 held: &mut HashMap<i64, usize>|
     -> bool {
        let (have, left) = out.get(&a.name).cloned().unwrap_or_default();
        if left == 0 || have.len() >= STATION_STATES || a.need <= 0.0 {
            return false;
        }
        let at = anchor(a);
        let best = rooms
            .keys()
            .filter(|s| !have.contains(s))
            .filter(|s| {
                // a state another army holds is shared only where its supply left carries ALL
                // of this army's divisions still to place (the game puts each army's divisions
                // on every key province of its states: a share is no small top-up)
                let room = cap(**s, a.need, supply, slots);
                if held.get(*s).copied().unwrap_or(0) > 0 {
                    // and at least one division a province: the order puts the second army on
                    // every key province of the state, however few it has left
                    room >= left.max(width[*s] as usize)
                } else {
                    room > 0
                }
            })
            .map(|s| {
                let shared = held.get(s).copied().unwrap_or(0) > 0;
                // a state that carries less than a division a province (or the army's rest)
                // comes after every state that does, its own states included (pr6b with Armee
                // Süd an operation's: its draw left state 67 room for 3 of Panzergruppe Ost's 14)
                let weak = cap(*s, a.need, supply, slots) < left.min(width[s] as usize);
                let rank = a.prefer.iter().position(|p| p == s).unwrap_or(usize::MAX);
                let d = match (at, centres.get(&(*s as i32))) {
                    (Some((cx, cz)), Some((x, z))) => (x - cx).powi(2) + (z - cz).powi(2),
                    _ => f64::MAX,
                };
                (shared, weak, rank, d, *s)
            })
            .min_by(|x, y| {
                x.0.cmp(&y.0)
                    .then(x.1.cmp(&y.1))
                    .then(x.2.cmp(&y.2))
                    .then(x.3.total_cmp(&y.3))
                    .then(x.4.cmp(&y.4))
            });
        let Some((_, _, _, _, s)) = best else {
            return false;
        };
        let fits = cap(s, a.need, supply, slots).min(left);
        let each = fits as f64 / width[&s];
        if let Some(sp) = supply.get_mut(&s) {
            *sp -= each * a.need;
        }
        if let Some(sl) = slots.get_mut(&s) {
            *sl -= each;
        }
        *held.entry(s).or_default() += 1;
        if let Some(e) = out.get_mut(&a.name) {
            e.0.push(s);
            e.1 -= fits;
        }
        true
    };
    for a in &order {
        place(a, &mut out, &mut supply, &mut slots, &mut held);
    }
    for a in &order {
        while place(a, &mut out, &mut supply, &mut slots, &mut held) {}
    }
    out
}

/// ONE DESTINATION PER ARMY (builder 283c): after a step moved divisions into or out of an
/// army, no other step moves that army's divisions the other way for CLAIM_HOLD, the span of one
/// march order (two game days). s1pol (5 Dec 2026): the layout carved Armee Rhein from Armee
/// Mitte on 10.11 and op_lowlands' assembly put 12 divisions into Mitte and took 1 out on 10.12.
pub(super) const CLAIM_HOLD: GameHour = 2 * DAY;

/// Records that `owner` (an operation id, or `layout`) moved divisions of `army` now.
pub(super) fn claim_army(state: &mut State, army: &str, owner: &str, now: GameHour) {
    state
        .done
        .retain(|k, t| !k.starts_with("claim:") || now - *t < CLAIM_HOLD);
    state.done.insert(format!("claim:{army}\u{1}{owner}"), now);
}

/// The other owner that moved divisions of one of `armies` within CLAIM_HOLD, if any.
pub(super) fn claimed_elsewhere(
    state: &State,
    armies: &[&str],
    owner: &str,
    now: GameHour,
) -> Option<String> {
    let mut by: Vec<String> = state
        .done
        .iter()
        .filter(|(_, t)| now >= **t && now - **t < CLAIM_HOLD)
        .filter_map(|(k, _)| {
            let (army, who) = k.strip_prefix("claim:")?.split_once('\u{1}')?;
            (who != owner && armies.contains(&army)).then(|| who.to_string())
        })
        .collect();
    by.sort_unstable();
    by.dedup();
    (!by.is_empty()).then(|| by.join(", "))
}

/// The start states a marching formation spreads over (builder 283c): its own states in order,
/// each read state taking the whole divisions its tightest province carries (`station_rooms`
/// with the formation's own divisions left out, at most the stack limit a province), until the
/// formation's divisions are carried. A state with no reading is passed over (no room assumed);
/// with nothing read, or when the first state carries them all, the first state alone.
pub(super) fn march_states(read: &Value, army: &str, own: &[i64], divisions: usize) -> Vec<i64> {
    let Some(first) = own.first().copied() else {
        return Vec::new();
    };
    let needs: Vec<f64> = list(read, "divisions")
        .iter()
        .filter(|d| text(&d["army"]) == army)
        .filter_map(|d| d["supply_need"].as_f64())
        .collect();
    let rooms = station_rooms(read, &[army.to_string()]);
    if needs.is_empty() || rooms.is_empty() {
        return vec![first];
    }
    let need = needs.iter().sum::<f64>() / needs.len() as f64;
    if need <= 0.0 {
        return vec![first];
    }
    let stack = ground::STACKING_START;
    let mut out: Vec<i64> = Vec::new();
    let mut carried = 0usize;
    for s in own {
        let Some(r) = rooms.get(s) else {
            continue;
        };
        if out.contains(s) {
            continue;
        }
        let per = (r.low / need).min(stack).max(0.0);
        let fits = (per * r.provinces.max(1) as f64 + 1e-9).floor() as usize;
        if fits == 0 {
            continue;
        }
        out.push(*s);
        carried += fits;
        if carried >= divisions {
            break;
        }
    }
    if out.is_empty() {
        return vec![first];
    }
    out
}

/// The read states for the station solve: per read province the supply left after the divisions
/// of armies outside `stationed` standing there, gathered by state (`StateRoom::of`); pure.
pub(super) fn station_rooms(read: &Value, stationed: &[String]) -> HashMap<i64, StateRoom> {
    let mut other: HashMap<i64, f64> = HashMap::new();
    for d in list(read, "divisions") {
        if stationed.iter().any(|n| n == text(&d["army"])) {
            continue;
        }
        if let Some(p) = d["province_id"].as_i64() {
            *other.entry(p).or_default() += d["supply_need"].as_f64().unwrap_or(0.0);
        }
    }
    let mut left: HashMap<i64, Vec<f64>> = HashMap::new();
    for p in list(read, "provinces") {
        let (Some(s), Some(pid)) = (p["state_id"].as_i64(), p["province_id"].as_i64()) else {
            continue;
        };
        let supply = p["supply"].as_f64().unwrap_or(0.0);
        left.entry(s)
            .or_default()
            .push(supply - other.get(&pid).copied().unwrap_or(0.0));
    }
    left.into_iter()
        .map(|(s, v)| (s, StateRoom::of(&v)))
        .collect()
}

/// The states of an army's area order in a roster read (`hoi4_armies`: the order row's `states`
/// or its line's), else the states its divisions stand in; pure.
pub(super) fn area_states(row: &Value) -> Vec<i64> {
    let mut out: Vec<i64> = list(row, "plan")
        .iter()
        .filter(|o| text(&o["kind"]) == "area_defense")
        .flat_map(|o| {
            let v = ints(&o["line"]["states"]);
            if v.is_empty() {
                ints(&o["states"])
            } else {
                v
            }
        })
        .collect();
    out.dedup();
    if out.is_empty() {
        standing_states(row)
    } else {
        out
    }
}

/// The provinces a station solve answers (a standing condition, cured whatever caused it): holding
/// divisions of a stationed army and either more divisions than the stack limit
/// (COMBAT_STACKING_START) or several divisions at negative read headroom, short by at least one
/// division's draw or shared by two armies. Sorted; pure.
pub(super) fn station_trouble(
    read: &Value,
    provinces: &ProvinceSupply,
    stationed: &[String],
) -> Vec<i64> {
    let mut armies: HashMap<i64, HashSet<&str>> = HashMap::new();
    let mut count: HashMap<i64, usize> = HashMap::new();
    let mut least = f64::INFINITY;
    for d in list(read, "divisions") {
        let army = text(&d["army"]);
        if let Some(pid) = d["province_id"].as_i64() {
            *count.entry(pid).or_default() += 1;
        }
        if !stationed.iter().any(|n| n == army) {
            continue;
        }
        if let Some(pid) = d["province_id"].as_i64() {
            armies.entry(pid).or_default().insert(army);
        }
        if let Some(need) = d["supply_need"].as_f64().filter(|x| *x > 0.0) {
            least = least.min(need);
        }
    }
    let mut out: Vec<i64> = armies
        .iter()
        .filter(|(p, who)| {
            let n = count.get(p).copied().unwrap_or(0);
            // several divisions over the province's supply (whatever put them there: a station,
            // the deployment, returned volunteers, a merge), or more than the stack limit
            n > ground::STACKING_START as usize
                || provinces
                    .get(p)
                    .is_some_and(|(_, h)| *h < 0.0 && n >= 2 && (-h >= least || who.len() >= 2))
        })
        .map(|(p, _)| *p)
        .collect();
    out.sort_unstable();
    out
}

/// STATIONS SOLVED TOGETHER (builder 281, round 5; replaces 275's widening by shortfall): in
/// peace the stations of every stationed army are one assignment, judged from the game's supply
/// read. The game keeps ONE area order per army and puts one of its divisions on every key
/// province of every state in it, so armies whose orders share states meet in the same
/// provinces (pr8b 1939.04-07: 11467, state 67's hub, held divisions of four armies at
/// -1.1..-3.2), and widening one army by one state at a time sent one more division of each
/// widened army into the same shared provinces (17 widenings, never cleared). When the read shows
/// a province in trouble (`station_trouble`), `solve_stations` places every stationed army's
/// whole divisions over the read states by their supply and the stack limit
/// (COMBAT_STACKING_START), and of the armies with divisions there (largest first) the first
/// whose order differs from its solved states takes it: added states only by one area order,
/// a station that drops states by clearing its orders and one new area order. One army a call
/// (the next calls move the others to the same solve: a moved army keeps its solved states
/// first); a moved army is judged again only after STATION_WALK (its divisions walk). An army whose order already matches the solve is never touched: no move
/// without a clear change in the read. The same peace gates as `stations`, only armies whose every
/// order is an area defence. `war.stations: false` turns it off with the stations.
#[allow(clippy::too_many_arguments)]
fn feed_stations(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    roster: &Value,
    wars: &Value,
    reserve: &[String],
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if state.skipped(now, "feedst", "x") {
        return Ok(None);
    }
    let mut stationed: Vec<String> = area_held(roster)
        .into_iter()
        .filter(|n| {
            !state.op_owned.contains_key(n)
                && !reserve.contains(n)
                && !state.war_move.contains(n)
                && !state.war_rest.contains_key(n)
                && !state.war_stage.contains_key(&format!("guard:{n}"))
                && !super::plan_encircle::committed(state, n)
                && !in_contact(roster, wars, n)
        })
        .collect();
    if stationed.is_empty() {
        return Ok(None);
    }
    stationed.sort();
    let read = tools.call("hoi4_supply", &json!({}))?;
    let Some(provinces) = settled_supply(state, &read) else {
        return Ok(None);
    };
    let trouble = station_trouble(&read, &provinces, &stationed);
    if trouble.is_empty() {
        state.skip(now, "feedst", "x", DAY);
        return Ok(None);
    }
    let rooms = station_rooms(&read, &stationed);
    let mut needs: HashMap<&str, Vec<f64>> = HashMap::new();
    let mut in_trouble: HashMap<&str, usize> = HashMap::new();
    for d in list(&read, "divisions") {
        let army = text(&d["army"]);
        if stationed.iter().any(|n| n == army) {
            needs
                .entry(army)
                .or_default()
                .push(d["supply_need"].as_f64().unwrap_or(0.0));
            if d["province_id"]
                .as_i64()
                .is_some_and(|p| trouble.contains(&p))
            {
                *in_trouble.entry(army).or_default() += 1;
            }
        }
    }
    let role_of: HashMap<String, String> = state
        .layout
        .iter()
        .filter(|(_, a)| !a.is_empty())
        .map(|(h, a)| (a.clone(), h.clone()))
        .collect();
    let armies: Vec<StationArmy> = stationed
        .iter()
        .filter_map(|n| {
            let row = army_row(roster, n)?;
            let v = needs.get(n.as_str())?;
            let mut prefer = area_states(row);
            let hint = role_of.get(n).cloned().unwrap_or_default();
            for s in station_states(plan, &hint, row) {
                if !prefer.contains(&s) {
                    prefer.push(s);
                }
            }
            Some(StationArmy {
                name: n.clone(),
                divisions: row["division_count"].as_u64().unwrap_or(v.len() as u64) as usize,
                need: v.iter().sum::<f64>() / v.len() as f64,
                prefer,
            })
        })
        .collect();
    let me = player(tools, plan);
    learn_centres(state, tools, std::slice::from_ref(&me));
    let solved = solve_stations(
        &armies,
        &rooms,
        &state.centers,
        ground::STACKING_START as usize,
    );
    let mut movers: Vec<(&str, usize)> = in_trouble.into_iter().collect();
    movers.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    for (name, k) in movers {
        if state.skipped(now, "feedst", name) {
            continue;
        }
        let Some(row) = army_row(roster, name) else {
            continue;
        };
        let cur = area_states(row);
        let Some((to, unfed)) = solved.get(name).filter(|(to, _)| !to.is_empty()) else {
            continue;
        };
        let (mut a, mut b) = (cur.clone(), to.clone());
        a.sort_unstable();
        b.sort_unstable();
        if a == b {
            continue;
        }
        state.skip(now, "feedst", name, STATION_WALK);
        let short = if *unfed > 0 {
            format!("; {unfed} division(s) no read state carries: railway or hub needed")
        } else {
            String::new()
        };
        let what = format!(
            "{name}'s station {cur:?} has {k} division(s) in overdrawn or shared provinces {trouble:?}: the stations solved together give it {to:?} (area defence){short}"
        );
        let to = to.clone();
        if cur.iter().all(|s| to.contains(s)) {
            return Ok(Some(order(
                state,
                tools,
                lease,
                "station",
                &what,
                "hoi4_army_area_defense",
                json!({"army": name, "states": to}),
            )?));
        }
        // a station that drops states: the game keeps one area order an army and a click on a
        // held state removes it, so the old order goes and the solved one is drawn new
        let cleared = order(
            state,
            tools,
            lease,
            "station",
            &format!("{name}'s station moves: its old orders are cleared first"),
            "hoi4_army_plan",
            json!({"army": name, "clear_orders": true}),
        )?;
        if state.last_ok == Some(false) {
            return Ok(Some(cleared));
        }
        return Ok(Some(order(
            state,
            tools,
            lease,
            "station",
            &what,
            "hoi4_army_area_defense",
            json!({"army": name, "states": to}),
        )?));
    }
    // nothing to move: the read room is spent; say which stations need more supply
    let short: Vec<String> = stationed
        .iter()
        .filter_map(|n| {
            let (_, unfed) = solved.get(n)?;
            (*unfed > 0).then(|| format!("{n} {unfed}"))
        })
        .collect();
    if !short.is_empty() {
        plan_manage_note(
            state,
            format!(
                "stations solved together: no read state carries these divisions (railway or hub needed): {}; troubled provinces {trouble:?}",
                short.join(", ")
            ),
        );
    }
    state.skip(now, "feedst", "x", DAY);
    Ok(None)
}

/// The armies with divisions whose every order is an area defence (a station: the game places
/// their divisions); pure.
pub(super) fn area_held(roster: &Value) -> HashSet<String> {
    list(roster, "armies")
        .iter()
        .filter(|r| r["division_count"].as_i64().unwrap_or(0) > 0)
        .filter(|r| {
            let rows = list(r, "plan");
            !rows.is_empty() && rows.iter().all(|o| text(&o["kind"]) == "area_defense")
        })
        .map(|r| text(&r["army"]).to_string())
        .filter(|n| !n.is_empty())
        .collect()
}

/// A digest note of the stations (plan_manage's notes, key "stations").
fn plan_manage_note(state: &mut State, line: String) {
    super::plan_manage::note(state, "stations", line);
}

/// The armies with divisions that carry no order of their own and stand in no army group whose
/// front is theirs (the monitor's `army_without_order`); pure.
pub(super) fn unordered_armies(roster: &Value) -> Vec<String> {
    list(roster, "armies")
        .iter()
        .filter(|r| r["division_count"].as_i64().unwrap_or(0) > 0)
        .map(|r| text(&r["army"]).to_string())
        .filter(|n| !n.is_empty() && !has_orders(roster, n))
        .filter(|n| {
            army_row(roster, n)
                .and_then(|r| r["army_group"].as_str())
                .is_none_or(|g| !has_orders(roster, g))
        })
        .collect()
}

/// The states an army's divisions stand in, most divisions first (the roster's `states`), else
/// its main state; pure.
fn standing_states(row: &Value) -> Vec<i64> {
    let mut by: Vec<(i64, i64)> = row["states"]
        .as_object()
        .map(|m| {
            m.iter()
                .filter_map(|(s, n)| Some((s.parse().ok()?, n.as_i64().unwrap_or(0))))
                .collect()
        })
        .unwrap_or_default();
    by.sort_by_key(|(s, n)| (std::cmp::Reverse(*n), *s));
    let out: Vec<i64> = by.into_iter().map(|(s, _)| s).collect();
    if out.is_empty() {
        row["main_state"].as_i64().into_iter().collect()
    } else {
        out
    }
}

/// NO ARMY WITHOUT AN ORDER AT A DECLARATION: in the declaration's own tick every army with
/// divisions and no order (and no group front over it) gets one first, one order per call: an army
/// without a general gets the command step's turn (no battle-plan order takes without one), an
/// army with a general holds the states its divisions stand in by an area defence (whatever owns
/// it: this is the operation's own readiness, so an echelon or a pool is no exception; its owner
/// may move it later). Each army is tried at most IDLE_HOLD_TRIES times. Returns the order sent
/// (None when nothing was sent) and the armies still without an order. p129a (28 Nov 2026): Army 1
/// (24 divisions over 12 states) and Armee West Süd (14) stood without a general and an order
/// through the declaration on Poland; their generals came 14 to 69 wall seconds after it.
pub(super) fn order_before_declaration(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<(Option<String>, Vec<String>)> {
    orders_for_declaration(state, tools, plan, lease, now, false)
}

/// At most this many armies get their order before the declaration in its own tick.
pub(super) const PREDECL_PER_TICK: usize = 4;

/// EVERY ORDER, THEN THE DECLARATION IN THE SAME TICK (builder 283c): the armies without an order
/// get theirs one after another (at most PREDECL_PER_TICK, one call each) and the declaration
/// follows in the same tick; an order sent no longer costs the declaration its tick. c15p (6 Dec
/// 2026, cut15): the tick of 09.01.01 sent Armee West Nord's area defence and ended as 'the
/// declaration waits for its armies' orders'; Poland was declared in the next tick, 09.01.12 (c13n:
/// Denmark and Norway 04.09.21 for 04.09, the Low Countries 05.11.02 for 05.10, each 19 hours
/// late the same way). Returns the orders sent and the armies still without one.
pub(super) fn orders_before_declaration(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<(Vec<String>, Vec<String>)> {
    let mut sent: Vec<String> = Vec::new();
    let mut idle: Vec<String> = Vec::new();
    for _ in 0..PREDECL_PER_TICK {
        let (one, still) = order_before_declaration(state, tools, plan, lease, now)?;
        idle = still;
        match one {
            Some(line) => sent.push(line),
            None => break,
        }
        // THE BOUND ON THE GAME'S CLOCK (J2e, 11 Dec 2026): the game runs while the orders go
        // out; PRE_HOLD counts the hours the game has run since the first pass, read live, not the
        // tick's start hour (four orders by mouse took 22 s, about 4 game days at speed 3, and
        // Denmark and Norway went out after them)
        let first = state.done.get(PREDECL_FIRST).copied().unwrap_or(now);
        if super::game_hour(state, tools).saturating_sub(first) > PRE_HOLD {
            break;
        }
    }
    idle.retain(|name| {
        let says = format!("{name} has no ");
        !sent
            .iter()
            .any(|l| l.starts_with(&says) || l.contains(&format!(": {says}")))
    });
    Ok((sent, idle))
}

/// The same orders AHEAD of a dated declaration (builder 283c): sent in the days before its date
/// (plan_run declare_first, within `plan_speed::DECLARE_LEAD`), outside the PRE_HOLD bound and
/// holding nothing, so the date's own tick only bursts and declares. p10a (5 Dec 2026, cut10): the
/// tick of 08.31.19 read 'declaring: nothing', the next came on 09.02.10 and spent its turn on
/// 'Armee West Nord has no order before the declaration'; Poland was declared on 09.02.14.
pub(super) fn order_ahead_of_declaration(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    Ok(orders_for_declaration(state, tools, plan, lease, now, true)?.0)
}

fn orders_for_declaration(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
    ahead: bool,
) -> Result<(Option<String>, Vec<String>)> {
    let roster = tools.call("hoi4_armies", &json!({"threat": false}))?;
    let idle = unordered_armies(&roster);
    // BOUNDED (builder 283b): the armies' orders hold a due declaration PRE_HOLD game hours from
    // the first such pass, then never again for this war, and a refused order holds nothing.
    // pr8b 1939.09.01-09.16: every executor tick (one each 2-3 game days) sent one area defence
    // over a state Germany does not control ('state 71 is not controlled by the player'), was
    // refused, and still ended the tick as 'the declaration waits for its armies' orders'; the
    // war on Poland was never declared.
    if !ahead {
        let first = *state.done.entry(PREDECL_FIRST.to_string()).or_insert(now);
        if now.saturating_sub(first) > PRE_HOLD {
            return Ok((None, idle));
        }
    }
    // the states the player controls (an area defence covers own states only: pr8b 'state 71 is
    // not controlled by the player'); an unreadable list leaves the states as they stand
    let mut controlled: Option<Vec<i64>> = None;
    for name in &idle {
        let tk = format!("predecl:{name}");
        let tries = state.done.get(&tk).copied().unwrap_or(0);
        if tries >= IDLE_HOLD_TRIES || state.skipped(now, "predecl", name) {
            continue;
        }
        let Some(row) = army_row(&roster, name) else {
            continue;
        };
        // AHEAD, an army an operation owns or a group carries gets only its general: its order
        // comes from its operation's prepare (c11w, 6 Dec 2026: the orders ahead gave Armee
        // Pommern an area defence on 05.08, op_lowlands cleared it again in the declaration's
        // burst, and the burst's seconds went to three such clears before op_france's execute)
        // and AT THE DATE an army of a group an operation owns is left to that group too: the
        // operation commits its line armies to the group's front and clears their own orders
        // (c11n, 6 Dec 2026: Armee Pommern of Army Group 2 got an area defence in Denmark's tick
        // and op_lowlands cleared it in the same burst, three times over, while the declaration
        // waited for 'its armies' orders'; Denmark went 04.10.17)
        let group = row["army_group"].as_str().filter(|g| !g.is_empty());
        if !row["commander"].is_null()
            && ((ahead && (state.op_owned.contains_key(name.as_str()) || group.is_some()))
                || group.is_some_and(|g| state.op_owned.contains_key(g)))
        {
            continue;
        }
        state.done.insert(tk, tries + 1);
        state.skip(now, "predecl", name, 1);
        if row["commander"].is_null() {
            // the command step's turn now (its own rests would leave the army leaderless until
            // after the war began)
            state.bad.remove(&super::skip_key("command", "armies"));
            state.bad.remove(&super::skip_key("cgen", name));
            let line = super::plan_formations::command_step(state, tools, plan, lease, now)?;
            if let Some(line) = line {
                return Ok((
                    Some(format!(
                        "{name} has no general before the declaration: {line}"
                    )),
                    idle,
                ));
            }
            continue;
        }
        let mut states = standing_states(row);
        let own = controlled.get_or_insert_with(|| {
            let me = player(tools, plan);
            tools
                .call("hoi4_states", &json!({"query": me, "owned_only": true}))
                .map(|r| {
                    list(&r, "states")
                        .iter()
                        .filter(|s| text(&s["controller"]) == me)
                        .filter_map(|s| s["state_id"].as_i64())
                        .collect()
                })
                .unwrap_or_default()
        });
        if !own.is_empty() {
            states.retain(|s| own.contains(s));
        }
        if states.is_empty() {
            state.op_notes.insert(
                format!("predecl:{name}"),
                format!("before the declaration_bounded: {name} stands in no state the player controls; no area defence"),
            );
            continue;
        }
        let was = state.op_acting;
        state.op_acting = true;
        let sent = order(
            state,
            tools,
            lease,
            "declare",
            &format!(
                "{name} has no order before the declaration: it holds {states:?} (area defence)"
            ),
            "hoi4_army_area_defense",
            json!({"army": name, "states": states}),
        );
        state.op_acting = was;
        let sent = sent?;
        // a refused order (`operation declare: ...: false ...`) holds nothing: the next army, or
        // the declaration, in the same tick
        if sent.contains(": false ") {
            // logged once with its reason: the army is not tried again before this declaration
            state
                .done
                .insert(format!("predecl:{name}"), IDLE_HOLD_TRIES);
            state.op_notes.insert(
                format!("predecl:{name}"),
                format!("before the declaration_bounded: {sent}"),
            );
            continue;
        }
        return Ok((Some(sent), idle));
    }
    Ok((None, idle))
}

/// `done` key: the hour of the first pre-declaration orders pass of the war now due (removed
/// when the declaration goes out, and when no declaration is due any more: every declaration
/// gets its own bounded hold).
pub(super) const PREDECL_FIRST: &str = "predecl0";

/// A pass of declare_first: with no declaration due now, the hold of an earlier one (sent or
/// never sent) is cleared with its armies' tries, so a later war gets its own bounded hold.
pub(super) fn predecl_settle(state: &mut State, due: bool) {
    if !due {
        state.done.remove(PREDECL_FIRST);
        state.done.retain(|k, _| !k.starts_with("predecl:"));
    }
}

/// Game hours an execute-then-declare mark (plan_run declare_first) lets a prepared operation
/// execute before its war.
pub(super) const PRE_EXECUTE: GameHour = 12;

/// The declaration is going out now: the prepared operations execute first.
/// Game hours a declaration waits after the pre-declaration burst for the attackers the roster
/// does not read executing yet (a failed execute is tried again after 3 hours).
pub(super) const PRE_HOLD: GameHour = 6;

/// Whether one of the operation's enemies is at war already (the pass is no longer before it).
fn before_war_of(op: &Value, at_war: &[String]) -> bool {
    strings(op, "enemies").iter().any(|e| at_war.contains(e))
}

/// The operations whose pre-declaration pass left an attacker not executing (within the
/// pre-execute window): the declaration waits for them (`PRE_HOLD`). The notes name them.
pub(super) fn pre_pending(state: &State, now: GameHour) -> Vec<String> {
    let mut out: Vec<String> = state
        .done
        .iter()
        .filter(|(k, t)| k.ends_with(":prepending") && now >= **t && now - **t <= PRE_EXECUTE)
        .filter_map(|(k, _)| {
            let id = k.strip_prefix("op:")?.strip_suffix(":prepending")?;
            // an attacker whose execute only the war lets the game take holds no declaration
            if waits_for_the_war(state, id, &Value::Null, None) {
                return None;
            }
            Some(
                state
                    .op_notes
                    .get(&format!("{id}:prepending"))
                    .cloned()
                    .unwrap_or_else(|| format!("operation {id}: an attacker is being executed")),
            )
        })
        .collect();
    out.sort();
    out
}

/// The done-key prefix of a target whose declaration the pre-declaration burst is for.
pub(super) const PRE_FOR: &str = "preexecfor:";

/// The pre-declaration burst is on AND it is for a declaration against one of the operation's
/// enemies: an operation of another war is not executed by it, its own `execute_on` decides
/// (builder 283c, s2aw: op_france executed in Denmark's burst). A burst with no target recorded
/// (none read) counts for every operation, as before.
fn pre_executing_op(state: &State, op: &Value, now: GameHour) -> bool {
    if !pre_executing(state, now) {
        return false;
    }
    let mut any = false;
    for (k, t) in &state.done {
        let Some(tag) = k.strip_prefix(PRE_FOR) else {
            continue;
        };
        any = true;
        if now >= *t && now - *t <= PRE_EXECUTE && strings(op, "enemies").iter().any(|e| e == tag) {
            return true;
        }
    }
    !any
}

pub(super) fn pre_executing(state: &State, now: GameHour) -> bool {
    state
        .done
        .get("preexec")
        .is_some_and(|at| now >= *at && now - *at <= PRE_EXECUTE)
}

/// An operation is under way: prepared (its armies own their lines, in peace too) and not
/// finished. The air goes over its regions from the prepare on, so the wings already fly there
/// when the war starts.
pub(super) fn active(state: &State) -> bool {
    state.done.keys().any(|k| {
        k.starts_with("op:")
            && k.ends_with(":prep")
            && !state
                .done
                .contains_key(&format!("{}:end", &k[..k.len() - 5]))
    })
}

/// Whether the war on `target` may start: every running operation against it has prepared
/// (read back), and one runs; true when the plan has no operation against it.
pub(super) fn prepared_against(state: &State, plan: &Value, target: &str) -> bool {
    let ops: Vec<String> = list(plan, "operations")
        .iter()
        .enumerate()
        .filter(|(_, op)| strings(op, "enemies").iter().any(|e| e == target))
        .map(|(i, op)| op_id(op, i))
        .collect();
    ops.is_empty()
        || ops
            .iter()
            .any(|id| started(state, id) && state.done.contains_key(&key(id, "ready")))
            && unready(state, plan, target).is_none()
}

/// An operation executes (its war was declared and it has not finished).
/// When the earliest operation still executing began executing.
pub(super) fn executing_since(state: &State) -> Option<GameHour> {
    state
        .done
        .iter()
        .filter(|(k, _)| {
            k.starts_with("op:")
                && k.ends_with(":exec")
                && !state
                    .done
                    .contains_key(&format!("{}:end", &k[..k.len() - 5]))
        })
        .map(|(_, at)| *at)
        .min()
}

pub(super) fn executing_any(state: &State) -> bool {
    state.done.keys().any(|k| {
        k.starts_with("op:")
            && k.ends_with(":exec")
            && !state
                .done
                .contains_key(&format!("{}:end", &k[..k.len() - 5]))
    })
}

/// A running operation against `target` whose prepare has not finished (some front, hold or
/// assembly does not read back yet): its id. The declaration waits for it (o2b, 18 Nov 2026: the
/// war was declared while the West hold's front was still refused, and France took four states).
pub(super) fn unready(state: &State, plan: &Value, target: &str) -> Option<String> {
    list(plan, "operations")
        .iter()
        .enumerate()
        .map(|(i, op)| (op_id(op, i), op))
        .find(|(id, op)| {
            started(state, id)
                && !state.done.contains_key(&key(id, "ready"))
                // an operation already executing against another enemy of the same war holds
                // no declaration: the war is one opening blow, declared together (w47r1, 23
                // Nov 2026: Luxembourg's declaration waited 10 days on Panzergruppe Ost's new
                // front while Holland and Belgium were at war; the wing holds until the blow
                // is ready anyway)
                && !state.done.contains_key(&key(id, "exec"))
                && strings(op, "enemies").iter().any(|e| e == target)
                && !attack_refused(state, op)
                && !waits_for_the_war(state, id, op, Some(target))
                && stalled(state, id).is_none()
        })
        .map(|(id, _)| id)
}

/// THE DECLARATION WAITS ONLY ON WHAT PEACE CAN CHANGE (R-q16, R-q18): the operation holds no
/// declaration against `target` (None: any of its enemies) when its last step was one only the
/// war lets the game take (`warstep`, set by `order` from `war_only_step`), or it stands
/// prepared waiting for its execute_on and that trigger is the war on the target (`awaitwar`;
/// R-q15, J2l: op_weser_den held DEN and NOR from 04.09 to 04.21.11). Every hold of a
/// declaration behind an operation asks this: `unready` (the declaration step's opening hold,
/// plan_affairs) and `pre_pending` (the pre-declaration burst's wait for attackers, plan_run).
pub(super) fn waits_for_the_war(state: &State, id: &str, op: &Value, target: Option<&str>) -> bool {
    state.done.contains_key(&key(id, "warstep"))
        || (state.done.contains_key(&key(id, "awaitwar"))
            && target.is_some_and(|t| {
                op["execute_on"]
                    .to_string()
                    .contains(&format!("\"at_war_with:{t}\""))
            }))
}

/// The operation's attack order (hoi4_army_offensive) stands refused for one of its formations'
/// armies (an order that took clears the mark; a refusal older than ATTACK_REFUSED_FOR is
/// forgotten): waiting cannot make the operation ready, so it holds no declaration. J2f (11 Dec 2026): Armee Dänemark and Army 3 were refused army_has_no_front
/// ('stands on no border with a hostile state': only the war gives them one) on 04.01 and 04.03,
/// and op_weser_den would have held Denmark's declaration the default 10 days (to 04.19).
pub(super) fn attack_refused(state: &State, op: &Value) -> bool {
    list(op, "formations").iter().any(|f| {
        state
            .oblige
            .op_refused
            .get(&(
                text(&f["army"]).to_string(),
                "hoi4_army_offensive".to_string(),
            ))
            .is_some_and(|(_, _, at)| state.last_hour.saturating_sub(*at) <= ATTACK_REFUSED_FOR)
    })
}

/// Game hours a refused attack order keeps its operation from holding a declaration (the
/// default declaration wait, plan_affairs OP_DECLARE_WAIT).
const ATTACK_REFUSED_FOR: GameHour = 10 * DAY;

/// What holds an operation's prepare, from its notes: an army short against a small enemy of
/// its opening (with the army and the numbers), the planning gate, its own wait. Sorted.
pub(super) fn short_notes(state: &State, id: &str) -> Vec<String> {
    let opening = format!("{id}:opening:");
    let planning = format!("{id}:planning");
    let supply = format!("{id}:supply_work");
    let mut out: Vec<String> = state
        .op_notes
        .iter()
        .filter(|(k, v)| {
            (k.starts_with(&opening) && (v.contains("SHORT") || v.contains("refused")))
                || **k == planning
                || (**k == supply && v.contains("NOT QUEUED"))
                || (k.as_str() == id && v.contains(" waits "))
        })
        .map(|(_, v)| v.clone())
        .collect();
    out.sort_unstable();
    out
}

/// An operation is prepared (read back as ready, or primed: its attack reads back and only a
/// march is under way) and waits for its war: not executed, not ended.
pub(super) fn awaiting_war(state: &State) -> bool {
    state.done.keys().any(|k| {
        let base = k
            .strip_suffix(":ready")
            .or_else(|| k.strip_suffix(":primed"));
        k.starts_with("op:")
            && base.is_some_and(|base| {
                !state.done.contains_key(&format!("{base}:exec"))
                    && !state.done.contains_key(&format!("{base}:end"))
            })
    })
}

/// An operation against `target` is prepared and waits for its war.
pub(super) fn awaiting_war_on(state: &State, plan: &Value, target: &str) -> bool {
    list(plan, "operations").iter().enumerate().any(|(i, op)| {
        let id = op_id(op, i);
        let prepared = (state.done.contains_key(&key(&id, "ready"))
            || state.done.contains_key(&key(&id, "primed")))
            && !state.done.contains_key(&key(&id, "exec"));
        // an executing operation whose later enemy is not fought yet waits for that war too
        // (w42w1, 23 Nov 2026: Belgium went out 7 days after Holland fell and Luxembourg 9 days
        // after Belgium, behind the economy lanes)
        let later = state.done.contains_key(&key(&id, "exec"))
            && !state
                .done
                .contains_key(&key(&id, &format!("fought:{target}")));
        strings(op, "enemies").iter().any(|e| e == target)
            && (prepared || later)
            && !state.done.contains_key(&key(&id, "end"))
    })
}

/// An operation against `target` has started (preparing, primed or ready) and is neither
/// executed nor ended: its war is still to come.
pub(super) fn pending_on(state: &State, plan: &Value, target: &str) -> bool {
    list(plan, "operations").iter().enumerate().any(|(i, op)| {
        let id = op_id(op, i);
        let started = ["prep", "primed", "ready"]
            .iter()
            .any(|w| state.done.contains_key(&key(&id, w)));
        started
            && strings(op, "enemies").iter().any(|e| e == target)
            && !state.done.contains_key(&key(&id, "exec"))
            && !state.done.contains_key(&key(&id, "end"))
    })
}

/// An operation started and not yet read back as ready (its prepare still has orders to give).
pub(super) fn preparing(state: &State) -> bool {
    state.done.keys().any(|k| {
        k.starts_with("op:") && k.ends_with(":prep") && {
            let base = &k[..k.len() - 5];
            !state.done.contains_key(&format!("{base}:ready"))
                && !state.done.contains_key(&format!("{base}:end"))
        }
    })
}

/// Ends the quiet timer: the next call of the step looks at once (after a declaration).
pub(super) fn wake(state: &mut State) {
    state.bad.remove(&super::skip_key("opstep", "x"));
    state.op_owned_at = None;
}

#[allow(clippy::too_many_arguments)]
fn one(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    id: &str,
    op: &Value,
    roster: &Value,
    wars: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let all_enemies = strings(op, "enemies");
    let mut at_war = war_tags(wars);
    state.done.insert(
        key(id, "replace_arrows"),
        i64::from(op["replace_arrows"] == json!(true)),
    );
    state
        .done
        .insert(key(id, "by_command"), i64::from(by_command(op)));
    state.done.insert(
        key(id, "deep_line"),
        i64::from(by_command(op) && op["deep_line"] != json!(false)),
    );
    let executed = state.done.contains_key(&key(id, "exec"));
    // THE AXIS BY TERRAIN: each `axis_by: "terrain"` formation's path is chosen once (in peace,
    // or on its first war day when the operation began at war) before its lines are drawn
    plan_axes(state, tools, plan, id, op, wars, now);
    let (mut units, group) = units(state, id, op, roster);
    // ONE OWNER: an army or group another operation holds (it started first), or one this
    // operation handed on, takes no order from this one (a free start fights with what it has)
    units.retain(|u| !owned_elsewhere(state, id, &u.name) && !released(state, id, &u.name));
    // an enemy of the operation that was fought and is no longer at war (it capitulated) hands
    // its units to the operation's next enemy at war: their fronts are clicked at that enemy's
    // contact line (the Dutch side's group goes on into Belgium over Brabant)
    for e in &all_enemies {
        if at_war.contains(e) {
            state.done.insert(key(id, &format!("fought:{e}")), now);
            // the hour the operation first met this war (the ledger's W, the opening's age)
            state
                .done
                .entry(key(id, &format!("war0:{e}")))
                .or_insert(now);
        }
    }
    // OUT: an enemy fought and no longer at war, or left with a remnant across the sea
    // (capitulated:<TAG> holds: at most a twentieth of its victory points). It counts as out of
    // this operation for good: its units go on to the next enemy and no line aims at it (w42g2,
    // 23 Nov 2026: the Netherlands kept Suriname and Curacao, stayed "at war", the group and both
    // Panzergruppen kept Holland as their enemy and attacked Dutch Brabant 35, already ours, for
    // 15 days after Belgium was declared)
    let mut out: Vec<String> = Vec::new();
    for e in &all_enemies {
        if enemy_out(state, tools, id, wars, &at_war, e, now) {
            out.push(e.clone());
        }
    }
    let enemies: Vec<String> = all_enemies
        .iter()
        .filter(|e| !out.contains(e))
        .cloned()
        .collect();
    at_war.retain(|t| !out.contains(t));
    for e in enemies.iter().filter(|e| at_war.contains(e)) {
        if let Some(line) = opening_day(state, id, &units, roster, wars, e, now) {
            eprintln!("[ops] {line} ({id})");
        }
    }
    // the next enemy: the first one at war, else the first one not yet fought (its war is
    // declared next: the units' fronts and arrows are drawn against it before the declaration)
    let next = enemies
        .iter()
        .find(|e| at_war.contains(e))
        .or_else(|| enemies.first())
        .cloned();
    // BEATEN, NOT OUT: an enemy left with a remnant of its victory points that still has
    // divisions on our border keeps the line armies facing it (w43c1: Holland retook 20 points
    // when every unit left), but the armour goes on to the next enemy at once (w47c1, 23 Nov
    // 2026: Holland held 89 of 91 points on day 37 with a few divisions in Zeeland, and the whole
    // operation, both Panzergruppen with it, faced that remnant for 18 days while Belgium stood
    // untouched). Read once a game day per enemy.
    let mut beaten: Vec<String> = Vec::new();
    for e in &enemies {
        if !at_war.contains(e) || !state.done.contains_key(&key(id, &format!("fought:{e}"))) {
            continue;
        }
        let bk = key(id, &format!("beaten:{e}"));
        if state.done.contains_key(&bk) {
            beaten.push(e.clone());
            continue;
        }
        if state.skipped(now, "opbeaten", e) {
            continue;
        }
        state.skip(now, "opbeaten", e, DAY);
        if let Ok(read) = tools.call("hoi4_states", &json!({"query": e})) {
            if crate::plan_predicate::remnant(list(&read, "states"), e) {
                state.done.insert(bk, now);
                beaten.push(e.clone());
            }
        }
    }
    // SPENT: an enemy that lost land and stands too weak for what faces it gives the line and its
    // units to the next enemy within the day (its fronts stay on the remnant's border)
    let spent = spent_enemies(state, id, op, &units, roster, wars, &enemies, &at_war, now);
    let next = if spent.is_empty() {
        next
    } else {
        enemies
            .iter()
            .find(|e| at_war.contains(e) && !spent.contains(e))
            .or_else(|| enemies.iter().find(|e| !spent.contains(e)))
            .cloned()
    };
    let after_beaten = enemies
        .iter()
        .find(|e| !beaten.contains(e) && !spent.contains(e) && at_war.contains(e))
        .or_else(|| {
            enemies
                .iter()
                .find(|e| !beaten.contains(e) && !spent.contains(e))
        })
        .cloned();
    if let Some(next) = after_beaten {
        for u in units.iter_mut() {
            if beaten.contains(&u.enemy)
                && (u.role == Role::Strike || u.spear || u.role == Role::Mobile)
            {
                u.enemy = next.clone();
            }
        }
    }
    // the force of an enemy that is out goes on to the next operation when that one's war is on
    // and its border can be reached (FORCE BY NEED: France is fought while Belgium still is)
    release_to_next(
        state, plan, id, op, &mut units, roster, wars, &out, &at_war, now,
    );
    // the line's states an out or spent enemy still holds need no more attack
    let gone: Vec<String> = out.iter().chain(spent.iter()).cloned().collect();
    if let Some(next) = next {
        hand_over_out(&mut units, &gone, &beaten, &at_war, &next);
    }
    // the next lines are chosen among the enemies still standing (a spent one is never all of them)
    let enemies: Vec<String> = enemies
        .iter()
        .filter(|e| !spent.contains(e))
        .cloned()
        .collect();
    widen_wings(&mut units, &enemies, wars);
    // AN ENEMY OUT STOPS THE MOVES AT ONCE (builder 283c): with every enemy out of the war the
    // operation only finishes (its orders cleared, its echelons back, its `redeploy` rows); no
    // strike, reserve, stacking or front step of the finished war moves an army any more (s1pol,
    // 5 Dec 2026: after Poland's capitulation on 10.08 the armies of op_poland were still moved
    // while the next operation's assembly and the layout took them west)
    // WAR-LANE REVIEW H1 (coordinator 9, 10 Dec): an operation aborted (by rule or by its plan
    // key) before it executed finishes too (orders cleared, echelons back, its end set): it
    // owned nothing from the abort on, yet stayed started for ever and went on preparing
    let aborted = state.done.contains_key(&key(id, "aborted"));
    if (executed && enemies.is_empty()) || (aborted && !executed) {
        return advance(
            state, tools, plan, id, op, &units, roster, wars, &enemies, &at_war, &gone, lease, now,
        );
    }
    if executed {
        // every tag is read once per server life (learn_centres keeps the tags it read): the air
        // plan's own-state centres in peace must not stop the enemies' from being read here
        if enemies.iter().any(|t| !state.centre_tags.contains(t)) {
            let mut tags = enemies.clone();
            tags.push(player(tools, plan));
            learn_centres(state, tools, &tags);
        }
        solo_watch(state, id, op, roster, &at_war, now);
        // THE GROUP COMMITS WHOLE: at war too, a line army with an order of its own is cleared
        // once, so the group's front carries it
        if let Some(line) = commit_lines(
            state,
            tools,
            id,
            &units,
            group.as_deref(),
            roster,
            lease,
            now,
        )? {
            return Ok(Some(line));
        }
        // SPEARHEAD POCKETS: two spearheads that can meet behind enemy divisions are painted to
        // the pocket's neck, and the arms of a closed ring hold it
        spear_pockets(
            state, tools, plan, op, &mut units, roster, &enemies, &at_war, now,
        )?;
        // the strike formations first: their orders are quick whole-army moves, and behind the
        // line work they got no turn while a line order kept failing (qb1, 19 Nov 2026: the
        // column stood in Lodz from day 28 to day 56 while the burst ended on resting redraws)
        if let Some(line) = strikes(
            state, tools, plan, op, &units, roster, &enemies, &at_war, lease, now,
        )? {
            return Ok(Some(line));
        }
        // the force a finished operation handed on gets its line on the capitulation path
        joined_line(state, tools, plan, id, op, roster, &at_war, now);
        // THE DECISIVE OBJECTIVE: the states that end each enemy's war; every attack aims there
        decisive_line(
            state, tools, plan, id, op, &units, roster, wars, &at_war, now,
        );
        if let Some(line) = reserves(
            state,
            tools,
            id,
            op,
            group.as_deref(),
            roster,
            wars,
            lease,
            now,
        )? {
            return Ok(Some(line));
        }
        // THE OPENING: each small enemy's deadline and force (the echelons go to the one behind)
        if let Some(line) = opening(
            state, tools, id, op, &units, roster, wars, &at_war, lease, now,
        )? {
            return Ok(Some(line));
        }
        if let Some(line) = stacking(state, tools, plan, id, op, &units, roster, wars, lease, now)?
        {
            return Ok(Some(line));
        }
        if let Some(line) = wrong_piece(state, tools, id, &units, roster, wars, lease, now)? {
            return Ok(Some(line));
        }
        if let Some(line) = border_fronts(state, tools, id, op, &units, roster, wars, lease, now)? {
            return Ok(Some(line));
        }
        if let Some(line) = advance(
            state, tools, plan, id, op, &units, roster, wars, &enemies, &at_war, &gone, lease, now,
        )? {
            return Ok(Some(line));
        }
        // THE EXECUTION MODE BY VALUE, once the war's own orders stand
        if let Some(line) = war_modes(state, tools, id, op, &units, roster, &at_war, lease, now)? {
            return Ok(Some(line));
        }
        // REFINEMENTS LAST (the stuck point, the shed): direct orders that take divisions out of
        // the battle plan's own distribution come after every order that starts or steers the
        // attack, and never while the opening's own orders are still to stand (w101c, 28 Nov
        // 2026: three sheds by the mouse went first in the declaration's burst, 31 s, before
        // Luxembourg's army executed, before the rush modes and the air; the next war turn came
        // at W+3 and Holland, out at W+3.1 in w101b, held every state on W+15)
        if opening_orders_first(state, id, op, &units, roster, &at_war, now) {
            return Ok(None);
        }
        // ROTATION: a worn attacker swaps its worn divisions for fresh ones of an idle army
        if let Some(line) = rotate(state, tools, plan, id, op, &units, roster, wars, lease, now)? {
            return Ok(Some(line));
        }
        return stuck_push_step(state, tools, id, op, &units, roster, wars, lease, now);
    }
    // BORDER FRONTS: marked before the prepare's own reconcile, so the unit's line offensive goes
    // under its own front and each border front gets its own
    if let Some(line) = border_fronts(state, tools, id, op, &units, roster, wars, lease, now)? {
        return Ok(Some(line));
    }
    if let Some(line) = prepare(
        state,
        tools,
        plan,
        id,
        op,
        &units,
        group.as_deref(),
        roster,
        wars,
        lease,
        now,
    )? {
        return Ok(Some(line));
    }
    // THE EXECUTION MODE (`execution`: careful, balanced or rush): each attacker with its arrow
    // gets the operation's mode once, in the prepare, so the attack starts in it (t1939n, 27 Nov
    // 2026: op_lowlands named "balanced" and no order ever set it; only `war.execution` was sent)
    if let Some(line) = execution_modes(state, tools, id, op, &units, roster, lease, now)? {
        return Ok(Some(line));
    }
    // THE PRE-DECLARATION PASS EXECUTES FIRST: a railway or a restack started now would not stand
    // before the attack anyway, and its mouse work takes the pass's few seconds (p101b, 28 Nov
    // 2026: the pass sent one railway that failed after 5 s and no execute; three attackers
    // executed after the declaration, behind the events it opened)
    let pre_pass = pre_executing_op(state, op, now)
        && !strings(op, "enemies").is_empty()
        && !before_war_of(op, &at_war);
    // THE ATTACK'S HOUR EXECUTES FIRST: once execute_on holds, an attacker that can execute now
    // (not executing, its line or front drawn, no commence wait read, no execute this hour) is
    // ordered before the prepare's arrows, opening fill, supply and stacking, as in the pass
    // before a declaration; they follow once it executes. w10f (5 Dec 2026): op_france was at war
    // with FRA since 1939, so the pre-declaration pass never applied; from HOL's declaration
    // (hour 60797693) each pass ended at a prepare order ('form the second echelon ?: false
    // deferred', 'supply before the attack: railway toward province 3488 ... false deferred')
    // and Army Group 3 executed only at 60798686 (W+41).
    let execute_on = neighbour_free(op, list(plan, "operations"), &at_war, &op["execute_on"]);
    let exec_due = !op["execute_on"].is_null() && holds(state, tools, &execute_on, now);
    let front_only = |state: &State, u: &Unit| {
        at_war.contains(&u.enemy) && has_front(roster, &u.name) && drawn_out(state, id, u)
    };
    let attack_first = !pre_pass
        && exec_due
        && units.iter().any(|u| {
            attacker(u)
                && u.role != Role::Wing
                && !executing(roster, &u.name)
                && (!offensives(roster, &u.name).is_empty() || front_only(state, u))
                && !state
                    .done
                    .contains_key(&key(id, &format!("commence:{}", u.name)))
                && !state.skipped(now, "opexec", &u.name)
        });
    if attack_first {
        state.op_notes.insert(
            format!("{id}:attack_first"),
            format!(
                "operation {id}: execute_on holds: the attack executes first, the prepare's \
                 arrows, supply and stacking follow"
            ),
        );
    } else {
        state.op_notes.remove(&format!("{id}:attack_first"));
    }
    let pre_pass = pre_pass || attack_first;
    // THE ARROWS OVER OPEN GROUND: an arrow the game routed through one rough-ground choke is
    // redrawn over an open way in, or its army keeps what the choke carries
    if !pre_pass {
        if let Some(line) = choke_step(state, tools, id, op, &units, roster, wars, lease, now)? {
            return Ok(Some(line));
        }
    }
    // THE OPENING BEFORE THE WAR: the army facing a small enemy is filled from an echelon by what
    // can stand there within its deadline (its would-be allies across its other borders)
    if !pre_pass && !op["opening"]["deadline_days"].is_null() {
        if let Some(line) = opening_prewar(
            state, tools, id, op, &units, roster, wars, &at_war, lease, now,
        )? {
            return Ok(Some(line));
        }
    }
    // SUPPLY BEFORE THE ATTACK: railway to the start line where its stacks starve
    if !pre_pass {
        if let Some(line) = prepare_supply(state, tools, id, op, &units, roster, lease, now)? {
            return Ok(Some(line));
        }
    }
    // every order of the prepare reads back (none rests after a failure): a declaration
    // against its enemies may go out
    let secondary_free = due(state, id);
    let resting = state.bad.iter().any(|(k, until)| {
        *until > now && (k.starts_with("opdraw:") || (k.starts_with("opasm:") && !secondary_free))
    });
    // PLANNING KEPT (`planning_gate`): the declaration waits for the attackers' planning bonus
    // (or its plateau) unless the plan's date has forced it for `max_wait_days`
    let gate = planning_held(state, id, op, &units, roster, now);
    if let Some(note) = &gate {
        state
            .op_notes
            .insert(format!("{id}:planning"), note.clone());
    } else {
        // a gate that passed leaves no note behind (w92c, 28 Nov 2026: "planning 0.15 against 0.27"
        // stood from W-142 to the end of the war while the attackers read 0.34-0.43)
        state.op_notes.remove(&format!("{id}:planning"));
    }
    // THE GROUND (`weather_gate`, on unless false): bad ground in the attack's regions that
    // clears within the wait holds the declaration (weather_gate.rs)
    let ground = if !resting && gate.is_none() && !before_war_of(op, &at_war) {
        weather_held(state, tools, id, op, &units, now)
    } else {
        None
    };
    // THE SKY (`air.superiority: true`): the enemy's fighters out-sizing ours over the
    // operation's air regions hold its start for the plan's bound (air_gate.rs)
    let sky = if !resting && gate.is_none() && ground.is_none() {
        air_held(state, tools, plan, id, op, lease, now)
    } else {
        None
    };
    if !resting && gate.is_none() && ground.is_none() && sky.is_none() {
        state.done.entry(key(id, "ready")).or_insert(now);
    }
    // PRIMED: the attack itself reads back (no front or arrow rests) while only secondary orders
    // (a strike formation's march to its start state) are still under way: the declaration's
    // scheduling (declaration first, air held, the target's diplomacy read ahead) applies from
    // here, not only once the march is done (b38g, 19 Nov 2026: Panzergruppe Nord's march was
    // never finished, the operation never read as ready before the declaration's day, the air
    // batches took the ticks and the war came on 6 September instead of the 1st)
    let drawing = state
        .bad
        .iter()
        .any(|(k, until)| *until > now && k.starts_with("opdraw:"));
    if !drawing {
        state.done.entry(key(id, "primed")).or_insert(now);
        // the line stands: its provinces are kept within what they supply before the attack
        // (not in the pre-declaration pass: the execute goes first)
        if !pre_pass {
            if let Some(line) =
                stacking(state, tools, plan, id, op, &units, roster, wars, lease, now)?
            {
                return Ok(Some(line));
            }
        }
    }
    // EXECUTE, THEN DECLARE: in the tick its declaration goes out (plan_run declare_first) a
    // prepared operation executes first, so the attack starts on the declaration's hour (s7n,
    // 24 Nov 2026: declared on 1 September, the events the declaration opened held the execute
    // and the attack began on the 4th). Planning decays 0.01 a day while executing: the few
    // game hours before the war cost nothing.
    let pre = pre_executing_op(state, op, now) && !strings(op, "enemies").is_empty();
    // a free start executes once its war is on (its plan trigger is what did not hold)
    let free = state.done.contains_key(&key(id, "freestart"))
        && strings(op, "enemies").iter().any(|e| at_war.contains(e));
    if let Some(line) = sky.filter(|_| !state.done.contains_key(&key(id, "exec"))) {
        state.op_notes.insert(id.to_string(), line);
        return Ok(None);
    }
    if !pre && !free && !exec_due {
        state.op_notes.insert(
            id.to_string(),
            format!("operation {id}: prepared, waits for execute_on"),
        );
        state.done.insert(key(id, "awaitwar"), now);
        return Ok(None);
    }
    // EXECUTE: every attacker, never a hold. At war an attacker whose offensive never read back
    // executes its front alone (its divisions attack along the line) rather than stand.
    // a wing whose every way in is a hard crossing holds (ASSAULT GUARD)
    let mut guarded: HashSet<String> = HashSet::new();
    // the attackers this pass executes besides a wing: the operation's own attack of the same
    // hour (EXECUTE, THEN DECLARE), so a wing is not alone while they are only being executed
    // (p101a, 28 Nov 2026: Armee Nord's 23 divisions held "never alone" in the pre-declaration
    // burst because the group and both Panzergruppen were executed one order after another in
    // the same burst; the guard's day-long read kept it holding to the first war turn at W+3)
    let pass: Vec<String> = units
        .iter()
        .filter(|v| {
            attacker(v)
                && v.role != Role::Wing
                && (!offensives(roster, &v.name).is_empty() || front_only(state, v))
        })
        .map(|v| v.name.clone())
        .collect();
    for u in units.iter().filter(|u| u.role == Role::Wing) {
        if assault_guarded(state, tools, plan, id, op, u, roster, wars, &pass, now) {
            guarded.insert(u.name.clone());
        }
    }
    for u in units
        .iter()
        .filter(|u| attacker(u) && !guarded.contains(&u.name))
    {
        if executing(roster, &u.name)
            || (offensives(roster, &u.name).is_empty() && !front_only(state, u))
        {
            continue;
        }
        if state.skipped(now, "opexec", &u.name) {
            continue;
        }
        // THE PHASE COMMENCES READY: at war (not in the pass before a declaration) an attacker
        // waits for the organisation and planning the game says it can reach
        if !pre
            && at_war.contains(&u.enemy)
            && commence_wait(state, tools, plan, id, op, u, roster, now).is_some()
        {
            continue;
        }
        state.skip(now, "opexec", &u.name, 3);
        let line = order(
            state,
            tools,
            lease,
            id,
            &format!("execute {}", u.name),
            "hoi4_army_plan",
            json!({"army": u.name, "execute": true}),
        )?;
        // before the war the declaration waits until the roster reads it executing
        if pre && !before_war_of(op, &at_war) {
            state.done.insert(key(id, "prepending"), now);
        }
        return Ok(Some(line));
    }
    let attackers: Vec<&Unit> = units
        .iter()
        .filter(|u| {
            attacker(u)
                && !guarded.contains(&u.name)
                && (!offensives(roster, &u.name).is_empty() || front_only(state, u))
        })
        .collect();
    // EVERY FORMATION EXECUTES BEFORE THE DECLARATION, VERIFIED: in the pre-declaration pass the
    // attackers the roster does not read executing yet hold the declaration (plan_run
    // declare_first, at most PRE_HOLD game hours); the note names them
    if pre && !before_war_of(op, &at_war) {
        let pending: Vec<&str> = attackers
            .iter()
            .filter(|u| !executing(roster, &u.name))
            .map(|u| u.name.as_str())
            .collect();
        if pending.is_empty() {
            state.done.remove(&key(id, "prepending"));
            state.op_notes.remove(&format!("{id}:prepending"));
        } else {
            state.done.insert(key(id, "prepending"), now);
            state.op_notes.insert(
                format!("{id}:prepending"),
                format!(
                    "operation {id}: before the declaration {} not executing yet",
                    pending.join(", ")
                ),
            );
        }
    }
    if let Some(line) = strikes(
        state, tools, plan, op, &units, roster, &enemies, &at_war, lease, now,
    )? {
        return Ok(Some(line));
    }
    // an attacker still drawing at war (no offensive yet, its draws not out) is waited for: the
    // operation counts as executed only once nothing is left to execute
    let drawing = units.iter().any(|u| {
        attacker(u)
            && at_war.contains(&u.enemy)
            && army_row(roster, &u.name)
                .or_else(|| group_row(roster, &u.name))
                .is_some()
            && !executing(roster, &u.name)
            && offensives(roster, &u.name).is_empty()
            && !drawn_out(state, id, u)
            && state
                .done
                .get(&key(id, &format!("fronts:{}", u.name)))
                .copied()
                .unwrap_or(0)
                < 3 * REDRAWS
    });
    // executed before its war (EXECUTE, THEN DECLARE): counted as executing once the war is on
    if attackers.iter().all(|u| executing(roster, &u.name))
        && !attackers.is_empty()
        && !drawing
        && (!pre || !at_war.is_empty())
    {
        state.done.insert(key(id, "exec"), now);
        state.done.insert(key(id, "line"), 0);
        state.done.insert(key(id, "moved"), now);
        state.op_notes.insert(
            id.to_string(),
            format!(
                "operation {id}: executing ({})",
                attackers
                    .iter()
                    .map(|u| u.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
    }
    Ok(None)
}

/// THE EXECUTION MODE BY VALUE (`execution` absent or "auto"; the numbers in `execution_rule`,
/// see pace.rs): at war, every `execution_rule.days` (2) per executing attacker, the mode follows
/// its battles and the losses against the countries it fights: rush while each loss of ours costs
/// the enemy at least as much (`rush_ratio` 1.0), balanced when ours outrun theirs, careful under
/// `careful_ratio` (0.5) with most battles lost. The losses are read over the days since the last
/// reading once they hold `min_losses`, else over the war. A plan that names a mode keeps it. No
/// battle read, nothing judged. o96a (28 Nov 2026): balanced took 7 of Holland's 91 points in 21
/// days at 0.92 enemy losses to 1 own; rush took Holland in 6 days at 1.10 and Belgium at 4.5.
#[allow(clippy::too_many_arguments)]
fn war_modes(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    op: &Value,
    units: &[Unit],
    roster: &Value,
    at_war: &[String],
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if !pace::auto(op) {
        return Ok(None);
    }
    let rule = pace::Rule::of(op);
    let due: Vec<&Unit> = units
        .iter()
        .filter(|u| {
            attacker(u)
                && at_war.contains(&u.enemy)
                && executing(roster, &u.name)
                && !state.skipped(now, "opmodeauto", &u.name)
        })
        .collect();
    if due.is_empty() {
        return Ok(None);
    }
    let Ok(battles) = tools.call("hoi4_battles", &json!({"divisions": true})) else {
        return Ok(None);
    };
    if !battles["list"].is_array() {
        return Ok(None);
    }
    let army_of: HashMap<String, String> = tools
        .call("hoi4_supply", &json!({}))
        .map(|read| {
            list(&read, "divisions")
                .iter()
                .filter_map(|d| {
                    let id = d["id"]
                        .as_str()
                        .map(String::from)
                        .or_else(|| d["id"].as_i64().map(|n| n.to_string()))?;
                    Some((id, text(&d["army"]).to_string()))
                })
                .collect()
        })
        .unwrap_or_default();
    let table = tools
        .call("hoi4_war_stats", &json!({}))
        .ok()
        .and_then(|s| super::plan_military::losses_by_enemy(&s))
        .unwrap_or_default();
    for u in due {
        state.skip(now, "opmodeauto", &u.name, rule.days * DAY);
        let members: HashSet<String> = if u.role == Role::Group || joined_group(u) {
            list(roster, "armies")
                .iter()
                .filter(|r| r["army_group"].as_str() == Some(u.name.as_str()))
                .map(|r| text(&r["army"]).to_string())
                .collect()
        } else {
            HashSet::from([u.name.clone()])
        };
        let odds = pace::battle_odds(&battles, &members, &army_of);
        let mut tags = odds.tags.clone();
        tags.extend(at_war.iter().cloned());
        let total = pace::losses_against(&table, &tags);
        let (lo, le) = (
            key(id, &format!("modelo:{}", u.name)),
            key(id, &format!("modele:{}", u.name)),
        );
        let window = match (state.done.get(&lo), state.done.get(&le)) {
            (Some(o), Some(e)) => (
                (total.0 - *o as f64).max(0.0),
                (total.1 - *e as f64).max(0.0),
            ),
            _ => (0.0, 0.0),
        };
        state.done.insert(lo, total.0.round() as i64);
        state.done.insert(le, total.1.round() as i64);
        let (mode, why) = pace::choose(&odds, window, total, &rule);
        // AN EXHAUSTED ATTACK IS NOT RUSHED (war engineer 146): in rush the game's plan attacks
        // with divisions down to the rush share of their organisation; an attacker named
        // attacking exhausted (`ready_pace`) that may not rest attacks balanced, where the game
        // itself keeps its worn divisions out of the attack (w129a, 28 Nov 2026: France was
        // attacked in rush at organisation 26-36 of about 70)
        let (mode, why) = if mode == "rush" && worn(state, id, &u.name) {
            (
                "balanced",
                format!("{why}; attacking exhausted: balanced keeps its worn divisions out of the attack"),
            )
        } else {
            (mode, why)
        };
        // NO RUSH INTO THE FORTS: rush attacks every province of the plan, the forts the decisive
        // objective leaves alone too; while it leaves any, the attack goes balanced at most
        // (w10f, 5 Dec 2026: Army Group 3 went rush on 1940.06.29 with its front 163 on the
        // Maginot, 1 of 4 battles won, 3 lost)
        let prefix = key(id, "decisiveoff:");
        let forts_left = state.done.keys().any(|k| k.starts_with(&prefix));
        let (mode, why) = if mode == "rush" && forts_left {
            (
                "balanced",
                format!("{why}; the decisive objective leaves forts alone: rush would attack them"),
            )
        } else {
            (mode, why)
        };
        // the attack WINS when it presses on the losses' word (not only for want of losses): the
        // supply pace lets such an attacker go on (see `supply_pace`)
        let judged = window.0 + window.1 >= rule.min_losses || total.0 + total.1 >= rule.min_losses;
        let wk = key(id, &format!("modewin:{}", u.name));
        if mode == "rush" && judged {
            state.done.insert(wk, now);
        } else {
            state.done.remove(&wk);
        }
        let mk = key(id, &format!("modeauto:{}", u.name));
        state.op_notes.insert(
            format!("{id}:mode:{}", u.name),
            format!("{}: {mode} ({why})", u.name),
        );
        if state.done.get(&mk).copied() == pace::index(mode) {
            continue;
        }
        let line = order(
            state,
            tools,
            lease,
            id,
            &format!("{} attacks in the {mode} mode: {why}", u.name),
            "hoi4_army_plan",
            json!({"army": u.name, "mode": mode}),
        )?;
        if state.last_ok == Some(true) {
            if let Some(i) = pace::index(mode) {
                state.done.insert(mk, i);
            }
        }
        return Ok(Some(line));
    }
    Ok(None)
}

/// The operation's `execution` mode, once per attacker that has an arrow (`op:<id>:mode:<unit>`);
/// a refused mode is tried again after a game day, at most REDRAWS times. One order per call.
#[allow(clippy::too_many_arguments)]
fn execution_modes(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    op: &Value,
    units: &[Unit],
    roster: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let Some(mode) = op["execution"]
        .as_str()
        .filter(|m| super::plan_war::EXECUTION_MODES.contains(m))
    else {
        return Ok(None);
    };
    for u in units.iter().filter(|u| attacker(u)) {
        let mk = key(id, &format!("mode:{}", u.name));
        let tries = key(id, &format!("modetry:{}", u.name));
        let n = state.done.get(&tries).copied().unwrap_or(0);
        if state.done.contains_key(&mk)
            || n >= REDRAWS
            || offensives(roster, &u.name).is_empty()
            || state.skipped(now, "opmode", &u.name)
        {
            continue;
        }
        state.done.insert(tries, n + 1);
        let line = order(
            state,
            tools,
            lease,
            id,
            &format!("{} attacks in the {mode} mode", u.name),
            "hoi4_army_plan",
            json!({"army": u.name, "mode": mode}),
        )?;
        if state.last_ok == Some(true) {
            state.done.insert(mk, now);
        } else {
            state.skip(now, "opmode", &u.name, DAY);
        }
        return Ok(Some(line));
    }
    Ok(None)
}

/// THE GROUP COMMITS WHOLE at war: a line army of the operation's group that carries an order of
/// its own (an area defence the idle-army hold gave it, an old front) ignores the group's front;
/// it is cleared once (`clrwar:<army>`), so the group's front takes its divisions.
#[allow(clippy::too_many_arguments)]
fn commit_lines(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    units: &[Unit],
    group: Option<&str>,
    roster: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    // a joined group (THE FORCE FOLLOWS THE NEXT ENEMY) commits whole the same way once its
    // own front stands
    for u in units
        .iter()
        .filter(|u| u.role == Role::Wing && !u.members.is_empty() && has_front(roster, &u.name))
    {
        for m in &u.members {
            if !has_orders(roster, m) || !commit_due(state, id, m, now) {
                continue;
            }
            let prev = state.done.insert(key(id, &format!("clrwar:{m}")), now);
            let line = order(
                state,
                tools,
                lease,
                id,
                &format!(
                    "{m} stands in {} with an order of its own: cleared, it fights on {}'s front",
                    u.name, u.name
                ),
                "hoi4_army_plan",
                json!({"army": m, "clear_orders": true}),
            )?;
            commit_sent(state, id, m, prev, &line);
            return Ok(Some(line));
        }
    }
    let Some(g) = group.filter(|g| has_front(roster, g)) else {
        return Ok(None);
    };
    for u in units.iter().filter(|u| u.role == Role::Line) {
        let in_group =
            army_row(roster, &u.name).is_some_and(|r| r["army_group"].as_str() == Some(g));
        if !in_group || !has_orders(roster, &u.name) || !commit_due(state, id, &u.name, now) {
            continue;
        }
        let prev = state
            .done
            .insert(key(id, &format!("clrwar:{}", u.name)), now);
        let line = order(
            state,
            tools,
            lease,
            id,
            &format!(
                "{} stands in {g} with an order of its own: cleared, it fights on {g}'s front",
                u.name
            ),
            "hoi4_army_plan",
            json!({"army": u.name, "clear_orders": true}),
        )?;
        commit_sent(state, id, &u.name, prev, &line);
        return Ok(Some(line));
    }
    Ok(None)
}

/// Whether a line army that still carries an order of its own is cleared now: never cleared, or
/// its clear refused a day ago and its orders stand, while REDRAWS retries are left. w189a (4 Dec 2026): Armee West Süd's clear was marked at W+0.9, the war's turn by
/// command deferred it for want of the input, it was never sent, and its bed fronts 17 and 18
/// (24 divisions) stood unexecuted beside Army Group 2's front to W+35.
fn commit_due(state: &State, id: &str, army: &str, now: GameHour) -> bool {
    match state.done.get(&key(id, &format!("clrwar:{army}"))) {
        None => true,
        Some(t) => {
            now.saturating_sub(*t) >= DAY
                && state
                    .done
                    .get(&key(id, &format!("clrwarn:{army}")))
                    .copied()
                    .unwrap_or(0)
                    < REDRAWS
        }
    }
}

/// After a clear of `commit_lines`: a deferred one was not sent, the mark goes back to what it
/// was (it goes in the war's next input turn); one the game took is done for good (orders read
/// later are new ones another rule gave: cleared once at war, never a loop); a refused one is
/// tried again, the retries counted.
fn commit_sent(state: &mut State, id: &str, army: &str, prev: Option<GameHour>, line: &str) {
    let k = key(id, &format!("clrwar:{army}"));
    let n = key(id, &format!("clrwarn:{army}"));
    if line.contains(": false deferred") {
        match prev {
            Some(t) => state.done.insert(k, t),
            None => state.done.remove(&k),
        };
    } else if state.last_ok == Some(true) {
        state.done.insert(n, REDRAWS);
    } else if prev.is_some() {
        *state.done.entry(n).or_insert(0) += 1;
    }
}

/// A line army at war whose own read-back shows no executing order for SOLO_AFTER game hours
/// gets its own front and an offensive on its nearest objectives (it becomes a wing of the
/// operation for good). pb1 and g17k (19 Nov 2026): Armee Mitte and Armee Sued stood behind the
/// group's whole-border front with no order of their own for the whole war (24 divisions idle
/// in Silesia), and the group's one country-wide arrow took three states in 56 days.
/// Whether another line army of `row`'s army group is already driven by objectives: one at a
/// time leaves the group's front (qc3, 19 Nov 2026: Mitte and Süd both left it, Poland walked
/// into Silesia behind them and retook 30 of the 50 points it had lost).
fn group_driven(state: &State, id: &str, op: &Value, roster: &Value, row: Option<&Value>) -> bool {
    let Some(group) = row.and_then(|r| r["army_group"].as_str()) else {
        return false;
    };
    list(op, "formations").iter().any(|f| {
        let other = name_of(state, roster, text(&f["army"]));
        state.done.contains_key(&key(id, &format!("drive:{other}")))
            && army_row(roster, &other).and_then(|r| r["army_group"].as_str()) == Some(group)
    })
}

fn solo_watch(
    state: &mut State,
    id: &str,
    op: &Value,
    roster: &Value,
    at_war: &[String],
    now: GameHour,
) {
    // The war runs on few executed battle plans (the owner's rule, 19 Nov 2026: "Do not create
    // multiple front lines ... Keep front lines to a minimum"): an army that idles inside its
    // group's plan is not given a front of its own nor driven as a stack by direct moves any
    // more; the operation's `solo_armies: true` restores the old behaviour for a test.
    if op["solo_armies"] != json!(true) {
        return;
    }
    if !strings(op, "enemies").iter().any(|e| at_war.contains(e)) {
        return;
    }
    for f in list(op, "formations") {
        // a wing is driven when it stands (qc4: Armee Nord stood in East Prussia 56 war days on
        // an executing offensive that never drew); only a line army fights on a front of its own
        let wing = text(&f["role"]) == "wing";
        if !matches!(text(&f["role"]), "" | "line" | "wing") {
            continue;
        }
        let name = name_of(state, roster, text(&f["army"]));
        let solo = key(id, &format!("solo:{name}"));
        let idle = key(id, &format!("idle:{name}"));
        if name.is_empty()
            || state.done.contains_key(&solo)
            || state.done.contains_key(&key(id, &format!("drive:{name}")))
            || army_row(roster, &name).is_none()
        {
            continue;
        }
        // the army's own orders, or its group's executing front (it carries the army: qb1, the
        // group's whole-border front left no border for an army front of its own)
        let row = army_row(roster, &name);
        let own_executing = row.is_some_and(|r| {
            r["plan_executing"] == json!(true)
                || list(r, "plan")
                    .iter()
                    .any(|o| o["executing"] == json!(true))
        }) || row
            .and_then(|r| r["army_group"].as_str())
            .is_some_and(|g| executing(roster, g));
        // an army that stands in the same state for STUCK_DAYS of the war while its group's
        // front executes is moved up by objectives (pb1, qc1, qc2, 19 Nov 2026: Armee Mitte
        // stood in German Silesia 71 for 56 war days on the group's executing front)
        if let Some(main) = row.and_then(|r| r["main_state"].as_i64()) {
            let at = key(id, &format!("at:{name}"));
            let since = key(id, &format!("atsince:{name}"));
            if state.done.get(&at) != Some(&main) {
                state.done.insert(at, main);
                state.done.insert(since, now);
            } else if state
                .done
                .get(&since)
                .is_some_and(|t| now - t >= STUCK_DAYS * DAY)
                && !group_driven(state, id, op, roster, row)
            {
                state.done.insert(key(id, &format!("drive:{name}")), now);
                state.op_notes.insert(
                    format!("{id}:{name}"),
                    format!(
                        "{name}: stood in state {main} for {STUCK_DAYS} war days: driven by objectives as one stack"
                    ),
                );
                continue;
            }
        }
        if own_executing || wing {
            state.done.remove(&idle);
            continue;
        }
        let since = *state.done.entry(idle).or_insert(now);
        if now - since >= SOLO_AFTER {
            state.done.insert(solo, now);
            state.op_notes.insert(
                format!("{id}:{name}"),
                format!(
                    "{name}: no executing order of its own for {} game hours at war: its own front and offensive",
                    (now - since)
                ),
            );
        }
    }
}

/// The operation's strike formations (`drive: "strike"`) at war: the strike engine moves each as
/// one column, at most `stack` (4) divisions a province, on the victory points of its line's
/// states in order (then the nearest ones), resting by organisation. A segment front could not
/// be drawn for the mobile army (the game took the whole 26-province border every time, beds
/// o1i-o1n and airdbg4-5, 18 Nov 2026), and on the whole border its 15 divisions stood one a
/// province and took nothing in 14 days. The infantry's executed plan follows behind.
#[allow(clippy::too_many_arguments)]
fn strikes(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    op: &Value,
    units: &[Unit],
    roster: &Value,
    enemies: &[String],
    at_war: &[String],
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let strikers: Vec<&Unit> = units
        .iter()
        .filter(|u| u.role == Role::Strike && army_row(roster, &u.name).is_some())
        .collect();
    let fighting: HashSet<String> = enemies
        .iter()
        .filter(|e| at_war.contains(e))
        .cloned()
        .collect();
    if strikers.is_empty() || fighting.is_empty() {
        return Ok(None);
    }
    // the largest victory point of every enemy state
    let mut best: HashMap<i64, (i64, f64)> = HashMap::new();
    let mut tags: Vec<&String> = fighting.iter().collect();
    tags.sort();
    for tag in tags {
        let read = tools.call("hoi4_states", &json!({"query": tag}))?;
        for row in list(&read, "states") {
            let Some(sid) = row["state_id"].as_i64() else {
                continue;
            };
            for vp in list(row, "victory_points") {
                let (Some(p), v) = (
                    vp["province"].as_i64(),
                    vp["victory_points"].as_f64().unwrap_or(0.0),
                ) else {
                    continue;
                };
                if best.get(&sid).is_none_or(|b| v > b.1) {
                    best.insert(sid, (p, v));
                }
            }
        }
    }
    // The enemy's largest victory point (its capital) is every formation's LAST row: it is
    // taken late and from several sides, after the points around it (qc2-qc4, 19 Nov 2026: the
    // columns struck Warsaw, urban behind a river, from one side for weeks at 17-31%
    // organisation and casualties went to 1:1 while Krakow, Kielce and Lublin stood open).
    let capital = best
        .values()
        .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))
        .map(|b| b.0);
    let me = player(tools, plan);
    let names: Vec<String> = strikers.iter().map(|u| u.name.clone()).collect();
    let pocket = if op["pockets"] == json!(false) {
        None
    } else {
        pocket_step(state, tools, roster, &names, &fighting, &best, &me, now)?
    };
    let mut rows: Vec<Value> = Vec::new();
    let mut knobs = json!({});
    for u in &strikers {
        if let Some(pk) = &pocket {
            if pk.arms.contains(&u.name) {
                // an arm of the pocket: the neck only while it closes, nothing while it holds
                if !pk.closed {
                    rows.push(json!({"army": u.name, "province": pk.province, "path": []}));
                }
                continue;
            }
        }
        let mut last: Vec<i64> = Vec::new();
        // a line that STARTS with the capital's state strikes it first: the plan put it there on
        // purpose (Holland 7 holds Amsterdam, Rotterdam and The Hague, and the Dutch flood fires only
        // while Holland holds all of state 7: as the last row the armour went to Antwerp first and
        // Holland flooded, w42v, 23 Nov 2026)
        let first = u.line.first().copied();
        for s in &u.line {
            if let Some((p, _)) = best.get(s) {
                if Some(*p) == capital && Some(*s) != first {
                    last.push(*p);
                } else {
                    rows.push(json!({"army": u.name, "province": p, "path": []}));
                }
            }
        }
        for p in last {
            rows.push(json!({"army": u.name, "province": p, "path": []}));
        }
        if let Some(f) = list(op, "formations")
            .iter()
            .find(|f| name_of(state, roster, text(&f["army"])) == u.name)
        {
            if f["strike"].is_object() {
                knobs = f["strike"].clone();
            }
        }
    }
    // no posts on covered states: the strike engine would send divisions of the line armies
    // (which the executed plan carries) to hold own states (o2a: Mitte and Süd)
    if knobs.get("cover").is_none() {
        knobs["cover"] = json!(0);
    }
    knobs["way"] = json!(true);
    concentrate(&mut knobs);
    // a driven infantry army does not fight as one stack: it widens (at most STACK_INFANTRY a
    // province), feeds and garrisons its points (qc5, 19 Nov 2026: Armee Nord and Süd struck as
    // 17- and 20-division stacks and Germany lost 129k to Poland's 68k)
    let id = text(&op["id"]);
    for u in &strikers {
        if state
            .done
            .contains_key(&key(id, &format!("drive:{}", u.name)))
        {
            knobs["armies"][u.name.as_str()] = json!({
                "widen": true, "feed": true, "garrison": true, "stack": STACK_INFANTRY
            });
        }
    }
    let mut p = plan.clone();
    p["war"]["strike"] = knobs;
    p["vp_targets"] = json!(rows);
    // the arms of a closed ring hold it: no strike order goes to them
    let holding: Vec<String> = pocket
        .filter(|pk| pk.closed)
        .map(|pk| pk.arms)
        .unwrap_or_default();
    let reserve: Vec<String> = list(roster, "armies")
        .iter()
        .map(|a| text(&a["army"]).to_string())
        .filter(|n| !strikers.iter().any(|u| &u.name == n) || holding.contains(n))
        .collect();
    Ok(super::plan_strike::step(state, tools, &p, lease, &me, &fighting, &reserve, now)?.flatten())
}

/// Game hours between two reads of the pockets the enemy's map offers.
const POCKET_SCAN: GameHour = 2 * DAY;
/// Game days two armour formations have to meet in a pocket's neck before the pocket is given up
/// ("cut off within about three days": twice that, the march included).
const POCKET_CLOSE_DAYS: i64 = 6;
/// Game days the arms hold a closed ring while the group's plan reduces the pocket.
const POCKET_HOLD_DAYS: i64 = 10;
/// Game days a given-up neck is not tried again.
const POCKET_RETRY_DAYS: i64 = 20;

/// The armour's pocket: the two strike formations sent to meet in its neck, the neck's province
/// they march at, and whether the ring is closed (the neck held: the arms hold it).
struct PocketOrder {
    arms: Vec<String>,
    province: i64,
    closed: bool,
}

/// THE POCKET ORDER, the one place the owner wants direct orders (19 Nov 2026: "Micro generally
/// for creating encirclements"): from the state-control read (hoi4_encirclement_candidates, one
/// neck state) the best pocket two strike formations can cut off is chosen, both march at the
/// neck by whole-army moves, the ring is held (no strike order to the arms) while the group's
/// plan reduces it, and the armour goes back to its objectives when the pocket's states are
/// held or after POCKET_HOLD_DAYS. A neck not taken in POCKET_CLOSE_DAYS is given up for
/// POCKET_RETRY_DAYS. Pockets closed are counted in `op:pockets_closed`. `pockets: false` on the
/// operation switches it off.
#[allow(clippy::too_many_arguments)]
fn pocket_step(
    state: &mut State,
    tools: &dyn Tools,
    roster: &Value,
    strikers: &[String],
    fighting: &HashSet<String>,
    best: &HashMap<i64, (i64, f64)>,
    me: &str,
    now: GameHour,
) -> Result<Option<PocketOrder>> {
    pocket_step_with(
        state, tools, roster, strikers, fighting, best, me, now, true,
    )
}

/// `pocket_step`; without `need_province` (spearheads, painted to the neck STATE) a neck state
/// with no victory point is a pocket too (its province is 0).
#[allow(clippy::too_many_arguments)]
fn pocket_step_with(
    state: &mut State,
    tools: &dyn Tools,
    roster: &Value,
    strikers: &[String],
    fighting: &HashSet<String>,
    best: &HashMap<i64, (i64, f64)>,
    me: &str,
    now: GameHour,
    need_province: bool,
) -> Result<Option<PocketOrder>> {
    let arms_now = |state: &State| -> Vec<String> {
        strikers
            .iter()
            .filter(|n| state.done.contains_key(&format!("pocket:arm:{n}")))
            .cloned()
            .collect()
    };
    let end = |state: &mut State| {
        state.done.retain(|k, _| {
            !(k.starts_with("pocket:arm:")
                || k.starts_with("pocket:in:")
                || matches!(
                    k.as_str(),
                    "pocket:neck" | "pocket:prov" | "pocket:at" | "pocket:closed"
                ))
        });
    };
    if let Some(neck) = state.done.get("pocket:neck").copied() {
        let arms = arms_now(state);
        let province = state.done.get("pocket:prov").copied().unwrap_or(0);
        let at = state.done.get("pocket:at").copied().unwrap_or(now);
        let inside: Vec<i64> = state
            .done
            .keys()
            .filter_map(|k| k.strip_prefix("pocket:in:").and_then(|s| s.parse().ok()))
            .collect();
        if arms.len() < 2 {
            end(state);
            return Ok(None);
        }
        let closed_at = state.done.get("pocket:closed").copied();
        if closed_at.is_none() && !held(tools, me, &[neck]).is_empty() {
            state.done.insert("pocket:closed".into(), now);
            *state.done.entry("op:pockets_closed".into()).or_insert(0) += 1;
            state.op_notes.insert(
                "pocket".into(),
                format!(
                    "pocket closed at state {neck} by {}: {} state(s) {inside:?} cut off, the ring held",
                    arms.join(" and "),
                    inside.len()
                ),
            );
        }
        if let Some(c) = state.done.get("pocket:closed").copied() {
            let reduced = held(tools, me, &inside).len() == inside.len();
            if reduced || now - c >= POCKET_HOLD_DAYS * DAY {
                state.op_notes.insert(
                    "pocket".into(),
                    format!(
                        "pocket at state {neck}: {} after {} days; the armour goes on",
                        if reduced { "reduced" } else { "held" },
                        (now - c) / DAY
                    ),
                );
                end(state);
                return Ok(None);
            }
            return Ok(Some(PocketOrder {
                arms,
                province,
                closed: true,
            }));
        }
        if now - at >= POCKET_CLOSE_DAYS * DAY {
            state.done.insert(format!("pocket:tried:{neck}"), now);
            state.op_notes.insert(
                "pocket".into(),
                format!(
                    "pocket at state {neck}: neck not taken in {POCKET_CLOSE_DAYS} days, given up"
                ),
            );
            end(state);
            return Ok(None);
        }
        return Ok(Some(PocketOrder {
            arms,
            province,
            closed: false,
        }));
    }
    if strikers.len() < 2
        || state
            .done
            .get("pocket:scan")
            .is_some_and(|t| now >= *t && now - t < POCKET_SCAN)
    {
        return Ok(None);
    }
    state.done.insert("pocket:scan".into(), now);
    let mut tags: Vec<&String> = fighting.iter().collect();
    tags.sort();
    let Ok(read) = tools.call(
        "hoi4_encirclement_candidates",
        &json!({"enemy": tags, "max_gap": 1, "limit": 8}),
    ) else {
        return Ok(None);
    };
    let mains: HashMap<String, (f64, f64)> = strikers
        .iter()
        .filter_map(|n| {
            let s = army_row(roster, n)?["main_state"].as_i64()?;
            Some((n.clone(), state.centers.get(&(s as i32)).copied()?))
        })
        .collect();
    // what the scan saw, in the operation's notes when no pocket is taken (w96d, 28 Nov 2026: a
    // scan every few days and no pocket note in ten war days: which condition failed was unread)
    let (mut cut, mut unready, mut capital, mut necks_n, mut tried, mut far) = (0, 0, 0, 0, 0, 0);
    let seen = list(&read, "pockets").len();
    for pk in list(&read, "pockets") {
        if pk["already_cut_off"] == json!(true) {
            cut += 1;
            continue;
        }
        if pk["pincer_ready"] != json!(true) {
            unready += 1;
            continue;
        }
        if pk["capital_inside"] == json!(true) {
            capital += 1;
            continue;
        }
        let necks: Vec<i64> = list(pk, "neck_states")
            .iter()
            .filter_map(|n| n["state_id"].as_i64())
            .collect();
        let [neck] = necks.as_slice() else {
            necks_n += 1;
            continue;
        };
        let neck = *neck;
        if state
            .done
            .get(&format!("pocket:tried:{neck}"))
            .is_some_and(|t| now - t < POCKET_RETRY_DAYS * DAY)
        {
            tried += 1;
            continue;
        }
        let province = match best.get(&neck).copied() {
            Some((p, _)) => p,
            None if !need_province => 0,
            None => continue,
        };
        // the two strike formations nearest the neck (map centres of their main states)
        let Some(at) = state.centers.get(&(neck as i32)).copied() else {
            continue;
        };
        let mut near: Vec<(f64, String)> = strikers
            .iter()
            .filter_map(|n| {
                let (x, z) = mains.get(n).copied()?;
                Some(((x - at.0).hypot(z - at.1), n.clone()))
            })
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        if near.len() < 2 {
            far += 1;
            continue;
        }
        let inside: Vec<i64> = list(pk, "pocket_states")
            .iter()
            .filter_map(|n| n["state_id"].as_i64())
            .collect();
        state.done.insert("pocket:neck".into(), neck);
        state.done.insert(format!("pocket:chosen:{neck}"), now);
        state.done.insert("pocket:prov".into(), province);
        state.done.insert("pocket:at".into(), now);
        for (_, n) in near.iter().take(2) {
            state.done.insert(format!("pocket:arm:{n}"), now);
        }
        for s in &inside {
            state.done.insert(format!("pocket:in:{s}"), 1);
        }
        let arms: Vec<String> = near.iter().take(2).map(|(_, n)| n.clone()).collect();
        state.op_notes.insert(
            "pocket".into(),
            format!(
                "pocket: {} meet in state {neck} (province {province}) to cut off {inside:?}",
                arms.join(" and ")
            ),
        );
        return Ok(Some(PocketOrder {
            arms,
            province,
            closed: false,
        }));
    }
    state.op_notes.insert(
        "pocket".into(),
        format!(
            "pocket scan: {seen} candidate(s) against {}: {cut} already cut off, {unready} not pincer-ready, {capital} with the capital inside, {necks_n} with more than one neck state, {tried} tried lately, {far} without two strike formations placed; no pocket taken",
            tags.iter().map(|t| t.as_str()).collect::<Vec<_>>().join(", ")
        ),
    );
    Ok(None)
}

/// An operation's strike formation fights as ONE stack on whole-army orders: no part of it is
/// split off (no stack limit, widening, feeding, garrison or post), it never rests longer than a
/// day, and a strike that has not taken its objective in STRIKE_MAX_DAYS gives way to the next
/// objective. pb1 and g17k (19 Nov 2026): the division-list orders of the split column failed
/// about half the time ("not on screen", 30 s each) while every whole-army order read back, and
/// the column stood 70 days after its first state between rests, closures and failed splits.
fn concentrate(knobs: &mut Value) {
    for k in ["widen", "feed", "garrison", "halt"] {
        knobs[k] = json!(false);
    }
    knobs["stack"] = json!(0);
    knobs["cover"] = json!(0);
    let capped = |v: &Value, default: f64, max: f64| v.as_f64().unwrap_or(default).min(max);
    knobs["rest_days"] = json!(capped(
        &knobs["rest_days"],
        STRIKE_REST_DAYS,
        STRIKE_REST_DAYS
    ));
    knobs["max_days"] = json!(capped(&knobs["max_days"], STRIKE_MAX_DAYS, STRIKE_MAX_DAYS));
    knobs["close_days"] = json!(capped(&knobs["close_days"], 3.0, 3.0));
    knobs["worn_gate"] = json!(knobs["worn_gate"].as_f64().unwrap_or(STRIKE_WORN));
    // a column under STRIKE_SUPPLY percent supply stops where it stands and waits for the supply
    // and the infantry; it resumes once fed (qc4: Warsaw struck at 4-8% supply)
    if knobs.get("supply_gate").is_none() {
        knobs["supply_gate"] = json!(STRIKE_SUPPLY);
    }
    knobs["rest"] = json!(capped(&knobs["rest"], 0.25, 0.25));
}

/// A formation to assemble: its army's game name, the plan's name, {template: count}, the one
/// army it is taken from (a hold part of a wing), else None (every army but the wings), and the
/// states whose divisions it takes first (a hold's own states).
type Mobile = (String, String, Vec<(String, i64)>, Option<String>, Vec<i64>);

/// The assembly of a `mobile` formation: its `divisions` ({template: count}) are gathered out of
/// every other army (a wing keeps its own: it fights on a separate border) with hoi4_army_detach,
/// a source army never emptied; without the army on the map the first detach forms it and the new
/// army is renamed to the formation's name. Bed 1 (bp2): the 8 Panzer and 12 motorised divisions
/// stood one to four in every army, the hold on the French border included. A hold army with
/// `divisions` is assembled the same way, its own states' divisions first, and never out of
/// what a line formation's own `divisions` keep (it26b, 18 Nov 2026: Italy's North Guard and
/// Jubaland Guard never formed and Jubaland was lost).
#[allow(clippy::too_many_arguments)]
fn assemble(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    op: &Value,
    units: &[Unit],
    roster: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let wings: HashSet<&str> = units
        .iter()
        .filter(|u| u.role == Role::Wing)
        .map(|u| u.name.as_str())
        .collect();
    let want_of = |f: &Value| -> Option<Vec<(String, i64)>> {
        Some(
            f["divisions"]
                .as_object()?
                .iter()
                .filter_map(|(t, n)| Some((t.clone(), n.as_i64()?)))
                .collect(),
        )
    };
    // a hold army with `from` (a holding part of an attacking wing that has its own land behind
    // it: o1n, Armee Nord attacked Danzig and lost East Prussia's states 5 and 188) is assembled
    // out of that one army; a hold army without `from` out of the others, its states first
    let hold_parts: Vec<(&Value, Vec<i64>)> = list(op, "holds")
        .iter()
        .flat_map(|h| {
            let near: Vec<i64> = list(h, "states").iter().filter_map(Value::as_i64).collect();
            list(h, "armies").iter().map(move |a| (a, near.clone()))
        })
        .collect();
    let mobiles: Vec<Mobile> = list(op, "formations")
        .iter()
        .filter(|f| text(&f["role"]) == "mobile")
        .map(|f| (f, Vec::new()))
        .chain(hold_parts)
        .filter_map(|(f, near)| {
            let want = want_of(f)?;
            let hint = text(&f["army"]).to_string();
            let from = f["from"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(|s| resolve(state, s));
            Some((resolve(state, &hint), hint, want, from, near))
        })
        .filter(|(name, _, want, _, _)| !name.is_empty() && !want.is_empty())
        .collect();
    // what each line formation keeps of its own `divisions` (a hold never takes those)
    let mut kept: HashMap<(String, String), i64> = HashMap::new();
    for f in list(op, "formations")
        .iter()
        .filter(|f| !matches!(text(&f["role"]), "mobile" | "wing"))
    {
        let army = resolve(state, text(&f["army"]));
        for (t, n) in want_of(f).unwrap_or_default() {
            *kept.entry((army.clone(), t)).or_insert(0) += n;
        }
    }
    let mobile_names: HashSet<String> = mobiles.iter().map(|m| m.0.clone()).collect();
    // the attacking mobile formations (not the hold armies) and the line formations with the
    // number of divisions each names
    let strike_names: HashSet<String> = list(op, "formations")
        .iter()
        .filter(|f| text(&f["role"]) == "mobile")
        .map(|f| resolve(state, text(&f["army"])))
        .filter(|a| !a.is_empty())
        .collect();
    let lines: Vec<(String, i64)> = list(op, "formations")
        .iter()
        .filter(|f| text(&f["role"]) == "line")
        .map(|f| {
            let n: i64 = want_of(f).unwrap_or_default().iter().map(|(_, n)| *n).sum();
            (resolve(state, text(&f["army"])), n)
        })
        .filter(|(a, _)| !a.is_empty())
        .collect();
    for (name, hint, want, from, near) in &mobiles {
        // a formed army that kept the game's name: renamed once; the operation orders it under
        // the game's name (o1e: the name box read empty right after the detach; qb2, qc5,
        // 19 Nov 2026: every retry failed the same way and the 7 s tries before the war pushed
        // the declaration 10-18 days late)
        if name != hint && army_row(roster, hint).is_none() && army_row(roster, name).is_some() {
            let rk = key(id, &format!("rename:{hint}"));
            let n = state.done.get(&rk).copied().unwrap_or(0);
            if n < RENAME_TRIES && !state.skipped(now, "oprename", hint) {
                state.done.insert(rk, n + 1);
                state.skip(now, "oprename", hint, DAY);
                let line = order(
                    state,
                    tools,
                    lease,
                    id,
                    &format!("name {name} {hint}"),
                    "hoi4_army_rename",
                    json!({"army": name, "name": hint}),
                )?;
                if state.last_ok != Some(false) {
                    state.layout.insert(hint.clone(), hint.clone());
                }
                return Ok(Some(line));
            }
        }
        let done = key(id, &format!("asm:{name}"));
        let tries = key(id, &format!("asmtry:{name}"));
        // THE ARMOUR GATHERS UNTIL THE WAR: an attacking mobile formation assembled before its
        // operation executes reads its template again once `refine_days` (divisions trained or
        // freed since then join it). pr193c (4 Dec 2026): Panzergruppe Ost's assembly was done on
        // 1940.04.01 with 8 Panzer divisions; 3 more stood in Army 6 at the declaration on 05.10
        // and fought as Army 4's echelon
        if strike_names.contains(name) && !state.done.contains_key(&key(id, "exec")) {
            let days = op["refine_days"]
                .as_i64()
                .filter(|d| *d >= 0)
                .unwrap_or(REFINE_DAYS);
            if state
                .done
                .get(&done)
                .is_some_and(|t| now.saturating_sub(*t) >= days * DAY)
            {
                state.done.remove(&done);
                state.done.remove(&tries);
            }
        }
        let n = state.done.get(&tries).copied().unwrap_or(0);
        if !state.done.contains_key(&done) && n >= 1 && due(state, id) {
            state.done.insert(done, now);
            let note = if army_row(roster, name).is_none() {
                format!("{name}: assembly left at the declaration, not on the map after {n} tries")
            } else {
                format!(
                    "{name}: assembly left after {n} move(s) at the declaration; the rest fights in its own army"
                )
            };
            state.op_notes.insert(format!("{id}:{name}"), note);
            continue;
        }
        if state.done.contains_key(&done) || state.skipped(now, "opasm", name) {
            continue;
        }
        if n >= 12 {
            state.op_notes.insert(
                format!("{id}:{name}"),
                format!("{name}: assembly stopped after {n} moves"),
            );
            continue;
        }
        let Ok(read) = tools.call("hoi4_supply", &json!({"summary": false})) else {
            continue;
        };
        let divisions = list(&read, "divisions");
        let size = |army: &str| {
            divisions
                .iter()
                .filter(|d| text(&d["army"]) == army)
                .count()
        };
        // A mobile formation holds only its own templates: what else stands in it (the game's
        // start army, an absorbed trainee) goes to the line formation most short of its own
        // divisions before anything is gathered in (g17k, g17m: Panzergruppe Ost was the start
        // army with 17 infantry divisions and marched to its narrow front with them).
        if strike_names.contains(name.as_str()) && army_row(roster, name).is_some() {
            let own: Vec<&Value> = divisions
                .iter()
                .filter(|d| text(&d["army"]) == name)
                .collect();
            // the fast templates keep up with the armour: they stay (w101a, 28 Nov 2026: the
            // motorised divisions were sent out of Panzergruppe Ost into Army 2, and the
            // armour's thrust into Luxembourg had no infantry of its own speed behind it)
            let fast = fast_templates(state, tools, now);
            let mut strays: Vec<String> = own
                .iter()
                .filter(|d| !want.iter().any(|(t, _)| t == text(&d["template"])))
                .filter(|d| !fast.contains(text(&d["template"])))
                .filter_map(|d| d["id"].as_str().map(str::to_string))
                .collect();
            if strays.len() == own.len() {
                // the formation's army is never emptied: one stays until its own are in
                strays.truncate(strays.len().saturating_sub(1));
            }
            strays.truncate(18);
            let target = lines
                .iter()
                .filter(|(army, _)| army != name && army_row(roster, army).is_some())
                .max_by_key(|(army, n)| n - size(army) as i64)
                .map(|(army, _)| army.clone());
            let out_key = key(id, &format!("asmout:{name}"));
            let k = state.done.get(&out_key).copied().unwrap_or(0);
            if let Some(target) = target.filter(|_| !strays.is_empty()) {
                if let Some(by) = claimed_elsewhere(state, &[name, &target], id, now) {
                    state.op_notes.insert(
                        format!("{id}:claim:{name}"),
                        format!("assemble {name}: waits, {by} moves its divisions these days"),
                    );
                } else if k < 6 && !state.skipped(now, "opasmout", name) {
                    state.done.insert(out_key, k + 1);
                    let line = order(
                        state,
                        tools,
                        lease,
                        id,
                        &format!(
                            "assemble {name}: {} division(s) of other templates out to {target}",
                            strays.len()
                        ),
                        "hoi4_army_detach",
                        json!({"army": name, "divisions": strays, "into": target}),
                    )?;
                    if state.last_ok == Some(false) {
                        state.skip(now, "opasmout", name, DAY / 4);
                    } else {
                        claim_army(state, name, id, now);
                        claim_army(state, &target, id, now);
                    }
                    return Ok(Some(line));
                }
            }
        }
        // THE SOURCE MUST BE ON THE MAP: a `from` army that holds no division (renamed, merged or
        // never formed in this save line) gives way to a computed source: the divisions of
        // armies no other started operation owns, nearest the formation's front first
        // (s2aw, 5 Dec 2026: op_weser_den's 'Armee Garnison Ost' did not exist on 1940.03.04,
        // Armee Dänemark's assembly read done with nothing moved, and the army was 'not on the
        // map' on every [ops] line to the leg's end)
        let from_on_map: Option<&String> = from.as_ref().filter(|src| size(src) > 0);
        let fallback = from.is_some() && from_on_map.is_none();
        let free = |army: &str| {
            state
                .op_owned
                .get(army)
                .is_none_or(|o| o == id || !started(state, o))
        };
        let goal: Option<(f64, f64)> = fallback
            .then(|| {
                let f = list(op, "formations")
                    .iter()
                    .chain(
                        list(op, "holds")
                            .iter()
                            .flat_map(|h| list(h, "armies").iter()),
                    )
                    .find(|f| text(&f["army"]) == hint.as_str())?;
                let at: Vec<i64> = list(&f["front"], "own_states")
                    .iter()
                    .filter_map(Value::as_i64)
                    .chain(near.iter().copied())
                    .collect();
                at.iter()
                    .find_map(|s| state.centers.get(&(*s as i32)).copied())
            })
            .flatten();
        let far = |d: &Value| -> f64 {
            let at = d["state_id"]
                .as_i64()
                .and_then(|s| state.centers.get(&(s as i32)).copied());
            match (goal, at) {
                (Some((gx, gz)), Some((x, z))) => (gx - x).hypot(gz - z),
                _ => f64::MAX,
            }
        };
        // per template: what the army still lacks, and where it stands elsewhere
        let mut moves: Vec<(String, Vec<String>)> = Vec::new();
        // spare per (army, template) of a line formation that names its own divisions
        let mut spare: HashMap<(String, String), i64> = HashMap::new();
        for ((army, t), keep) in &kept {
            let n = divisions
                .iter()
                .filter(|d| text(&d["army"]) == army && text(&d["template"]) == t)
                .count() as i64;
            spare.insert((army.clone(), t.clone()), n - keep);
        }
        for (template, count) in want {
            let have = divisions
                .iter()
                .filter(|d| text(&d["army"]) == name && text(&d["template"]) == template)
                .count() as i64;
            let mut lack = count - have;
            let mut offered: Vec<&Value> = divisions
                .iter()
                .filter(|d| {
                    let army = text(&d["army"]);
                    text(&d["template"]) == template
                        && !army.is_empty()
                        && army != name
                        && match from_on_map {
                            Some(src) => army == src,
                            None => {
                                !wings.contains(army)
                                    && !mobile_names.contains(army)
                                    && (!fallback || free(army))
                            }
                        }
                })
                .collect();
            if fallback {
                offered.sort_by(|a, b| far(a).total_cmp(&far(b)));
            }
            // a hold's own states first (a division across the enemy cannot reach it)
            offered.sort_by_key(|d| !d["state_id"].as_i64().is_some_and(|s| near.contains(&s)));
            for d in offered {
                if lack <= 0 {
                    break;
                }
                let army = text(&d["army"]).to_string();
                // never what a line formation keeps of its own `divisions` (a mobile neither:
                // Italy's North Strike would empty the Gondar Group's Fanteria)
                if from_on_map.is_none() {
                    if let Some(left) = spare.get_mut(&(army.clone(), template.clone())) {
                        if *left <= 0 {
                            continue;
                        }
                        *left -= 1;
                    }
                }
                let Some(div) = d["id"].as_str() else {
                    continue;
                };
                match moves.iter_mut().find(|m| m.0 == army) {
                    Some(m) => m.1.push(div.to_string()),
                    None => moves.push((army, vec![div.to_string()])),
                }
                lack -= 1;
            }
        }
        if let Some(src) = from.as_ref().filter(|_| fallback) {
            state.op_notes.insert(
                format!("{id}:{name}:source"),
                format!(
                    "{name}: its source {src} is not on the map; gathers from the armies no other started operation owns, nearest its front first"
                ),
            );
        }
        // a source army keeps one division; one detach moves at most 18
        for m in moves.iter_mut() {
            let keep = size(&m.0).saturating_sub(1);
            m.1.truncate(keep.min(18));
        }
        moves.retain(|m| !m.1.is_empty());
        moves.sort_by_key(|m| std::cmp::Reverse(m.1.len()));
        let Some((source, ids)) = moves.into_iter().next() else {
            // done only when the formation's army reads back on the map with divisions; an
            // army with nothing to gather rests a day and is left at the declaration
            if size(name) > 0 {
                state.done.insert(done, now);
            } else {
                state.done.insert(tries, n + 1);
                state.skip(now, "opasm", name, DAY);
                let wanted: Vec<&str> = want.iter().map(|(t, _)| t.as_str()).collect();
                state.op_notes.insert(
                    format!("{id}:{name}:assembly"),
                    format!(
                        "{name}: not assembled, not on the map: no division of {wanted:?} to gather{}",
                        from.as_ref()
                            .map(|s| format!(" (its source {s} is not on the map)"))
                            .filter(|_| fallback)
                            .unwrap_or_default()
                    ),
                );
            }
            continue;
        };
        // ONE DESTINATION PER ARMY: an army another step (the layout, another operation) moved
        // divisions of within CLAIM_HOLD is not pulled the other way now
        if let Some(by) = claimed_elsewhere(state, &[source.as_str(), name.as_str()], id, now) {
            state.op_notes.insert(
                format!("{id}:claim:{name}"),
                format!("assemble {name}: waits, {by} moves the divisions of {source} these days"),
            );
            continue;
        }
        state.done.insert(tries, n + 1);
        let exists = army_row(roster, name).is_some();
        let before: HashSet<String> = list(roster, "armies")
            .iter()
            .map(|a| text(&a["army"]).to_string())
            .collect();
        let mut args = json!({"army": source, "divisions": ids});
        if exists {
            args["into"] = json!(name);
        }
        let mut line = order(
            state,
            tools,
            lease,
            id,
            &format!("assemble {name}: {} division(s) out of {source}", ids.len()),
            "hoi4_army_detach",
            args,
        )?;
        if state.last_ok == Some(false) {
            state.skip(now, "opasm", name, DAY / 4);
            return Ok(Some(line));
        }
        claim_army(state, &source, id, now);
        claim_army(state, name, id, now);
        if !exists {
            // the new army: the one name the roster did not have; renamed to the formation's
            let after = tools.call("hoi4_armies", &json!({"threat": false}))?;
            let new = list(&after, "armies")
                .iter()
                .map(|a| text(&a["army"]).to_string())
                .find(|a| !before.contains(a));
            if let Some(new) = new {
                // the formation is this army from now on, whatever the rename does
                state.layout.insert(hint.clone(), new.clone());
                state.skip(now, "oprename", hint, DAY / 4);
                line = format!("{line}; the formation {hint} is {new}");
            } else {
                state.skip(now, "opasm", name, DAY / 4);
            }
        }
        return Ok(Some(line));
    }
    Ok(None)
}

/// Marches a reserve army may take to its station before it takes its standing order where it
/// stands.
const RESERVE_MARCHES: i64 = 4;
/// Tries of a reserve army's standing order.
const RESERVE_ORDERS: i64 = 2;

/// The reserve rows' army hints released `to: "operation"` (they join the group at its regroup).
fn released_to_group(state: &State, id: &str, op: &Value) -> Vec<String> {
    if op["reserve_orders"] != json!(true) {
        return Vec::new();
    }
    list(op, "reserve")
        .iter()
        .filter(|r| text(&r["to"]) == "operation")
        .map(|r| text(&r["army"]).to_string())
        .filter(|a| !a.is_empty() && state.done.contains_key(&key(id, &format!("rel:{a}"))))
        .collect()
}

/// The reserve rows' armies the operation owns (`reserve_orders: true`), as game names.
fn reserve_names(state: &State, op: &Value, roster: &Value) -> Vec<String> {
    if op["reserve_orders"] != json!(true) {
        return Vec::new();
    }
    list(op, "reserve")
        .iter()
        .map(|r| name_of(state, roster, text(&r["army"])))
        .filter(|a| !a.is_empty())
        .collect()
}

/// Whether an army carries any order of its own (battle plan, fallback or area defence).
fn has_orders(roster: &Value, name: &str) -> bool {
    army_row(roster, name).is_some_and(|r| {
        !list(r, "plan").is_empty()
            || r["battle_plan_orders"].as_i64().unwrap_or(0) > 0
            || r["defensive_orders"].as_i64().unwrap_or(0) > 0
    })
}

/// RESERVES (`reserve_orders: true`): every reserve row's army gets a real standing order. Before
/// its release (`release_when`) it marches as one army to its `station` (whole-army move, at most
/// RESERVE_MARCHES tries, never while it stands in contact with an enemy), then holds there: a
/// fallback line through the row's `fallback` states, else an area defence of the station. Once
/// `release_when` holds the row is released: released `to: "operation"` it joins the group at the
/// group's next regroup; released to a hold it keeps its standing order (one front per border
/// piece: no second front is drawn for it). One order per call.
#[allow(clippy::too_many_arguments)]
fn reserves(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    op: &Value,
    group: Option<&str>,
    roster: &Value,
    wars: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if op["reserve_orders"] != json!(true) {
        return Ok(None);
    }
    for row in list(op, "reserve") {
        let hint = text(&row["army"]).to_string();
        let name = name_of(state, roster, &hint);
        let Some(army) = army_row(roster, &name) else {
            continue;
        };
        let rel = key(id, &format!("rel:{hint}"));
        if !state.done.contains_key(&rel) {
            if !row["release_when"].is_null() && holds(state, tools, &row["release_when"], now) {
                state.done.insert(rel, now);
                let to = text(&row["to"]);
                let line = format!(
                    "operation {id}: reserve {name} released ({})",
                    if to == "operation" {
                        "joins the group at its next regroup".to_string()
                    } else {
                        format!("keeps its standing order for {to}")
                    }
                );
                state.op_notes.insert(format!("{id}:{name}"), line.clone());
                if to == "operation" {
                    // its own orders would keep it out of the group's front
                    state.done.remove(&key(id, &format!("resord:{name}")));
                    if has_orders(roster, &name) {
                        return Ok(Some(order(
                            state,
                            tools,
                            lease,
                            id,
                            &format!("reserve {name} released: clear its standing order"),
                            "hoi4_army_plan",
                            json!({"army": name, "clear_orders": true}),
                        )?));
                    }
                }
                return Ok(Some(line));
            }
        } else {
            continue;
        }
        if state.skipped(now, "opres", &name) {
            continue;
        }
        let station = row["station"].as_i64();
        let total = army["division_count"].as_i64().unwrap_or(0).max(1);
        let there = station.map_or(total, |s| {
            army["states"][s.to_string()].as_i64().unwrap_or(0)
        });
        let marches_key = key(id, &format!("resmarch:{name}"));
        let marches = state.done.get(&marches_key).copied().unwrap_or(0);
        if let Some(s) = station.filter(|_| there * 2 < total) {
            // a SECOND ECHELON: a reserve the source left inside a group, on the group's front:
            // its orders are cleared first (else the group's front pulls it back onto the line)
            // and it marches back even from the border (w43l1, 23 Nov 2026: Armee Süd's march
            // to its station read back three times while its 20 divisions stayed on the Dutch
            // border, 23 divisions in one province)
            // the reserve stands in ANOTHER game group (the old one the regroup left behind)
            // whose front still holds it on the line: that old group's orders are cleared once
            // (w43o1, 23 Nov 2026: the group formed again from Mitte and Nord, Armee Süd stayed
            // on Army Group 1's old front with 11 divisions in Friesland 36)
            // never a hold's group (its army stands in it) or a group another operation owns
            let holds_in = |g: &str| {
                list(op, "holds").iter().any(|h| {
                    list(h, "armies").iter().any(|a| {
                        army_row(roster, &name_of(state, roster, text(&a["army"])))
                            .is_some_and(|r| r["army_group"].as_str() == Some(g))
                    })
                })
            };
            if let Some(old) = army["army_group"].as_str().filter(|g| {
                Some(*g) != group
                    && has_front(roster, g)
                    && !holds_in(g)
                    && !owned_elsewhere(state, id, g)
            }) {
                let gk = key(id, &format!("resgclr:{old}"));
                if let std::collections::hash_map::Entry::Vacant(e) = state.done.entry(gk) {
                    e.insert(now);
                    return Ok(Some(order(
                        state,
                        tools,
                        lease,
                        id,
                        &format!(
                            "reserve {name} stands on its old group {old}'s front: clear {old}"
                        ),
                        "hoi4_army_plan",
                        json!({"army": old, "clear_orders": true}),
                    )?));
                }
            }
            let clear_key = key(id, &format!("resclear:{name}"));
            let cleared = state.done.contains_key(&clear_key);
            let echelon = cleared || (!army["army_group"].is_null() && has_orders(roster, &name));
            if echelon && !cleared && marches < RESERVE_MARCHES {
                state.done.insert(clear_key, now);
                return Ok(Some(order(
                    state,
                    tools,
                    lease,
                    id,
                    &format!("reserve {name} stands on its group's front: clear its orders"),
                    "hoi4_army_plan",
                    json!({"army": name, "clear_orders": true}),
                )?));
            }
            if marches < RESERVE_MARCHES && (echelon || !in_contact(roster, wars, &name)) {
                state.done.insert(marches_key, marches + 1);
                state.skip(now, "opres", &name, 2 * DAY);
                return Ok(Some(order(
                    state,
                    tools,
                    lease,
                    id,
                    &format!("reserve {name} marches to its station {s}"),
                    "hoi4_army_move",
                    json!({"army": name, "state_id": s}),
                )?));
            }
            // a reserve that cannot march because it stands on a hold's border (in contact with
            // the hold's enemy) simply joins that hold's front: its own front clicked where the
            // hold's is (w42s2, 23 Nov 2026: Armee Pommern touched France in Saarland 42 and stood
            // the whole war on its old front)
            if marches < RESERVE_MARCHES && !has_orders(roster, &name) {
                let facing: Vec<String> = contact_tags(roster, wars, &name);
                let hold = list(op, "holds").iter().find(|h| {
                    strings(h, "facing").iter().any(|t| facing.contains(t))
                        && h["click_state"].is_i64()
                });
                let jk = key(id, &format!("resjoin:{name}"));
                let joins = state.done.get(&jk).copied().unwrap_or(0);
                if let Some(h) = hold.filter(|_| joins < RESERVE_ORDERS) {
                    state.done.insert(jk, joins + 1);
                    state.skip(now, "opres", &name, DAY);
                    let click = h["click_state"].as_i64().unwrap_or(0);
                    return Ok(Some(order(
                        state,
                        tools,
                        lease,
                        id,
                        &format!(
                            "reserve {name} stands on the border of hold {}: joins its front at {click}",
                            text(&h["id"])
                        ),
                        "hoi4_army_front",
                        json!({"army": name, "state_id": click}),
                    )?));
                }
            }
            if marches < RESERVE_MARCHES {
                continue;
            }
        }
        let ord_key = key(id, &format!("resord:{name}"));
        let tries = state.done.get(&ord_key).copied().unwrap_or(0);
        if has_orders(roster, &name) || tries >= RESERVE_ORDERS {
            continue;
        }
        state.done.insert(ord_key, tries + 1);
        state.skip(now, "opres", &name, DAY);
        let fallback = ints(&row["fallback"]);
        let (what, tool, args) = if !fallback.is_empty() {
            (
                format!("reserve {name} holds the fallback line {fallback:?}"),
                "hoi4_army_fallback",
                json!({"army": name, "states": fallback}),
            )
        } else if let Some(s) = station {
            (
                format!("reserve {name} holds its station {s} (area defence)"),
                "hoi4_army_area_defense",
                json!({"army": name, "states": [s]}),
            )
        } else {
            continue;
        };
        return Ok(Some(order(state, tools, lease, id, &what, tool, args)?));
    }
    Ok(None)
}

/// ASSAULT GUARD: the attack penalty at or below which a crossing is hard (a river with -0.3
/// plus rough ground, a large river, a fort line).
const ASSAULT_HARD: f64 = -0.4;
/// A wing attacks alone only with this many divisions for each enemy division standing in the
/// target's border states.
const ASSAULT_SUPERIORITY: i64 = 2;
/// The longest a guarded wing waits once an attack of its war executes beside it: then it
/// attacks with it whatever stands there (never held forever).
const JOINT_MAX_WAIT: GameHour = 21 * DAY;
/// Attack penalty counted per level of a fort in the province's history (about the defence a
/// land fort level gives).
const FORT_STEP: f64 = -0.15;

/// The attack penalty of one crossing into a province (a province graph row) over one of its
/// borders: the river the border is (share at least one half) plus the province's terrain
/// attack modifier plus its history's forts. Pure.
fn crossing_penalty(row: &Value, border: &Value) -> f64 {
    let river = if border["river_share"].as_f64().unwrap_or(0.0) >= 0.5 {
        border["river_attack_penalty"].as_f64().unwrap_or(0.0)
    } else {
        0.0
    };
    let terrain = row["attack_modifier"].as_f64().unwrap_or(0.0).min(0.0);
    let forts: i64 = list(row, "forts_in_history")
        .iter()
        .filter(|f| text(&f["building"]) == "bunker")
        .filter_map(|f| ground::fort_level(&f["level"]))
        .max()
        .unwrap_or(0);
    river + terrain + FORT_STEP * forts as f64
}

/// The ways into `targets` from `from` states in a province graph read: (target province, own
/// province, penalty, what stands there). Pure.
fn crossings(graph: &Value, targets: &[i64], from: &[i64]) -> Vec<(i64, i64, f64, String)> {
    let state_of: HashMap<i64, i64> = list(graph, "provinces")
        .iter()
        .filter_map(|p| Some((p["province"].as_i64()?, p["state_id"].as_i64()?)))
        .collect();
    let mut out = Vec::new();
    for row in list(graph, "provinces") {
        if !row["state_id"]
            .as_i64()
            .is_some_and(|s| targets.contains(&s))
        {
            continue;
        }
        let p = row["province"].as_i64().unwrap_or(0);
        for b in list(row, "borders") {
            let Some(q) = b["province"].as_i64() else {
                continue;
            };
            if !state_of.get(&q).is_some_and(|s| from.contains(s)) {
                continue;
            }
            let pen = crossing_penalty(row, b);
            let forts = list(row, "forts_in_history")
                .iter()
                .filter_map(|f| ground::fort_level(&f["level"]))
                .max()
                .unwrap_or(0);
            let what = format!(
                "{p} {} {}{}",
                text(&row["terrain"]),
                if b["river_share"].as_f64().unwrap_or(0.0) >= 0.5 {
                    format!("{} river ", text(&b["river"]))
                } else {
                    String::new()
                },
                if forts > 0 {
                    format!("fort {forts} ")
                } else {
                    String::new()
                }
            );
            out.push((p, q, pen, what.trim().to_string()));
        }
    }
    out
}

/// ASSAULT GUARD (`assault_guard`, on unless `false`): a wing (an army attacking on its own,
/// not armour) never assaults alone when every way into the enemy states it attacks crosses a
/// river, a fort or rough ground worth ASSAULT_HARD or worse (w43n1, 23 Nov 2026: Armee West
/// Süd's 7 divisions lost 19,357 men to Luxembourg's 353 over two weeks, attacking across the
/// Sauer and the Moselle into the hills). It keeps its front and planning and executes the day
/// a way in opens (the group or the armour took a neighbouring state, so a crossing without the
/// penalty exists): the small country is cut off and falls with its neighbour. Read once a game
/// day per wing (hoi4_province_graph of the target and our border states facing it); the
/// operation's note says what stands there. True: hold, do not attack.
#[allow(clippy::too_many_arguments)]
fn assault_guarded(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    id: &str,
    op: &Value,
    u: &Unit,
    roster: &Value,
    wars: &Value,
    pass: &[String],
    now: GameHour,
) -> bool {
    if u.role != Role::Wing || u.spear || op["assault_guard"] == json!(false) {
        return false;
    }
    let k = key(id, &format!("guard:{}", u.name));
    let alone_k = key(id, &format!("guardalone:{}", u.name));
    let war_of = |owner_id: &str| {
        list(plan, "operations")
            .iter()
            .enumerate()
            .find(|(i, o)| op_id(o, *i) == owner_id)
            .map(|(_, o)| text(&o["war"]).to_string())
    };
    let my_war = text(&op["war"]).to_string();
    // the joint attack: an army of an operation of the same war that executes, and the attackers
    // this operation executes in the same pass
    let mut joint: Vec<String> = state
        .op_owned
        .iter()
        .filter(|(army, owner)| {
            **army != u.name
                && (my_war.is_empty() || war_of(owner).is_some_and(|w| w == my_war))
                && executing(roster, army)
        })
        .map(|(army, _)| army.clone())
        .collect();
    for a in pass {
        if *a != u.name && !joint.contains(a) {
            joint.push(a.clone());
        }
    }
    joint.sort();
    if state.skipped(now, "opguard", &u.name) {
        // a hold read while no attack of the war ran is read again once one runs
        let alone = state.done.get(&alone_k) == Some(&1);
        if !(alone && !joint.is_empty()) {
            return state.done.get(&k) == Some(&1);
        }
    }
    state.skip(now, "opguard", &u.name, DAY);
    let me = player(tools, plan);
    let mine = held(tools, &me, &u.line);
    let targets: Vec<i64> = u
        .line
        .iter()
        .copied()
        .filter(|s| !mine.contains(s))
        .collect();
    let from: Vec<i64> = list(wars, "borders")
        .iter()
        .filter(|b| text(&b["neighbour_tag"]) == u.enemy)
        .flat_map(|b| ints(&b["own_border_states"]))
        .collect();
    if targets.is_empty() || from.is_empty() {
        state.done.insert(k, 0);
        return false;
    }
    let mut ask: Vec<i64> = targets.clone();
    ask.extend(from.iter().copied());
    ask.truncate(128);
    let Ok(graph) = tools.call("hoi4_province_graph", &json!({"states": ask})) else {
        return state.done.get(&k) == Some(&1);
    };
    let ways = crossings(&graph, &targets, &from);
    if ways.is_empty() {
        state.done.insert(k, 0);
        return false;
    }
    let best = ways
        .iter()
        .max_by(|a, b| a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal))
        .cloned()
        .unwrap();
    // what stands there: every enemy's divisions in the target's border states (the French in
    // Luxembourg), against the wing's own
    let theirs = list(wars, "borders")
        .iter()
        .find(|b| text(&b["neighbour_tag"]) == u.enemy)
        .and_then(|b| {
            b["hostile_divisions_in_border_states"]
                .as_i64()
                .or(b["neighbour_divisions_in_border_states"].as_i64())
        });
    // a group's divisions stand in its member armies: its own row has none (w189a: "Army Group 1
    // (0 divisions) ATTACKS", and with the odds on a group would always read weak)
    let ours = named_divisions(roster, &u.name);
    // THE ODDS (`assault_guard: "odds"` only): the divisions our country sees in the target's
    // border states against the wing's. Off by default: the count is what stands at the border,
    // not what defends the way in, and it held Armee West Süd (14 against 2 x 8 seen) five days
    // at the opening and Army 3 (8 against 2 x 5) twelve days while the joint attack ran (w92c,
    // 28 Nov 2026)
    let odds = op["assault_guard"].as_str() == Some("odds");
    let weak = odds && theirs.is_some_and(|t| t > 0 && ours < ASSAULT_SUPERIORITY * t);
    let hard_alone = best.2 <= ASSAULT_HARD || weak;
    // NEVER ALONE, NEVER FOREVER (w46c1: the wing assaulted alone and bled 26.2k:0.5k; w46e1/f1:
    // the guard held it all war and Luxembourg was never attacked). The wing attacks together
    // with an attack of the same war (an army of an operation of the same `war` executes: the
    // group's or the armour's attack on the neighbours): at once when the ground and the odds
    // allow, at even odds when they do not, and after JOINT_MAX_WAIT of the joint attack
    // whatever stands there (the neighbours' attack has drawn them off or never will).
    let jk = key(id, &format!("joint:{}", u.name));
    let joint_days = if joint.is_empty() {
        state.done.remove(&jk);
        None
    } else {
        Some((now - *state.done.entry(jk).or_insert(now)) / DAY)
    };
    // A SECOND DIRECTION: a border state facing the target that was not ours when the guard
    // first read (the group or the armour took a neighbour of the target): the small country is
    // cut off and the wing attacks with that attack at once (w47p1, 23 Nov 2026: at even odds
    // from its own border alone the wing lost 18.2k men to Luxembourg's 0 in 28 days).
    let mut second: Vec<i64> = Vec::new();
    for st in &from {
        let k0 = key(id, &format!("from0:{}:{st}", u.name));
        if !state.done.contains_key(&k0) {
            if state
                .done
                .contains_key(&key(id, &format!("from0:{}", u.name)))
            {
                second.push(*st);
            } else {
                state.done.insert(k0, now);
            }
        }
    }
    state
        .done
        .entry(key(id, &format!("from0:{}", u.name)))
        .or_insert(now);
    let _ = hard_alone;
    // after JOINT_MAX_WAIT of the joint attack without a second direction it attacks only at
    // the odds an assault needs (w47c1, 23 Nov 2026: at 21 days it attacked 7 against the French
    // standing in Luxembourg and lost 17.4k men to none in a week); otherwise it keeps holding
    // and its note says what it waits for (a second direction or the odds), never silently
    // NOT ALONE: an army of this operation executing an offensive into the same target states
    // (the armour leading through the same piece) makes one blow with the wing; it attacks at
    // once when the two together have the odds (owner, 23 Nov 2026: Luxembourg is always taken
    // in the opening, armour leading, never by a weak wing alone; w47r1: Armee West Süd held
    // ten days behind Panzergruppe Ost's attack on the same state)
    let beside: Vec<(String, i64)> = state
        .op_owned
        .iter()
        .filter(|(army, owner)| {
            **army != u.name
                && owner.as_str() == id
                && executing(roster, army)
                && offensives(roster, army).iter().any(|o| {
                    ints(&o["target_states"])
                        .iter()
                        .any(|t| targets.contains(t))
                })
        })
        .map(|(army, _)| {
            // an army group beside counts its member armies' divisions
            (army.clone(), named_divisions(roster, army))
        })
        .collect();
    let together = ours + beside.iter().map(|(_, n)| n).sum::<i64>();
    let one_blow =
        !beside.is_empty() && (!odds || theirs.is_none_or(|t| together >= ASSAULT_SUPERIORITY * t));
    // THE DECLARATION'S BURST: in the tick the war is declared every attacker of the war's
    // operations executes (plan_run declare_first), so the wing is not alone; it executes with
    // them, not a war turn later (p101a, 28 Nov 2026: Armee Nord, 23 divisions, held 'never
    // alone' through the burst and stood until the next war turn 70 game hours on)
    let burst_joint = joint.is_empty()
        && !weak
        && pre_executing(state, now)
        && state.op_owned.iter().any(|(army, owner)| {
            *army != u.name
                && (owner.as_str() == id
                    || (!my_war.is_empty() && war_of(owner).is_some_and(|w| w == my_war)))
        });
    // NEVER ALONE is the rule: with an attack of the same war executing the wing attacks with it
    // at once; the wait for a second direction or JOINT_MAX_WAIT applies only with the odds
    let hard = match joint_days {
        _ if one_blow || burst_joint => false,
        None => true,
        Some(days) => odds && second.is_empty() && (days < JOINT_MAX_WAIT / DAY || weak),
    };
    let mut seen: Vec<String> = ways.iter().map(|w| w.3.clone()).collect();
    seen.sort();
    seen.dedup();
    state.op_notes.insert(
        format!("{id}:guard:{}", u.name),
        format!(
            "operation {id}: {} ({ours} divisions) {} {:?}: {} way(s) in, the best {} from {} at {:+.2} ({}); {} enemy division(s) stand there; there: {}",
            u.name,
            match (joint_days, hard) {
                _ if one_blow => format!(
                    "ATTACKS in one blow with {} ({together} divisions together)",
                    beside
                        .iter()
                        .map(|(a, _)| a.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                (None, _) => "HOLDS (never alone: no attack of the same war executes)".to_string(),
                (Some(d), true) => format!(
                    "HOLDS (no second direction yet{}; the joint attack of {} runs {d} of {} days)",
                    if weak {
                        ", too weak for an assault: it waits for a second direction or the odds"
                    } else {
                        ""
                    },
                    joint.join(", "),
                    JOINT_MAX_WAIT / DAY
                ),
                (Some(_), false) if !second.is_empty() => format!(
                    "ATTACKS together with {} (a second direction from state(s) {second:?})",
                    joint.join(", ")
                ),
                (Some(_), false) => format!(
                    "ATTACKS together with {} (the joint attack has run {} days)",
                    joint.join(", "),
                    JOINT_MAX_WAIT / DAY
                ),
            },
            targets,
            ways.len(),
            best.0,
            best.1,
            best.2,
            best.3,
            theirs.map_or("?".to_string(), |n| n.to_string()),
            seen.join("; ")
        ),
    );
    state.done.insert(k, i64::from(hard));
    state
        .done
        .insert(alone_k, i64::from(hard && joint_days.is_none()));
    hard
}

/// STACKING: the most divisions one province takes before the stacking penalty bites (research
/// A1: -2% a division above 5 in a battle, 3 more allowed per extra attack direction: a front
/// province attacks in about three).
const STACK_MAX: i64 = 11;
/// Surplus divisions (over all of the operation's provinces) below which nothing is moved.
const STACK_MIN_SURPLUS: i64 = 3;
/// Supply reads in a row that must show the surplus before an echelon is made (research H3: an
/// overdrawn province for two reads).
const STACK_READS: i64 = 2;
/// A line army's organisation below this share of its echelon's: the echelon is fed forward
/// (the stacking check then takes the most worn divisions back).
const STACK_TIRED: f64 = 0.6;

/// What one supply read says about the operation's provinces (pure: see `stack_read`).
#[derive(Debug, Default)]
struct StackRead {
    /// per line army: the division ids over what their provinces carry, most worn first
    surplus: Vec<(String, Vec<String>)>,
    /// surplus divisions in all
    total: i64,
    /// divisions the line's provinces could still take
    room: i64,
    /// the most divisions in one province, its province and what it carries
    top: (i64, i64, i64),
    /// per army: mean organisation of its divisions
    org: HashMap<String, f64>,
}

/// Game hours an echelon rests before it goes forward again.
const STACK_REST: GameHour = 2 * DAY;
/// Supply share a province's divisions keep once the surplus is out (research H2: attack at 50%
/// and more; a lower share costs attack and organisation).
const STACK_FLOOR: f64 = 0.5;
/// Supply share below which a stack is overdrawn and thinned (research H2: attrition starts at
/// 35%, `SUPPLY_THRESHOLD_FOR_ARMY_ATTRITION`).
const STACK_ATTRITION: f64 = 0.35;

/// A province's carry: the divisions its supply feeds at STACK_FLOOR (its divisions times supply
/// over half the demand, rounded down), never more than `max` (the width the battle takes) and
/// at least one.
fn stack_carry(divisions: i64, supply: f64, demand: f64, max: i64) -> i64 {
    let fed = if demand > 0.0 {
        ((divisions as f64) * supply / (STACK_FLOOR * demand)).floor() as i64
    } else {
        divisions
    };
    fed.min(max).max(1)
}

/// The surplus of the operation's line armies (`line`) from a hoi4_supply read: in each province
/// where they stand, the divisions over its carry (`stack_carry`), the line armies' most worn
/// divisions there first (lowest organisation); and the room the line's other provinces have.
/// A province holds at most its cap (`caps`: province -> the divisions its battles take, see
/// `width_caps`; `max` elsewhere). With `by_width` a province of a state where the armour stands
/// is thinned by its width cap alone (never for supply: the breakthrough keeps its weight, but no
/// more divisions than its battles take). In `peace` the start line's reading: only the
/// provinces `caps` names (the front provinces) count, and every one of them is kept within its
/// carry whatever its supply share (no attrition floor: see THE START LINE IN PEACE). Pure.
///
/// ONE BUDGET IN PEACE: before the war a front province is held to its supply-fed carry even in
/// a state where the armour stands (the armour stays; the infantry beside it leave), and the
/// divisions of the operation's holds (`holds`: armies that will not attack from there) standing
/// on an overdrawn start-line province leave it first, then the line's most worn. w169b (29 Nov
/// 2026, 1940.05.09, three days before the declarations): the two Rhineland provinces facing
/// Luxembourg (9575, 11435: 18.6 supply) held 31 divisions (demand 50): the hold Armee West Nord
/// 8, the armour 6, the other operation's line 3, the group 14; only the group's were ever taken
/// out, the armour went to war from 25-36% of its need.
#[allow(clippy::too_many_arguments)]
fn stack_read_mode(
    read: &Value,
    line: &HashSet<String>,
    pick: &HashSet<String>,
    holds: &HashSet<String>,
    max: i64,
    caps: &HashMap<i64, i64>,
    by_width: bool,
    peace: bool,
) -> StackRead {
    let mut out = StackRead::default();
    let rows: HashMap<String, &Value> = list(read, "divisions")
        .iter()
        .filter_map(|d| {
            let id = d["id"]
                .as_str()
                .map(String::from)
                .or_else(|| d["id"].as_i64().map(|n| n.to_string()))?;
            Some((id, d))
        })
        .collect();
    let mut orgs: HashMap<String, (f64, f64)> = HashMap::new();
    for d in rows.values() {
        let army = text(&d["army"]);
        if line.contains(army) {
            if let Some(o) = d["organisation"].as_f64() {
                let e = orgs.entry(army.to_string()).or_default();
                e.0 += o;
                e.1 += 1.0;
            }
        }
    }
    out.org = orgs
        .into_iter()
        .map(|(a, (s, n))| (a, if n > 0.0 { s / n } else { 0.0 }))
        .collect();
    // the states where the armour (line armies that are not picked: the Panzergruppen) stands
    let armour_states: HashSet<i64> = rows
        .values()
        .filter(|d| {
            let army = text(&d["army"]);
            line.contains(army) && !pick.contains(army)
        })
        .filter_map(|d| d["state_id"].as_i64())
        .collect();
    let mut per: HashMap<String, Vec<String>> = HashMap::new();
    for p in list(read, "provinces") {
        let ids: Vec<String> = list(p, "division_ids")
            .iter()
            .filter_map(|v| {
                v.as_str()
                    .map(String::from)
                    .or_else(|| v.as_i64().map(|n| n.to_string()))
            })
            .collect();
        let n = p["divisions"].as_i64().unwrap_or(ids.len() as i64);
        let on_line = ids.iter().any(|id| {
            rows.get(id)
                .is_some_and(|d| line.contains(text(&d["army"])))
        });
        if !on_line {
            continue;
        }
        if peace
            && !p["province_id"]
                .as_i64()
                .is_some_and(|id| caps.contains_key(&id))
        {
            continue;
        }
        let pmax = p["province_id"]
            .as_i64()
            .and_then(|id| caps.get(&id).copied())
            .unwrap_or(max)
            .max(1);
        // the breakthrough sector keeps its full weight: no province of a state where the
        // armour stands is thinned (w46d1, 23 Nov 2026: the echelons took 21 divisions out of
        // the attack and Holland's line held at 11 of 91 points); by width, only what its
        // battles cannot take leaves it
        // (in peace the armour's provinces are held to their supply as well: the armour stays,
        // the infantry beside it leave)
        let armour_here = armour_states.contains(&p["state_id"].as_i64().unwrap_or(-1));
        if armour_here && !peace && !(by_width && n > pmax) {
            continue;
        }
        // the divisions that may go back: STANDING divisions (no movement or attack under way:
        // a division that heads somewhere fights its battle and is never taken out of it) of an
        // infantry line or wing army (the armour keeps its concentration)
        // (in peace a hold's divisions on the start line go too, before the line's)
        let mut ours: Vec<(&String, f64, &str)> = ids
            .iter()
            .filter_map(|id| {
                let d = rows.get(id)?;
                let army = text(&d["army"]);
                let movable = pick.contains(army) || (peace && holds.contains(army));
                (movable && d["heading_province"].is_null())
                    .then(|| (id, d["organisation"].as_f64().unwrap_or(0.0), army))
            })
            .collect();
        let carry = if armour_here && !peace {
            pmax
        } else {
            stack_carry(
                n,
                p["supply"].as_f64().unwrap_or(0.0),
                p["demand"].as_f64().unwrap_or(0.0),
                pmax,
            )
        };
        if n > out.top.0 {
            out.top = (n, p["province_id"].as_i64().unwrap_or(0), carry);
        }
        if n <= carry {
            out.room += carry - n;
            continue;
        }
        // thinned only when the stack starves (below the attrition share), and by at most half
        // its divisions at once (research H2: pull 25-50% out of an overdrawn province): w46d1
        // (23 Nov 2026) took every division over a full-supply carry out of the attacking group
        // and Holland's line stood at 11 of 91 points from day 14 to day 35
        let ratio = match (p["supply"].as_f64(), p["demand"].as_f64()) {
            (Some(sup), Some(dem)) if dem > 0.0 => sup / dem,
            _ => 1.0,
        };
        if !peace && ratio >= STACK_ATTRITION && n <= pmax {
            continue;
        }
        let over = (n - carry).min(n / 2).min(ours.len() as i64);
        ours.sort_by(|a, b| {
            let hold = |army: &str| !holds.contains(army);
            hold(a.2)
                .cmp(&hold(b.2))
                .then(a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
        });
        for (id, _, army) in ours.into_iter().take(over as usize) {
            per.entry(army.to_string()).or_default().push(id.clone());
        }
        out.total += over;
    }
    let mut surplus: Vec<(String, Vec<String>)> = per.into_iter().collect();
    surplus.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(&b.0)));
    out.surplus = surplus;
    out
}

/// The echelons the operation made: (line army, echelon army), from the layout memory.
fn echelons(state: &State, id: &str) -> Vec<(String, String)> {
    let prefix = format!("echelon:{id}:");
    let mut out: Vec<(String, String)> = state
        .layout
        .iter()
        .filter_map(|(k, v)| Some((k.strip_prefix(&prefix)?.to_string(), v.clone())))
        .filter(|(_, v)| !v.is_empty())
        .collect();
    out.sort();
    out
}

/// The echelon's station: an own border state facing one of the operation's enemies that no
/// division of ours holds (the whole border piece is used before any state is stacked twice),
/// else the nearest own state behind the line (no border with a country at war). By the map
/// centres; `stacking.station` overrides. Pure but for the centres the state learned.
fn stack_station(
    state: &State,
    op: &Value,
    wars: &Value,
    own: &[i64],
    from: Option<i64>,
) -> Option<i64> {
    if let Some(s) = op["stacking"]["station"].as_i64() {
        return Some(s);
    }
    let enemies = strings(op, "enemies");
    let fighting = war_tags(wars);
    let centre = |s: i64| state.centers.get(&(s as i32)).copied();
    let dist = |s: i64| -> f64 {
        match (from.and_then(centre), centre(s)) {
            (Some((x0, z0)), Some((x, z))) => ((x - x0).powi(2) + (z - z0).powi(2)).sqrt(),
            _ => f64::MAX,
        }
    };
    let nearest = |c: Vec<i64>| -> Option<i64> {
        c.into_iter().min_by(|a, b| {
            dist(*a)
                .partial_cmp(&dist(*b))
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.cmp(b))
        })
    };
    let empty: Vec<i64> = list(wars, "borders")
        .iter()
        .filter(|b| {
            let t = text(&b["neighbour_tag"]);
            enemies.iter().any(|e| e == t) && fighting.iter().any(|f| f == t)
        })
        .flat_map(|b| ints(&b["uncovered_own_border_states"]))
        .collect();
    if let Some(s) = nearest(empty) {
        return Some(s);
    }
    let contact = contact_states(wars);
    nearest(
        own.iter()
            .copied()
            .filter(|s| !contact.contains(s) && Some(*s) != from)
            .collect(),
    )
}

/// Whether the operation's line stands: a front of its group, a line army or a wing reads back
/// (before that its divisions are still assembling, see `stacking`).
fn line_stands(units: &[Unit], roster: &Value) -> bool {
    units
        .iter()
        .filter(|u| matches!(u.role, Role::Group | Role::Line | Role::Wing))
        .any(|u| has_front(roster, &u.name))
}

/// The own states on a border with a country any operation of the plan names as an enemy, or
/// with a country hostile to us (`hoi4_wars` borders): the start lines.
fn enemy_border_states(plan: &Value, wars: &Value) -> HashSet<i64> {
    let enemies: HashSet<String> = list(plan, "operations")
        .iter()
        .flat_map(|o| strings(o, "enemies"))
        .collect();
    list(wars, "borders")
        .iter()
        .filter(|b| b["hostile"] == json!(true) || enemies.contains(text(&b["neighbour_tag"])))
        .flat_map(|b| ints(&b["own_border_states"]))
        .collect()
}

/// A second echelon's station before the war: the own state nearest `from` (map centres) that is
/// not `from` and lies on no start line (`banned`), so the echelon waits on fed ground behind
/// the line and no other operation's start line is stacked with it. Pure.
fn rear_station(
    centres: &HashMap<i32, (f64, f64)>,
    own: &[i64],
    banned: &HashSet<i64>,
    from: Option<i64>,
) -> Option<i64> {
    let at = from.and_then(|s| centres.get(&(s as i32)).copied());
    own.iter()
        .copied()
        .filter(|s| Some(*s) != from && !banned.contains(s))
        .filter_map(|s| {
            let (x, z) = centres.get(&(s as i32)).copied()?;
            let d = at.map_or(0.0, |(x0, z0)| ((x - x0).powi(2) + (z - z0).powi(2)).sqrt());
            Some((d, s))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
        .map(|(_, s)| s)
}

/// STACKING (`stacking`, on unless `false` or `{"enabled": false}`; keys `max_per_province` 11,
/// `min_surplus` 3, `station`): no province of the operation holds more of its line, wing and
/// spearhead divisions than its supply feeds and the battle's width takes. Twice a game day the
/// supply read is compared with each province's carry (`stack_read`); a surplus seen in
/// STACK_READS reads in a row is taken out of the line army with the most of it, its most worn
/// divisions first, into one SECOND ECHELON army per line army (hoi4_army_detach, the echelon
/// is owned by the operation) with a real order of its own: an area defence of its station
/// (`stack_station`: an empty state of the enemy border first, else the nearest state behind
/// the line), which keeps it off the group's front. The echelon is FED FORWARD (merged back
/// into its line army) when the line's provinces have room for it (provinces taken, divisions
/// lost) or when its line army has worn down below STACK_TIRED of its organisation; the next
/// check then takes the most worn divisions back: a rotation. One order per call.
///
/// THE START LINE IN PEACE (`stacking.peace`, on unless `false`): once the line stands (a front
/// of the operation's group or line armies reads back) the same reads run before the war, on the
/// FRONT PROVINCES only (those touching an enemy province: the assembly stacks behind are not
/// the front's), and every front province is kept within its carry: the divisions its supply
/// feeds at STACK_FLOOR of their need and its battles' width takes (no attrition floor in peace:
/// months on a starving start line cost the attack its organisation). The surplus forms the
/// second echelon as at war, stationed by `rear_station` on a state that touches none of the
/// plan's enemies, and is never fed forward before the war (the group's front would only pull it
/// back); at war it goes forward as the line's provinces have room, by the feed forward. w163b
/// (29 Nov 2026): 22 divisions stood seven months on province 9575 at 29-34% of their need
/// (width 8) and 21 on 11435 at 19-23% (width 6); the Luxembourg attackers entered the war at
/// organisation 29 of 46, were exhausted on day 6 at 9% supply and Luxembourg held on day 14.
#[allow(clippy::too_many_arguments)]
fn stacking(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    id: &str,
    op: &Value,
    units: &[Unit],
    roster: &Value,
    wars: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let cfg = &op["stacking"];
    if *cfg == json!(false) || cfg["enabled"] == json!(false) {
        return Ok(None);
    }
    let width = by_width(op);
    let exec = state.done.contains_key(&key(id, "exec"));
    // before the attack the divisions may still be marching to their line and the assembly
    // stacks are not the front's (w46b1, 23 Nov 2026: in the paused prepare 14 of Panzergruppe
    // Nord's 15 divisions were taken out at their start province): in peace only a line that
    // stands is thinned (`line_stands`), and only on its front provinces. Without the peace
    // thinning, by width the standing line's capacity is noted once a game day, no order.
    if !exec && !(cfg["peace"] != json!(false) && line_stands(units, roster)) {
        if width && !state.skipped(now, "opwfc", id) {
            state.skip(now, "opwfc", id, DAY);
            width_forecast(state, tools, id, op, units, wars, now);
        }
        return Ok(None);
    }
    if state.skipped(now, "opstk", id) {
        return Ok(None);
    }
    state.skip(now, "opstk", id, DAY / 2);
    let max = cfg["max_per_province"]
        .as_i64()
        .filter(|m| *m >= 1)
        .unwrap_or(STACK_MAX);
    let min_surplus = cfg["min_surplus"]
        .as_i64()
        .filter(|m| *m >= 1)
        .unwrap_or(STACK_MIN_SURPLUS);
    let line: HashSet<String> = units
        .iter()
        .filter(|u| matches!(u.role, Role::Line | Role::Wing | Role::Mobile))
        .map(|u| u.name.clone())
        .chain(
            units
                .iter()
                .filter(|u| u.role == Role::Group || joined_group(u))
                .flat_map(|u| u.members.iter().cloned()),
        )
        .collect();
    if line.is_empty() {
        return Ok(None);
    }
    let pick: HashSet<String> = units
        .iter()
        .filter(|u| matches!(u.role, Role::Line | Role::Wing) && !u.spear)
        .map(|u| u.name.clone())
        .chain(
            units
                .iter()
                .filter(|u| u.role == Role::Group || joined_group(u))
                .flat_map(|u| u.members.iter().cloned()),
        )
        .collect();
    let Ok(read) = tools.call("hoi4_supply", &json!({})) else {
        return Ok(None);
    };
    if read["supply_available"] == json!(false) {
        return Ok(None);
    }
    // CONCENTRATION AND WIDTH: each front province's cap is what the battles it faces take
    // (terrain width, directions, the divisions' width), and the battles' reserves beyond what
    // the plan keeps there are surplus too, attacking or not
    // (in peace always: the caps name the front provinces, the only ones thinned before the war)
    let caps = if width || !exec {
        width_caps(state, tools, id, op, &read, &line, wars, now)
    } else {
        HashMap::new()
    };
    if !exec && caps.is_empty() {
        return Ok(None);
    }
    // the operation's hold armies (they never attack from the start line: in peace they leave
    // an overdrawn start-line province first)
    let holds: HashSet<String> = units
        .iter()
        .filter(|u| u.role == Role::Hold)
        .flat_map(|u| std::iter::once(u.name.clone()).chain(u.members.iter().cloned()))
        .filter(|a| !pick.contains(a))
        .collect();
    let mut seen = stack_read_mode(
        &read,
        &line,
        &pick,
        &holds,
        max,
        &caps,
        width || !exec,
        !exec,
    );
    if width && exec {
        battle_reserves(state, tools, id, op, &read, &pick, &mut seen);
    }
    let ech = echelons(state, id);
    // an echelon whose army is gone (merged, destroyed) is forgotten
    for (src, e) in &ech {
        if army_row(roster, e).is_none() {
            state.layout.remove(&format!("echelon:{id}:{src}"));
        }
    }
    let ech: Vec<(String, String)> = ech
        .into_iter()
        .filter(|(_, e)| army_row(roster, e).is_some())
        .collect();
    // a reserve released to the operation while its war runs cannot join the group (no regroup
    // at war): it becomes the echelon of the group's line army with the most room and is fed
    // forward like one (w46c1, 23 Nov 2026: Armee Süd, 20 divisions, released on Holland's
    // ground, stood at its station with no order for the rest of the war)
    // (at war only: in peace the regroup takes a released reserve into the group)
    let group = units.iter().find(|u| u.role == Role::Group && exec);
    let mut ech = ech;
    if let Some(g) = group {
        // and so does a surplus another operation released early to this one
        let released: Vec<String> = released_to_group(state, id, op)
            .iter()
            .map(|h| resolve(state, h))
            .chain(
                joined_armies(state, id)
                    .into_iter()
                    .filter(|a| !handed_force(state, id, a)),
            )
            .collect();
        for r in released {
            let outside = army_row(roster, &r)
                .is_some_and(|row| row["army_group"].as_str() != Some(g.name.as_str()));
            if !outside || ech.iter().any(|(_, e)| *e == r) {
                continue;
            }
            let src = g
                .members
                .iter()
                .filter(|m| !ech.iter().any(|(s, _)| s == *m))
                .min_by_key(|m| {
                    army_row(roster, m)
                        .and_then(|row| row["division_count"].as_i64())
                        .unwrap_or(99)
                })
                .cloned();
            if let Some(src) = src {
                state
                    .layout
                    .insert(format!("echelon:{id}:{src}"), r.clone());
                state
                    .done
                    .entry(key(id, &format!("echmade:{r}")))
                    .or_insert(now);
                ech.push((src, r));
            }
        }
    }
    // 1. FEED FORWARD: room on the line for a whole echelon, or its line army worn down; an
    // echelon larger than its army takes (24) goes forward in parts (hoi4_army_detach into it);
    // never before the war: the group's front would pull it straight back onto the start line
    for (src, e) in ech.iter().filter(|_| exec) {
        let Some(row) = army_row(roster, e) else {
            continue;
        };
        if army_row(roster, src).is_none() {
            continue;
        }
        let size = row["division_count"].as_i64().unwrap_or(0);
        let rested = state
            .done
            .get(&key(id, &format!("echmade:{e}")))
            .is_some_and(|t| now - *t >= STACK_REST);
        let worn = match (seen.org.get(src), seen.org.get(e)) {
            (Some(a), Some(b)) => *b > 0.0 && *a < STACK_TIRED * *b,
            _ => false,
        };
        let src_row = army_row(roster, src);
        let src_size = src_row
            .and_then(|r| r["division_count"].as_i64())
            .unwrap_or(24);
        // the army's own commander limit (the game's base plus his traits), 24 when unread
        let src_cap = src_row
            .and_then(|r| r["division_limit"].as_i64())
            .filter(|l| *l > 0)
            .unwrap_or(24);
        let army_room = (src_cap - src_size).max(0);
        // whole when it fits the line and the army, else the part both take
        let part = size
            .min(army_room)
            .min(if seen.total == 0 { seen.room } else { 0 });
        let fits = size > 0 && seen.room >= size && seen.total == 0 && army_room >= size;
        let partial = !fits && part >= STACK_MIN_SURPLUS;
        // a rested echelon goes forward whenever its army has room: a rotation, never a standing
        // mass behind the line (w46d1, 23 Nov 2026: 18 + 20 divisions stood at their stations
        // for the rest of the war while Holland's line held at 11 of 91 points)
        // by width a rested echelon goes forward only into room the line's battles have (or to
        // relieve a worn army): fed into a full line it would stand in the reserve again
        let rotate = rested && army_room > 0 && (!width || seen.room > 0 || worn);
        if !(fits || partial || rotate)
            || state.skipped(now, "opfeed", e)
            || !refine_due(state, id, op, src, now)
        {
            continue;
        }
        refined(state, id, src, now);
        state.skip(now, "opfeed", e, STACK_REST);
        state.skip(now, "opstkdet", id, DAY);
        state.done.remove(&key(id, "stkseen"));
        let why = if fits || partial {
            format!("the line has room for {} more", seen.room)
        } else if worn {
            format!(
                "{src} is worn ({:.0} against the echelon's {:.0} organisation)",
                seen.org.get(src).copied().unwrap_or(0.0),
                seen.org.get(e).copied().unwrap_or(0.0)
            )
        } else {
            format!("rested, {src} has room for {army_room}")
        };
        let whole = size <= army_room && (fits || rested);
        let (ok, res) = if whole {
            state.act(
                tools,
                lease,
                "hoi4_army_merge",
                json!({"source": e, "target": src}),
                "opfd",
            )?
        } else {
            // the freshest of the echelon go first
            let n = if partial {
                part
            } else if width && !worn {
                size.min(army_room).min(seen.room.max(1))
            } else {
                size.min(army_room)
            };
            let mut rows: Vec<(String, f64)> = list(&read, "divisions")
                .iter()
                .filter(|d| text(&d["army"]) == e.as_str())
                .filter_map(|d| {
                    Some((
                        d["id"].as_str()?.to_string(),
                        d["organisation"].as_f64().unwrap_or(0.0),
                    ))
                })
                .collect();
            rows.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            let ids: Vec<String> = rows
                .into_iter()
                .take((n.min(size - 1).max(0) as usize).min(18))
                .map(|(i, _)| i)
                .collect();
            if ids.is_empty() {
                continue;
            }
            state.act(
                tools,
                lease,
                "hoi4_army_detach",
                json!({"army": e, "divisions": ids, "into": src}),
                "opfd",
            )?
        };
        if ok && whole {
            state.layout.remove(&format!("echelon:{id}:{src}"));
        }
        if ok && (fits || partial) {
            // its line has room again: the opening may send it more
            state.done.remove(&key(id, &format!("thinned:{src}")));
        }
        let line =
            format!("operation {id}: echelon {e} fed forward into {src} ({why}): {ok} {res}");
        state
            .op_notes
            .insert(format!("{id}:stacking"), line.clone());
        return Ok(Some(line));
    }
    // 2. every echelon holds its station (a real order keeps it off the group's front)
    for (src, e) in &ech {
        if has_orders(roster, e) {
            continue;
        }
        let k = key(id, &format!("echord:{e}"));
        let tries = state.done.get(&k).copied().unwrap_or(0);
        if tries > RESERVE_ORDERS || state.skipped(now, "opech", e) {
            continue;
        }
        // AN ECHELON IS LED: the game takes no battle-plan or area order from an army without a
        // general (t1939n, 27 Nov 2026: "second echelon Army 1 holds its station 57: false
        // no_commander"): a free general first, plain generals before field marshals
        if army_row(roster, e).is_some_and(|r| r["commander"].is_null()) {
            let gk = key(id, &format!("echgen:{e}"));
            if state.done.contains_key(&gk) || state.skipped(now, "opechgen", e) {
                continue;
            }
            state.skip(now, "opechgen", e, DAY);
            let Some(general) = free_general(state, tools, plan) else {
                state.op_notes.insert(
                    format!("{id}:stacking"),
                    format!("operation {id}: echelon {e} of {src} has no general and none is free"),
                );
                continue;
            };
            let line = order(
                state,
                tools,
                lease,
                id,
                &format!("{general} leads the second echelon {e} (from {src})"),
                "hoi4_army_commander",
                json!({"army": e, "general": general}),
            )?;
            if state.last_ok == Some(true) {
                state.done.insert(gk, now);
            }
            return Ok(Some(line));
        }
        let from = army_row(roster, e).and_then(main_state);
        let own = own_states_of(state, tools, plan);
        // FLANK GUARD: the echelon stands on the spearhead's corridor (the deepest state of its
        // axis we hold), so the armour's path is held behind it
        // in peace the corridor and the empty border states are the start line itself: the
        // echelon waits on a state behind it that touches none of the plan's enemies
        let station = if exec {
            flank_station(state, tools, plan, id, op, units, roster, &own)
                .or_else(|| stack_station(state, op, wars, &own, from))
        } else {
            op["stacking"]["station"].as_i64().or_else(|| {
                let banned = enemy_border_states(plan, wars);
                rear_station(&state.centers, &own, &banned, from)
            })
        };
        let Some(station) = station else {
            state.op_notes.insert(
                format!("{id}:stacking"),
                format!("operation {id}: echelon {e} of {src}: no station found"),
            );
            continue;
        };
        state.done.insert(k, tries + 1);
        state.skip(now, "opech", e, DAY);
        // the area defence would not place (w46b1: "placed no new battle-plan order" for an
        // echelon of armour): after its tries the echelon marches to the station as one army
        if tries == RESERVE_ORDERS {
            return Ok(Some(order(
                state,
                tools,
                lease,
                id,
                &format!("second echelon {e} (from {src}) marches to its station {station}"),
                "hoi4_army_move",
                json!({"army": e, "state_id": station}),
            )?));
        }
        return Ok(Some(order(
            state,
            tools,
            lease,
            id,
            &format!("second echelon {e} (from {src}) holds its station {station}"),
            "hoi4_army_area_defense",
            json!({"army": e, "states": [station]}),
        )?));
    }
    // 2b. every army released early to the next operation is led and holds that one's front
    if let Some(line) = surplus_stations(state, tools, plan, id, op, roster, lease, now)? {
        return Ok(Some(line));
    }
    // 3. MAKE AN ECHELON (`stacking.thin_at_war: true` only): at war a thinned division leaves
    // its order (planning 0) for an echelon that stands behind on area defence or without a
    // front, and the feed forward and the opening move it again (w92c, 28 Nov 2026: 13 moves
    // in 28 days; the overstack itself came from 1-4 province arrows, which the deep line ends)
    // (in peace the start line is thinned: no order runs there yet, see THE START LINE IN PEACE)
    if exec && cfg["thin_at_war"] != json!(true) {
        // what the line has no room for goes on to the next operation (never back and forth)
        if let Some(line) =
            release_surplus(state, tools, plan, id, op, roster, wars, &seen, lease, now)?
        {
            return Ok(Some(line));
        }
        state.op_notes.insert(
            format!("{id}:stacking"),
            format!(
                "operation {id}: top province {} holds {}, carries {} (no thinning at war: stacking.thin_at_war)",
                seen.top.1, seen.top.0, seen.top.2
            ),
        );
        return Ok(None);
    }
    let sk = key(id, "stkseen");
    if seen.total < min_surplus {
        state.done.remove(&sk);
        state.op_notes.insert(
            format!("{id}:stacking"),
            format!(
                "operation {id}: stacking ok (top province {} holds {}, carries {}; room {})",
                seen.top.1, seen.top.0, seen.top.2, seen.room
            ),
        );
        return Ok(None);
    }
    let reads = state.done.get(&sk).copied().unwrap_or(0) + 1;
    state.done.insert(sk.clone(), reads);
    if reads < STACK_READS || state.skipped(now, "opstkdet", id) {
        return Ok(None);
    }
    for (army, ids) in &seen.surplus {
        let Some(row) = army_row(roster, army) else {
            continue;
        };
        let count = row["division_count"].as_i64().unwrap_or(0);
        // never the whole army, at most what one order moves
        // never more than a third of the army at once, at most what one order moves
        let mut take: Vec<String> = ids
            .iter()
            .take(((count / 3).max(0) as usize).min(18))
            .cloned()
            .collect();
        if take.is_empty()
            || state.skipped(now, "opdet", army)
            || !refine_due(state, id, op, army, now)
        {
            continue;
        }
        let into = ech.iter().find(|(s, _)| s == army).map(|(_, e)| e.clone());
        // an echelon full to 24 is not given more (one nearly full takes what fits)
        if let Some(e) = &into {
            let size = army_row(roster, e)
                .and_then(|r| r["division_count"].as_i64())
                .unwrap_or(0);
            take.truncate((24 - size).max(0) as usize);
            if take.is_empty() {
                continue;
            }
        }
        state.skip(now, "opdet", army, DAY);
        state.done.remove(&sk);
        let present: HashSet<String> = list(roster, "armies")
            .iter()
            .map(|a| text(&a["army"]).to_string())
            .collect();
        let mut args = json!({"army": army, "divisions": take});
        if let Some(e) = &into {
            args["into"] = json!(e);
        }
        let (ok, why) = state.act(tools, lease, "hoi4_army_detach", args, "opdt")?;
        refined(state, id, army, now);
        let made = if ok && into.is_none() {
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
            into.clone()
        };
        if ok {
            state.done.insert(key(id, &format!("thinned:{army}")), now);
        }
        if let Some(e) = made.as_ref().filter(|_| ok) {
            state
                .layout
                .insert(format!("echelon:{id}:{army}"), e.clone());
            state.done.insert(key(id, &format!("echmade:{e}")), now);
            state.done.remove(&key(id, &format!("echord:{e}")));
        }
        let line = format!(
            "operation {id}: {} of {army}'s divisions over their provinces' supply and width{} (top province {} holds {}, carries {}) form the second echelon {}: {ok} {why}",
            take.len(),
            if exec { "" } else { " on the start line before the war" },
            seen.top.1,
            seen.top.0,
            seen.top.2,
            made.as_deref().unwrap_or("?")
        );
        state
            .op_notes
            .insert(format!("{id}:stacking"), line.clone());
        return Ok(Some(line));
    }
    Ok(None)
}

/// A free general of ours for an army without one: plain generals before field marshals.
pub(super) fn free_general(state: &State, tools: &dyn Tools, plan: &Value) -> Option<String> {
    let tag = super::plan_formations::country_tag(state, tools, plan);
    tools
        .call("hoi4_commanders", &json!({}))
        .ok()
        .and_then(|read| {
            let rows = list(&read, "commanders");
            let mut free = super::plan_formations::free_commanders(rows, &tag);
            free.sort_by_key(|c| super::plan_formations::is_field_marshal(c));
            free.first().map(|c| text(&c["name"]).to_string())
        })
        .filter(|g| !g.is_empty())
}

/// The operation an operation hands its force on to (`on_capitulation.next`), when the plan has it.
fn next_operation<'a>(plan: &'a Value, op: &Value) -> Option<&'a Value> {
    let next_id = text(&op["on_capitulation"]["next"]);
    if next_id.is_empty() {
        return None;
    }
    list(plan, "operations")
        .iter()
        .find(|o| text(&o["id"]) == next_id)
}

/// THE FORCE FOLLOWS THE NEXT ENEMY: when an operation ends and its `on_capitulation.next`
/// executes already (its war is on and its attack runs), every army the ending operation owned
/// joins the next one (`op:<next>:joined:<army>` and `op:<next>:force:<army>`), so no idle-army
/// hold or loan rule takes it:
/// in the next operation it fights on a front of its own (`joined_units`). An army the next
/// operation names already is its own anyway. Returns the armies handed on.
/// w155a (29 Nov 2026): op_lowlands ended at W+10.5 with Belgium out; op_france already
/// attacked, so its four armies (81 divisions, organisation 35-43) were left to the idle-army
/// hold, joined the Westwall hold's front on the French border and stood there, "meets an enemy,
/// holds where it stands", to W+35 while France held 397 of its 398 victory points.
fn hand_on_force(
    state: &mut State,
    plan: &Value,
    op: &Value,
    roster: &Value,
    wars: &Value,
    now: GameHour,
) -> Vec<String> {
    let Some(next) = next_operation(plan, op) else {
        return Vec::new();
    };
    let next_id = text(&next["id"]).to_string();
    let fighting = war_tags(wars);
    let attacks = started(state, &next_id)
        && state.done.contains_key(&key(&next_id, "exec"))
        && strings(next, "enemies")
            .iter()
            .any(|e| fighting.contains(e));
    if !attacks {
        return Vec::new();
    }
    let theirs: HashSet<String> = army_hints(next)
        .iter()
        .map(|h| name_of(state, roster, h))
        .collect();
    let mut out = Vec::new();
    for name in owned_names(state, plan, op, roster) {
        let Some(row) = army_row(roster, &name) else {
            continue;
        };
        if theirs.contains(&name) || row["division_count"].as_i64().unwrap_or(0) == 0 {
            continue;
        }
        state
            .done
            .insert(key(&next_id, &format!("joined:{name}")), now);
        state
            .done
            .insert(key(&next_id, &format!("force:{name}")), now);
        out.push(name);
    }
    out
}

/// The units the armies another operation handed on to this one fight as (`hand_on_force`,
/// `op:<id>:joined:<army>`), the plan's own formations and the operation's game group left out:
/// the joined armies of one game army group that holds no other army fight as that group, on
/// ONE front of its own (one field marshal's front per border piece) with its own offensive on
/// the operation's line states nearest them; a joined army in no group (or in a group it shares)
/// fights as a wing on its own front the same way. Members of such a group are its `members`
/// (their own orders are cleared once the group's front stands: `commit_lines`). Pure.
fn joined_units(
    state: &State,
    id: &str,
    op: &Value,
    roster: &Value,
    op_line: &[i64],
    taken: &HashSet<String>,
    group: Option<&str>,
) -> Vec<Unit> {
    let joined: Vec<String> = joined_armies(state, id)
        .into_iter()
        .filter(|a| !taken.contains(a) && army_row(roster, a).is_some())
        // a surplus released early is fed forward as an echelon (`stacking`), not a unit
        .filter(|a| handed_force(state, id, a))
        .collect();
    // the capitulation path worked out for the joined force (`joined_line`), else the line
    let stored = stored_joined_line(state, id);
    let op_line: &[i64] = if stored.is_empty() { op_line } else { &stored };
    let enemy = op["front"]["enemy"]
        .as_str()
        .map(str::to_string)
        .or_else(|| strings(op, "enemies").first().cloned())
        .unwrap_or_default();
    let wing = |name: String, members: Vec<String>, line: Vec<i64>| Unit {
        own_states: Vec::new(),
        name,
        role: Role::Wing,
        members,
        enemy: enemy.clone(),
        click: None,
        anchor: line.first().copied(),
        line,
        spear: false,
        side: None,
        own_enemy: false,
        ring: false,
        path: Vec::new(),
        enemies: Vec::new(),
    };
    let mut by_group: Vec<(String, Vec<String>)> = Vec::new();
    let mut out = Vec::new();
    for a in &joined {
        let g = army_row(roster, a)
            .and_then(|r| r["army_group"].as_str())
            .filter(|g| Some(*g) != group && group_row(roster, g).is_some())
            .map(str::to_string);
        // a group fights whole only when every army in it is a joined one
        let whole = g.as_ref().is_some_and(|g| {
            list(roster, "armies")
                .iter()
                .filter(|r| r["army_group"].as_str() == Some(g.as_str()))
                .all(|r| joined.iter().any(|j| j == text(&r["army"])))
        });
        match g.filter(|_| whole) {
            Some(g) => match by_group.iter().position(|(n, _)| *n == g) {
                Some(i) => by_group[i].1.push(a.clone()),
                None => by_group.push((g, vec![a.clone()])),
            },
            None => {
                let line = solo_line(state, roster, a, op_line);
                out.push(wing(a.clone(), Vec::new(), line));
            }
        }
    }
    for (g, members) in by_group {
        let line = nearest_line(state, roster, &members, op_line);
        out.push(wing(g, members, line));
    }
    out
}

/// The joined force's line `joined_line` stored (`op:<id>:jline:<i>`), empty when none.
fn stored_joined_line(state: &State, id: &str) -> Vec<i64> {
    (0..SOLO_STATES as i64)
        .map_while(|i| state.done.get(&key(id, &format!("jline:{i}"))).copied())
        .collect()
}

/// THE CAPITULATION PATH (pure): from `rows` (state, worth, centre) the state with the most worth
/// for the distance from `from` (worth / (1 + distance / DEEP_CLUSTER)), then the next best whose
/// centre lies within 2 x DEEP_CLUSTER of it, so the line is one piece of ground.
fn capitulation_line(
    rows: &[(i64, f64, (f64, f64))],
    from: (f64, f64),
    costs: &HashMap<i64, f64>,
) -> Vec<i64> {
    let dist = |a: (f64, f64), b: (f64, f64)| ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
    // BY THE GROUND WHEN IT IS READ: worth over the ground's cost from where the force stands
    // (movement, terrain, rivers, forts and the enemy seen: the armour's own measure), so a
    // fortress line near the front no longer outranks open ground; by the distance otherwise
    let by_ground = rows
        .iter()
        .any(|(s, w, _)| *w > 0.0 && costs.contains_key(s));
    let mut scored: Vec<(f64, i64, (f64, f64))> = rows
        .iter()
        .filter(|(s, w, _)| *w > 0.0 && (!by_ground || costs.contains_key(s)))
        .map(|(s, w, c)| {
            let score = match costs.get(s) {
                Some(cost) if by_ground => w / (1.0 + cost),
                _ => w / (1.0 + dist(*c, from) / DEEP_CLUSTER),
            };
            (score, *s, *c)
        })
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let Some(&(_, first, at)) = scored.first() else {
        return Vec::new();
    };
    let mut line = vec![first];
    if let Some(&(_, s, _)) = scored
        .iter()
        .skip(1)
        .find(|(_, _, c)| dist(*c, at) <= 2.0 * DEEP_CLUSTER)
    {
        line.push(s);
    }
    line.truncate(SOLO_STATES);
    line
}

/// The ground's cost from where the joined force stands to each enemy state of `rows` (the
/// infantry's weights over the province graph: movement, terrain, rivers, forts, the enemy
/// seen); empty when a read fails (the line then goes by the distance). w189a (4 Dec 2026): from
/// W+27.4 the handed-on force's line was [16, 28], Paris and Alsace-Lorraine behind the Maginot
/// (fort 10 on all 15 ways in), and the own casualties against France went from 50 to 96
/// thousand in the last week.
fn joined_costs(
    tools: &dyn Tools,
    joined: &[String],
    rows: &[(i64, f64, (f64, f64))],
) -> HashMap<i64, f64> {
    let Ok(supply) = tools.call("hoi4_supply", &json!({})) else {
        return HashMap::new();
    };
    let mine: Vec<&Value> = list(&supply, "divisions")
        .iter()
        .filter(|d| joined.iter().any(|a| a == text(&d["army"])))
        .collect();
    let starts: Vec<i64> = mine
        .iter()
        .filter_map(|d| d["province_id"].as_i64())
        .collect();
    if starts.is_empty() {
        return HashMap::new();
    }
    let wars = tools.call("hoi4_wars", &json!({})).unwrap_or(Value::Null);
    let tags = war_tags(&wars);
    // our side first (where the force stands, our border states), then the enemy's states by
    // worth, within the graph read's limit
    let mut ask: Vec<i64> = mine.iter().filter_map(|d| d["state_id"].as_i64()).collect();
    for b in list(&wars, "borders")
        .iter()
        .filter(|b| tags.iter().any(|t| t == text(&b["neighbour_tag"])))
    {
        ask.extend(ints(&b["own_border_states"]));
        ask.extend(ints(&b["neighbour_states"]));
    }
    let mut by_worth: Vec<&(i64, f64, (f64, f64))> = rows.iter().collect();
    by_worth.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    ask.extend(by_worth.iter().map(|r| r.0));
    let mut seen = HashSet::new();
    ask.retain(|s| seen.insert(*s));
    ask.truncate(128);
    let Ok(read) = tools.call("hoi4_province_graph", &json!({"states": ask})) else {
        return HashMap::new();
    };
    let g = ground::read_graph(&read);
    let hostile = ground::hostile_by_state(&wars, &tags);
    let allowed = |_: i64| true;
    let infrastructure = |_: i64| None;
    let enemy = |s: i64| hostile.get(&s).copied().unwrap_or(0.0);
    let ground = ground::Ground {
        g: &g,
        allowed: &allowed,
        infrastructure: &infrastructure,
        enemy: &enemy,
    };
    let costs = ground::state_costs(&ground, &starts, &ground::INFANTRY);
    rows.iter()
        .filter_map(|(s, _, _)| costs.get(s).map(|c| (*s, *c)))
        .collect()
}

/// THE FORCE TURNS ON THE CAPITULATION PATH: once a game day while armies a finished operation
/// handed on fight here (`hand_on_force`), their line is the enemy's own unheld land that brings
/// its capitulation nearest for the distance: every state owned and still held by an enemy this
/// operation is fought for (`aims_at`), worth one per province and ten per victory point (the
/// surrender progress counts victory points), weighed by the distance from the joined armies'
/// divisions (`capitulation_line`). Without it each joined army took the two states of the
/// current line nearest its divisions, held or not, of any enemy: w163b (29 Nov 2026) at W+14.1
/// Army 1 (17 divisions, in Antwerp and Holland) was given [980, 8], the Ardennes and
/// Luxembourg, instead of the north of France.
#[allow(clippy::too_many_arguments)]
fn joined_line(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    id: &str,
    op: &Value,
    roster: &Value,
    at_war: &[String],
    now: GameHour,
) {
    let joined: Vec<String> = joined_armies(state, id)
        .into_iter()
        .filter(|a| handed_force(state, id, a) && army_row(roster, a).is_some())
        .collect();
    if joined.is_empty() || state.skipped(now, "opjline", id) {
        return;
    }
    state.skip(now, "opjline", id, DAY);
    let (mut x, mut z, mut n) = (0.0, 0.0, 0.0);
    for a in &joined {
        let Some(at) = army_row(roster, a).and_then(|r| r["states"].as_object()) else {
            continue;
        };
        for (sid, count) in at {
            let (Ok(sid), Some(count)) = (sid.parse::<i32>(), count.as_f64()) else {
                continue;
            };
            if let Some(p) = state.centers.get(&sid) {
                x += p.0 * count;
                z += p.1 * count;
                n += count;
            }
        }
    }
    if n == 0.0 {
        return;
    }
    let me = player(tools, plan);
    let mut rows: Vec<(i64, f64, (f64, f64))> = Vec::new();
    for t in strings(op, "enemies")
        .into_iter()
        .filter(|t| at_war.contains(t) && aims_at(op, t))
    {
        let Ok(read) = tools.call("hoi4_states", &json!({"query": t})) else {
            continue;
        };
        for r in list(&read, "states") {
            let Some(sid) = r["state_id"].as_i64() else {
                continue;
            };
            // the enemy's own land, still held by its side
            if r["owner"].as_str().is_some_and(|o| o != t) || text(&r["controller"]) == me {
                continue;
            }
            let (Some(cx), Some(cz)) = (r["x"].as_f64(), r["z"].as_f64()) else {
                continue;
            };
            state.centers.insert(sid as i32, (cx, cz));
            let provinces = list(r, "provinces").len().max(1) as f64;
            let vp = r["victory_points_total"].as_f64().unwrap_or(0.0);
            rows.push((sid, provinces + 10.0 * vp, (cx, cz)));
        }
    }
    let costs = joined_costs(tools, &joined, &rows);
    let line = capitulation_line(&rows, (x / n, z / n), &costs);
    if line.is_empty() {
        return;
    }
    for i in 0..SOLO_STATES as i64 {
        state.done.remove(&key(id, &format!("jline:{i}")));
    }
    for (i, s) in line.iter().enumerate() {
        state.done.insert(key(id, &format!("jline:{i}")), *s);
    }
    state.op_notes.insert(
        format!("{id}:jline"),
        format!(
            "operation {id}: the force handed on ({}) attacks on the capitulation path {line:?} (worth 1 a province + 10 a victory point {}, of {} enemy states)",
            joined.join(", "),
            if costs.is_empty() {
                "for the distance".to_string()
            } else {
                format!(
                    "over the ground's cost from where it stands: {}",
                    line.iter()
                        .map(|s| format!("{s} cost {:.1}", costs.get(s).copied().unwrap_or(0.0)))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            },
            rows.len()
        ),
    );
}

/// THE DECISIVE OBJECTIVE (pure): which of an enemy's unheld states end its war and which the
/// operation leaves alone. `rows` are (state, worth) of the enemy's own land still held by its
/// side (worth 1 a province + 10 a victory point: the surrender formula's measure), `costs` the
/// ground's cost from where our force stands (`ground::state_costs`: movement, terrain, rivers,
/// forts, the enemy seen), `fortified` the states whose every way in crosses a fort, `need` the
/// worth still to take for the capitulation. The set: the unfortified states by worth over cost
/// until `need` is covered, then the next one as the margin; fortified states only when the open
/// ones cannot cover it. Off: every row the set does not need: a fortified state outside the
/// set, a state no way reaches, and a state that costs more to reach than the dearest of the
/// set (a state on the way to the set costs less, so the way stays open). Empty set and off
/// when no cost was read (nothing is restricted then). pr193c (4 Dec 2026): from 06.09 France
/// stood at 0.497 of its surrender with Paris (worth 509, enough alone) attacked by 2 divisions
/// while 4 of 13 battles were fought in Alsace behind the Maginot (fort 10 on every way in) and
/// the group's deep offensive aimed at 23 French states; +0.007 in the last week for 40,700 own
/// casualties.
fn decisive_pick(
    rows: &[(i64, f64)],
    costs: &HashMap<i64, f64>,
    fortified: &HashSet<i64>,
    need: f64,
) -> (Vec<i64>, Vec<i64>) {
    if costs.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let mut scored: Vec<(f64, i64, f64, bool)> = rows
        .iter()
        .filter(|(_, w)| *w > 0.0)
        .filter_map(|(s, w)| {
            let c = *costs.get(s)?;
            Some((w / (1.0 + c), *s, *w, fortified.contains(s)))
        })
        .collect();
    // open ground first, then by worth over cost
    scored.sort_by(|a, b| a.3.cmp(&b.3).then(b.0.total_cmp(&a.0)).then(a.1.cmp(&b.1)));
    let mut set: Vec<i64> = Vec::new();
    let mut got = 0.0;
    let mut covered = false;
    for (_, s, w, fort) in &scored {
        if covered {
            // the margin: the next state on open ground (never a fortress for the margin)
            if !fort {
                set.push(*s);
            }
            break;
        }
        set.push(*s);
        got += w;
        covered = got >= need;
    }
    let dearest = set
        .iter()
        .filter_map(|s| costs.get(s).copied())
        .fold(0.0, f64::max);
    let mut off: Vec<i64> = rows
        .iter()
        .map(|(s, _)| *s)
        .filter(|s| !set.contains(s))
        .filter(|s| match costs.get(s) {
            None => true,
            Some(c) => fortified.contains(s) || *c > dearest + 1e-9,
        })
        .collect();
    off.sort_unstable();
    off.dedup();
    (set, off)
}

/// The states of a province graph whose every way in from outside the enemy's unheld land
/// (`enemy_land`: our states, others') crosses a fort (the province entered holds a bunker in
/// its history). A way in from another enemy state does not count: it opens once that state is
/// ours (Alsace 28, 1.20.1: seven of its eight provinces hold bunker 10, the eighth, 1346,
/// borders only Lorraine 17). A state with no such border in the read is not counted. Pure.
fn fortified_states(g: &HashMap<i64, ground::Prov>, enemy_land: &HashSet<i64>) -> HashSet<i64> {
    let mut entries: HashMap<i64, (usize, usize)> = HashMap::new();
    for row in g.values() {
        let outside = row.borders.iter().any(|(q, _)| {
            g.get(q)
                .is_some_and(|r| r.state != row.state && !enemy_land.contains(&r.state))
        });
        if !outside {
            continue;
        }
        let e = entries.entry(row.state).or_insert((0, 0));
        e.0 += 1;
        if row.forts > 0 {
            e.1 += 1;
        }
    }
    entries
        .into_iter()
        .filter(|(_, (n, f))| *n > 0 && n == f)
        .map(|(s, _)| s)
        .collect()
}

/// The worth the enemy's surrender still needs (pure): from the game's progress when it reads
/// above zero (the worth held over the progress, the rest of it), else the operation's limit
/// share of all its worth.
fn decisive_need(held_worth: f64, total_worth: f64, progress: Option<f64>, limit: f64) -> f64 {
    match progress.filter(|p| *p > 0.0 && *p < 1.0 && held_worth > 0.0) {
        Some(p) => (held_worth / p - held_worth).max(0.0),
        None => (limit * total_worth - held_worth).max(0.0),
    }
}

/// Whether the decisive objective leaves state `s` alone (`decisive_line`).
fn decisive_off(state: &State, id: &str, s: i64) -> bool {
    state
        .done
        .contains_key(&key(id, &format!("decisiveoff:{s}")))
}

/// A unit's wanted line without the states the decisive objective leaves alone; when none is
/// left, the decisive states nearest its divisions (`nearest_line`), so the attack turns there
/// instead of standing.
fn decisive_trim(
    state: &mut State,
    roster: &Value,
    id: &str,
    u: &Unit,
    wanted: Vec<i64>,
) -> Vec<i64> {
    if !wanted.iter().any(|s| decisive_off(state, id, *s)) {
        return wanted;
    }
    let dropped: Vec<i64> = wanted
        .iter()
        .copied()
        .filter(|s| decisive_off(state, id, *s))
        .collect();
    let mut kept: Vec<i64> = wanted
        .into_iter()
        .filter(|s| !decisive_off(state, id, *s))
        .collect();
    if kept.is_empty() {
        let set: Vec<i64> = (0..64)
            .map_while(|i| state.done.get(&key(id, &format!("decisive:{i}"))).copied())
            .collect();
        let mut armies = vec![u.name.clone()];
        armies.extend(u.members.iter().cloned());
        kept = nearest_line(state, roster, &armies, &set);
    }
    state.op_notes.insert(
        format!("{id}:decisive:{}", u.name),
        format!(
            "{}: line without {dropped:?} (left alone by the decisive objective): {kept:?}",
            u.name
        ),
    );
    kept
}

/// THE DECISIVE OBJECTIVE, once a game day at war (`decisive: false` switches it off): for each
/// enemy this operation is fought for (`aims_at`) at war, the states that end its war
/// (`decisive_pick`) from where the operation's armies stand; every other state of that enemy
/// is off (`op:<id>:decisiveoff:<state>`): no line, spearhead, armour objective, handed-on
/// objective, deep target or stuck-point push of the operation aims there. The set is kept as
/// `op:<id>:decisive:<i>` for the note.
#[allow(clippy::too_many_arguments)]
fn decisive_line(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    id: &str,
    op: &Value,
    units: &[Unit],
    roster: &Value,
    wars: &Value,
    at_war: &[String],
    now: GameHour,
) {
    if op["decisive"] == json!(false) || state.skipped(now, "opdecisive", id) {
        return;
    }
    state.skip(now, "opdecisive", id, DAY);
    let me = player(tools, plan);
    let armies: Vec<String> = attacking_armies(units, roster).into_iter().collect();
    let mut all_set: Vec<i64> = Vec::new();
    let mut all_off: Vec<i64> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    for t in strings(op, "enemies")
        .into_iter()
        .filter(|t| at_war.contains(t) && aims_at(op, t))
    {
        let Ok(read) = tools.call("hoi4_states", &json!({"query": t})) else {
            continue;
        };
        let (mut rows, mut centres) = (Vec::new(), Vec::new());
        let (mut held_worth, mut total) = (0.0, 0.0);
        for r in list(&read, "states") {
            let Some(sid) = r["state_id"].as_i64() else {
                continue;
            };
            if r["owner"].as_str().is_some_and(|o| o != t) {
                continue;
            }
            let provinces = list(r, "provinces").len().max(1) as f64;
            let worth = provinces + 10.0 * r["victory_points_total"].as_f64().unwrap_or(0.0);
            total += worth;
            if text(&r["controller"]) == me {
                held_worth += worth;
                continue;
            }
            if let (Some(cx), Some(cz)) = (r["x"].as_f64(), r["z"].as_f64()) {
                centres.push((sid, worth, (cx, cz)));
                state.centers.insert(sid as i32, (cx, cz));
            }
            rows.push((sid, worth));
        }
        if rows.is_empty() {
            continue;
        }
        let progress = list(&wars["wars"], "wars")
            .iter()
            .find(|w| {
                w["enemy"]["tag"].as_str().or_else(|| w["enemy"].as_str()) == Some(t.as_str())
            })
            .and_then(|w| w["enemy_surrender_progress"].as_f64())
            .map(|v| if v > 1.0 { v / 100.0 } else { v });
        let need = decisive_need(held_worth, total, progress, surrender_limit(op, &t));
        let land: HashSet<i64> = rows.iter().map(|(s, _)| *s).collect();
        let (costs, fortified) = decisive_ground(tools, &armies, &centres, &land);
        let (set, off) = decisive_pick(&rows, &costs, &fortified, need);
        if set.is_empty() {
            notes.push(format!("{t}: no ground cost read, nothing restricted"));
            continue;
        }
        notes.push(format!(
            "{t}: the states that end the war {set:?} (need {need:.0} of worth {total:.0}, held {held_worth:.0}, progress {}); left alone {} state(s){}",
            progress.map_or("unread".to_string(), |p| format!("{p:.2}")),
            off.len(),
            {
                let forts: Vec<i64> = off.iter().copied().filter(|s| fortified.contains(s)).collect();
                if forts.is_empty() {
                    String::new()
                } else {
                    format!(", behind forts on every way in: {forts:?}")
                }
            }
        ));
        all_set.extend(set);
        all_off.extend(off);
    }
    let pre = key(id, "decisive");
    state.done.retain(|k, _| !k.starts_with(pre.as_str()));
    if notes.is_empty() {
        return;
    }
    for (i, s) in all_set.iter().enumerate() {
        state.done.insert(key(id, &format!("decisive:{i}")), *s);
    }
    for s in &all_off {
        state.done.insert(key(id, &format!("decisiveoff:{s}")), now);
    }
    state.op_notes.insert(
        format!("{id}:decisive"),
        format!("operation {id}: decisive objective: {}", notes.join("; ")),
    );
}

/// The ground's cost from the divisions of `armies` to each state of `rows` and the states whose
/// every way in crosses a fort (`fortified_states`), from one province-graph read; empty when a
/// read fails.
fn decisive_ground(
    tools: &dyn Tools,
    armies: &[String],
    rows: &[(i64, f64, (f64, f64))],
    enemy_land: &HashSet<i64>,
) -> (HashMap<i64, f64>, HashSet<i64>) {
    let Ok(supply) = tools.call("hoi4_supply", &json!({})) else {
        return (HashMap::new(), HashSet::new());
    };
    let mine: Vec<&Value> = list(&supply, "divisions")
        .iter()
        .filter(|d| armies.iter().any(|a| a == text(&d["army"])))
        .collect();
    let starts: Vec<i64> = mine
        .iter()
        .filter_map(|d| d["province_id"].as_i64())
        .collect();
    if starts.is_empty() {
        return (HashMap::new(), HashSet::new());
    }
    let wars = tools.call("hoi4_wars", &json!({})).unwrap_or(Value::Null);
    let tags = war_tags(&wars);
    let mut ask: Vec<i64> = mine.iter().filter_map(|d| d["state_id"].as_i64()).collect();
    for b in list(&wars, "borders")
        .iter()
        .filter(|b| tags.iter().any(|t| t == text(&b["neighbour_tag"])))
    {
        ask.extend(ints(&b["own_border_states"]));
        ask.extend(ints(&b["neighbour_states"]));
    }
    let mut by_worth: Vec<&(i64, f64, (f64, f64))> = rows.iter().collect();
    by_worth.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    ask.extend(by_worth.iter().map(|r| r.0));
    let mut seen = HashSet::new();
    ask.retain(|s| seen.insert(*s));
    ask.truncate(128);
    let Ok(read) = tools.call("hoi4_province_graph", &json!({"states": ask})) else {
        return (HashMap::new(), HashSet::new());
    };
    let g = ground::read_graph(&read);
    let hostile = ground::hostile_by_state(&wars, &tags);
    let allowed = |_: i64| true;
    let infrastructure = |_: i64| None;
    let enemy = |s: i64| hostile.get(&s).copied().unwrap_or(0.0);
    let gr = ground::Ground {
        g: &g,
        allowed: &allowed,
        infrastructure: &infrastructure,
        enemy: &enemy,
    };
    let costs = ground::state_costs(&gr, &starts, &ground::INFANTRY);
    let fortified = fortified_states(&g, enemy_land);
    (
        rows.iter()
            .filter_map(|(s, _, _)| costs.get(s).map(|c| (*s, *c)))
            .collect(),
        fortified,
    )
}

/// Whether a unit is a game group a finished operation handed on (`joined_units`): a wing whose
/// divisions stand in its member armies.
fn joined_group(u: &Unit) -> bool {
    u.role == Role::Wing && !u.members.is_empty()
}

/// Whether `army` came to the operation with a finished operation's force (`hand_on_force`).
fn handed_force(state: &State, id: &str, army: &str) -> bool {
    state.done.contains_key(&key(id, &format!("force:{army}")))
}

/// The SOLO_STATES states of `op_line` nearest the divisions of `armies` (map centres; the
/// line's first states when none is known). Pure.
fn nearest_line(state: &State, roster: &Value, armies: &[String], op_line: &[i64]) -> Vec<i64> {
    let (mut x, mut z, mut n) = (0.0, 0.0, 0.0);
    for a in armies {
        let Some(at) = army_row(roster, a).and_then(|r| r["states"].as_object()) else {
            continue;
        };
        for (sid, count) in at {
            let (Ok(sid), Some(count)) = (sid.parse::<i32>(), count.as_f64()) else {
                continue;
            };
            if let Some(p) = state.centers.get(&sid) {
                x += p.0 * count;
                z += p.1 * count;
                n += count;
            }
        }
    }
    let mut line: Vec<i64> = op_line.to_vec();
    if n > 0.0 {
        let (x, z) = (x / n, z / n);
        let d = |s: &i64| {
            state
                .centers
                .get(&(*s as i32))
                .map_or(f64::MAX, |p| (p.0 - x).powi(2) + (p.1 - z).powi(2))
        };
        line.sort_by(|a, b| d(a).total_cmp(&d(b)));
    }
    line.truncate(SOLO_STATES);
    line
}

/// The armies an operation released early to its next operation (`op:<id>:surplus:<army>`).
fn surplus_armies(state: &State, id: &str) -> Vec<String> {
    let pre = key(id, "surplus:");
    let mut out: Vec<String> = state
        .done
        .keys()
        .filter_map(|k| k.strip_prefix(pre.as_str()).map(str::to_string))
        .collect();
    out.sort();
    out
}

/// The armies another operation released early to this one (`op:<id>:joined:<army>`).
fn joined_armies(state: &State, id: &str) -> Vec<String> {
    let pre = key(id, "joined:");
    let mut out: Vec<String> = state
        .done
        .keys()
        .filter_map(|k| k.strip_prefix(pre.as_str()).map(str::to_string))
        .collect();
    out.sort();
    out
}

/// Whether an operation's surplus may leave for `next`: always once none of the operation's own
/// enemies fights on (at war and not capitulated by the game's flag), else only while one of
/// `next`'s enemies fights us. Pure.
fn surplus_may_leave(op: &Value, next: &Value, wars: &Value) -> bool {
    let fighting = war_tags(wars);
    let at = |o: &Value| {
        strings(o, "enemies").iter().any(|e| {
            fighting.contains(e) && crate::plan_predicate::game_capitulated(wars, e) != Some(true)
        })
    };
    !at(op) || at(next)
}

/// The surplus an operation may release to its next operation from one stacking read: the
/// divisions over their provinces' carry that the line's other provinces have no room for; pure.
fn releasable(seen: &StackRead) -> i64 {
    (seen.total - seen.room).max(0)
}

/// The most divisions a unit of the operation holds on its fronts beyond what they take, from the
/// capacity readings of the last game day (`capacity_turn`); None without a fresh reading.
fn fronts_beyond(state: &State, id: &str, now: GameHour) -> Option<i64> {
    let pre = key(id, "beyondat:");
    state
        .done
        .iter()
        .filter_map(|(k, at)| {
            let unit = k.strip_prefix(pre.as_str())?;
            if now.saturating_sub(*at) > DAY {
                return None;
            }
            state.done.get(&key(id, &format!("beyond:{unit}"))).copied()
        })
        .max()
}

/// Where a released surplus goes: the army of the next operation (one no running operation
/// owns, on the map, led, with an order of its own) with the most room under its commander's
/// limit (`division_limit`, read from the game; an army whose limit is unread takes none), and
/// that room. Pure.
fn surplus_receiver(state: &State, next: &Value, roster: &Value) -> Option<(String, i64)> {
    army_hints(next)
        .iter()
        .map(|h| name_of(state, roster, h))
        .filter(|n| !n.is_empty() && !state.op_owned.contains_key(n))
        .filter_map(|n| {
            let row = army_row(roster, &n)?;
            if row["commander"].is_null() || !has_orders(roster, &n) {
                return None;
            }
            let limit = row["division_limit"].as_i64().filter(|l| *l > 0)?;
            let room = limit - row["division_count"].as_i64().unwrap_or(0);
            (room > 0).then_some((n, room))
        })
        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
}

/// SURPLUS TO THE NEXT OPERATION (at war, with `stacking.thin_at_war` off, when the operation has
/// an `on_capitulation.next`): divisions over their provinces' carry (supply and the width their
/// battles take, both read from the game) that the line's other provinces have no room for, seen
/// in STACK_READS reads in a row once the opening's first days are past, leave the operation for
/// good. They go into the next operation's army with the most room under its commander's limit
/// (`surplus_receiver`: that army's order takes them to its front; never more than the unit's
/// fronts hold beyond what they take, `fronts_beyond`), else into a new army that the
/// operation keeps until the next one starts and that holds the next operation's front
/// (`front.own_states`) by an area defence; the next operation owns it from its start
/// (`op:<next>:joined:<army>`). The armour and the divisions under way are never taken
/// (`stack_read_caps`); at most one order's divisions at a time. p129a (28 Nov 2026): 24
/// divisions stood in one province and 57 on a front whose battles took 9 while Poland held its
/// last three provinces; nothing moved, because no stretch had room.
#[allow(clippy::too_many_arguments)]
fn release_surplus(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    id: &str,
    op: &Value,
    roster: &Value,
    wars: &Value,
    seen: &StackRead,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let Some(next) = next_operation(plan, op) else {
        return Ok(None);
    };
    let next_id = text(&next["id"]).to_string();
    let sk = key(id, "relseen");
    // A FIGHTING OPERATION GIVES NOTHING TO ONE THAT IS NOT DUE: while an enemy of this operation
    // is at war, its surplus goes on only to a next operation whose own enemy is at war with us
    // too; otherwise it stays with this operation (its spread by capacity and its rests use it).
    // w155a (29 Nov 2026): op_france sent 13, 18, 17, 9, 13, 8 and 4 divisions (Guderian's and
    // Hoth's new armies among them) to op_sov, at peace with the Soviet Union, between W+4.7 and
    // W+33.6 while France held 397 of its 398 victory points
    if !surplus_may_leave(op, next, wars) {
        if state.done.remove(&sk).is_some() || seen.total > seen.room {
            state.op_notes.insert(
                format!("{id}:surplus"),
                format!(
                    "operation {id}: {} over the line's room stay with it: the next operation \
                     {next_id} has no enemy at war with us while {id} fights",
                    releasable(seen)
                ),
            );
        }
        return Ok(None);
    }
    let over = releasable(seen);
    let min_surplus = op["stacking"]["min_surplus"]
        .as_i64()
        .filter(|m| *m >= 1)
        .unwrap_or(STACK_MIN_SURPLUS);
    let opened = state
        .done
        .get(&key(id, "exec"))
        .is_some_and(|t| now.saturating_sub(*t) >= OPENING_FIRST);
    if over < min_surplus || !opened || started(state, &next_id) {
        state.done.remove(&sk);
        return Ok(None);
    }
    let reads = state.done.get(&sk).copied().unwrap_or(0) + 1;
    state.done.insert(sk.clone(), reads);
    if reads < STACK_READS || state.skipped(now, "oprel", id) {
        return Ok(None);
    }
    let Some((army, ids)) = seen.surplus.first() else {
        return Ok(None);
    };
    // never more than the fronts hold beyond what their battles take (the capacity reading)
    let over = fronts_beyond(state, id, now).map_or(over, |b| over.min(b));
    let receiver = surplus_receiver(state, next, roster);
    let n = receiver
        .as_ref()
        .map_or(over, |(_, room)| over.min(*room))
        .min(ONE_ORDER);
    let take: Vec<String> = ids.iter().take(n.max(0) as usize).cloned().collect();
    if take.is_empty() {
        return Ok(None);
    }
    state.skip(now, "oprel", id, DAY);
    state.done.remove(&sk);
    let present: HashSet<String> = list(roster, "armies")
        .iter()
        .map(|a| text(&a["army"]).to_string())
        .collect();
    let mut args = json!({"army": army, "divisions": take});
    if let Some((r, _)) = &receiver {
        args["into"] = json!(r);
    }
    let (ok, why) = state.act(tools, lease, "hoi4_army_detach", args, "oprel")?;
    let made = if ok && receiver.is_none() {
        tools
            .call("hoi4_armies", &json!({"threat": false}))
            .ok()
            .and_then(|after| {
                list(&after, "armies")
                    .iter()
                    .map(|a| text(&a["army"]).to_string())
                    .find(|n| !n.is_empty() && !present.contains(n))
            })
    } else {
        None
    };
    if let Some(e) = &made {
        state.done.insert(key(id, &format!("surplus:{e}")), now);
        state
            .done
            .insert(key(&next_id, &format!("joined:{e}")), now);
    }
    let to = match (&receiver, &made) {
        (Some((r, room)), _) => format!("into {r} of {next_id} (room {room} under its commander)"),
        (None, Some(e)) => format!("into the new army {e}, which holds {next_id}'s front"),
        (None, None) => format!("into a new army for {next_id}"),
    };
    let line = format!(
        "operation {id}: {} of {army}'s divisions over their provinces' carry, with no room on the line ({} over, room {}; top province {} holds {}, carries {}), go to the next operation {to}: {ok} {why}",
        take.len(),
        seen.total,
        seen.room,
        seen.top.1,
        seen.top.0,
        seen.top.2
    );
    state.op_notes.insert(format!("{id}:surplus"), line.clone());
    Ok(Some(line))
}

/// Every army the operation released early to its next operation is led and holds that
/// operation's front (`front.own_states`, the first state of it we control): a free general
/// first (no area order takes without one), then an area defence, and after RESERVE_ORDERS
/// tries a march as one army. One order per call.
#[allow(clippy::too_many_arguments)]
fn surplus_stations(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    id: &str,
    op: &Value,
    roster: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let Some(next) = next_operation(plan, op) else {
        return Ok(None);
    };
    let next_id = text(&next["id"]).to_string();
    for e in surplus_armies(state, id) {
        let Some(row) = army_row(roster, &e) else {
            continue;
        };
        if has_orders(roster, &e) || state.skipped(now, "opsurp", &e) {
            continue;
        }
        if row["commander"].is_null() {
            let gk = key(id, &format!("surpgen:{e}"));
            if state.done.get(&gk).copied().unwrap_or(0) > RESERVE_ORDERS {
                continue;
            }
            state.skip(now, "opsurp", &e, DAY);
            *state.done.entry(gk).or_insert(0) += 1;
            let Some(general) = free_general(state, tools, plan) else {
                state.op_notes.insert(
                    format!("{id}:surplus"),
                    format!("operation {id}: {e} (released to {next_id}) has no general and none is free"),
                );
                continue;
            };
            return Ok(Some(order(
                state,
                tools,
                lease,
                id,
                &format!("{general} leads {e}, released to {next_id}"),
                "hoi4_army_commander",
                json!({"army": e, "general": general}),
            )?));
        }
        let own = own_states_of(state, tools, plan);
        let Some(station) = ints(&next["front"]["own_states"])
            .into_iter()
            .find(|s| own.contains(s))
        else {
            state.op_notes.insert(
                format!("{id}:surplus"),
                format!("operation {id}: {e} (released to {next_id}): no state of {next_id}'s front is ours"),
            );
            continue;
        };
        let k = key(id, &format!("surpord:{e}"));
        let tries = state.done.get(&k).copied().unwrap_or(0);
        if tries > RESERVE_ORDERS {
            continue;
        }
        state.done.insert(k, tries + 1);
        state.skip(now, "opsurp", &e, DAY);
        let (what, tool, args) = if tries == RESERVE_ORDERS {
            (
                format!("{e} (released to {next_id}) marches to {next_id}'s front state {station}"),
                "hoi4_army_move",
                json!({"army": e, "state_id": station}),
            )
        } else {
            (
                format!("{e} (released to {next_id}) holds {next_id}'s front state {station}"),
                "hoi4_army_area_defense",
                json!({"army": e, "states": [station]}),
            )
        };
        return Ok(Some(order(state, tools, lease, id, &what, tool, args)?));
    }
    Ok(None)
}

/// The divisions one detach order moves at most.
const ONE_ORDER: i64 = 18;

/// The state where most of an army's divisions stand (its `states` counts).
fn main_state(row: &Value) -> Option<i64> {
    row["states"].as_object().and_then(|m| {
        m.iter()
            .filter_map(|(k, v)| Some((k.parse::<i64>().ok()?, v.as_i64()?)))
            .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
            .map(|(s, _)| s)
    })
}

/// The states the player controls (hoi4_states of the player's tag; their centres are learned
/// with them).
fn own_states_of(state: &mut State, tools: &dyn Tools, plan: &Value) -> Vec<i64> {
    let tag = player(tools, plan);
    if tag.is_empty() {
        return Vec::new();
    }
    let Ok(read) = tools.call("hoi4_states", &json!({"query": tag})) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for row in list(&read, "states") {
        let Some(id) = row["state_id"].as_i64() else {
            continue;
        };
        if let (Some(x), Some(z)) = (row["x"].as_f64(), row["z"].as_f64()) {
            state.centers.insert(id as i32, (x, z));
        }
        if row["controller"].as_str() == Some(tag.as_str()) {
            out.push(id);
        }
    }
    out
}

/// REDEPLOYMENT (the operation's `redeploy` rows, read when its enemies are out): each row's
/// army, unless it stands in contact with an enemy still at war, is cleared of its orders and
/// moved as one army to the row's `state` (Poland to the West, the West to the East). One order
/// per call; each row is ordered once and never holds the operation's end.
#[allow(clippy::too_many_arguments)]
fn redeploy(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    op: &Value,
    roster: &Value,
    wars: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    for row in list(op, "redeploy") {
        let name = name_of(state, roster, text(&row["army"]));
        let (Some(army), Some(to)) = (army_row(roster, &name), row["state"].as_i64()) else {
            continue;
        };
        let k = key(id, &format!("redeploy:{name}"));
        if state.done.contains_key(&k) {
            continue;
        }
        let total = army["division_count"].as_i64().unwrap_or(0).max(1);
        let there = army["states"][to.to_string()].as_i64().unwrap_or(0);
        if there * 2 >= total || in_contact(roster, wars, &name) {
            state.done.insert(k, now);
            let why = if there * 2 >= total {
                "already there"
            } else {
                "stays: in contact with an enemy"
            };
            state
                .op_notes
                .insert(format!("{id}:{name}"), format!("redeploy {name}: {why}"));
            continue;
        }
        let clear = key(id, &format!("redeploy_clear:{name}"));
        if has_orders(roster, &name) && !state.done.contains_key(&clear) {
            state.done.insert(clear, now);
            return Ok(Some(order(
                state,
                tools,
                lease,
                id,
                &format!("redeploy {name}: clear its orders first"),
                "hoi4_army_plan",
                json!({"army": name, "clear_orders": true}),
            )?));
        }
        state.done.insert(k, now);
        return Ok(Some(order(
            state,
            tools,
            lease,
            id,
            &format!("redeploy {name} to state {to}"),
            "hoi4_army_move",
            json!({"army": name, "state_id": to}),
        )?));
    }
    Ok(None)
}

/// The operation's own-front units (holds, mobile and wing armies) that stand on the map with no
/// order at all, holds first: the ones the HANDOVER draws before the rest of the prepare. Pure.
fn orderless_first<'a>(units: &'a [Unit], roster: &Value) -> Vec<&'a Unit> {
    let bare =
        |u: &&Unit| army_row(roster, &u.name).is_some() && orders(roster, &u.name).is_empty();
    let mut out: Vec<&Unit> = units
        .iter()
        .filter(|u| u.role == Role::Hold)
        .filter(bare)
        .collect();
    out.extend(
        units
            .iter()
            .filter(|u| matches!(u.role, Role::Mobile | Role::Wing))
            .filter(bare),
    );
    out
}

#[allow(clippy::too_many_arguments)]
fn prepare(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    id: &str,
    op: &Value,
    units: &[Unit],
    group: Option<&str>,
    roster: &Value,
    wars: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    // exercising divisions lose organisation: an owned army stops before its war
    let training: Vec<String> = units
        .iter()
        .filter(|u| !matches!(u.role, Role::Group | Role::Hold))
        .map(|u| u.name.clone())
        .chain(units.iter().flat_map(|u| u.members.iter().cloned()))
        .filter(|a| army_row(roster, a).is_some_and(|r| r["exercising"] == json!(true)))
        .collect();
    if !training.is_empty() && !state.skipped(now, "opex", id) {
        state.skip(now, "opex", id, DAY);
        let line = order(
            state,
            tools,
            lease,
            id,
            &format!("stop exercises of {}", training.join(", ")),
            "hoi4_army_exercise",
            json!({"armies": training, "on": false}),
        )?;
        return Ok(Some(line));
    }
    // the group: formed when its line armies stand in none; formed again with every line army
    // when one of them stands outside it before the war (g17m, 19 Nov 2026: the group was made in
    // 1936 of the two line armies that existed, Armee Süd formed later and stood outside it on
    // the group's war day, with no front and no planning bonus). The game keeps the fronts and
    // planning of a regrouped army (probe rp2).
    // With `regroup_at_war: true` the regroup also runs while the country fights someone else
    // (Germany stays at war with Britain after Poland: without it the armies that were not in the
    // group for Poland never join it for France or the USSR): it runs while the OPERATION's
    // enemies are not at war with us, takes an army standing in another group too, and never
    // moves an army another running operation owns or one standing in contact with an enemy
    // (its states on a border with a country at war with us, or across it).
    // the split of two groups needs the front states' map centres
    if op["group_cap"].is_i64() {
        let mut tags: Vec<String> = units.iter().map(|u| u.enemy.clone()).collect();
        tags.push(player(tools, plan));
        learn_centres(state, tools, &tags);
    }
    let at_war_regroup = op["regroup_at_war"] == json!(true);
    let line_armies: Vec<&Unit> = units.iter().filter(|u| u.role == Role::Line).collect();
    let line_names: Vec<String> = line_armies.iter().map(|u| u.name.clone()).collect();
    let parts = split_parts(state, op, roster, &line_names);
    if let Some((_, low, high)) = &parts {
        for (part, side) in [(low, 1), (high, 2)] {
            for n in part {
                state.done.insert(key(id, &format!("side:{n}")), side);
            }
        }
    }
    // (whether the operation's war has begun: see LATE ARMIES JOIN AT WAR below)
    let before_execution = !state.done.contains_key(&key(id, "exec"))
        && !op["execute_on"].is_null()
        && !holds(state, tools, &op["execute_on"], now);
    // at war, never an army another operation owns (a late army joins only its own group)
    let war_now = state.war_active;
    let movable = |name: &str| -> bool {
        if at_war_regroup {
            !owned_elsewhere(state, id, name) && !in_contact(roster, wars, name)
        } else {
            !war_now || !owned_elsewhere(state, id, name)
        }
    };
    // AN OPERATION'S ARMY IN ANOTHER GROUP IS OUTSIDE ITS GROUP, in peace too (S1936, 11 Dec
    // 2026: the structure step put Mitte Brandenburg into a theatre group of its own, Army Group 2,
    // while Armee Süd stood in Army Group 1; only an army in no group counted as outside, so the
    // operation went to war under two marshals and two fronts). At war only with
    // `regroup_at_war` (and `movable` keeps out any army in contact or another operation's).
    let outside_of = |r: &Value| -> bool {
        if at_war_regroup || !war_now {
            match group {
                Some(_) => r["army_group"].as_str() != group,
                None => r["army_group"].is_null(),
            }
        } else {
            r["army_group"].is_null()
        }
    };
    // a surplus another operation released early to this one joins the group with them
    let released: Vec<String> = released_to_group(state, id, op)
        .iter()
        .map(|h| resolve(state, h))
        .chain(joined_armies(state, id))
        .collect();
    let outside = line_armies
        .iter()
        .map(|u| &u.name)
        .chain(released.iter())
        .any(|n| army_row(roster, n).is_some_and(outside_of) && movable(n));
    // a reserve row's army (not yet released) the source left inside the operation's group: the
    // group's front holds it on the line whatever its own orders say (w43n1, 23 Nov 2026: Armee
    // Süd's 20 divisions stayed on the Dutch border in Army Group 1 after its orders were cleared
    // and its march read back), so the group is formed again from the line armies alone
    let held_back: Vec<String> = reserve_names(state, op, roster)
        .into_iter()
        .filter(|n| !released.contains(n))
        .collect();
    let reserve_inside = group.is_some()
        && held_back
            .iter()
            .any(|n| army_row(roster, n).is_some_and(|r| r["army_group"].as_str() == group));
    let outside = outside || reserve_inside;
    let regroup_key = key(id, "group_again");
    let regroups = state.done.get(&regroup_key).copied().unwrap_or(0);
    // LATE ARMIES JOIN AT WAR: until the operation executes (its `execute_on` not yet holding),
    // its group takes the line armies the layout formed after it, at war too (p10a, 5 Dec 2026: op_france formed Army Group 1 on
    // 1939.09.27 from West Süd and Army 1; the layout formed Armee Weißrussland on 09.28 and
    // Armee Rhein on 09.29, Germany stayed at war with France and Britain, and both stood
    // outside the group to the end, without a field marshal or the group's front)
    let calm = if at_war_regroup {
        let fighting = war_tags(wars);
        !strings(op, "enemies").iter().any(|e| fighting.contains(e))
    } else {
        !state.war_active || before_execution
    };
    let regroup = group.is_some() && outside && calm && regroups < 3;
    // TWO GROUPS (`group_cap`): each half of the line armies is formed into its own group, one
    // group order per call; the single-group regroup never runs for a split operation
    if let Some((_, low, high)) = &parts {
        let tries_key = key(id, "split_again");
        let tries = state.done.get(&tries_key).copied().unwrap_or(0);
        for part in [low, high] {
            if part.len() < 2 || part_formed(roster, part, &line_names).is_some() {
                continue;
            }
            let fresh = part.iter().all(|n| group_of(roster, n).is_none());
            if !(calm || fresh)
                || tries >= 6
                // a group of the operation's own line armies is re-formed while its enemies are
                // at peace even when a division stands beside a country at war: the contact guard
                // kept the second group from forming for good (its army's front piece touched the
                // French border state 42: w42u, 23 Nov 2026); never an army another operation owns
                || !part
                    .iter()
                    .all(|n| if calm { !owned_elsewhere(state, id, n) } else { movable(n) })
                || state.skipped(now, "opgrp", id)
            {
                break;
            }
            let names = part.clone();
            state.skip(now, "opgrp", id, 2 * DAY);
            state.done.insert(tries_key, tries + 1);
            let line = order(
                state,
                tools,
                lease,
                id,
                &format!("form one of the two groups of {}", names.join(", ")),
                "hoi4_army_group_create",
                json!({"armies": names}),
            )?;
            return Ok(Some(line));
        }
    }
    if parts.is_none()
        && (group.is_none() || regroup)
        && line_armies.len() >= 2
        && !state.skipped(now, "opgrp", id)
    {
        let joins = |n: &str| -> bool {
            !held_back.iter().any(|h| h == n)
                && army_row(roster, n).is_some_and(|r| {
                    (outside_of(r) && movable(n)) || (regroup && r["army_group"].as_str() == group)
                })
        };
        let mut names: Vec<String> = line_armies.iter().map(|u| u.name.clone()).collect();
        let planned = list(plan, "army_group")
            .iter()
            .find(|g| item_id(g).as_deref() == op["group"].as_str());
        // a plan group may list armies a LATER operation adds (op_sov's five line armies): one
        // that this operation orders in another role (a hold, a wing, a mobile formation) keeps
        // that role (bed c41d, 23 Nov 2026: the Westwall hold's army joined the Polish group, the
        // hold front kept no division and France walked in)
        let other_role: HashSet<&str> = units
            .iter()
            .filter(|u| !matches!(u.role, Role::Line | Role::Group))
            .flat_map(|u| {
                std::iter::once(u.name.as_str()).chain(u.members.iter().map(String::as_str))
            })
            .collect();
        let mut hints: Vec<String> = planned
            .map(|g| strings(g, "armies"))
            .unwrap_or_default()
            .into_iter()
            .filter(|h| !other_role.contains(resolve(state, h).as_str()))
            .collect();
        hints.extend(released);
        for hint in hints {
            let n = resolve(state, &hint);
            if joins(&n) && !names.contains(&n) {
                names.push(n);
            }
        }
        names.retain(|n| joins(n));
        if names.len() >= 2 {
            state.skip(now, "opgrp", id, 2 * DAY);
            if regroup {
                state.done.insert(regroup_key, regroups + 1);
            }
            let line = order(
                state,
                tools,
                lease,
                id,
                &format!("form the group of {}", names.join(", ")),
                "hoi4_army_group_create",
                json!({"armies": names}),
            )?;
            return Ok(Some(line));
        }
    }
    let mut tags: Vec<String> = units.iter().map(|u| u.enemy.clone()).collect();
    tags.push(player(tools, plan));
    learn_centres(state, tools, &tags);
    // the group's one offensive at the far side of what must fall, computed once in peace
    if group.is_some() && war_tags(wars).is_empty() {
        if let Some(far) = learn_deep(state, tools, id, op, &strings(op, "enemies")) {
            let share = state
                .done
                .get(&key(id, "deep_share"))
                .map_or(DEEP_SHARE, |v| *v as f64 / 100.0);
            let line = format!(
                "operation {id}: the group's one offensive runs at the far line {far:?} (behind {:.0}% of the enemy's victory points)",
                share * 100.0
            );
            state.op_notes.insert(id.to_string(), line.clone());
            return Ok(Some(line));
        }
    }
    // 1. a line army, and an army of a hold group, carries no orders of its own (it would
    //    ignore its group's front): cleared once; a group front drawn while one still had its
    //    own orders is cleared too and drawn again with every army on it
    let mut sets: Vec<(String, Vec<String>)> = units
        .iter()
        .filter(|u| u.role == Role::Group && u.side.is_some())
        .map(|u| (u.name.clone(), u.members.clone()))
        .collect();
    if let Some(g) = group.filter(|_| sets.is_empty()) {
        sets.push((
            g.to_string(),
            units
                .iter()
                .filter(|u| u.role == Role::Line)
                .map(|u| u.name.clone())
                .collect(),
        ));
    }
    for h in units
        .iter()
        .filter(|u| u.role == Role::Hold && !u.members.is_empty())
    {
        sets.push((h.name.clone(), h.members.clone()));
    }
    for (g, members) in sets {
        for m in members {
            let k = key(id, &format!("clr:{m}"));
            if orders(roster, &m).is_empty() || state.done.contains_key(&k) {
                continue;
            }
            state.done.insert(k, now);
            if has_front(roster, &g) {
                state.done.insert(key(id, &format!("regroup:{g}")), 0);
            }
            let line = order(
                state,
                tools,
                lease,
                id,
                &format!("clear the own orders of {m} (it fights on the front of {g})"),
                "hoi4_army_plan",
                json!({"army": m, "clear_orders": true}),
            )?;
            return Ok(Some(line));
        }
        let rk = key(id, &format!("regroup:{g}"));
        if state.done.get(&rk) == Some(&0) {
            state.done.insert(rk, 1);
            let line = order(
                state,
                tools,
                lease,
                id,
                &format!("clear {g} (drawn while an army had own orders): drawn again"),
                "hoi4_army_plan",
                json!({"army": g, "clear_orders": true}),
            )?;
            return Ok(Some(line));
        }
    }
    // THE MARCH FIRST (g17n, 23 Nov 2026): a strike formation's march is one whole-army move every
    // two game days; behind a group front or offensive that kept failing it got no turn from
    // October to May and the armour stood in Bohemia and Slovakia on the day of the war in the West.
    // It goes before the group's draws now (it costs them one tick in two days).
    // a strike formation marches to its start state (its `front.own_states`, first) before
    // the war, at once after its assembly and before the fronts are drawn (the march is game
    // days, the drawing real seconds: drawn first, the march began 12 days into the bed's prepare
    // and the declaration came 6-9 days late, rd2-rd6 19 Nov 2026): assembled where its divisions stood, the column began the war three to eleven
    // days' march from its first objective (qc1/qc2, 19 Nov 2026: Panzergruppe Ost formed in
    // Pomerania for a Lodz row and went by the Danzig corridor). Until it stands there the
    // operation is not ready (the declaration waits, at most its own cap).
    // before the war on the OPERATION's enemies: a hold's enemy may be at war already (the
    // Westwall hold faces France from September 1939: with it counted, no march ever went out and
    // both Panzergruppen stood in Poland and Slovakia until the war in the West, g17n and w42s)
    let op_enemies = strings(op, "enemies");
    if !war_tags(wars).iter().any(|t| op_enemies.contains(t)) {
        let mut supply: Option<Value> = None;
        for u in units.iter().filter(|u| u.role == Role::Strike || u.spear) {
            if u.own_states.is_empty() {
                continue;
            }
            let Some(row) = army_row(roster, &u.name) else {
                continue;
            };
            let total = row["division_count"].as_i64().unwrap_or(0).max(1);
            // a formation with its own front walks to it with the plan: a manual move on top
            // costs planning (PLAYER_ORDER_PLANNING_DECAY) and moves nothing the front does not
            if has_front(roster, &u.name) {
                continue;
            }
            // THE ASSEMBLY SPREADS BY ROOM (builder 283c): the column arrives in time but spread
            // over its own states by the same room rule as stationing (`station_rooms`: a state
            // carries what its tightest province carries), never piled into the first state
            // (pr9b, 1939.07-08: Panzergruppe Ost marching to 67 and Army 2 to 63 stood in the
            // overdrawn provinces the stack measure flagged)
            let read = supply.get_or_insert_with(|| {
                tools.call("hoi4_supply", &json!({})).unwrap_or(Value::Null)
            });
            let to = march_states(read, &u.name, &u.own_states, total as usize);
            let there: i64 = to
                .iter()
                .map(|s| row["states"][s.to_string()].as_i64().unwrap_or(0))
                .sum();
            if there * 2 >= total {
                continue;
            }
            // the spread order stands (its area reads back): the column is on its way, nothing is
            // sent again (pr9b: the march to 67 was re-sent every 2 game days while the column
            // walked, and its move budget, 3 in 10 days, refused it on the declaration's eve)
            if to.len() > 1 {
                let mut have = area_states(row);
                have.sort_unstable();
                let mut want = to.clone();
                want.sort_unstable();
                if have == want {
                    continue;
                }
            }
            state.skip(now, "opasm", &format!("march:{}", u.name), DAY / 2);
            // one march order per two GAME days: in the paused setup the column cannot move, and
            // a retry timer that ran on the wall clock sent the same march three times in
            // seconds until the move budget refused it (s7n, 24 Nov 2026)
            let mk = key(id, &format!("marched:{}", u.name));
            if state.skipped(now, "opmarch", &u.name)
                || state.done.get(&mk).is_some_and(|at| now - *at < 2 * DAY)
            {
                continue;
            }
            state.done.insert(mk, now);
            state.skip(now, "opmarch", &u.name, 2 * DAY);
            let line = if to.len() > 1 {
                order(
                    state,
                    tools,
                    lease,
                    id,
                    &format!(
                        "{} marches to its start states {to:?}, spread by their room",
                        u.name
                    ),
                    "hoi4_army_area_defense",
                    json!({"army": u.name, "states": to}),
                )?
            } else {
                order(
                    state,
                    tools,
                    lease,
                    id,
                    &format!("{} marches to its start state {}", u.name, to[0]),
                    "hoi4_army_move",
                    json!({"army": u.name, "state_id": to[0]}),
                )?
            };
            return Ok(Some(line));
        }
    }
    // a wing or mobile army still standing in a game group of its own (left over from an older
    // group) fights on that group's front, its own front gets no division: the old group's
    // orders are cleared once (w42x, 23 Nov 2026: Armee Pommern's wing front held 0 divisions,
    // its 23 stood on its old group's front, which had no arrow)
    for u in units
        .iter()
        .filter(|u| matches!(u.role, Role::Wing | Role::Mobile))
    {
        let Some(g) = army_row(roster, &u.name)
            .and_then(|r| r["army_group"].as_str())
            .map(str::to_string)
        else {
            continue;
        };
        let k = key(id, &format!("wingclr:{g}"));
        if Some(g.as_str()) == group || !has_front(roster, &g) || state.done.contains_key(&k) {
            continue;
        }
        state.done.insert(k, now);
        let line = order(
            state,
            tools,
            lease,
            id,
            &format!(
                "clear {g} (its army {} fights as a wing on its own front)",
                u.name
            ),
            "hoi4_army_plan",
            json!({"army": g, "clear_orders": true}),
        )?;
        return Ok(Some(line));
    }
    // 2. the group's front and its offensive FIRST, before any assembly, march or commander: the
    // planning bonus grows only while the line stands (PLANNING_GAIN 0.02 a day, the cap 0.3
    // and more from doctrines and the marshal), and the attack is the battle plan executed
    // with that bonus (the owner's war model, 19 Nov 2026). Drawn after the assembly and the
    // marches (rs5/rs6) the group's line stood six game days later.
    let fighting = war_tags(wars);
    for u in units.iter().filter(|u| u.role == Role::Group) {
        let one = key(id, &format!("one:{}:{}", u.name, line_tag(&u.line)));
        let line = match state.done.get(&one) {
            Some(first) => vec![*first],
            None => u.line.clone(),
        };
        let peace = !fighting.contains(&u.enemy);
        if let Some(line) = reconcile(state, tools, id, u, &line, roster, wars, lease, now, peace)?
        {
            return Ok(Some(line));
        }
    }
    // HANDOVER: while the country is at war, an army of this operation that carries no order at
    // all (the operation it fought in ended: the capitulation took its fronts with it) gets its
    // own front here before any assembly, marshal or commander order (t1939k, 24 Nov 2026: after
    // Poland fell six armies stood without an order 5-10 days while the next operation's prepare
    // shuffled divisions and named commanders first; an orderless army at war fights only where
    // each division wanders)
    if state.war_active {
        for u in orderless_first(units, roster) {
            let one = key(id, &format!("one:{}:{}", u.name, line_tag(&u.line)));
            let line = match state.done.get(&one) {
                Some(first) => vec![*first],
                None => u.line.clone(),
            };
            let peace = !fighting.contains(&u.enemy);
            if let Some(line) =
                reconcile(state, tools, id, u, &line, roster, wars, lease, now, peace)?
            {
                return Ok(Some(line));
            }
        }
    }
    // ASSEMBLE: a mobile formation gathers its templates' divisions out of the other armies
    if let Some(line) = assemble(state, tools, id, op, units, roster, lease, now)? {
        return Ok(Some(line));
    }
    // `marshals`: a group of the operation without a field marshal (a regroup or the second group
    // of a split makes a new game group, and a new group has none) gets the first named general
    // who leads no other group (hoi4_army_commander promotes him; its command power is waited for)
    let names = strings(op, "marshals");
    if !names.is_empty() {
        let leading: Vec<String> = list(roster, "army_groups")
            .iter()
            .filter_map(|g| g["field_marshal"].as_str().map(str::to_string))
            .collect();
        for u in units.iter().filter(|u| u.role == Role::Group) {
            let Some(row) = group_row(roster, &u.name) else {
                continue;
            };
            if !row["field_marshal"].is_null() || state.skipped(now, "opfm", &u.name) {
                continue;
            }
            // an unassigned field marshal before any promotion: the named ones first, then the
            // country's best free one, a named general (promoted for 40 command power) only when
            // no field marshal is free (owner, 23 Nov 2026; plan_military::marshal_pick)
            let free_names: Vec<String> = names
                .iter()
                .filter(|n| !leading.contains(n))
                .cloned()
                .collect();
            let picked = tools
                .call("hoi4_commanders", &json!({}))
                .ok()
                .and_then(|read| {
                    let tag = super::plan_formations::country_tag(state, tools, plan);
                    super::plan_military::marshal_pick(
                        list(&read, "commanders"),
                        &tag,
                        &free_names,
                        &|_| false,
                    )
                    .map(|(g, _)| g)
                });
            let Some(general) = picked.or_else(|| free_names.first().cloned()) else {
                state.op_notes.insert(
                    format!("{id}:{}", u.name),
                    format!(
                        "{}: no field marshal (every name of `marshals` leads a group)",
                        u.name
                    ),
                );
                continue;
            };
            state.skip(now, "opfm", &u.name, 7 * DAY);
            let line = order(
                state,
                tools,
                lease,
                id,
                &format!("{general} commands {} (field marshal)", u.name),
                "hoi4_army_commander",
                json!({"army": u.name, "general": general}),
            )?;
            return Ok(Some(line));
        }
    }
    // a formation's named commander where none leads
    for f in list(op, "formations") {
        let name = resolve(state, text(&f["army"]));
        let Some(general) = f["commander"].as_str().filter(|g| !g.is_empty()) else {
            continue;
        };
        let leaderless = army_row(roster, &name).is_some_and(|r| r["commander"].is_null());
        if leaderless && !state.skipped(now, "opgen", &name) {
            state.skip(now, "opgen", &name, 7 * DAY);
            let line = order(
                state,
                tools,
                lease,
                id,
                &format!("{general} commands {name}"),
                "hoi4_army_commander",
                json!({"army": name, "general": general}),
            )?;
            return Ok(Some(line));
        }
    }
    // 2-4. the holds first (a hold stands before any attack is drawn: qb2, 19 Nov 2026, the
    // West hold was still undrawn when the declaration's wait ran out and France took three
    // states in a week), then the group, then mobile and wing armies
    let mut ordered: Vec<&Unit> = units.iter().filter(|u| u.role == Role::Hold).collect();
    ordered.extend(units.iter().filter(|u| u.role == Role::Group));
    ordered.extend(
        units
            .iter()
            .filter(|u| matches!(u.role, Role::Mobile | Role::Wing)),
    );
    // a unit already at war with its enemy prepares by the war's rules (it15, 18 Nov 2026:
    // Italy starts at war with Ethiopia; the peace rules cleared every offensive that read back
    // over two of the line's three states until the draws ran out, and nothing ever executed)
    for u in ordered {
        // a line that would not draw is drawn one state at a time, its first state first
        let one = key(id, &format!("one:{}:{}", u.name, line_tag(&u.line)));
        let line = match state.done.get(&one) {
            Some(first) => vec![*first],
            None => u.line.clone(),
        };
        let peace = !fighting.contains(&u.enemy);
        if let Some(line) = reconcile(state, tools, id, u, &line, roster, wars, lease, now, peace)?
        {
            return Ok(Some(line));
        }
    }
    // the reserves' standing orders, after every front
    if let Some(line) = reserves(state, tools, id, op, group, roster, wars, lease, now)? {
        return Ok(Some(line));
    }
    // 5. execution mode, once per attacker
    if let Some(mode) = op["execution"]
        .as_str()
        .filter(|m| matches!(*m, "careful" | "rush"))
    {
        for u in units.iter().filter(|u| attacker(u)) {
            let k = key(id, &format!("mode:{}", u.name));
            if state.done.contains_key(&k) || orders(roster, &u.name).is_empty() {
                continue;
            }
            state.done.insert(k, now);
            let line = order(
                state,
                tools,
                lease,
                id,
                &format!("{mode} mode for {}", u.name),
                "hoi4_army_plan",
                json!({"army": u.name, "mode": mode}),
            )?;
            return Ok(Some(line));
        }
    }
    Ok(None)
}

/// One unit's wanted orders against the read-back: a front, then (attackers) an offensive that
/// covers `line`. A wrong offensive is cleared and drawn again at most REDRAWS times per line
/// (in peace; at war a missed line is drawn again over the standing front).
#[allow(clippy::too_many_arguments)]
fn reconcile(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    u: &Unit,
    line: &[i64],
    roster: &Value,
    wars: &Value,
    lease: &str,
    now: GameHour,
    peace: bool,
) -> Result<Option<String>> {
    if state.skipped(now, "opdraw", &u.name) {
        return Ok(None);
    }
    if army_row(roster, &u.name).is_none() && group_row(roster, &u.name).is_none() {
        state.op_notes.insert(
            format!("{id}:{}", u.name),
            format!("{} is not on the map", u.name),
        );
        return Ok(None);
    }
    let clicked = key(id, &format!("lastclick:{}", u.name));
    if has_front(roster, &u.name) {
        // a front that read back starts its click's count afresh: a front the game removes later
        // (its segment's border gone as the line moves) is drawn again, never left orderless by
        // the draws an earlier loss used (t1939j, 24 Nov 2026: Panzergruppe Ost's click had four
        // draws from two losses and the formation stood without an order to the capitulation)
        if let Some(c) = state.done.remove(&clicked) {
            state
                .done
                .remove(&key(id, &format!("fronts:{}:{c}", u.name)));
        }
    } else {
        // NO LAND BORDER, NO LAND FRONT: against a country we touch nowhere by land (the borders
        // read names no state of it) the game refuses every front ('no_border'); the landing
        // carries that war (the invasion step restarts an aborted one) and the front is drawn
        // once a beachhead makes the border (c11n, 6 Dec 2026: op_weser_nor drew 'front ...
        // no_border' against Norway every day 05.16-05.30)
        if no_land_border(wars, &u.enemy) {
            state.op_notes.insert(
                format!("{id}:{}", u.name),
                format!(
                    "{}: no land border with {}: no front; the landing carries this war",
                    u.name, u.enemy
                ),
            );
            state.skip(now, "opdraw", &u.name, DAY);
            return Ok(None);
        }
        // at war the front is clicked at the line to take: the nearest highlighted border there
        // is the contact line, not the pre-war border; then the contact state nearest the army
        // itself, then the line's first state: a click whose draws ran out gives way to the next
        let candidates: Vec<i64> = if peace {
            click_state(state, wars, u)
                .into_iter()
                .chain(line.first().copied())
                .collect()
        } else {
            let stands: Vec<i64> = army_row(roster, &u.name)
                .and_then(|r| r["states"].as_object())
                .map(|m| m.keys().filter_map(|k| k.parse().ok()).collect())
                .unwrap_or_default();
            contact_state(state, wars, &u.enemy, line)
                .into_iter()
                .chain(contact_state(state, wars, &u.enemy, &stands))
                .chain(line.first().copied())
                .chain(click_state(state, wars, u))
                .collect()
        };
        let count = |state: &State, c: i64| {
            state
                .done
                .get(&key(id, &format!("fronts:{}:{c}", u.name)))
                .copied()
                .unwrap_or(0)
        };
        let Some(click) = candidates
            .iter()
            .copied()
            .find(|c| count(state, *c) < 3 * REDRAWS)
        else {
            if !candidates.is_empty() {
                state.op_notes.insert(
                    format!("{id}:{}", u.name),
                    format!(
                        "{}: no front reads back at any of {candidates:?} after {} draws each",
                        u.name,
                        3 * REDRAWS
                    ),
                );
            }
            return Ok(None);
        };
        // the draws are counted per clicked state: a plan edit that moves the click (or a click
        // the operation chose again) draws afresh (g17n, 23 Nov 2026: six refused clicks at a state
        // that does not touch the border used the count up for good and the edited click was
        // never sent); `fronts:<unit>` keeps the count of the latest click
        let fk = key(id, &format!("fronts:{}:{click}", u.name));
        let fronts = count(state, click);
        state.done.insert(clicked, click);
        state.done.insert(fk, fronts + 1);
        state
            .done
            .insert(key(id, &format!("fronts:{}", u.name)), fronts + 1);
        // at war a mobile or wing army's front is the segment of the own border state it stands
        // in, facing its line (a spearhead's short front), not the plain click that takes the
        // whole border (w43r1, 23 Nov 2026: both Panzergruppen and the Belgian wing each drew a
        // front over the whole Belgian border, 16 divisions in one Ardennes province). A segment
        // the game refused once in this operation gives way to the plain click AT ONCE, in the
        // same call: an army without a front fights nowhere (t1939j, 24 Nov 2026: four segment
        // drags at war refused one by one, each followed by a rest, Panzergruppe Ost stood
        // without an order for days each time)
        let segfail = key(id, &format!("segfail:{}", u.name));
        let stand = (!peace && matches!(u.role, Role::Mobile | Role::Wing))
            .then(|| standing_border_state(roster, wars, &u.enemy, &u.name))
            .flatten()
            .filter(|_| fronts < 2 && !state.done.contains_key(&segfail));
        let args = match stand {
            Some(own) => json!({"army": u.name, "state_id": click, "from_state": own}),
            None => front_args(u, click, peace),
        };
        let args = command_front(state, id, u, args);
        let mut line = order(
            state,
            tools,
            lease,
            id,
            &format!(
                "front of {} near state {click}{}",
                u.name,
                stand.map_or(String::new(), |s| format!(" from {s}"))
            ),
            "hoi4_army_front",
            args,
        )?;
        if state.last_ok == Some(false) && stand.is_some() {
            state.done.insert(segfail, now);
            let args = command_front(state, id, u, front_args(u, click, peace));
            let plain = order(
                state,
                tools,
                lease,
                id,
                &format!("front of {} near state {click}", u.name),
                "hoi4_army_front",
                args,
            )?;
            line = format!("{line}; {plain}");
        }
        // a front by command that did not read back is drawn by the mouse in the same call (an
        // army without a front fights nowhere)
        if state.last_ok == Some(false) && by_cmd(state, id) {
            let plain = order(
                state,
                tools,
                lease,
                id,
                &format!("front of {} near state {click} (by the mouse)", u.name),
                "hoi4_army_front",
                front_args(u, click, peace),
            )?;
            line = format!("{line}; {plain}");
        }
        if state.last_ok == Some(false) {
            state.skip(now, "opdraw", &u.name, 2);
        }
        return Ok(Some(line));
    }
    // an army's front no division stands on (its divisions were bound to an older group's front,
    // w42x, 23 Nov 2026) is cleared and drawn again, at most REDRAWS times
    if peace && army_row(roster, &u.name).is_some() {
        let total = army_row(roster, &u.name)
            .and_then(|r| r["division_count"].as_i64())
            .unwrap_or(0);
        let counts: Vec<Option<i64>> = orders(roster, &u.name)
            .iter()
            .filter(|o| o["kind"] == json!("front"))
            .map(|o| o["divisions"].as_i64())
            .collect();
        let empty = !counts.is_empty() && counts.iter().all(|c| *c == Some(0));
        let ek = key(id, &format!("emptyfront:{}", u.name));
        let n = state.done.get(&ek).copied().unwrap_or(0);
        if total > 0 && empty && n < REDRAWS {
            state.done.insert(ek, n + 1);
            let out = order(
                state,
                tools,
                lease,
                id,
                &format!(
                    "clear {} (no division stands on its front): drawn again",
                    u.name
                ),
                "hoi4_army_plan",
                json!({"army": u.name, "clear_orders": true}),
            )?;
            return Ok(Some(out));
        }
    }
    // (a mobile army too: a plan that moves the armour's start state redraws its front there,
    // w43g1, 23 Nov 2026: Panzergruppe Ost kept its Rheinland front after the plan moved it to
    // Emsland)
    // a side on its own country's border whose front stands on another piece (a group kept from
    // before the split, its front on the other country's border: w42u, 23 Nov 2026) is cleared
    // and drawn again on its own piece, at most REDRAWS times. Any group or wing with own states
    // too: a group front clicked near an army still standing elsewhere took the next country's
    // highlight and stood on [42,51] against Belgium for months while its offensive into Holland
    // was refused (w42y/w42za, 23 Nov 2026)
    if peace
        && !u.own_states.is_empty()
        && (u.own_enemy || matches!(u.role, Role::Group | Role::Wing | Role::Mobile))
    {
        let fronts: Vec<&Value> = orders(roster, &u.name)
            .iter()
            .filter(|o| o["kind"] == json!("front"))
            .collect();
        let off_piece = !fronts.is_empty()
            && fronts.iter().all(|o| {
                let st = ints(&o["line"]["states"]);
                !st.is_empty() && !st.iter().any(|s| u.own_states.contains(s))
            });
        let ck = key(id, &format!("offpiece:{}", u.name));
        let n = state.done.get(&ck).copied().unwrap_or(0);
        if off_piece && n < REDRAWS {
            state.done.insert(ck, n + 1);
            let out = order(
                state,
                tools,
                lease,
                id,
                &format!(
                    "clear {} (its front stands off its own piece {:?}): drawn again",
                    u.name, u.own_states
                ),
                "hoi4_army_plan",
                json!({"army": u.name, "clear_orders": true}),
            )?;
            return Ok(Some(out));
        }
    }
    if u.role == Role::Hold || line.is_empty() {
        return Ok(None);
    }
    if covers(roster, u, line) && owed_armies(state, id, &u.name).is_empty() {
        return Ok(None);
    }
    let tag = line
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join("-");
    let stale = !line_offensives(state, id, roster, &u.name).is_empty();
    let k = key(id, &format!("redraw:{}:{tag}", u.name));
    let redraws = state.done.get(&k).copied().unwrap_or(0);
    // REPLACE, NEVER ADD (`replace_arrows`): an arrow that misses the line goes on its own (the
    // bar's delete tool on that arrow), so the front and its planning bonus stay and the new
    // arrow is the front's only one; the game gives a second arrow on one front no divisions
    // (spr1; b38g, 19 Nov 2026: the opening arrow kept all 56 divisions for weeks and the phase
    // line's arrow had none). At war, when the delete does not read back, the unit's orders are
    // cleared once and the front and the arrow drawn again.
    // BY COMMAND (`orders_by: "command"`): an arrow that misses the line gets the line's
    // provinces as its new path (the in-process set-path keeps the order's id, its divisions and
    // their planning bonus): never a delete and a new arrow, never a clear in peace
    if stale && by_cmd(state, id) {
        let rk = key(id, &format!("repath:{}:{tag}", u.name));
        let tries = state.done.get(&rk).copied().unwrap_or(0);
        let miss: Option<i64> = line_offensives(state, id, roster, &u.name)
            .into_iter()
            .find(|off| !aims(u, off, line))
            .and_then(|off| off["id"].as_i64());
        if let Some(oid) = miss.filter(|_| tries < REDRAWS) {
            let provinces = command_provinces(tools, u, line);
            if !provinces.is_empty() {
                state.done.insert(rk, tries + 1);
                let mut args = json!({"army": u.name,
                    "state_id": if u.spear { line[line.len() - 1] } else { line[0] },
                    "target_provinces": provinces, "replace_order": oid});
                if u.spear {
                    args["spearhead"] = json!(true);
                }
                let out = order(
                    state,
                    tools,
                    lease,
                    id,
                    &format!(
                        "new path for {}'s order {oid}: the line {tag} (by command; the order and its planning stay)",
                        u.name
                    ),
                    "hoi4_army_offensive",
                    args,
                )?;
                if state.last_ok == Some(false) {
                    state.skip(now, "opdraw", &u.name, 2);
                }
                return Ok(Some(out));
            }
        }
    }
    if stale && !u.spear && op_replaces(state, id) && redraws < REDRAWS {
        let miss: Option<i64> = line_offensives(state, id, roster, &u.name)
            .into_iter()
            .find(|off| !aims(u, off, line))
            .and_then(|off| off["id"].as_i64());
        let nodelete = key(id, &format!("nodelete:{}", u.name));
        if let Some(oid) = miss {
            if !state.done.contains_key(&nodelete) {
                state.done.insert(k, redraws + 1);
                let out = order(
                    state,
                    tools,
                    lease,
                    id,
                    &format!(
                        "delete the arrow {oid} of {} (it misses the line {tag}); the front stays",
                        u.name
                    ),
                    "hoi4_army_plan",
                    json!({"army": u.name, "delete_order": oid}),
                )?;
                if state.last_ok == Some(false) {
                    state.done.insert(nodelete, now);
                    state.skip(now, "opdraw", &u.name, 2);
                }
                return Ok(Some(out));
            }
            if !peace {
                state.done.insert(k, redraws + 1);
                let out = order(
                    state,
                    tools,
                    lease,
                    id,
                    &format!(
                        "clear {} (its arrow misses the line {tag} and would not delete alone): front and arrow drawn again",
                        u.name
                    ),
                    "hoi4_army_plan",
                    json!({"army": u.name, "clear_orders": true}),
                )?;
                return Ok(Some(out));
            }
        }
    }
    // a spearhead's divisions stay on the order they were given (a second arrow on the same front
    // gets none: spr1, 19 Nov 2026): a spear whose order no longer reaches its line is cleared
    // and painted again at war too
    // AT WAR A SPEARHEAD IS RE-AIMED, ITS FRONT STAYS: a spearhead whose line moved on (its state
    // taken, or given up) loses only its arrow (the bar's delete on that arrow), and the next one
    // is painted on the standing front; the unit's orders are never cleared at war (t1939j, 24
    // Nov 2026: each new line cleared Panzergruppe Ost's orders, the front would not draw again
    // where the army stood, and it fought without an order from 24 September to the capitulation)
    // AN EXECUTING SPEARHEAD STAYS while its own target lies ahead: at war a spearhead whose order
    // executes toward a state still on the line is never deleted or painted over (each delete
    // took its divisions off their planning; w92c, 28 Nov 2026: Army 9 was deleted and painted
    // three times, its set-path never took in the running game); one whose target is behind the
    // line (taken) has done its work and gives way to the next
    if stale
        && u.spear
        && !peace
        && line_offensives(state, id, roster, &u.name)
            .iter()
            .any(|off| {
                !aims(u, off, line)
                    && off["executing"] == json!(true)
                    && ints(&off["target"]["states"])
                        .iter()
                        .any(|s| line.contains(s))
            })
    {
        state.op_notes.insert(
            format!("{id}:{}", u.name),
            format!(
                "{}: its spearhead executes off the line {tag}: kept (an executing order is never deleted)",
                u.name
            ),
        );
        return Ok(None);
    }
    if stale && u.spear && !peace && redraws == 0 {
        state.done.insert(k.clone(), 1);
        let nodelete = key(id, &format!("nodelete:{}", u.name));
        let miss: Option<i64> = line_offensives(state, id, roster, &u.name)
            .into_iter()
            .find(|off| !aims(u, off, line))
            .and_then(|off| off["id"].as_i64());
        if let Some(oid) = miss.filter(|_| !state.done.contains_key(&nodelete)) {
            let out = order(
                state,
                tools,
                lease,
                id,
                &format!(
                    "delete the spearhead {oid} of {} (its line is now {tag}); the front stays",
                    u.name
                ),
                "hoi4_army_plan",
                json!({"army": u.name, "delete_order": oid}),
            )?;
            if state.last_ok == Some(false) {
                state.done.insert(nodelete, now);
            }
            return Ok(Some(out));
        }
        // an arrow the game would not delete stays (its divisions keep fighting on the front)
        // and the new spearhead is painted beside it below
    }
    if stale && u.spear && redraws >= 1 && (peace || !nodelete_set(state, id, u)) {
        state
            .done
            .insert(key(id, &format!("nospear:{}", u.name)), now);
        let line = format!(
            "operation {id}: the spearhead of {} misses the line {tag}: its own offensive line instead",
            u.name
        );
        state.op_notes.insert(id.to_string(), line.clone());
        return Ok(Some(line));
    }
    if stale && peace {
        if redraws >= REDRAWS && line.len() >= 2 {
            // o1f: the stroke Lodz-Warsaw read back over Gdynia twice; one state at a time
            state
                .done
                .insert(key(id, &format!("one:{}:{tag}", u.name)), line[0]);
            let line = format!(
                "operation {id}: the line {tag} of {} misses after {REDRAWS} redraws: one state at a time, {} first",
                u.name, line[0]
            );
            state.op_notes.insert(id.to_string(), line.clone());
            return Ok(Some(line));
        }
        if redraws >= REDRAWS {
            state.op_notes.insert(
                format!("{id}:{}", u.name),
                format!(
                    "{}: offensive misses the line {tag} after {REDRAWS} redraws",
                    u.name
                ),
            );
            return Ok(None);
        }
        state.done.insert(k, redraws + 1);
        let line = order(
            state,
            tools,
            lease,
            id,
            &format!("clear {} (offensive misses the line {tag})", u.name),
            "hoi4_army_plan",
            json!({"army": u.name, "clear_orders": true}),
        )?;
        return Ok(Some(line));
    }
    // AN ARROW THE GAME DREW ELSEWHERE IS KEPT AT WAR: a draw that read back Diverged left an
    // arrow into enemy land; it executes (EVERY ARROW EXECUTES) and no further arrow is added on
    // the same front for the same line. t1939n (27 Nov 2026): Army Group 2's stroke at Gelderland
    // came back over Antwerp four times; each draw added an arrow that took the group's 37
    // divisions off the executing one and none of them executed
    let kept = key(id, &format!("kept:{}:{tag}", u.name));
    if !peace && stale && state.done.contains_key(&kept) {
        return Ok(None);
    }
    // NO SECOND SPEARHEAD BESIDE AN UNDELETABLE ONE: at war, when the game would not delete a
    // spearhead's executing arrow, a new spearhead painted beside it on the same front gets no
    // divisions (spr1) and stands unexecuted: the executing arrow is kept, and its objective goes
    // to the attacker that can take it (`handoff_taker`). p129a (28 Nov 2026): 'delete_order 9'
    // NotApplied, then 'spearhead of Army 7 through 97' drew arrow 386 with 0 divisions, and six
    // executes over 5.3 days could not start it.
    if !peace
        && stale
        && u.spear
        && nodelete_set(state, id, u)
        && line_offensives(state, id, roster, &u.name)
            .iter()
            .any(|off| {
                off["executing"] == json!(true) && off["divisions"].as_i64().unwrap_or(1) > 0
            })
    {
        state.done.insert(kept, now);
        if let Some(t) = line.last() {
            state
                .done
                .entry(key(id, &format!("handoff:{t}")))
                .or_insert(now);
        }
        state.op_notes.insert(
            format!("{id}:{}", u.name),
            format!(
                "{}: its executing spearhead would not delete: kept; no second arrow beside it on the line {tag} (it would get no divisions)",
                u.name
            ),
        );
        return Ok(None);
    }
    let tries = key(id, &format!("draw:{}:{tag}", u.name));
    let n = state.done.get(&tries).copied().unwrap_or(0);
    // at war only the war's own draws count: a stroke drawn once in peace (when the arrow later
    // came off as the front reached its line) is drawn again whole before it is cut to one state
    let wtries = key(id, &format!("wdraw:{}:{tag}", u.name));
    let wn = state.done.get(&wtries).copied().unwrap_or(0);
    if !peace && line.len() >= 2 && wn >= 1 {
        // at war a stroke across several states does not draw on a group front the game has
        // split (e1g1, o1b): the line is taken one state at a time, its first state first. The
        // standing orders are never cleared at war (o1b: a cleared group found no border to
        // click and stood without orders).
        state
            .done
            .insert(key(id, &format!("one:{}:{tag}", u.name)), line[0]);
        let line = format!(
            "operation {id}: the line {tag} does not draw for {}: one state at a time, {} first",
            u.name, line[0]
        );
        state.op_notes.insert(id.to_string(), line.clone());
        return Ok(Some(line));
    }
    if peace && line.len() >= 2 && n >= REDRAWS {
        // in peace too a stroke that will not draw is drawn one state at a time, first the state
        // the front was clicked at (it borders the front): a front with no arrow gains no planning
        // (w43a1, 23 Nov 2026: both Panzergruppen and the Belgian wing stood on the line from
        // October with planning 0.0, their strokes 36-7, 35-977-6 and 34-6 refused four times
        // each; every front with an arrow read 0.36-0.43)
        let first = u
            .click
            .filter(|c| !u.own_states.contains(c))
            .unwrap_or(line[0]);
        state
            .done
            .insert(key(id, &format!("one:{}:{tag}", u.name)), first);
        let line = format!(
            "operation {id}: the line {tag} does not draw for {} in peace: one state at a time, {first} first",
            u.name
        );
        state.op_notes.insert(id.to_string(), line.clone());
        return Ok(Some(line));
    }
    if draws_spent(n, wn, peace) {
        state.op_notes.insert(
            format!("{id}:{}", u.name),
            format!(
                "{}: the line {tag} does not read back after {n} draws ({wn} at war)",
                u.name
            ),
        );
        return Ok(None);
    }
    state.done.insert(tries, n + 1);
    if !peace {
        state.done.insert(wtries, wn + 1);
    }
    let deep = if u.spear {
        Vec::new()
    } else {
        deep_target(state, tools, id, u, line, wars)
    };
    let line_states: Vec<i64> = line.to_vec();
    let stroke_args = offensive_order(&u.name, line, u.anchor, false);
    let args = if u.spear {
        command_spear(
            state,
            tools,
            id,
            u,
            roster,
            line,
            offensive_order(&u.name, &line[line.len() - 1..], None, true),
        )
    } else {
        let mut args = stroke_args.clone();
        if !deep.is_empty() {
            args["target_provinces"] = json!(deep);
            // under the front that holds the most divisions (a plan of several roots names one)
            let front = orders(roster, &u.name)
                .iter()
                .filter(|o| text(&o["kind"]) == "front" && !border_front(state, id, &u.name, o))
                .max_by_key(|o| o["divisions"].as_i64().unwrap_or(0))
                .and_then(|o| o["id"].as_i64());
            if let Some(f) = front {
                args["parent_order"] = json!(f);
            }
        }
        args
    };
    let mut line = order(
        state,
        tools,
        lease,
        id,
        &format!(
            "{} of {} through {tag}{}",
            if u.spear { "spearhead" } else { "offensive" },
            u.name,
            if deep.is_empty() {
                String::new()
            } else {
                format!(" on its far edge ({} provinces by command)", deep.len())
            }
        ),
        "hoi4_army_offensive",
        args,
    )?;
    // a deep line the module or the game did not take is drawn by the stroke in the same call:
    // a front without an offensive gains nothing
    if state.last_ok == Some(false) && !deep.is_empty() && !line.contains("Diverged") {
        let stroke = order(
            state,
            tools,
            lease,
            id,
            &format!("offensive of {} through {tag} (by the stroke)", u.name),
            "hoi4_army_offensive",
            stroke_args,
        )?;
        line = format!("{line}; {stroke}");
    }
    // A ROOT OF ITS OWN AT WAR: an arrow refused at war against the unit's enemy gets a front of
    // its own on that enemy's border section (by command, once a war), so the next draw goes
    // under a root the game binds to the war's section (w101a: Panzergruppe Ost's roots were
    // drawn in peace on the French and Belgian sections of the Rhineland border)
    if state.last_ok == Some(false)
        && !peace
        && by_cmd(state, id)
        && !u.enemy.is_empty()
        && !line_states.is_empty()
        && !line.contains("Diverged")
    {
        let wk = key(id, &format!("warroot:{}:{}", u.name, u.enemy));
        if let std::collections::hash_map::Entry::Vacant(e) = state.done.entry(wk) {
            e.insert(now);
            let mut args = json!({"army": u.name, "state_id": line_states[0], "against": u.enemy});
            if !u.own_states.is_empty() {
                args["own_states"] = json!(u.own_states);
            }
            let root = order(
                state,
                tools,
                lease,
                id,
                &format!(
                    "a front of {} of its own against {} (its arrow was refused at war)",
                    u.name, u.enemy
                ),
                "hoi4_army_front",
                args,
            )?;
            line = format!("{line}; {root}");
            if state.last_ok == Some(true) {
                return Ok(Some(line));
            }
        }
    }
    if state.last_ok == Some(false) {
        // the game drew the stroke to other states: the line is out of this front's reach as it
        // stands; the same stroke waits until the front has moved (s55a, 23 Nov 2026: Panzergruppe
        // Ost's stroke into state 34 went out five times in two weeks, each arrow standing over
        // 18 or 980, five arrows on one front)
        // the receipt reads "action_diverged ... (Diverged)" (t1939n): any Diverged is the game's
        // own drawing elsewhere, not a refusal
        if line.contains("Diverged") {
            if !peace {
                // the arrow it left is kept and executed, never stacked with another
                state.done.insert(kept, now);
            }
            state.skip(now, "opdraw", &u.name, 2 * DAY);
            state.op_notes.insert(
                format!("{id}:{}", u.name),
                format!(
                    "{}: the stroke {tag} is drawn elsewhere by the game ({line}); held 2 days",
                    u.name
                ),
            );
        } else {
            state.skip(now, "opdraw", &u.name, 2);
        }
    }
    Ok(Some(line))
}

/// The operation replaces an arrow that misses its line instead of adding one (`replace_arrows`).
/// Whether the game refused to delete one of the unit's arrows alone in this operation.
fn nodelete_set(state: &State, id: &str, u: &Unit) -> bool {
    state
        .done
        .contains_key(&key(id, &format!("nodelete:{}", u.name)))
}

fn op_replaces(state: &State, id: &str) -> bool {
    state.done.get(&key(id, "replace_arrows")) == Some(&1)
}

/// The states of `ids` the player controls.
fn held(tools: &dyn Tools, me: &str, ids: &[i64]) -> Vec<i64> {
    control(tools, me, ids).0
}

/// The states of `ids` the player controls (the state's controller, or every listed province)
/// and the provinces of `ids` it controls: the line's progress is counted in provinces (o1b: no
/// state of Poland's first line was whole in the first two weeks while the front moved).
fn control(tools: &dyn Tools, me: &str, ids: &[i64]) -> (Vec<i64>, usize) {
    let mut states = Vec::new();
    let mut provinces = 0;
    if me.is_empty() {
        return (states, provinces);
    }
    for id in ids {
        let Ok(read) = tools.call("hoi4_states", &json!({"query": id.to_string()})) else {
            continue;
        };
        let Some(row) = list(&read, "states")
            .iter()
            .find(|r| r["state_id"].as_i64() == Some(*id))
        else {
            continue;
        };
        let own: Vec<bool> = list(row, "provinces")
            .iter()
            .map(|p| text(&p["controller"]) == me)
            .collect();
        provinces += own.iter().filter(|o| **o).count();
        if text(&row["controller"]) == me || (!own.is_empty() && own.iter().all(|o| *o)) {
            states.push(*id);
        }
    }
    (states, provinces)
}

pub(super) fn player(tools: &dyn Tools, plan: &Value) -> String {
    if let Some(me) = plan["war"]["me"].as_str() {
        return me.to_string();
    }
    tools
        .call("hoi4_overview", &json!({}))
        .map(|o| text(&o["player"]).to_string())
        .unwrap_or_default()
}

/// The game's surrender limit with no modifier (defines `BASE_SURRENDER_LIMIT`), its floor
/// (`MIN_SURRENDER_LIMIT`); the far line keeps the margin DEEP_SHARE has over the base limit, in
/// proportion (Poland stood at 0.81 of its points for weeks on the base limit: b38f/b38g).
const BASE_SURRENDER_LIMIT: f64 = 0.8;
const MIN_SURRENDER_LIMIT: f64 = 0.2;

/// An enemy's surrender limit: the operation's `surrender_limit` {TAG: share} (the plan reads it
/// from the game files: the base define plus the national spirits' surrender_limit modifiers our
/// country sees, lowered by collaboration), else the base. Clamped to [MIN, 1].
fn surrender_limit(op: &Value, tag: &str) -> f64 {
    op["surrender_limit"][tag]
        .as_f64()
        .unwrap_or(BASE_SURRENDER_LIMIT)
        .clamp(MIN_SURRENDER_LIMIT, 1.0)
}

/// Where the limits came from, for the note.
fn limit_source(op: &Value, enemies: &[String]) -> String {
    enemies
        .iter()
        .map(|t| {
            format!(
                "{t} {:.2}{}",
                surrender_limit(op, t),
                if op["surrender_limit"][t.as_str()].is_number() {
                    " by the plan"
                } else {
                    " base"
                }
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The highest surrender limit of the enemies.
fn top_limit(op: &Value, enemies: &[String]) -> f64 {
    enemies
        .iter()
        .map(|t| surrender_limit(op, t))
        .fold(MIN_SURRENDER_LIMIT, f64::max)
}

/// The share of the enemies' points the far line lies behind: the highest of their surrender
/// limits with DEEP_SHARE's margin over the base in proportion, never over DEEP_SHARE (the base
/// limit gives DEEP_SHARE as before; France's 0.3 gives about 0.36).
fn must_fall_share(op: &Value, enemies: &[String]) -> f64 {
    (top_limit(op, enemies) * DEEP_SHARE / BASE_SURRENDER_LIMIT).min(DEEP_SHARE)
}

/// THE CHEAPEST VICTORY-POINT PATH TO A CAPITULATION (pure): from the front at `origin`, the
/// state with the most points per extra reach (its distance from the front beyond the deepest
/// state already taken: what lies within the reach costs only the base) until the points taken
/// reach `share` of all; (state, points) in order. France (1.20 files): Paris 50 with Calais,
/// Lille, Le Havre, Orleans and Metz are 28% of its 396 points against its 0.3 limit (the base
/// 0.8 less 0.5 of its disjointed government idea).
fn capitulation_path(origin: (f64, f64), states: &[Far], share: f64) -> Vec<(i64, f64)> {
    const REACH_BASE: f64 = 100.0;
    let total: f64 = states.iter().map(|s| s.vp.max(0.0)).sum();
    let away = |f: &Far| ((f.x - origin.0).powi(2) + (f.z - origin.1).powi(2)).sqrt();
    let mut left: Vec<&Far> = states.iter().filter(|s| s.vp > 0.0).collect();
    let (mut reach, mut got) = (0.0_f64, 0.0);
    let mut path = Vec::new();
    while got < share * total && !left.is_empty() {
        let worth = |f: &Far| f.vp / ((away(f) - reach).max(0.0) + REACH_BASE);
        let (i, s) = left
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| {
                worth(a)
                    .total_cmp(&worth(b))
                    .then(a.vp.total_cmp(&b.vp))
                    .then(b.id.cmp(&a.id))
            })
            .map(|(i, s)| (i, *s))
            .expect("not empty");
        got += s.vp;
        reach = reach.max(away(s));
        path.push((s.id, s.vp));
        left.remove(i);
    }
    path
}

/// Each state's points as PROVINCE WORTH (pure): its provinces in `g` count 1 each plus 10 x the
/// state's victory points; a state the graph does not list keeps 10 x its points plus 1.
fn province_worth(rows: &[Far], g: &HashMap<i64, ground::Prov>) -> Vec<Far> {
    let mut count: HashMap<i64, f64> = HashMap::new();
    for p in g.values() {
        *count.entry(p.state).or_default() += 1.0;
    }
    rows.iter()
        .map(|r| Far {
            vp: count.get(&r.id).copied().unwrap_or(1.0) + 10.0 * r.vp.max(0.0),
            ..*r
        })
        .collect()
}

/// One enemy state as the far line reads it: id, victory points, map centre.
#[derive(Clone, Copy, Debug)]
struct Far {
    id: i64,
    vp: f64,
    x: f64,
    z: f64,
}

/// The group's ONE offensive line, at the far side of what must fall (`offensive.deep`): the
/// enemy states ordered by depth from the group's own front (`origin`) along the way to the
/// enemy's victory points; the nearest of them that hold DEEP_SHARE of the points must fall;
/// the line runs through the deepest of those (a band of DEEP_BAND of the enemy's depth), the
/// nearer of two states side by side giving way to the deeper, listed from one end to the other.
/// A player draws it once and lets it run; a phase line's second arrow on the same front gets no
/// divisions from the game (b38g, 19 Nov 2026: Poland stood at 105-109 points for weeks while
/// the group's opening arrow kept all 56 divisions). Empty when there is nothing to order.
/// `share` = the share of the enemy's victory points the line lies behind (`must_fall_share`).
fn far_line_at(origin: (f64, f64), states: &[Far], share: f64) -> Vec<i64> {
    let total: f64 = states.iter().map(|s| s.vp.max(0.0)).sum();
    if states.len() < 2 || total <= 0.0 {
        return Vec::new();
    }
    let (cx, cz) = states.iter().fold((0.0, 0.0), |a, s| {
        (
            a.0 + s.x * s.vp.max(0.0) / total,
            a.1 + s.z * s.vp.max(0.0) / total,
        )
    });
    let (dx, dz) = (cx - origin.0, cz - origin.1);
    let len = (dx * dx + dz * dz).sqrt();
    if len < 1e-6 {
        return Vec::new();
    }
    let (ux, uz) = (dx / len, dz / len);
    let depth = |s: &Far| (s.x - origin.0) * ux + (s.z - origin.1) * uz;
    let side = |s: &Far| -(s.x - origin.0) * uz + (s.z - origin.1) * ux;
    let mut order: Vec<&Far> = states.iter().collect();
    order.sort_by(|a, b| depth(a).total_cmp(&depth(b)).then(a.id.cmp(&b.id)));
    let mut sum = 0.0;
    let mut needed: Vec<&Far> = Vec::new();
    for s in order.iter() {
        if sum >= share * total {
            break;
        }
        sum += s.vp.max(0.0);
        needed.push(s);
    }
    let near = order.first().map_or(0.0, |s| depth(s));
    let deepest = needed.iter().map(|s| depth(s)).fold(f64::MIN, f64::max);
    let band = (deepest - near) * DEEP_BAND;
    let (lo, hi) = states
        .iter()
        .map(side)
        .fold((f64::MAX, f64::MIN), |a, v| (a.0.min(v), a.1.max(v)));
    let gap = (hi - lo) * DEEP_GAP;
    let candidates: Vec<&Far> = needed
        .iter()
        .copied()
        .filter(|s| depth(s) >= deepest - band)
        .collect();
    let mut line: Vec<&Far> = candidates
        .iter()
        .copied()
        .filter(|s| {
            !candidates
                .iter()
                .any(|o| o.id != s.id && (side(o) - side(s)).abs() < gap && depth(o) > depth(s))
        })
        .collect();
    line.sort_by(|a, b| side(a).total_cmp(&side(b)));
    line.into_iter().take(12).map(|s| s.id).collect()
}

/// The far line computed for the operation (empty when none was).
fn deep(state: &State, id: &str) -> Vec<i64> {
    (0..12)
        .map_while(|i| state.done.get(&key(id, &format!("deep:{i}"))).copied())
        .collect()
}

/// The operation's phase lines: none once the far line stands (it already lies behind them).
fn phase_lines<'a>(state: &State, id: &str, op: &'a Value) -> &'a [Value] {
    if deep(state, id).is_empty() {
        list(op, "phase_lines")
    } else {
        &[]
    }
}

/// The far line, computed once in peace from the enemies' states (hoi4_states: controller,
/// victory_points_total, x, z) and the centre of the group's own front states; kept in the
/// done-memory so it never moves. None when the operation asks for none or it cannot be read.
fn learn_deep(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    op: &Value,
    enemies: &[String],
) -> Option<Vec<i64>> {
    if op["offensive"]["deep"] != json!(true) || !deep(state, id).is_empty() {
        return None;
    }
    let tried = key(id, "deep_tried");
    if state.done.contains_key(&tried) {
        return None;
    }
    let own: Vec<(f64, f64)> = ints(&op["front"]["own_states"])
        .iter()
        .filter_map(|s| state.centers.get(&(*s as i32)).copied())
        .collect();
    if own.is_empty() {
        return None;
    }
    let n = own.len() as f64;
    let origin = own
        .iter()
        .fold((0.0, 0.0), |a, p| (a.0 + p.0 / n, a.1 + p.1 / n));
    let mut rows = Vec::new();
    for tag in enemies {
        let Ok(read) = tools.call("hoi4_states", &json!({"query": tag})) else {
            continue;
        };
        for row in list(&read, "states") {
            if text(&row["controller"]) != tag {
                continue;
            }
            if let (Some(id), Some(x), Some(z)) = (
                row["state_id"].as_i64(),
                row["x"].as_f64(),
                row["z"].as_f64(),
            ) {
                let vp = row["victory_points_total"].as_f64().unwrap_or(0.0);
                rows.push(Far { id, vp, x, z });
            }
        }
    }
    if rows.is_empty() {
        // unread: tried again next time
        return None;
    }
    state.done.insert(tried, 0);
    // PROVINCE WORTH (with the plan's surrender limits): each province counts 1 + 10 x its
    // victory points (define VICTORY_POINT_WORTH_FACTOR, "province worth (surrender)")
    let by_worth = op["surrender_limit"]
        .as_object()
        .is_some_and(|m| !m.is_empty());
    if by_worth {
        let ids: Vec<i64> = rows.iter().map(|r| r.id).take(128).collect();
        if let Ok(read) = tools.call("hoi4_province_graph", &json!({"states": ids})) {
            let g = ground::read_graph(&read);
            rows = province_worth(&rows, &g);
        }
    }
    // THE CAPITULATION PATH: the far line lies behind what the enemies' surrender limits ask
    // (with the margin), and the cheapest path of points to it is noted
    let share = must_fall_share(op, enemies);
    state
        .done
        .insert(key(id, "deep_share"), (share * 100.0).round() as i64);
    let limit = top_limit(op, enemies);
    let path = capitulation_path(origin, &rows, limit);
    let total: f64 = rows.iter().map(|r| r.vp.max(0.0)).sum();
    let got: f64 = path.iter().map(|(_, v)| v).sum();
    state.op_notes.insert(
        format!("{id}:capitulation"),
        format!(
            "operation {id}: {} capitulate(s) at {:.0}% of their {} ({}): the cheapest path from the front {} = {got:.0} of {total:.0}",
            enemies.join(", "),
            if by_worth {
                "province worth (1 + 10 x victory points per province)"
            } else {
                "victory points"
            },
            limit * 100.0,
            limit_source(op, enemies),
            path.iter()
                .map(|(s, v)| format!("{s} ({v:.0})"))
                .collect::<Vec<_>>()
                .join(" -> ")
        ),
    );
    let line = far_line_at(origin, &rows, share);
    if line.len() < 2 {
        return None;
    }
    for (i, s) in line.iter().enumerate() {
        state.done.insert(key(id, &format!("deep:{i}")), *s);
    }
    Some(line)
}

/// The war's progress, wherever it is: the enemies' victory points the player holds (each
/// victory-point province by its controller; a state's whole total by the state's controller when
/// its provinces are not listed), in tenths of a point. The capitulation counts points, so a war
/// that takes empty
/// provinces while every city holds is stalled (b38g, 19 Nov 2026: 109 of 134 points from day 42
/// to day 56 while the front crept east).
fn enemy_points(tools: &dyn Tools, enemies: &[String], me: &str) -> i64 {
    let mut points = 0.0;
    for tag in enemies {
        let Ok(read) = tools.call("hoi4_states", &json!({"query": tag})) else {
            continue;
        };
        for row in list(&read, "states") {
            if text(&row["owner"]) != tag {
                continue;
            }
            let vps = list(row, "victory_points");
            if vps.iter().any(|v| v["controller"].is_string()) {
                points += vps
                    .iter()
                    .filter(|v| text(&v["controller"]) == me)
                    .map(|v| v["victory_points"].as_f64().unwrap_or(0.0))
                    .sum::<f64>();
            } else if text(&row["controller"]) == me {
                points += row["victory_points_total"].as_f64().unwrap_or(0.0);
            }
        }
    }
    (points * 10.0).round() as i64
}

/// The operation's current line: 0 = the group offensive, k = phase line k, beyond the phase
/// lines one state chosen at the time (kept as `auto:<k>`).
fn current_line(state: &State, id: &str, op: &Value) -> (i64, Vec<i64>) {
    let k = state.done.get(&key(id, "line")).copied().unwrap_or(0);
    // a rolling contact line (see `contact_line`) stands for the line until a phase line is due
    let roll: Vec<i64> = (0..ROLL_STATES as i64)
        .map_while(|i| state.done.get(&key(id, &format!("roll:{i}"))).copied())
        .collect();
    if !roll.is_empty() {
        return (k, roll);
    }
    let phases = phase_lines(state, id, op);
    let far = deep(state, id);
    let line = if k == 0 && !far.is_empty() {
        far
    } else if k == 0 {
        ints(&op["offensive"]["target_line"])
    } else if let Some(p) = phases.get(k as usize - 1) {
        ints(&p["target_line"])
    } else {
        state
            .done
            .get(&key(id, &format!("auto:{k}")))
            .map(|s| vec![*s])
            .unwrap_or_default()
    };
    (k, line)
}

/// The next enemy state to draw a line on: most victory points (plan vp_targets) per distance
/// from the line just reached; the enemy's states as hoi4_states lists them.
fn next_state(
    state: &State,
    tools: &dyn Tools,
    plan: &Value,
    enemies: &[String],
    from: &[i64],
) -> Option<i64> {
    let mut vp: HashMap<i64, f64> = HashMap::new();
    for v in list(plan, "vp_targets") {
        if let Some(s) = v["state"].as_i64() {
            *vp.entry(s).or_default() += v["vp"].as_f64().unwrap_or(1.0);
        }
    }
    let pts: Vec<(f64, f64)> = from
        .iter()
        .filter_map(|s| state.centers.get(&(*s as i32)).copied())
        .collect();
    let mut best: Option<(f64, i64)> = None;
    for tag in enemies {
        let Ok(read) = tools.call("hoi4_states", &json!({"query": tag})) else {
            continue;
        };
        for row in list(&read, "states") {
            if text(&row["controller"]) != tag {
                continue;
            }
            let Some(sid) = row["state_id"].as_i64() else {
                continue;
            };
            let worth = vp
                .get(&sid)
                .copied()
                .or_else(|| row["victory_points_total"].as_f64())
                .unwrap_or(0.0)
                + 1.0;
            let dist = match (row["x"].as_f64(), row["z"].as_f64()) {
                (Some(x), Some(z)) if !pts.is_empty() => pts
                    .iter()
                    .map(|p| ((p.0 - x).powi(2) + (p.1 - z).powi(2)).sqrt())
                    .fold(f64::MAX, f64::min),
                _ => 1000.0,
            };
            let score = worth / (dist + 100.0);
            if best.is_none_or(|(b, _)| score > b) {
                best = Some((score, sid));
            }
        }
    }
    best.map(|(_, s)| s)
}

/// The enemy states the own land touches (hoi4_wars borders), the most victory points first
/// (hoi4_states `victory_points_total`), at most ROLL_STATES, none the player controls.
fn contact_line(tools: &dyn Tools, wars: &Value, enemies: &[String], me: &str) -> Vec<i64> {
    let touching: HashSet<i64> = list(wars, "borders")
        .iter()
        .filter(|b| enemies.iter().any(|e| e == text(&b["neighbour_tag"])))
        .flat_map(|b| ints(&b["neighbour_states"]))
        .collect();
    let mut rows: Vec<(f64, i64)> = Vec::new();
    for tag in enemies {
        let Ok(read) = tools.call("hoi4_states", &json!({"query": tag})) else {
            continue;
        };
        for row in list(&read, "states") {
            let Some(sid) = row["state_id"].as_i64() else {
                continue;
            };
            if touching.contains(&sid) && text(&row["controller"]) != me {
                rows.push((row["victory_points_total"].as_f64().unwrap_or(0.0), sid));
            }
        }
    }
    rows.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    rows.into_iter().take(ROLL_STATES).map(|(_, s)| s).collect()
}

/// A stalled far line's next target: the enemy state the front touches with the most victory
/// points, with the touching states that hold points within DEEP_CLUSTER of it (one place, so
/// the one arrow drawn through them does not run across the country: b38g's [85, 93, 97], Danzig
/// to Volhynia, read back Diverged). Empty when no touching state holds a point.
fn vp_cluster(
    state: &State,
    tools: &dyn Tools,
    wars: &Value,
    enemies: &[String],
    me: &str,
) -> Vec<i64> {
    let touching: HashSet<i64> = list(wars, "borders")
        .iter()
        .filter(|b| enemies.iter().any(|e| e == text(&b["neighbour_tag"])))
        .flat_map(|b| ints(&b["neighbour_states"]))
        .collect();
    let mut rows: Vec<(f64, i64)> = Vec::new();
    for tag in enemies {
        let Ok(read) = tools.call("hoi4_states", &json!({"query": tag})) else {
            continue;
        };
        for row in list(&read, "states") {
            let Some(sid) = row["state_id"].as_i64() else {
                continue;
            };
            let vp = row["victory_points_total"].as_f64().unwrap_or(0.0);
            if touching.contains(&sid) && text(&row["controller"]) != me && vp > 0.0 {
                rows.push((vp, sid));
            }
        }
    }
    cluster(&rows, &|s| state.centers.get(&(s as i32)).copied())
}

/// The state with the most points and those of `rows` (points, state) within DEEP_CLUSTER of it,
/// most points first, at most ROLL_STATES.
fn cluster(rows: &[(f64, i64)], at: &dyn Fn(i64) -> Option<(f64, f64)>) -> Vec<i64> {
    let mut rows = rows.to_vec();
    rows.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let Some(&(_, top)) = rows.first() else {
        return Vec::new();
    };
    let centre = at(top);
    rows.into_iter()
        .filter(|(_, s)| {
            *s == top
                || match (centre, at(*s)) {
                    (Some(c), Some(p)) => {
                        ((c.0 - p.0).powi(2) + (c.1 - p.1).powi(2)).sqrt() <= DEEP_CLUSTER
                    }
                    _ => false,
                }
        })
        .take(ROLL_STATES)
        .map(|(_, s)| s)
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn advance(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    id: &str,
    op: &Value,
    units: &[Unit],
    roster: &Value,
    wars: &Value,
    enemies: &[String],
    at_war: &[String],
    gone: &[String],
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    // M3 ABORT (plan key operations[].abort: true or a predicate): the finish path runs at once
    // (orders cleared, echelons merged back) and the operation ends without redeploy or next, so
    // its armies are released to the war step and the layout
    let aborted = state.done.contains_key(&key(id, "aborted"))
        || (!op["abort"].is_null()
            && op["abort"] != json!(false)
            && holds(state, tools, &op["abort"], now));
    if aborted {
        state.done.entry(key(id, "aborted")).or_insert(now);
    }
    // FINISH: every enemy out of the war (`enemies` holds the ones not out yet: an enemy not yet
    // declared keeps the operation going, its war comes next)
    if enemies.is_empty() || aborted {
        for u in units.iter().filter(|u| attacker(u)) {
            let k = key(id, &format!("fin:{}", u.name));
            if state.done.contains_key(&k) || orders(roster, &u.name).is_empty() {
                continue;
            }
            state.done.insert(k, now);
            let line = order(
                state,
                tools,
                lease,
                id,
                &format!("enemy out of the war: clear {}", u.name),
                "hoi4_army_plan",
                json!({"army": u.name, "clear_orders": true}),
            )?;
            return Ok(Some(line));
        }
        // the second echelons go back into their line armies, so the next operation's group
        // takes every division (no echelon is left on a station of a finished war)
        for (src, e) in echelons(state, id) {
            let k = key(id, &format!("finech:{e}"));
            if state.done.contains_key(&k)
                || army_row(roster, &e).is_none()
                || army_row(roster, &src).is_none()
            {
                state.layout.remove(&format!("echelon:{id}:{src}"));
                continue;
            }
            state.done.insert(k, now);
            state.layout.remove(&format!("echelon:{id}:{src}"));
            let line = order(
                state,
                tools,
                lease,
                id,
                &format!("enemy out of the war: echelon {e} rejoins {src}"),
                "hoi4_army_merge",
                json!({"source": e, "target": src}),
            )?;
            return Ok(Some(line));
        }
        if aborted {
            state.done.insert(key(id, "end"), now);
            state.op_owned_at = None;
            let rule = state
                .op_notes
                .get(id)
                .filter(|n| n.contains("aborted by rule"))
                .map(|n| format!(" ({n})"))
                .unwrap_or_default();
            let line = format!("operation {id}: aborted, its armies released{rule}");
            state.op_notes.insert(id.to_string(), line.clone());
            return Ok(Some(line));
        }
        if let Some(line) = redeploy(state, tools, id, op, roster, wars, lease, now)? {
            return Ok(Some(line));
        }
        state.done.insert(key(id, "end"), now);
        let next = op["on_capitulation"]["next"].as_str().unwrap_or("");
        // THE FORCE FOLLOWS THE NEXT ENEMY: a next operation already attacking takes the whole
        // force of this one (its armies join it and fight there on fronts of their own)
        let joined = hand_on_force(state, plan, op, roster, wars, now);
        if !next.is_empty() {
            state.done.entry(key(next, "prep")).or_insert(now);
        }
        state.op_owned_at = None;
        let line = format!(
            "operation {id}: done ({} out of the war){}",
            strings(op, "enemies").join(", "),
            if next.is_empty() {
                String::new()
            } else if joined.is_empty() {
                format!("; {next} prepares")
            } else {
                format!(
                    "; {next} attacks already and takes its force: {}",
                    joined.join(", ")
                )
            }
        );
        state.op_notes.insert(id.to_string(), line.clone());
        return Ok(Some(line));
    }
    let (k, line) = current_line(state, id, op);
    // ADVANCE: count the line every CHECK_HOURS, and at once when the whole line is held (once a
    // line): the next line is drawn the hour the last one falls, not up to CHECK_HOURS later
    // while the fronts attack states already taken (w42g2, 23 Nov 2026: the group's arrow stayed
    // on Dutch Brabant and Holland, both ours, while Belgium was at war)
    let held_now = !line.is_empty() && {
        let me = player(tools, plan);
        taken_or_gone(tools, &me, &line, gone).len() == line.len()
    };
    let once = key(id, &format!("heldcheck:{k}:{}", line_tag(&line)));
    let check_now = held_now && !state.done.contains_key(&once);
    if check_now {
        state.done.insert(once, now);
    }
    if check_now || !state.skipped(now, "opweek", id) {
        state.skip(now, "opweek", id, CHECK_HOURS);
        let me = player(tools, plan);
        let (mut got, provinces) = control(tools, &me, &line);
        // a state an out or spent enemy still holds is no more to take (w101b: Holland's corner)
        for s in taken_or_gone(tools, &me, &line, gone) {
            if !got.contains(&s) {
                got.push(s);
            }
        }
        let before = state.done.get(&key(id, "held")).copied().unwrap_or(0);
        if provinces as i64 > before {
            state.done.insert(key(id, "held"), provinces as i64);
            state.done.insert(key(id, "moved"), now);
        }
        let stall = op["stall_days"].as_i64().unwrap_or(STALL_DAYS) * DAY;
        let taken = !line.is_empty() && got.len() == line.len();
        state.op_notes.insert(
            id.to_string(),
            format!(
                "operation {id}: line {k} holds {}/{} states, day {}",
                got.len(),
                line.len(),
                (now - state.done.get(&key(id, "exec")).copied().unwrap_or(now)) / DAY
            ),
        );
        // the far line: the war's progress is the enemy's victory points taken anywhere (the line
        // lies behind the whole country and is reached last); flat points for `stall_days` while
        // the enemy still holds cities is the stall
        if !deep(state, id).is_empty() {
            let points = enemy_points(tools, enemies, &me);
            let pk = key(id, "enemy_points");
            if points > state.done.get(&pk).copied().unwrap_or(0) {
                state.done.insert(pk, points);
                state.done.insert(key(id, "moved"), now);
            }
        }
        let moved = state.done.get(&key(id, "moved")).copied().unwrap_or(now);
        let stalled = now - moved >= stall;
        let phases = phase_lines(state, id, op).to_vec();
        let due = phases.get(k as usize).is_some_and(|p| !p["when"].is_null()) && {
            let when = phases[k as usize]["when"].clone();
            holds(state, tools, &when, now)
        };
        // ROLLING CONTACT LINE: a line taken or stalled with no phase line due goes on to the
        // enemy states the front touches, the most victory points first (pb1/qb1, 19 Nov 2026:
        // the group's stalled country-wide line jumped to the far eastern border, which did not
        // draw, and the infantry took 3 states in 56 days)
        let roll_stall = ROLL_STALL_DAYS * DAY;
        let rolling = state.done.contains_key(&key(id, "roll:0"));
        let roll_stalled = rolling && now - moved >= roll_stall;
        if !due && (taken || stalled || roll_stalled) {
            let next = if deep(state, id).is_empty() {
                contact_line(tools, wars, enemies, &me)
            } else {
                vp_cluster(state, tools, wars, enemies, &me)
            };
            if !next.is_empty() && next != line {
                for i in 0..ROLL_STATES as i64 {
                    state.done.remove(&key(id, &format!("roll:{i}")));
                }
                for (i, s) in next.iter().enumerate() {
                    state.done.insert(key(id, &format!("roll:{i}")), *s);
                }
                state.done.insert(key(id, "held"), 0);
                state.done.insert(key(id, "moved"), now);
                let line = format!(
                    "operation {id}: line {} ({}/{} states): the contact line {:?}",
                    if taken { "taken" } else { "stalled" },
                    got.len(),
                    line.len(),
                    next
                );
                state.op_notes.insert(id.to_string(), line.clone());
                return Ok(Some(line));
            }
        }
        if due {
            for i in 0..ROLL_STATES as i64 {
                state.done.remove(&key(id, &format!("roll:{i}")));
            }
        }
        // a rolling line whose contact states have not changed keeps attacking them (the far
        // phase line is drawn only when it is due)
        if (taken || stalled || due || line.is_empty()) && (due || !rolling) {
            let mut next = k + 1;
            let mut chosen: Option<Vec<i64>> = None;
            while (next as usize) <= phases.len() {
                let want = ints(&phases[next as usize - 1]["target_line"]);
                let have = taken_or_gone(tools, &me, &want, gone);
                let rest: Vec<i64> = want.into_iter().filter(|s| !have.contains(s)).collect();
                if !rest.is_empty() {
                    chosen = Some(rest);
                    break;
                }
                next += 1;
            }
            if chosen.is_none() {
                let from = if got.is_empty() {
                    line.clone()
                } else {
                    got.clone()
                };
                if let Some(s) = next_state(state, tools, plan, enemies, &from) {
                    if line != [s] {
                        state.done.insert(key(id, &format!("auto:{next}")), s);
                        chosen = Some(vec![s]);
                    }
                }
            }
            if let Some(rest) = chosen {
                state.done.insert(key(id, "line"), next);
                state.done.insert(key(id, "held"), 0);
                state.done.insert(key(id, "moved"), now);
                let why = if due {
                    "phase line due"
                } else if taken {
                    "line taken"
                } else if stalled {
                    "line stalled"
                } else {
                    "no line"
                };
                let line = format!(
                    "operation {id}: {why} ({}/{} states): next line {next} through {:?}",
                    got.len(),
                    line.len(),
                    rest
                );
                state.op_notes.insert(id.to_string(), line.clone());
                return Ok(Some(line));
            }
        }
    }
    // the wanted line of each attacker: the states of the operation's line still to take; a
    // mobile or wing army keeps its own line until that is held
    let me = player(tools, plan);
    let still = |line: &[i64]| -> Vec<i64> {
        let have = taken_or_gone(tools, &me, line, gone);
        let rest: Vec<i64> = line.iter().copied().filter(|s| !have.contains(s)).collect();
        if rest.is_empty() {
            line.to_vec()
        } else {
            rest
        }
    };
    let op_line = still(&line);
    // the group first: it holds most of the divisions and its front and arrow carry the attack
    // (w43a1, 23 Nov 2026: after Holland the group's Belgian front came 14 game days after the
    // armour's and the wing's, behind their redraws and an air batch)
    let mut attackers: Vec<&Unit> = units.iter().filter(|u| attacker(u)).collect();
    attackers.sort_by_key(|u| u.role != Role::Group);
    let handed = handed_states(state, id);
    for u in attackers.clone() {
        // an arm of a closed pocket holds the ring: its orders stay as they are
        if u.ring {
            continue;
        }
        let own_line_held =
            u.line.is_empty() || taken_or_gone(tools, &me, &u.line, gone).len() == u.line.len();
        // ARMOUR WHERE IT CAN BREAK THROUGH: its next objective by the armour's ground cost, and
        // never the reserve of a battle on rough ground
        if u.spear && at_war.contains(&u.enemy) && pocket_neck(state, &u.name).is_none() {
            armour_ground(state, tools, plan, id, op, u, &op_line, wars, at_war, now);
        }
        let mut wanted: Vec<i64> = if u.spear {
            spear_line(state, id, roster, u, &me, tools, &op_line, now)
        } else if u.role == Role::Group {
            match (u.side, split_axis(state, op)) {
                (Some(low), Some(split)) => side_line(state, &split, low, &op_line),
                _ => op_line.clone(),
            }
        } else if own_line_held {
            op_line.clone()
        } else {
            still(&u.line)
        };
        // THE DECISIVE OBJECTIVE: a state the operation leaves alone is no target (`decisive_line`)
        wanted = decisive_trim(state, roster, id, u, wanted);
        // A SPEARHEAD'S STALLED OBJECTIVE IS HANDED ON (`handoff:<state>`), never dropped: the
        // attacker `handoff_taker` names ends its line on it while it stands untaken, unless an
        // offensive of its own already aims there (no redraw then). p129a/p129b (28 Nov 2026):
        // Army 7 and Army 9 left Warsaw (10) to "the infantry's plan" at W+14.8 in every leg and
        // no order took it up by name.
        if !u.spear {
            for t in &handed {
                if wanted.contains(t)
                    || decisive_off(state, id, *t)
                    || !held(tools, &me, &[*t]).is_empty()
                {
                    continue;
                }
                if let Some((taker, aiming)) = handoff_taker(&attackers, roster, *t) {
                    if taker == u.name && !aiming {
                        wanted.push(*t);
                        state.op_notes.insert(
                            format!("{id}:handoff:{t}"),
                            format!(
                                "state {t}, a spearhead's stalled objective, is handed to {}: its line now ends there",
                                u.name
                            ),
                        );
                    }
                }
            }
        }
        // WING STALL (`wing_stall: true` only): it clears an executing wing's orders and draws
        // them again, which resets the planning of every division (w92c, 28 Nov 2026: Army 3's
        // clear on W+5 took its planning from 0.41 to 0.32; its new arrow reached one province)
        if u.role == Role::Wing && !u.spear && !own_line_held && op["wing_stall"] == json!(true) {
            if let Some(line) =
                wing_stall(state, tools, id, u, &me, roster, &mut wanted, lease, now)?
            {
                return Ok(Some(line));
            }
        }
        // a line that would not draw at war is taken one state at a time
        let one = key(id, &format!("one:{}:{}", u.name, line_tag(&wanted)));
        if let Some(first) = state.done.get(&one).copied() {
            wanted = vec![first];
        }
        if let Some(line) = reconcile(
            state, tools, id, u, &wanted, roster, wars, lease, now, false,
        )? {
            return Ok(Some(line));
        }
        // ASSAULT GUARD: a wing with only hard ways in keeps its front and does not start its
        // attack alone; an executing order is never stopped by it (w92c, 28 Nov 2026: Army 3 was
        // stopped on W+16 and stood twelve days while Belgium held 2 of 86 points)
        if assault_guarded(state, tools, plan, id, op, u, roster, wars, &[], now)
            && !executing(roster, &u.name)
        {
            continue;
        }
        // THE ADVANCE WAITS FOR ITS SUPPLY: an attacker below the supply floor stops its arrow,
        // keeps its line and gets the relief levers until its supply is back (supply_pace)
        match supply_pace(state, tools, plan, id, op, u, roster, at_war, lease, now)? {
            Paced::Go => {}
            Paced::Held => {
                note_not_executing(state, id, u, false, at_war, now);
                continue;
            }
            Paced::Acted(line) => return Ok(Some(line)),
        }
        // THE ATTACK RESTS WHEN IT IS WORN AND LOSING, and goes on rested (ready_pace)
        match ready_pace(
            state, tools, plan, id, op, u, units, roster, at_war, lease, now,
        )? {
            Paced::Go => {}
            Paced::Held => {
                note_not_executing(state, id, u, false, at_war, now);
                continue;
            }
            Paced::Acted(line) => return Ok(Some(line)),
        }
        // REPAIR: the offensive on the wanted line executes (a new arrow on an executing front
        // starts unexecuted: the plan is stopped and executed again)
        let arrow = arrow_executing(roster, u, &wanted);
        // EVERY ARROW EXECUTES: at war an arrow that holds divisions and does not execute holds
        // them still, whatever line it aims at (the front's own flag reads executing then).
        // t1939n (27 Nov 2026): from W+13 Army Group 2's 37 divisions stood on four new arrows
        // the game had drawn to Antwerp, none executing, while the group front read executing
        let idle = at_war.contains(&u.enemy) && idle_arrows(roster, &u.name);
        note_not_executing(state, id, u, idle || arrow == Some(false), at_war, now);
        // AN ORDER WITHOUT DIVISIONS: the last execute was answered that orders of the plan hold
        // no divisions (no execute or stop starts them): each is given divisions or deleted
        if let Some(line) = empty_orders(state, tools, id, u, roster, lease)? {
            return Ok(Some(line));
        }
        if (arrow == Some(false) || idle) && !state.skipped(now, "opexec", &u.name) {
            state.skip(now, "opexec", &u.name, DAY / 4);
            let rk = key(id, &format!("restart:{}:{k}", u.name));
            let restarts = state.done.get(&rk).copied().unwrap_or(0);
            // a stop sent this game hour or the last is the stop: the roster read in the same
            // burst still shows the army executing, and a second stop went out instead of the
            // execute (t1939j, 24 Nov 2026: execute:false twice for Army 7, 9 and 2, I0169/I0172)
            let sk = key(id, &format!("stopped:{}", u.name));
            let just_stopped = state
                .done
                .get(&sk)
                .is_some_and(|t| now.saturating_sub(*t) <= 1);
            // the tool's answer to the last plain execute: the plan executes but these orders do
            // not, and an execute cannot start them (the card offers only stop): the restart goes
            // now, whatever restarts this line has spent
            let pk = key(id, &format!("partly:{}", u.name));
            // at most REDRAWS such restarts a line: an order a restart does not start stays for
            // the line's own redraws, never a stop every call (each stop resets the planning)
            let ptk = key(id, &format!("partlytry:{}:{k}", u.name));
            let partly_tries = state.done.get(&ptk).copied().unwrap_or(0);
            let partly = state.done.contains_key(&pk) && partly_tries < REDRAWS;
            let stop_first = executing(roster, &u.name)
                && !just_stopped
                && (partly || restarts < REDRAWS || restart_renewed(state, id, &u.name, k, now));
            if !stop_first {
                state.done.remove(&sk);
            }
            let line = order(
                state,
                tools,
                lease,
                id,
                &if stop_first {
                    format!(
                        "{}: the new line does not execute: stop, then execute",
                        u.name
                    )
                } else {
                    format!("{} is not executing: execute", u.name)
                },
                "hoi4_army_plan",
                json!({"army": u.name, "execute": !stop_first}),
            )?;
            let took = state.last_ok == Some(true);
            if took {
                *state
                    .done
                    .entry(key(id, &format!("notexectry:{}", u.name)))
                    .or_insert(0) += 1;
            }
            if stop_first && took {
                if state.done.remove(&pk).is_some() {
                    state.done.insert(ptk, partly_tries + 1);
                }
            } else if !stop_first && partly_executing(&line) {
                state.done.insert(pk, now);
                // the stop follows in the war's next call, not a quarter day later
                state.bad.remove(&super::skip_key("opexec", &u.name));
            } else if !stop_first && line.contains("plan_order_without_divisions") {
                // the answer (assign or delete) goes in the war's next call
                state
                    .done
                    .insert(key(id, &format!("empty:{}", u.name)), now);
            }
            // A restart counts only when its stop went: a stop deferred for want of the input or
            // refused spent the line's restarts without one being sent, and from then on only the
            // plain execute went, which leaves an arrow drawn on an executing front unexecuted
            // (w126a, 28 Nov 2026: Army 7's restarts of op_lowlands' line were spent before its
            // arrow into Luxembourg could be drawn; the arrow stood unexecuted 17.6 days while
            // seven executes read back Verified on its fronts).
            if stop_first && took {
                state.done.insert(rk, restarts + 1);
                state
                    .done
                    .insert(key(id, &format!("restartat:{}:{k}", u.name)), now);
                state.done.insert(sk, now);
            }
            if (stop_first && took) || line.contains(": false deferred") {
                // the execute follows in the next call; a deferred order goes in the war's next
                // input turn, not a quarter day later
                state.bad.remove(&super::skip_key("opexec", &u.name));
            }
            return Ok(Some(line));
        }
        // a stopped attacker with no arrow on its line (the draws gave up or rest) executes
        // its front rather than stand: it26b (18 Nov 2026) stopped the group to execute a new
        // arrow that never read back, and the group stood six weeks
        if arrow.is_none()
            && at_war.contains(&u.enemy)
            && has_front(roster, &u.name)
            && !executing(roster, &u.name)
            && !state.skipped(now, "opexec", &u.name)
        {
            state.skip(now, "opexec", &u.name, DAY / 2);
            let line = order(
                state,
                tools,
                lease,
                id,
                &format!(
                    "{} stands with no arrow on its line: execute its front",
                    u.name
                ),
                "hoi4_army_plan",
                json!({"army": u.name, "execute": true}),
            )?;
            return Ok(Some(line));
        }
    }
    // holds keep their fronts (never executed)
    for u in units.iter().filter(|u| u.role == Role::Hold) {
        if let Some(line) = reconcile(state, tools, id, u, &[], roster, wars, lease, now, false)? {
            return Ok(Some(line));
        }
    }
    Ok(None)
}

/// A wing that stood WING_STALL_DAYS at war with no state of its wanted line taken and none of
/// its divisions in land it does not control gives the line's first state up (to the group's
/// plan, or to a pocket) and attacks the next one: its own orders are cleared once, then its
/// front is clicked at the new line and the offensive drawn and executed as at the start of a
/// war. `wanted` loses the states given up. Never a new front of another army.
#[allow(clippy::too_many_arguments)]
fn wing_stall(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    u: &Unit,
    me: &str,
    roster: &Value,
    wanted: &mut Vec<i64>,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let gk = key(id, &format!("wingskip:{}", u.name));
    let given = state.done.get(&gk).copied().unwrap_or(0).max(0) as usize;
    let drop = given.min(wanted.len().saturating_sub(1));
    wanted.drain(..drop);
    let sk = key(id, &format!("wingsince:{}", u.name));
    let since = *state.done.entry(sk.clone()).or_insert(now);
    let stands: Vec<i64> = army_row(roster, &u.name)
        .and_then(|r| r["states"].as_object())
        .map(|m| m.keys().filter_map(|k| k.parse().ok()).collect())
        .unwrap_or_default();
    let across = !stands.is_empty() && held(tools, me, &stands).len() < stands.len();
    let gained = !held(tools, me, wanted).is_empty();
    if across || gained {
        state.done.insert(sk, now);
        return Ok(None);
    }
    if now - since < WING_STALL_DAYS * DAY || wanted.len() < 2 {
        return Ok(None);
    }
    let gone = wanted.remove(0);
    state.done.insert(gk, (given + 1) as i64);
    state.done.insert(sk, now);
    state.op_notes.insert(
        format!("{id}:{}", u.name),
        format!(
            "{}: stood {WING_STALL_DAYS} days with no state of its line taken: state {gone} left to the group, the next line {wanted:?}",
            u.name
        ),
    );
    let line = order(
        state,
        tools,
        lease,
        id,
        &format!(
            "{} stands before state {gone}: its orders cleared for the line {wanted:?}",
            u.name
        ),
        "hoi4_army_plan",
        json!({"army": u.name, "clear_orders": true}),
    )?;
    Ok(Some(line))
}

/// The neck state of the pocket `army` is an arm of, while that pocket stands.
fn pocket_neck(state: &State, army: &str) -> Option<i64> {
    let neck = state.done.get("pocket:neck").copied()?;
    state
        .done
        .contains_key(&format!("pocket:arm:{army}"))
        .then_some(neck)
}

/// The line a spearhead is painted to at war: the states of its own thrust still to take, then
/// the nearest state of the operation's line; a state its spearhead has not taken in
/// STRIKE_MAX_DAYS is handed to the attacker that can take it (`handoff_taker`) and the spearhead goes on to the next (qt1,
/// 19 Nov 2026: Panzergruppe Ost stood 35 days in Lodz on a Warsaw spearhead, behind the
/// Vistula and the city, while the states round it stood open).
#[allow(clippy::too_many_arguments)]
fn spear_line(
    state: &mut State,
    id: &str,
    roster: &Value,
    u: &Unit,
    me: &str,
    tools: &dyn Tools,
    op_line: &[i64],
    now: GameHour,
) -> Vec<i64> {
    // AN ARM OF A POCKET goes to the neck whatever its spearhead gave up before: the pocket has
    // its own time (POCKET_CLOSE_DAYS). w92c (28 Nov 2026): Army 7 had left state 35 to the
    // infantry 51 hours before the pocket "Army 9 and Army 7 meet in state 35 to cut off [36]"
    // was chosen; its line [35] was filtered out, it went on elsewhere, and the neck was given up
    // after 6 days with one arm
    if let Some(neck) = pocket_neck(state, &u.name) {
        if u.line == [neck] {
            return vec![neck];
        }
    }
    let skipped = |state: &State, s: i64| {
        state
            .done
            .contains_key(&key(id, &format!("spearskip:{}:{s}", u.name)))
            || decisive_off(state, id, s)
    };
    let have = held(tools, me, &u.line);
    let mut next: Vec<i64> = u
        .line
        .iter()
        .copied()
        .filter(|s| !have.contains(s) && !skipped(state, *s))
        .collect();
    if next.is_empty() {
        // the state the armour's ground cost chose (`armour_ground`), while still to take
        let pick = state
            .done
            .get(&key(id, &format!("armourpick:{}", u.name)))
            .copied()
            .filter(|s| !skipped(state, *s) && held(tools, me, &[*s]).is_empty());
        next = match pick {
            Some(s) => vec![s],
            None => solo_line(state, roster, &u.name, op_line)
                .into_iter()
                .filter(|s| !skipped(state, *s))
                .take(1)
                .collect(),
        };
    }
    let Some(target) = next.last().copied() else {
        return next;
    };
    let fk = key(id, &format!("spearfor:{}", u.name));
    let sk = key(id, &format!("spearsince:{}", u.name));
    if state.done.get(&fk) != Some(&target) {
        state.done.insert(fk, target);
        state.done.insert(sk, now);
    } else if state
        .done
        .get(&sk)
        .is_some_and(|t| (now - t) as f64 >= STRIKE_MAX_DAYS * DAY as f64)
    {
        state
            .done
            .insert(key(id, &format!("spearskip:{}:{target}", u.name)), now);
        // handed on, not dropped: the attacker that can take it ends its line there
        // (`handoff_taker`)
        state
            .done
            .entry(key(id, &format!("handoff:{target}")))
            .or_insert(now);
        state.op_notes.insert(
            format!("{id}:{}", u.name),
            format!(
                "{}: state {target} not taken in {STRIKE_MAX_DAYS} days on its spearhead: handed to the attacker that can take it",
                u.name
            ),
        );
        return spear_line(state, id, roster, u, me, tools, op_line, now);
    }
    next
}

/// The states the operation's spearheads handed on (`handoff:<state>`), in state order.
fn handed_states(state: &State, id: &str) -> Vec<i64> {
    let pre = key(id, "handoff:");
    let mut out: Vec<i64> = state
        .done
        .keys()
        .filter_map(|k| k.strip_prefix(pre.as_str())?.parse().ok())
        .collect();
    out.sort_unstable();
    out
}

/// The attacker that takes a spearhead's stalled objective `t`, and whether an offensive of its
/// own already aims there; pure. Never a spearhead or an arm of a closed pocket. First the
/// attacker with most divisions whose offensive targets `t`; else the one with most divisions
/// whose front touches `t`; else the army group; else the attacker with most divisions.
fn handoff_taker(attackers: &[&Unit], roster: &Value, t: i64) -> Option<(String, bool)> {
    let takers: Vec<&Unit> = attackers
        .iter()
        .copied()
        .filter(|u| !u.spear && !u.ring)
        .collect();
    let most = |pick: &dyn Fn(&Unit) -> bool| {
        takers
            .iter()
            .filter(|u| pick(u))
            .max_by_key(|u| {
                (
                    unit_division_count(roster, u),
                    std::cmp::Reverse(u.name.clone()),
                )
            })
            .map(|u| u.name.clone())
    };
    let aiming = |u: &Unit| {
        offensives(roster, &u.name)
            .iter()
            .any(|o| ints(&o["target"]["states"]).contains(&t))
    };
    let touching = |u: &Unit| {
        orders(roster, &u.name)
            .iter()
            .any(|o| text(&o["kind"]) == "front" && ints(&o["line"]["states"]).contains(&t))
    };
    if let Some(n) = most(&aiming) {
        return Some((n, true));
    }
    most(&touching)
        .or_else(|| most(&|u: &Unit| u.role == Role::Group))
        .or_else(|| most(&|_: &Unit| true))
        .map(|n| (n, false))
}

/// The own provinces of `armies` that draw more supply than they receive, from a `hoi4_supply`
/// read: (province, state, divisions, supply over demand, railway level), the most starved first
/// (its divisions times the missing share). Pure.
fn starved_start(read: &Value, armies: &HashSet<String>) -> Vec<(i64, i64, i64, f64, i64)> {
    let army_of: HashMap<String, String> = list(read, "divisions")
        .iter()
        .filter_map(|d| {
            let id = d["id"]
                .as_str()
                .map(String::from)
                .or_else(|| d["id"].as_i64().map(|n| n.to_string()))?;
            Some((id, text(&d["army"]).to_string()))
        })
        .collect();
    let mut out: Vec<(i64, i64, i64, f64, i64)> = list(read, "provinces")
        .iter()
        .filter_map(|p| {
            let ids: Vec<String> = list(p, "division_ids")
                .iter()
                .filter_map(|v| {
                    v.as_str()
                        .map(String::from)
                        .or_else(|| v.as_i64().map(|n| n.to_string()))
                })
                .collect();
            let n = ids
                .iter()
                .filter(|i| army_of.get(*i).is_some_and(|a| armies.contains(a)))
                .count() as i64;
            let supply = p["supply"].as_f64()?;
            let demand = p["demand"].as_f64().filter(|d| *d > 0.0)?;
            (n > 0 && supply < demand).then(|| {
                (
                    p["province_id"].as_i64().unwrap_or(0),
                    p["state_id"].as_i64().unwrap_or(0),
                    n,
                    supply / demand,
                    p["railway_level"].as_i64().unwrap_or(0),
                )
            })
        })
        .collect();
    out.sort_by(|a, b| {
        let w = |r: &(i64, i64, i64, f64, i64)| r.2 as f64 * (1.0 - r.3);
        w(b).total_cmp(&w(a)).then(a.0.cmp(&b.0))
    });
    out
}

/// The armies whose divisions attack in the operation: its attackers and line formations, a
/// group's member armies with them.
fn attacking_armies(units: &[Unit], roster: &Value) -> HashSet<String> {
    let mut armies: HashSet<String> = HashSet::new();
    for u in units.iter().filter(|u| attacker(u) || u.role == Role::Line) {
        armies.insert(u.name.clone());
        armies.extend(u.members.iter().cloned());
        if u.role == Role::Group {
            armies.extend(
                list(roster, "armies")
                    .iter()
                    .filter(|r| r["army_group"].as_str() == Some(u.name.as_str()))
                    .map(|r| text(&r["army"]).to_string()),
            );
        }
    }
    armies
}

/// THE STUCK POINT (`push`, on unless `false`; `push.min_hours` default 72, `push.days` 5,
/// `push.divisions` 6): once a game day at war, a battle of ours that has stood `min_hours`, is
/// not being won and has width to spare, bordered by own provinces whose fit divisions stand idle
/// beside it, is attacked from those sides by a direct order (`hoi4_army_move` with the
/// divisions, the province as target): the one place besides a pocket where a direct order breaks
/// a stuck point (the owner's model); the plan's lines stay as they are; one battle in `days`
/// (`capacity::stuck_push`). The battle plan attacks a province from the sides its divisions'
/// own scores choose (o96a, 28 Nov 2026: 3-7 of the 7-11 enemy provinces in reach attacked).
#[allow(clippy::too_many_arguments)]
fn stuck_push_step(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    op: &Value,
    units: &[Unit],
    roster: &Value,
    wars: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let cfg = &op["push"];
    if *cfg == json!(false) || state.skipped(now, "oppush", id) {
        return Ok(None);
    }
    state.skip(now, "oppush", id, DAY);
    let Ok(mut battles) = tools.call("hoi4_battles", &json!({"divisions": true})) else {
        return Ok(None);
    };
    // a battle in a state the decisive objective leaves alone gets no push (pr193c: pushes and
    // sideways moves fed 549 and 9559 behind the Maginot)
    if let Some(rows) = battles["list"].as_array_mut() {
        rows.retain(|b| {
            !b["state"]
                .as_i64()
                .is_some_and(|s| decisive_off(state, id, s))
        });
    }
    // the enemies at war this operation fights, their border states and ours facing them
    let at_war = war_tags(wars);
    let tags: Vec<String> = strings(op, "enemies")
        .into_iter()
        .filter(|t| at_war.contains(t))
        .collect();
    let mut enemy_states: Vec<i64> = Vec::new();
    let mut own_front: Vec<i64> = Vec::new();
    for b in list(wars, "borders") {
        if tags.iter().any(|t| t == text(&b["neighbour_tag"])) {
            enemy_states.extend(ints(&b["neighbour_states"]));
            own_front.extend(ints(&b["own_border_states"]));
        }
    }
    // THE POCKETS (`pockets`, on unless false): the enemy land the map shows cut off from its
    // supply (hoi4_pockets, once a day with this step), listed province by province (a larger
    // area is a theatre, not a pocket); its provinces are attacked first (REDUCE, below)
    let pockets: Vec<Value> = if op["pockets"] == json!(false) || tags.is_empty() {
        Vec::new()
    } else {
        tools
            .call("hoi4_pockets", &json!({"enemy": tags}))
            .map(|r| {
                list(&r, "pockets")
                    .iter()
                    .filter(|p| p["province_ids"].is_array())
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    };
    let states: Vec<i64> = {
        let mut v: Vec<i64> = list(&battles, "list")
            .iter()
            .filter(|b| text(&b["our_side"]) == "attacker")
            .filter_map(|b| b["state"].as_i64())
            .collect();
        v.extend(pockets.iter().flat_map(|p| ints(&p["states"])));
        v.extend(enemy_states.iter().copied());
        v.extend(own_front.iter().copied());
        let mut seen = HashSet::new();
        v.retain(|s| seen.insert(*s));
        v.truncate(128);
        v
    };
    if states.is_empty() {
        return Ok(None);
    }
    let Ok(read) = tools.call("hoi4_supply", &json!({})) else {
        return Ok(None);
    };
    let Ok(graph) = tools.call("hoi4_province_graph", &json!({"states": states})) else {
        return Ok(None);
    };
    let g = ground::read_graph(&graph);
    let mut armies = attacking_armies(units, roster);
    // a worn attacker (resting, or attacking exhausted: `ready_pace`) feeds no battle from more
    // sides (w129a, 28 Nov 2026: stuck points fed battles the game marked lost at organisation
    // 26-36 'from more sides')
    for u in units.iter().filter(|u| worn(state, id, &u.name)) {
        armies.remove(&u.name);
        for m in unit_members(roster, u) {
            armies.remove(&m);
        }
    }
    if let Some(line) = reduce_step(
        state, tools, id, op, &battles, &g, &read, &armies, &pockets, lease, now,
    )? {
        return Ok(Some(line));
    }
    let days = cfg["days"].as_i64().filter(|d| *d >= 1).unwrap_or(5);
    let pushed = |p: i64| {
        state
            .done
            .get(&key(id, &format!("push:{p}")))
            .is_some_and(|t| now.saturating_sub(*t) < days * DAY)
    };
    let Some(push) = capacity::stuck_push(
        &battles,
        &g,
        &read,
        &armies,
        cfg["min_hours"].as_i64().filter(|h| *h >= 1).unwrap_or(72),
        cfg["divisions"]
            .as_u64()
            .filter(|n| (1..=48).contains(n))
            .unwrap_or(6) as usize,
        &pushed,
    ) else {
        return shed_step(
            state,
            tools,
            id,
            op,
            &battles,
            &g,
            &read,
            &armies,
            &enemy_states,
            lease,
            now,
        );
    };
    state
        .done
        .insert(key(id, &format!("push:{}", push.province)), now);
    let what = format!(
        "stuck point: the battle at {} stood {} days not won, attacked from {} of the {} own sides: {} of {} attack it from {:?}",
        push.province,
        push.hours / 24,
        push.used,
        push.sides,
        push.divisions.len(),
        push.army,
        push.from
    );
    state
        .op_notes
        .insert(format!("{id}:push"), format!("operation {id}: {what}"));
    Ok(Some(order(
        state,
        tools,
        lease,
        id,
        &what,
        "hoi4_army_move",
        json!({"army": push.army, "divisions": push.divisions, "province_id": push.province, "state_id": push.state}),
    )?))
}

/// REDUCE (READINESS F8/B11, coordinator order 11 Dec 2026: operations had no reduce step and the
/// group's plan left every pocket standing): the provinces of the pockets the map shows (see
/// `stuck_push_step`) that no battle of ours attacks are attacked by the divisions waiting beside
/// them where they cannot fight (the reserve of a full battle, the fit idle ones on the line;
/// `capacity::shed` on the pocket's provinces only), by a direct order of the one army with most
/// of them, at most `push.divisions` (6), one pocket province in `push.days` (5); `push: false`
/// switches the step off with the push. The note names the pockets read and the one attacked, or why none was.
#[allow(clippy::too_many_arguments)]
fn reduce_step(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    op: &Value,
    battles: &Value,
    g: &HashMap<i64, ground::Prov>,
    read: &Value,
    armies: &HashSet<String>,
    pockets: &[Value],
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let nk = format!("{id}:pockets");
    if pockets.is_empty() {
        state.op_notes.remove(&nk);
        return Ok(None);
    }
    let ours: HashSet<i64> = list(read, "divisions")
        .iter()
        .filter_map(|d| d["province_id"].as_i64())
        .collect();
    let inside: HashSet<i64> = pockets
        .iter()
        .flat_map(|p| ints(&p["province_ids"]))
        .filter(|p| !ours.contains(p))
        .collect();
    let shown = pockets
        .iter()
        .map(|p| {
            format!(
                "{} provinces in states {:?}",
                p["provinces"],
                ints(&p["states"])
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    let cfg = &op["push"];
    let widths = template_widths(state, tools, now);
    let ws: Vec<f64> = list(read, "divisions")
        .iter()
        .filter(|d| armies.contains(text(&d["army"])))
        .filter_map(|d| widths.get(text(&d["template"])).copied())
        .collect();
    let width = if ws.is_empty() {
        ground::WIDTH_UNKNOWN
    } else {
        ws.iter().sum::<f64>() / ws.len() as f64
    };
    let days = cfg["days"].as_i64().filter(|d| *d >= 1).unwrap_or(5);
    let pushed = |p: i64| {
        state
            .done
            .get(&key(id, &format!("push:{p}")))
            .is_some_and(|t| now.saturating_sub(*t) < days * DAY)
    };
    let most = cfg["divisions"]
        .as_u64()
        .filter(|n| (1..=48).contains(n))
        .unwrap_or(6) as usize;
    let Some(push) = capacity::shed(battles, g, read, armies, &inside, width, most, &pushed) else {
        state.op_notes.insert(
            nk,
            format!(
                "operation {id}: pockets {shown}: every province attacked already, or no division                  waits free beside one"
            ),
        );
        return Ok(None);
    };
    state
        .done
        .insert(key(id, &format!("push:{}", push.province)), now);
    let n = state
        .done
        .get(&key(id, "reduce_orders"))
        .copied()
        .unwrap_or(0)
        + 1;
    state.done.insert(key(id, "reduce_orders"), n);
    let what = format!(
        "reduce: {} of {} attack pocket province {} (state {}) from {:?}; pockets {shown}",
        push.divisions.len(),
        push.army,
        push.province,
        push.state,
        push.from
    );
    state.op_notes.insert(nk, format!("operation {id}: {what}"));
    Ok(Some(order(
        state,
        tools,
        lease,
        id,
        &what,
        "hoi4_army_move",
        json!({"army": push.army, "divisions": push.divisions, "province_id": push.province, "state_id": push.state}),
    )?))
}

/// SHED TO THE UNATTACKED (`push.shed`, OFF unless `true`): with no stuck battle to push, the
/// divisions that wait where they cannot fight (a full battle's reserve, the fit idle ones on the
/// line) attack the enemy province beside them that no battle of ours attacks (`capacity::shed`),
/// by a direct order of the one army with most of them, within its refinement cool-down; one
/// province in `push.days`. w101a (28 Nov 2026, W+10): 3488 held 21 for a width of 7, 4 of the 7
/// enemy provinces in reach were attacked, and no push went out in ten war days.
/// OFF BY DEFAULT (engineer 104): the first leg with it on (w101c, 28 Nov 2026) shed 9 divisions
/// of the Holland group by the mouse in its first three war turns, Holland held every state on
/// W+15 where w101b without it had Holland out on W+3.1, and the engaged share fell (8-22% against
/// 10-36%): a refinement that lowers the engaged share or delays a capitulation stays off until a
/// leg proves it.
#[allow(clippy::too_many_arguments)]
fn shed_step(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    op: &Value,
    battles: &Value,
    g: &HashMap<i64, ground::Prov>,
    read: &Value,
    armies: &HashSet<String>,
    enemy_states: &[i64],
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let cfg = &op["push"];
    if cfg["shed"] != json!(true) || enemy_states.is_empty() {
        return Ok(None);
    }
    let due: HashSet<String> = armies
        .iter()
        .filter(|a| refine_due(state, id, op, a, now))
        .cloned()
        .collect();
    if due.is_empty() {
        return Ok(None);
    }
    let ours: HashSet<i64> = list(read, "divisions")
        .iter()
        .filter_map(|d| d["province_id"].as_i64())
        .collect();
    // the enemy's border states and the states its battles stand in (deeper as the front moves)
    let mut theirs: HashSet<i64> = enemy_states.iter().copied().collect();
    theirs.extend(
        list(battles, "list")
            .iter()
            .filter(|b| text(&b["our_side"]) == "attacker")
            .filter_map(|b| b["state"].as_i64()),
    );
    let enemy = ground::enemy_provinces(g, &theirs, &ours, &HashSet::new());
    // the mean width of the divisions that may go
    let widths = template_widths(state, tools, now);
    let ws: Vec<f64> = list(read, "divisions")
        .iter()
        .filter(|d| due.contains(text(&d["army"])))
        .filter_map(|d| widths.get(text(&d["template"])).copied())
        .collect();
    let width = if ws.is_empty() {
        ground::WIDTH_UNKNOWN
    } else {
        ws.iter().sum::<f64>() / ws.len() as f64
    };
    let days = cfg["days"].as_i64().filter(|d| *d >= 1).unwrap_or(5);
    let pushed = |p: i64| {
        state
            .done
            .get(&key(id, &format!("push:{p}")))
            .is_some_and(|t| now.saturating_sub(*t) < days * DAY)
    };
    let most = cfg["divisions"]
        .as_u64()
        .filter(|n| (1..=48).contains(n))
        .unwrap_or(6) as usize;
    let Some(push) = capacity::shed(battles, g, read, &due, &enemy, width, most, &pushed) else {
        return Ok(None);
    };
    state
        .done
        .insert(key(id, &format!("push:{}", push.province)), now);
    refined(state, id, &push.army, now);
    let what = format!(
        "shed: {} of {} waiting where they cannot fight attack the unattacked province {} (state {}) from {:?}",
        push.divisions.len(),
        push.army,
        push.province,
        push.state,
        push.from
    );
    state
        .op_notes
        .insert(format!("{id}:push"), format!("operation {id}: {what}"));
    Ok(Some(order(
        state,
        tools,
        lease,
        id,
        &what,
        "hoi4_army_move",
        json!({"army": push.army, "divisions": push.divisions, "province_id": push.province, "state_id": push.state}),
    )?))
}

/// The supply nodes that feed own province `p` in a `hoi4_supply` read, the largest flow first:
/// (node province, the node's railway level). Pure.
fn feeders(read: &Value, p: i64) -> Vec<(i64, i64)> {
    let rail: HashMap<i64, i64> = list(read, "supply_nodes")
        .iter()
        .filter_map(|n| {
            Some((
                n["province_id"].as_i64()?,
                n["railway_level"].as_i64().unwrap_or(0),
            ))
        })
        .collect();
    let Some(row) = list(read, "provinces")
        .iter()
        .find(|r| r["province_id"].as_i64() == Some(p))
    else {
        return Vec::new();
    };
    let mut flows: Vec<(f64, i64)> = list(row, "flows")
        .iter()
        .filter_map(|f| {
            Some((
                f["flow"].as_f64().unwrap_or(0.0),
                f["node_province"].as_i64()?,
            ))
        })
        .collect();
    flows.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut out: Vec<(i64, i64)> = Vec::new();
    for (_, q) in flows {
        if !out.iter().any(|(x, _)| *x == q) {
            out.push((q, rail.get(&q).copied().unwrap_or(0)));
        }
    }
    out
}

/// SUPPLY BEFORE THE ATTACK (`supply.prepare`, on unless `false`): once a game day while the
/// operation prepares, the provinces where its attackers' divisions stand are read. Supply reaches
/// a province from the supply nodes (hubs, ports, the capital) that feed it, and a node carries
/// what its railway brings: for the most starved province whose feeding node has no railway, that
/// node gets one from the nearest node the network feeds (`hoi4_railway_build` to_province = the
/// node, from_nearest_node; each node once in 30 days), so the line is fed before the declaration,
/// not after the advance has outrun it. A province fed by railed nodes only is short by its
/// stack or by the hub's reach: the note says so (the capacity spread takes the stack down; the
/// hubs rule brings trucks after reading the stock). o96a (28 Nov 2026): 26 divisions in the
/// Ardennes forest province 3488 on supply 1.7 against 21.3; w96c (28 Nov): a railway to the
/// starved province's NEAREST node (to_nearest_node) chose node 3458, already the network's own,
/// as both ends: railway_not_queued.
#[allow(clippy::too_many_arguments)]
fn prepare_supply(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    op: &Value,
    units: &[Unit],
    roster: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if op["supply"]["prepare"] == json!(false) || state.skipped(now, "opprepsup", id) {
        return Ok(None);
    }
    state.skip(now, "opprepsup", id, DAY);
    let armies = attacking_armies(units, roster);
    let Ok(read) = tools.call("hoi4_supply", &json!({})) else {
        return Ok(None);
    };
    if read["supply_available"] == json!(false) {
        return Ok(None);
    }
    let starved = starved_start(&read, &armies);
    let nk = format!("{id}:supply_prepare");
    if starved.is_empty() {
        state.op_notes.insert(
            nk,
            format!("operation {id}: every province of the start line feeds its divisions"),
        );
        return Ok(None);
    }
    let shown: Vec<String> = starved
        .iter()
        .take(4)
        .map(|(p, s, n, r, _)| {
            let fed: Vec<String> = feeders(&read, *p)
                .iter()
                .map(|(q, rail)| format!("node {q} railway {rail}"))
                .collect();
            let flows = list(&read, "provinces")
                .iter()
                .find(|row| row["province_id"].as_i64() == Some(*p))
                .map_or(0, |row| list(row, "flows").len());
            format!(
                "{p} (state {s}): {n} divisions at {:.0}% of their need, fed by {}",
                r * 100.0,
                if !fed.is_empty() {
                    fed.join(", ")
                } else if flows > 0 {
                    format!("no node read ({flows} flow(s) whose node is not in the own node list)")
                } else {
                    "no node read (no flow in the read)".to_string()
                }
            )
        })
        .collect();
    state.op_notes.insert(
        nk.clone(),
        format!(
            "operation {id}: start line short of supply: {}",
            shown.join("; ")
        ),
    );
    // a railway the game did not queue for a target is that target's answer for this
    // operation (the tool names why); a target the game refused is not asked again
    let recent = |state: &State, q: i64| {
        state.done.contains_key(&key(id, &format!("prailno:{q}")))
            || state
                .done
                .get(&key(id, &format!("prail:{q}")))
                .is_some_and(|t| now.saturating_sub(*t) < 30 * DAY)
    };
    // WORTH A RAILWAY: a province short by less than one of its divisions' share of the need is
    // short by its stack, not by its line (the capacity spread takes one division off it); a
    // railway goes only where more than that is missing (w101a, 28 Nov 2026: the France prepare
    // built railways to 3444 at 96% of its need)
    let worth = |n: i64, r: f64| n as f64 * (1.0 - r) >= 1.0;
    // SHORT BY ITS STACK: a province on the railway holding more divisions than its supply feeds
    // at the stacking floor (`stack_carry`, every army's divisions counted) is fed by spreading them
    // (the start line's thinning and the capacity spread), not by a railway: w169b (29 Nov
    // 2026) the prepare's railways went to the two Rhineland provinces facing Luxembourg (31
    // divisions on 18.6 supply, railway 2 next to the Rhineland hub) and the last one before
    // the declarations to a province of one division, while the stack stayed at 25-36%
    let overstacked: HashSet<i64> = list(&read, "provinces")
        .iter()
        .filter_map(|row| {
            let n = row["divisions"].as_i64()?;
            let carry = stack_carry(
                n,
                row["supply"].as_f64()?,
                row["demand"].as_f64()?,
                i64::MAX,
            );
            // on the railway already (an unrailed province or node is still railed: o96a, w96d)
            let railed = row["railway_level"].as_i64().unwrap_or(0) >= 1;
            (railed && n > carry)
                .then(|| row["province_id"].as_i64())
                .flatten()
        })
        .collect();
    let by_stack: Vec<String> = starved
        .iter()
        .filter(|(p, _, _, _, _)| overstacked.contains(p))
        .take(4)
        .map(|(p, _, _, _, _)| p.to_string())
        .collect();
    if !by_stack.is_empty() {
        if let Some(v) = state.op_notes.get_mut(&nk) {
            v.push_str(&format!(
                "; short by their stack, to be spread (no railway): {}",
                by_stack.join(", ")
            ));
        }
    }
    let starved: Vec<(i64, i64, i64, f64, i64)> = starved
        .into_iter()
        .filter(|(p, _, n, r, _)| worth(*n, *r) && !overstacked.contains(p))
        .collect();
    let due = starved.iter().find_map(|(p, s, n, r, _)| {
        feeders(&read, *p)
            .into_iter()
            .find(|(q, rail)| *rail == 0 && !recent(state, *q))
            .map(|(q, _)| (*p, *s, *n, *r, q))
    });
    let Some((p, s, n, r, q)) = due else {
        // NO NODE READ: the read names no feeding node for the worst-fed start province (w96d, 28
        // Nov 2026: every start province 'fed by no node', no railway in the whole prepare, the
        // start line at 51% supply against 63%): the railway goes to that province's nearest
        // railway end from the nearest fed node, as the tool chooses them (to_nearest_node,
        // from_nearest_node), once a province in 30 days
        let Some((p, s, n, r, _)) = starved
            .iter()
            .find(|(p, _, _, _, _)| feeders(&read, *p).is_empty() && !recent(state, *p))
            .copied()
        else {
            return Ok(None);
        };
        state.done.insert(key(id, &format!("prail:{p}")), now);
        let line = order(
            state,
            tools,
            lease,
            id,
            &format!(
                "supply before the attack: railway toward province {p} (state {s}: {n} divisions at {:.0}% of their need; no feeding node read: its nearest railway end)",
                r * 100.0
            ),
            "hoi4_railway_build",
            json!({"to_province": p, "to_state": s, "to_nearest_node": true, "from_nearest_node": true}),
        )?;
        supply_work_queued(state, id, p, s, n, r, &line, now);
        return Ok(Some(line));
    };
    state.done.insert(key(id, &format!("prail:{q}")), now);
    let line = order(
        state,
        tools,
        lease,
        id,
        &format!(
            "supply before the attack: railway to the supply node in province {q}, which feeds province {p} (state {s}: {n} divisions at {:.0}% of their need)",
            r * 100.0
        ),
        "hoi4_railway_build",
        json!({"to_province": q, "from_nearest_node": true}),
    )?;
    supply_work_queued(state, id, q, s, n, r, &line, now);
    Ok(Some(line))
}

/// THE PREPARE CONFIRMS ITS SUPPLY WORK: a railway the game took is kept in the operation's
/// notes as queued; one it refused (a deferred order goes again) stands there as NOT QUEUED with
/// the tool's reason and the divisions it leaves short, and its target is not asked again in
/// this operation. p141b (29 Nov 2026): railways toward 9470 and 3283 refused 'railway_not_queued'
/// five times, retried every ~10 days, the attackers at 45-63% of their supply need, and no note
/// said the work was missing.
#[allow(clippy::too_many_arguments)]
fn supply_work_queued(
    state: &mut State,
    id: &str,
    target: i64,
    s: i64,
    n: i64,
    r: f64,
    line: &str,
    now: GameHour,
) {
    let nk = format!("{id}:supply_work");
    let head = format!("operation {id}: supply work: ");
    let mut rows: Vec<String> = state
        .op_notes
        .get(&nk)
        .map(|v| {
            v.strip_prefix(head.as_str())
                .unwrap_or(v)
                .split(" | ")
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    rows.retain(|row| !row.contains(&format!("province {target} ")));
    let row = if state.last_ok == Some(true) {
        format!("railway to province {target} (state {s}) queued")
    } else if line.contains(": false deferred") {
        // the war's next input turn sends it again
        state.done.remove(&key(id, &format!("prail:{target}")));
        return;
    } else {
        state
            .done
            .insert(key(id, &format!("prailno:{target}")), now);
        let why = line.split(": false ").nth(1).unwrap_or(line);
        format!(
            "railway to province {target} (state {s}) NOT QUEUED: {n} divisions stay at {:.0}% of their need: {}",
            r * 100.0,
            why.chars().take(160).collect::<String>()
        )
    };
    rows.push(row);
    let keep = rows.len().saturating_sub(4);
    state
        .op_notes
        .insert(nk, format!("{head}{}", rows[keep..].join(" | ")));
}

/// Whether an operation is fought for `tag`'s capitulation: its `surrender_limit` names it (an
/// operation without one: every enemy it names).
fn aims_at(op: &Value, tag: &str) -> bool {
    match op["surrender_limit"].as_object().filter(|m| !m.is_empty()) {
        Some(m) => m.contains_key(tag),
        None => strings(op, "enemies").iter().any(|e| e == tag),
    }
}

/// Whether `tag` is another operation's to take: the operation `id` is not fought for its
/// capitulation (`aims_at`) and another operation of the plan that executes (prepared and
/// attacking, not finished) names it among its enemies and is fought for it.
fn fought_elsewhere(state: &State, plan: &Value, id: &str, tag: &str) -> bool {
    let mine = list(plan, "operations")
        .iter()
        .find(|o| text(&o["id"]) == id)
        .is_some_and(|o| aims_at(o, tag));
    !mine
        && list(plan, "operations").iter().any(|o| {
            let other = text(&o["id"]);
            other != id
                && started(state, other)
                && state.done.contains_key(&key(other, "exec"))
                && strings(o, "enemies").iter().any(|e| e == tag)
                && aims_at(o, tag)
        })
}

/// ARMOUR WHERE IT CAN BREAK THROUGH (`armour_ground`, on unless `false`), once a game day per
/// spearhead formation at war:
/// - OFF ROUGH GROUND: when most of its divisions that stand in battles wait in the reserves of
///   battles on rough ground (a terrain or river penalty to the attack, or a fort: the battle's
///   own read), the state its spearhead was given by the operation (not the plan's own thrust)
///   is left to the infantry (`spearskip`), so the spearhead is painted elsewhere;
/// - THE NEXT OBJECTIVE: among the states of the operation's line and the contact states of its
///   enemies at war, the one the armour reaches cheapest from where its divisions stand by the
///   ground model's armour weights (movement, the assault penalty of terrain, rivers and forts,
///   narrow ground, roads, the hostile divisions seen), kept as `armourpick:<army>` for
///   `spear_line` instead of the nearest state.
///
/// o96a (28 Nov 2026): the Panzer divisions stood in the reserves of the Ardennes forest battles
/// (3488, then 13375) for 25 days at 10-24% supply, none in the one plains battle; breakthroughs
/// 0, pockets 0.
#[allow(clippy::too_many_arguments)]
fn armour_ground(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    id: &str,
    op: &Value,
    u: &Unit,
    op_line: &[i64],
    wars: &Value,
    at_war: &[String],
    now: GameHour,
) {
    if op["armour_ground"] == json!(false) || state.skipped(now, "oparmour", &u.name) {
        return;
    }
    state.skip(now, "oparmour", &u.name, DAY);
    // this turn's reading only (the note grew by one pick a day: p101c's ran to 10 repeats)
    state.op_notes.remove(&format!("{id}:armour:{}", u.name));
    let Ok(read) = tools.call("hoi4_supply", &json!({})) else {
        return;
    };
    let mine: Vec<&Value> = list(&read, "divisions")
        .iter()
        .filter(|d| text(&d["army"]) == u.name)
        .collect();
    let ids: HashSet<String> = mine
        .iter()
        .filter_map(|d| {
            d["id"]
                .as_str()
                .map(String::from)
                .or_else(|| d["id"].as_i64().map(|n| n.to_string()))
        })
        .collect();
    let starts: Vec<i64> = mine
        .iter()
        .filter_map(|d| d["province_id"].as_i64())
        .collect();
    if starts.is_empty() {
        return;
    }
    let me = player(tools, plan);
    // an enemy another executing operation fights is that operation's ground: the armour goes for
    // the enemies only this operation takes (w163b, 29 Nov 2026: op_france's Panzergruppe Ost
    // turned from Sedan to Antwerp 977 at W+6.4 because Belgium, op_lowlands' enemy, was among
    // op_france's border enemies, then to Luxembourg; France held 398 of 398 points on day 14)
    let mut tags: Vec<String> = strings(op, "enemies")
        .into_iter()
        .filter(|t| at_war.contains(t))
        .collect();
    let own_only: Vec<String> = tags
        .iter()
        .filter(|t| !fought_elsewhere(state, plan, id, t))
        .cloned()
        .collect();
    if !own_only.is_empty() {
        tags = own_only;
    }
    let mut contact: Vec<i64> = list(wars, "borders")
        .iter()
        .filter(|b| tags.iter().any(|t| t == text(&b["neighbour_tag"])))
        .flat_map(|b| ints(&b["neighbour_states"]))
        .collect();
    contact.sort_unstable();
    contact.dedup();
    let mut cands: Vec<i64> = op_line.to_vec();
    for s in &contact {
        if !cands.contains(s) {
            cands.push(*s);
        }
    }
    let have = held(tools, &me, &cands);
    let skip = |state: &State, s: i64| {
        state
            .done
            .contains_key(&key(id, &format!("spearskip:{}:{s}", u.name)))
    };
    cands.retain(|s| !have.contains(s) && !skip(state, *s) && !decisive_off(state, id, *s));
    // our side: where the armour stands and our border states facing the enemies at war (the
    // way round a forest may run through our own land)
    let mut ask: Vec<i64> = mine.iter().filter_map(|d| d["state_id"].as_i64()).collect();
    ask.extend(
        list(wars, "borders")
            .iter()
            .filter(|b| tags.iter().any(|t| t == text(&b["neighbour_tag"])))
            .flat_map(|b| ints(&b["own_border_states"])),
    );
    ask.extend(cands.iter().copied());
    for t in &tags {
        ask.extend(enemy_states(tools, wars, t));
    }
    let mut seen_ids = HashSet::new();
    ask.retain(|s| seen_ids.insert(*s));
    ask.truncate(128);
    if ask.is_empty() || starts.is_empty() {
        return;
    }
    let Ok(graph) = tools.call("hoi4_province_graph", &json!({"states": ask})) else {
        return;
    };
    let g = ground::read_graph(&graph);
    // 1. OFF ROUGH GROUND
    if let Ok(battles) = tools.call("hoi4_battles", &json!({"divisions": true})) {
        let (mut in_battle, mut rough) = (0usize, 0usize);
        let mut worst: Option<i64> = None;
        // the states where a rough-ground battle of ours is held by divisions of another country
        // than the one the armour attacks (its allies got in first)
        let mut allied: HashSet<i64> = HashSet::new();
        for b in list(&battles, "list") {
            let (side, them) = if text(&b["our_side"]) == "attacker" {
                (&b["attacker"], &b["defender"])
            } else {
                (&b["defender"], &b["attacker"])
            };
            if capacity::rough_battle(b, &g) && !u.enemy.is_empty() {
                let others = list(them, "engaged_divisions")
                    .iter()
                    .chain(list(them, "reserve_divisions").iter())
                    .any(|d| d["tag"].as_str().is_some_and(|t| t != u.enemy));
                if let Some(s) = b["province"]
                    .as_i64()
                    .and_then(|p| g.get(&p))
                    .map(|r| r.state)
                {
                    if others {
                        allied.insert(s);
                    }
                }
            }
            let count = |field: &str| {
                list(side, field)
                    .iter()
                    .filter(|d| {
                        d["id"]
                            .as_str()
                            .map(String::from)
                            .or_else(|| d["id"].as_i64().map(|n| n.to_string()))
                            .is_some_and(|i| ids.contains(&i))
                    })
                    .count()
            };
            let (engaged, waiting) = (count("engaged_divisions"), count("reserve_divisions"));
            in_battle += engaged + waiting;
            if waiting > 0 && capacity::rough_battle(b, &g) {
                rough += waiting;
                worst = worst.or(b["province"].as_i64());
            }
        }
        let target = state
            .done
            .get(&key(id, &format!("spearfor:{}", u.name)))
            .copied();
        if rough >= 2 && 2 * rough >= in_battle {
            // THE PLAN'S OWN THRUST HELD BY ALLIES: the small enemy's allies got into its rough
            // ground first; the armour does not feed that battle, the infantry holds it and the
            // mass goes round over the open ground to cut it off (the owner's model: direct
            // orders only for the pocket). w101c (28 Nov 2026): Luxembourg's forest 6583 held by
            // French divisions, attacked from one side by 2 Panzer divisions engaged and 3 in
            // reserve at 65% supply, from W+1 to the end of the leg
            let own_held = target.filter(|t| u.line.contains(t) && allied.contains(t));
            match target.filter(|t| !u.line.contains(t)).or(own_held) {
                Some(t) => {
                    state
                        .done
                        .insert(key(id, &format!("spearskip:{}:{t}", u.name)), now);
                    cands.retain(|s| *s != t);
                    state.op_notes.insert(
                        format!("{id}:armour:{}", u.name),
                        format!(
                            "{}: {rough} of its {in_battle} divisions in battle wait in the reserve of rough-ground battles ({}): state {t} is left to the infantry{}",
                            u.name,
                            worst.map_or("?".into(), |p| p.to_string()),
                            if own_held.is_some() {
                                " (the plan's own thrust: another country's divisions got into its rough ground first; the armour goes round)"
                            } else {
                                ""
                            }
                        ),
                    );
                }
                None => {
                    state.op_notes.insert(
                        format!("{id}:armour:{}", u.name),
                        format!(
                            "{}: {rough} of its {in_battle} divisions in battle wait in the reserve of rough-ground battles ({}) on the plan's own thrust: kept",
                            u.name,
                            worst.map_or("?".into(), |p| p.to_string())
                        ),
                    );
                }
            }
        }
    }
    // 2. THE NEXT OBJECTIVE by the armour's ground cost
    let pk = key(id, &format!("armourpick:{}", u.name));
    // the formation's own line still to take: its spearhead's arrow goes there first
    // (`spear_line`), the pick after it
    let own_have = held(tools, &me, &u.line);
    let pending_line: Vec<i64> = u
        .line
        .iter()
        .copied()
        .filter(|s| !own_have.contains(s) && !skip(state, *s))
        .collect();
    if cands.is_empty() {
        state.done.remove(&pk);
        return;
    }
    let mut infra: HashMap<i64, f64> = HashMap::new();
    let mut points: HashMap<i64, f64> = HashMap::new();
    for t in tags.iter().cloned().chain(std::iter::once(me.clone())) {
        if let Ok(rows) = tools.call("hoi4_states", &json!({"query": t})) {
            for r in list(&rows, "states") {
                let Some(sid) = r["state_id"].as_i64() else {
                    continue;
                };
                if let Some(l) = r["buildings"]["infrastructure"].as_f64() {
                    infra.insert(sid, l);
                }
                if t != me {
                    if let Some(vp) = r["victory_points_total"].as_f64() {
                        points.insert(sid, vp);
                    }
                }
            }
        }
    }
    let seen = ground::hostile_by_state(wars, &tags);
    let allowed: HashSet<i64> = ask.iter().copied().collect();
    let gr = ground::Ground {
        g: &g,
        allowed: &|s| allowed.contains(&s),
        infrastructure: &|s| infra.get(&s).copied(),
        enemy: &|s| seen.get(&s).copied().unwrap_or(0.0),
    };
    // THE AIM HOLDS: the objective chosen before is kept while it is still to take (not held,
    // not left to the infantry) and the armour's ground still reaches it; only then is the next
    // one chosen. w163b (29 Nov 2026): Panzergruppe Ost's objective went from state 16 to 977 to
    // Luxembourg in six days as the candidates and the hostile divisions seen changed under a
    // daily re-pick, and it attacked where no breakthrough was planned
    let kept = state
        .done
        .get(&pk)
        .copied()
        .filter(|s| cands.contains(s))
        .and_then(|s| armour_objective(&gr, &starts, &[s], &points));
    let held_aim = kept.is_some();
    match kept.or_else(|| armour_objective(&gr, &starts, &cands, &points)) {
        Some((s, path, cost, worth)) => {
            state.done.insert(pk, s);
            let way: Vec<String> = path
                .iter()
                .filter_map(|p| g.get(p).map(|r| format!("{p} {}", r.terrain)))
                .collect();
            let k = format!("{id}:armour:{}", u.name);
            let before = state.op_notes.get(&k).cloned().unwrap_or_default();
            state.op_notes.insert(
                k,
                format!(
                    "{}{}: {} by worth over the armour's ground: state {s} (worth {worth:.0}, cost {cost:.1}; {}){}",
                    if before.is_empty() {
                        String::new()
                    } else {
                        format!("{before}; ")
                    },
                    u.name,
                    if held_aim {
                        "objective kept until taken or out of reach"
                    } else {
                        "next objective"
                    },
                    way.join(", "),
                    if pending_line.is_empty() {
                        String::new()
                    } else {
                        format!(
                            "; its arrow takes its own line {pending_line:?} first (the plan's thrust)"
                        )
                    }
                ),
            );
        }
        None => {
            state.done.remove(&pk);
        }
    }
}

/// The armour's next objective among `cands`: the state whose WORTH (the capitulation measure:
/// 1 a province of the state in the graph read, 10 a victory point our country sees) is largest
/// per unit of the armour's ground cost to reach it (`worth / (1 + cost)`; the cheaper on a
/// tie). The cheapest state alone sent Poland's Panzergruppe into Trans-Olza (p101c, 28 Nov 2026:
/// 'next objective by the armour's ground: state 72 (cost 6.2; 6590 hills, 9567 hills)', worth 2
/// of Poland's 1491; then Krakow's mountains): 8 mobile divisions fought no battle in 8 days and
/// stood in German Silesia to W+23 while Lodz (107) and Warsaw (269) lay over open plains. Pure.
fn armour_objective(
    gr: &ground::Ground<'_>,
    starts: &[i64],
    cands: &[i64],
    points: &HashMap<i64, f64>,
) -> Option<(i64, Vec<i64>, f64, f64)> {
    let mut best: Option<(f64, f64, i64, Vec<i64>, f64)> = None;
    for &s in cands {
        let goal: HashSet<i64> = std::iter::once(s).collect();
        let Some((path, cost)) = ground::axis(gr, starts, &goal, &ground::ARMOUR) else {
            continue;
        };
        let provinces = gr.g.values().filter(|r| r.state == s).count() as f64;
        let worth = provinces.max(1.0) + 10.0 * points.get(&s).copied().unwrap_or(0.0);
        let value = worth / (1.0 + cost.max(0.0));
        let better = best.as_ref().is_none_or(|(v, c, ..)| {
            value > *v + 1e-9 || ((value - *v).abs() <= 1e-9 && cost < *c)
        });
        if better {
            best = Some((value, cost, s, path, worth));
        }
    }
    best.map(|(_, cost, s, path, worth)| (s, path, cost, worth))
}

// THE GROUND, THE AXIS, COMMANDS, PLANNING, POCKETS AND THE OPENING (all behind operation keys,
// off unless the plan sets them; the mouse path is unchanged without them).

/// CONCENTRATION AND WIDTH (`stacking: {"by_width": true}`; `keep` divisions of reserve each
/// front province keeps over its battles' fit, default 0; `battle_reserve` the divisions a
/// battle's reserve keeps, default 0): each own front province holds no more divisions than the
/// battles it faces take with profit (`ground::province_caps`: the terrain's width and support
/// width per direction, the divisions' template width, the over-width and stacking penalties of
/// the defines), and the divisions a battle read shows waiting beyond the width are surplus too.
/// The surplus forms the second echelon (an empty border state first: the adjacent front set,
/// else a state behind the line, or the spearhead's corridor with `flank_guard`), fed forward
/// into room the battles have or to relieve a worn army.
fn by_width(op: &Value) -> bool {
    op["stacking"]["by_width"] == json!(true)
}

/// ORDERS BY COMMAND (`orders_by: "command"`): the operation's orders carry exact provinces for
/// the in-process commands of the army tools (engineer 74's mapping): a front gets `against` and
/// `own_states` (one front order per connected stretch: the Shift+click form for an army group),
/// a spearhead `target_provinces` under its front's id (`parent_order`), and an arrow that misses
/// its line a new path on the same order (`replace_order` + `target_provinces`: the set-path
/// command keeps the order's id and the divisions' planning bonus) instead of a delete or a clear.
/// Off by default: these arguments exist only where the in-process families `orders`/`orders2`
/// are built and proven (S4-ORDERS, S5-PLAN).
fn by_command(op: &Value) -> bool {
    orders_by_command(
        op,
        std::env::var("HOI4_INPROC_POST").ok().as_deref(),
        std::env::var("HOI4_BACKEND").ok().as_deref(),
    )
}

/// The default of `orders_by`: by command when the run posts both battle-plan families in
/// process (`HOI4_INPROC_POST` names `orders` and `orders2`, the backend is not `gui`), so a
/// line that moves is given a new path on the same order (set path: the order, its divisions
/// and their planning stay) instead of a new arrow or a redrawn front. t1939n (27 Nov 2026, the
/// mouse plan): the group's line was redrawn F1x -> F4x and its planning went with it. A plan's
/// own `orders_by` (`"command"`, or anything else for the mouse) always wins. Pure.
fn orders_by_command(op: &Value, posted: Option<&str>, backend: Option<&str>) -> bool {
    if let Some(chosen) = op["orders_by"].as_str() {
        return chosen == "command";
    }
    let families: HashSet<&str> = posted
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|f| !f.is_empty())
        .collect();
    backend.map(str::trim) != Some("gui")
        && families.contains("orders")
        && families.contains("orders2")
}

/// Whether the operation's orders go by command (set from the plan each tick, see `one`).
fn by_cmd(state: &State, id: &str) -> bool {
    state.done.get(&key(id, "by_command")) == Some(&1)
}

/// Whether a refinement may act on `army` now: none acted on it within the operation's
/// `refine_days` (REFINE_DAYS). Pure.
fn refine_due(state: &State, id: &str, op: &Value, army: &str, now: GameHour) -> bool {
    let days = op["refine_days"]
        .as_i64()
        .filter(|d| *d >= 0)
        .unwrap_or(REFINE_DAYS);
    state
        .done
        .get(&key(id, &format!("refine:{army}")))
        .is_none_or(|t| now.saturating_sub(*t) >= days * DAY)
}

/// A refinement acted on `army` now (see `refine_due`).
fn refined(state: &mut State, id: &str, army: &str, now: GameHour) {
    state.done.insert(key(id, &format!("refine:{army}")), now);
}

/// THE DEEP LINE (`deep_line`, on by default when orders go by command): the target line of a
/// plain offensive is the far edge of its line's states seen from our border (`ground::far_edge`:
/// the coast, the far border, the back of the last state), sent as exact provinces, so the whole
/// front advances through the enemy country instead of converging on the few provinces a stroke
/// between two state centres reads back (w92c, 28 Nov 2026: every plain offensive read back 1-4
/// provinces in the first enemy state; 21-31 divisions piled on one province; Holland 7 was
/// reached on W+4 and the group sat there until Holland retook it). Empty when off, when the
/// graph cannot be read, or when it holds none of our provinces: the stroke is drawn then.
fn deep_target(
    state: &State,
    tools: &dyn Tools,
    id: &str,
    u: &Unit,
    line: &[i64],
    wars: &Value,
) -> Vec<i64> {
    if state.done.get(&key(id, "deep_line")) != Some(&1) || line.is_empty() {
        return Vec::new();
    }
    // our side: the unit's own states and every own state on a border that faces its enemy or
    // touches the line; the enemy states on those borders let the depth reach a line behind them
    let mut ours: Vec<i64> = u.own_states.clone();
    let mut between: Vec<i64> = Vec::new();
    for b in list(wars, "borders") {
        let theirs = ints(&b["neighbour_states"]);
        if text(&b["neighbour_tag"]) == u.enemy || theirs.iter().any(|s| line.contains(s)) {
            ours.extend(ints(&b["own_border_states"]));
            between.extend(theirs);
        }
    }
    ours.sort_unstable();
    ours.dedup();
    ours.retain(|s| !line.contains(s));
    if ours.is_empty() {
        return Vec::new();
    }
    let mut ask: Vec<i64> = line.to_vec();
    for s in between.into_iter().chain(ours.iter().copied()) {
        if !ask.contains(&s) {
            ask.push(s);
        }
    }
    ask.truncate(128);
    let Ok(read) = tools.call("hoi4_province_graph", &json!({"states": ask})) else {
        return Vec::new();
    };
    let g = ground::read_graph(&read);
    let mut far = ground::far_edge(&g, line, &ours);
    // never beyond into a state the decisive objective leaves alone
    far.retain(|p| !g.get(p).is_some_and(|r| decisive_off(state, id, r.state)));
    far.truncate(1024);
    far
}

/// EVERY ENEMY OF THE OPENING HAS A FRONT: a wing standing on own states that border other
/// enemies of its operation takes their border pieces too (`enemies`), so each gets its own root,
/// its share of the wing's divisions by capacity (the hostile divisions seen there count) and its
/// own offensive. w101a (28 Nov 2026): Luxembourg borders only the Rhineland (42); Armee West Süd
/// stood there against Belgium with 14 divisions and Luxembourg was Panzergruppe Ost's alone (8
/// against 13-15 French), untaken at W+10. Spearheads keep their one narrow front.
fn widen_wings(units: &mut [Unit], enemies: &[String], wars: &Value) {
    for u in units
        .iter_mut()
        .filter(|u| u.role == Role::Wing && !u.spear)
    {
        if u.own_states.is_empty() || u.enemy.is_empty() {
            continue;
        }
        for e in enemies {
            if *e == u.enemy || u.enemies.contains(e) {
                continue;
            }
            let touches = list(wars, "borders").iter().any(|b| {
                text(&b["neighbour_tag"]) == e.as_str()
                    && ints(&b["own_border_states"])
                        .iter()
                        .any(|s| u.own_states.contains(s))
            });
            if touches {
                u.enemies.push(e.clone());
            }
        }
    }
}

/// OUT for one enemy of operation `id`: fought and no longer at war, or capitulated with no state
/// on our border, or its land left (`left_the_land`); recorded once (`out:<TAG>`) and kept. An
/// enemy that still holds a POCKET inside our land (`pocket_held`) is never out, and one marked
/// out is faced again the moment such a pocket is read (BACK IN before it re-emerges). False for
/// an enemy never fought.
fn enemy_out(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    wars: &Value,
    at_war: &[String],
    e: &str,
    now: GameHour,
) -> bool {
    let at_war = at_war.iter().any(|t| t == e);
    let fought = state.done.contains_key(&key(id, &format!("fought:{e}")));
    let ok = key(id, &format!("out:{e}"));
    if !fought {
        return false;
    }
    // a remnant still holding land on our border fights on (w43c1, 23 Nov 2026: the
    // Netherlands kept 2 of 91 points in Zeeland, the units left for Belgium and Holland
    // retook 20 points): out only with no state touching ours
    // (none of its divisions on our border: its states there are empty, w43n1)
    let touching = crate::plan_predicate::border_held(wars, e);
    // POCKETS (coordinator 9, 11 Dec: the fault that ended the 6 Dec stream): a capitulated
    // enemy keeping provinces cut off inside land we control is not out while they stand
    let pocket = at_war && pocket_held(state, e);
    // BACK IN: an enemy that un-capitulated (the game's own flag reads false again) and holds
    // our border with its divisions is faced again (w150a, 29 Nov 2026: Belgium capitulated on
    // day 11, op_lowlands marked it out and released its units, the Allies walked back in and
    // Belgium came back while no operation faced it); so is one holding a pocket, before it can
    if state.done.contains_key(&ok) && at_war && (pocket || came_back(wars, e)) {
        state.done.remove(&ok);
        return false;
    }
    if pocket {
        return false;
    }
    if !at_war
        || state.done.contains_key(&ok)
        || left_the_land(state, id, wars, e)
        || (!touching && holds(state, tools, &json!(format!("capitulated:{e}")), now))
    {
        state.done.entry(ok).or_insert(now);
        return true;
    }
    false
}

/// Whether the last pockets read (`pocket_watch`) found provinces of `tag` cut off inside our
/// land.
fn pocket_held(state: &State, tag: &str) -> bool {
    state.done.contains_key(&format!("{POCKET_OF}{tag}"))
}

/// An enemy that un-capitulated: the game's own capitulated flag reads false (not unread) and
/// its divisions hold our border again. Pure.
fn came_back(wars: &Value, tag: &str) -> bool {
    crate::plan_predicate::border_held(wars, tag)
        && crate::plan_predicate::game_capitulated(wars, tag) == Some(false)
}

/// LAND LOST: an enemy we fought on a land front that now has no land touching ours (`hoi4_wars`
/// `wars.no_land_front`: what a capitulated country keeps across the sea while its government in
/// exile keeps the war) AND that the game reads capitulated or landless (`really_out`) is out of
/// the operation: its units turn on the next enemy at once. An
/// enemy never met on land (a landing's target) is not. w101b (28 Nov 2026): Holland
/// capitulated at W+3.1 keeping three states overseas; the capitulation predicate read "not
/// capitulated" (30 of 91 victory points abroad), 82 divisions stayed "facing" Holland ("HOL day
/// 22 of 12: 82 facing it against 0") while Belgium "waits for frontage" and fell at W+21.
fn left_the_land(state: &mut State, id: &str, wars: &Value, e: &str) -> bool {
    let land = list(wars, "borders")
        .iter()
        .any(|b| text(&b["neighbour_tag"]) == e && !ints(&b["neighbour_states"]).is_empty());
    let met = key(id, &format!("land:{e}"));
    if land {
        state.done.entry(met).or_insert(0);
        return false;
    }
    if !state.done.contains_key(&met)
        || !list(&wars["wars"], "no_land_front")
            .iter()
            .any(|t| t.as_str() == Some(e))
    {
        return false;
    }
    if really_out(wars, e) {
        return true;
    }
    state.op_notes.insert(
        format!("{id}:notout:{e}"),
        format!(
            "operation {id}: {e} has no land front but has not capitulated (game flag {:?}): not out, the attack goes on over the straits or by sea",
            crate::plan_predicate::game_capitulated(wars, e)
        ),
    );
    false
}

/// REALLY OUT (seat 300): the game itself says the enemy is beaten: its own capitulated flag is
/// set (`enemy_capitulated`), or it controls no state any more (`wars.wars_won`). No land touching
/// ours is never enough by itself: a country whose last states lie across a strait or the sea
/// fights on (c11n, 6 Dec 2026: Denmark held Zealand and Copenhagen, 24 of 39 victory points,
/// across the Great Belt; op_weser_den read "enemy out of the war", cleared Army 7 and Denmark
/// never capitulated, surrender progress 0.36 on 06.09). An unread flag is not a capitulation.
/// Peace is the caller's `at_war` test. Pure.
fn really_out(wars: &Value, e: &str) -> bool {
    crate::plan_predicate::game_capitulated(wars, e) == Some(true)
        || list(&wars["wars"], "wars_won")
            .iter()
            .any(|t| t.as_str() == Some(e))
}

/// Divisions over what a choke carries before the surplus is taken off the army.
const CHOKE_MIN_SURPLUS: i64 = 3;

/// What one arrow's read-back path asks of its army (pure): `Redraw(provinces)` = the arrow
/// enters through rough ground while an open way in exists from its front, its new target is the
/// open way's path to the objective; `Cap(entry, carries)` = no open way in, the army fights the
/// choke with what it carries; None = the arrow enters over open ground (or reads no entry).
#[derive(Clone, Debug, PartialEq)]
enum ArrowGround {
    Redraw(Vec<i64>),
    Cap(i64, i64),
}

/// THE ARROW OVER OPEN GROUND (pure): `path` = the arrow's provinces as the game routed them,
/// `ours` = its front's own provinces, `theirs` = the enemy's provinces, `goal` = the arrow's
/// target states, `w` = the army's division width; `weights` the ground cost of its kind.
fn arrow_ground(
    g: &HashMap<i64, ground::Prov>,
    path: &[i64],
    ours: &HashSet<i64>,
    theirs: &HashSet<i64>,
    goal: &HashSet<i64>,
    w: f64,
    weights: &ground::Weights,
) -> Option<ArrowGround> {
    let entry = ground::arrow_entry(path, theirs)?;
    if !g.get(&entry).is_some_and(ground::rough) {
        return None;
    }
    let opens = ground::open_entries(g, ours, theirs);
    if !opens.is_empty() {
        let allowed: HashSet<i64> = theirs
            .iter()
            .filter_map(|p| g.get(p).map(|r| r.state))
            .collect();
        let gr = ground::Ground {
            g,
            allowed: &|s| allowed.contains(&s),
            infrastructure: &|_| None,
            enemy: &|_| 0.0,
        };
        if let Some((way, _)) = ground::axis(&gr, &opens, goal, weights) {
            return Some(ArrowGround::Redraw(way));
        }
    }
    let sides = ours
        .iter()
        .filter(|p| {
            g.get(p)
                .is_some_and(|r| r.borders.iter().any(|(q, _)| *q == entry))
        })
        .count();
    Some(ArrowGround::Cap(
        entry,
        ground::choke_carries(&g[&entry], sides, w),
    ))
}

/// THE ARROWS OVER OPEN GROUND (`choke` on the operation; off without it), in the prepare only
/// (planning, never at war): every attacker's offensive whose path the game routed (read back,
/// `path_ids`) is judged once: an arrow entering the enemy through one rough-ground province
/// while its front touches an open way in gets the open way's path as its new target (by command,
/// the order and its planning stay); with no open way in, an army (not a group) holding more than
/// that choke carries gives the surplus to a reserve behind the operation's line army with the
/// fewest divisions (its echelon: the feed-forward sends it where the battles have room), and the
/// opening no longer refills it. w101b (28 Nov 2026): Armee West Süd's offensive [980, 34] went
/// through the one forest battle at 3488 (Belgian Ardennes), which held 15-29 divisions for a
/// width of 2-5 in both runs while the plains of Brabant were attacked by few.
#[allow(clippy::too_many_arguments)]
fn choke_step(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    op: &Value,
    units: &[Unit],
    roster: &Value,
    wars: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if op["choke"].is_null() || op["choke"] == json!(false) {
        return Ok(None);
    }
    let min = op["choke"]["min_surplus"]
        .as_i64()
        .filter(|m| *m >= 1)
        .unwrap_or(CHOKE_MIN_SURPLUS);
    for u in units
        .iter()
        .filter(|u| attacker(u) && u.role != Role::Strike && !u.spear && !u.enemy.is_empty())
    {
        if state
            .done
            .contains_key(&key(id, &format!("choke:{}", u.name)))
            || state.skipped(now, "opchoke", &u.name)
        {
            continue;
        }
        let arrows: Vec<(Value, Value)> = orders(roster, &u.name)
            .iter()
            .filter(|f| text(&f["kind"]) == "front")
            .flat_map(|f| {
                list(f, "offensives")
                    .iter()
                    .filter(|o| !ints(&o["path_ids"]).is_empty())
                    .map(|o| (f.clone(), o.clone()))
                    .collect::<Vec<_>>()
            })
            .collect();
        if arrows.is_empty() {
            continue;
        }
        state.skip(now, "opchoke", &u.name, 2 * DAY);
        let tags: Vec<String> = std::iter::once(u.enemy.clone())
            .chain(u.enemies.iter().cloned())
            .collect();
        let mut enemy: HashSet<i64> = HashSet::new();
        for t in &tags {
            enemy.extend(enemy_states(tools, wars, t));
        }
        let mut ask: Vec<i64> = arrows
            .iter()
            .flat_map(|(f, o)| {
                ints(&f["line"]["states"])
                    .into_iter()
                    .chain(ints(&o["path_states"]))
                    .chain(ints(&o["target"]["states"]))
            })
            .collect();
        let mut es: Vec<i64> = enemy.iter().copied().collect();
        es.sort_unstable();
        ask.extend(es);
        let mut seen_ids = HashSet::new();
        ask.retain(|s| seen_ids.insert(*s));
        ask.truncate(128);
        let Ok(read) = tools.call("hoi4_province_graph", &json!({"states": ask})) else {
            continue;
        };
        let g = ground::read_graph(&read);
        let widths = template_widths(state, tools, now);
        let supply = tools.call("hoi4_supply", &json!({})).unwrap_or(Value::Null);
        let (_, w) = unit_divisions(&supply, roster, u, &widths);
        let weights = if matches!(u.role, Role::Mobile) {
            ground::ARMOUR
        } else {
            ground::INFANTRY
        };
        for (f, o) in &arrows {
            let ours: HashSet<i64> = ints(&f["line"]["ids"]).into_iter().collect();
            if ours.is_empty() {
                continue;
            }
            let theirs: HashSet<i64> = g
                .iter()
                .filter(|(p, r)| enemy.contains(&r.state) && !ours.contains(p))
                .map(|(p, _)| *p)
                .collect();
            let goal: HashSet<i64> = ints(&o["target"]["states"])
                .into_iter()
                .filter(|s| enemy.contains(s))
                .collect();
            let path = ints(&o["path_ids"]);
            let Some(judged) = arrow_ground(&g, &path, &ours, &theirs, &goal, w, &weights) else {
                continue;
            };
            let oid = o["id"].as_i64().unwrap_or(0);
            let entry = ground::arrow_entry(&path, &theirs).unwrap_or(0);
            let terrain = g
                .get(&entry)
                .map_or("?", |r| r.terrain.as_str())
                .to_string();
            state
                .done
                .insert(key(id, &format!("choke:{}", u.name)), now);
            match judged {
                ArrowGround::Redraw(way) if by_cmd(state, id) => {
                    let first = way.first().copied().unwrap_or(0);
                    let goal_state = ints(&o["target"]["states"]).first().copied().unwrap_or(0);
                    let line = order(
                        state,
                        tools,
                        lease,
                        id,
                        &format!(
                            "{}'s arrow {oid} ran through the rough-ground choke {entry} ({terrain}): its target goes over the open way in at {first} ({} provinces by command; the order and its planning stay)",
                            u.name,
                            way.len()
                        ),
                        "hoi4_army_offensive",
                        json!({"army": u.name, "state_id": goal_state,
                               "target_provinces": way, "replace_order": oid}),
                    )?;
                    return Ok(Some(line));
                }
                ArrowGround::Redraw(_) => {
                    state.op_notes.insert(
                        format!("{id}:choke:{}", u.name),
                        format!(
                            "{}'s arrow {oid} runs through the rough-ground choke {entry} ({terrain}); an open way in exists but orders go by the mouse: kept",
                            u.name
                        ),
                    );
                }
                ArrowGround::Cap(_, carries) => {
                    // what goes through the choke is the arrow's own divisions (the read-back's
                    // count), else the unit's: a group has no army row, and its count read 0
                    // (w126a, 28 Nov 2026: "Army Group 2's arrow 51 ... carries 11 of 0" for
                    // 75 lines while 16 of its divisions stood on that arrow, never capped)
                    let count = o["divisions"]
                        .as_i64()
                        .unwrap_or_else(|| unit_division_count(roster, u));
                    let surplus = count - carries;
                    // the army whose divisions leave: the unit, or for a group the member with
                    // most divisions on this arrow's front
                    let donor = if u.role == Role::Group {
                        choke_donor(&supply, roster, u, &ours)
                    } else {
                        Some(u.name.clone())
                    };
                    let note = format!(
                        "{}'s arrow {oid} runs through the rough-ground choke {entry} ({terrain}) with no open way in from its front: it carries {carries} of {count}",
                        u.name
                    );
                    let Some(donor) = donor.filter(|_| surplus >= min) else {
                        state
                            .op_notes
                            .insert(format!("{id}:choke:{}", u.name), note);
                        continue;
                    };
                    // the reserve stands behind the line army with the fewest divisions
                    let src = units
                        .iter()
                        .filter(|l| l.role == Role::Line && l.name != u.name)
                        .filter_map(|l| {
                            Some((
                                army_row(roster, &l.name)?["division_count"].as_i64()?,
                                l.name.clone(),
                            ))
                        })
                        .min()
                        .map(|(_, n)| n);
                    let Some(src) = src else {
                        state.op_notes.insert(
                            format!("{id}:choke:{}", u.name),
                            format!("{note}: no line army to stand behind, kept"),
                        );
                        continue;
                    };
                    let into = state
                        .layout
                        .get(&format!("echelon:{id}:{src}"))
                        .cloned()
                        .filter(|e| {
                            army_row(roster, e)
                                .and_then(|r| r["division_count"].as_i64())
                                .is_some_and(|n| n + surplus <= 24)
                        });
                    // the divisions farthest from the choke go first
                    let near: HashSet<i64> = g
                        .get(&entry)
                        .map(|r| r.borders.iter().map(|(q, _)| *q).collect())
                        .unwrap_or_default();
                    let mut rows: Vec<(bool, String)> = list(&supply, "divisions")
                        .iter()
                        .filter(|d| text(&d["army"]) == donor)
                        .filter_map(|d| {
                            Some((
                                d["province_id"].as_i64().is_some_and(|p| near.contains(&p)),
                                d["id"].as_str()?.to_string(),
                            ))
                        })
                        .collect();
                    rows.sort();
                    let ids: Vec<String> = rows
                        .into_iter()
                        .take((surplus as usize).min(18))
                        .map(|(_, i)| i)
                        .collect();
                    if ids.is_empty() {
                        state
                            .op_notes
                            .insert(format!("{id}:choke:{}", u.name), note);
                        continue;
                    }
                    let present: HashSet<String> = list(roster, "armies")
                        .iter()
                        .map(|a| text(&a["army"]).to_string())
                        .collect();
                    let mut args = json!({"army": donor, "divisions": ids});
                    if let Some(e) = &into {
                        args["into"] = json!(e);
                    }
                    let n = ids.len();
                    let from = if donor == u.name {
                        String::new()
                    } else {
                        format!(" (out of {donor})")
                    };
                    let line = order(
                        state,
                        tools,
                        lease,
                        id,
                        &format!("{note}: {n} go to the reserve behind {src}{from}"),
                        "hoi4_army_detach",
                        args,
                    )?;
                    if state.last_ok == Some(true) {
                        state
                            .done
                            .insert(key(id, &format!("thinned:{}", u.name)), now);
                        let made = into.clone().or_else(|| {
                            tools
                                .call("hoi4_armies", &json!({"threat": false}))
                                .ok()
                                .and_then(|after| {
                                    list(&after, "armies")
                                        .iter()
                                        .map(|a| text(&a["army"]).to_string())
                                        .find(|n| !present.contains(n))
                                })
                        });
                        if let Some(e) = made {
                            state
                                .layout
                                .insert(format!("echelon:{id}:{src}"), e.clone());
                            state
                                .done
                                .entry(key(id, &format!("echmade:{e}")))
                                .or_insert(now);
                        }
                    }
                    return Ok(Some(line));
                }
            }
        }
    }
    Ok(None)
}

/// The hostile divisions our country sees in an enemy's border states (`hoi4_wars` borders): its
/// own and any ally's standing there; 0 when unread.
fn seen_on_border(wars: &Value, tag: &str) -> f64 {
    list(wars, "borders")
        .iter()
        .find(|b| text(&b["neighbour_tag"]) == tag)
        .and_then(|b| {
            b["hostile_divisions_in_border_states"]
                .as_f64()
                .or(b["neighbour_divisions_in_border_states"].as_f64())
        })
        .unwrap_or(0.0)
}

/// The enemy has lost land: it controls fewer states than it owns (`hoi4_wars` wars[].enemy_land).
fn land_lost(wars: &Value, tag: &str) -> bool {
    list(&wars["wars"], "wars").iter().any(|w| {
        text(&w["enemy"]["tag"]) == tag
            && match (
                w["enemy_land"]["states_controlled"].as_i64(),
                w["enemy_land"]["states_owned"].as_i64(),
            ) {
                (Some(c), Some(o)) => c < o,
                _ => false,
            }
    })
}

/// The divisions of the units whose enemy is `tag` (a group counts its line armies).
fn facing_divisions(units: &[Unit], roster: &Value, tag: &str) -> i64 {
    let mut names: Vec<String> = Vec::new();
    for u in units.iter().filter(|u| attacker(u) && u.enemy == tag) {
        if u.role == Role::Group {
            names.extend(
                units
                    .iter()
                    .filter(|l| l.role == Role::Line)
                    .filter(|l| {
                        army_row(roster, &l.name).and_then(|r| r["army_group"].as_str())
                            == Some(u.name.as_str())
                    })
                    .map(|l| l.name.clone()),
            );
        } else {
            names.push(u.name.clone());
        }
    }
    names.sort();
    names.dedup();
    names
        .iter()
        .filter_map(|a| army_row(roster, a)?["division_count"].as_i64())
        .sum()
}

/// What a spent enemy is beside what faces it: the force the ratio asks against what is seen is at
/// most this share of the divisions facing it.
const SPENT_SHARE: f64 = 0.25;

/// A SPENT ENEMY (pure): it has lost land, and the ratio's force against what our country sees on
/// its border (at least one division) is at most SPENT_SHARE of what faces it.
fn spent_reading(lost: bool, facing: i64, seen: f64, ratio: f64) -> bool {
    lost && facing > 0 && ratio * seen.max(1.0) <= SPENT_SHARE * facing as f64
}

/// THE SPENT ENEMIES of the operation: at war, fought for a day, land lost and too weak to hold
/// what faces it (`spent_reading`) at two readings half a day apart, while another enemy of the
/// operation is at war and not spent; it stays spent until what faces it falls under the
/// ratio's force again. The line's states it still controls count as taken and its units turn
/// on the next enemy; its own fronts stay where they stand (a front keeps the remnant's border).
/// w101b (28 Nov 2026): Holland capitulated at W+3.1 but kept a corner of Brabant behind the
/// Belgian line; the group's line stayed on Holland's states 35 and 7, its arrow ran through
/// Belgium toward that corner ([980, 34, 977, 35]) and its 33 divisions piled 24-29 in the
/// forest of Dutch Limburg 11562 (width 5) until the line stalled at W+21; "HOL day 22 of 12: 82
/// facing it against 0".
#[allow(clippy::too_many_arguments)]
fn spent_enemies(
    state: &mut State,
    id: &str,
    op: &Value,
    units: &[Unit],
    roster: &Value,
    wars: &Value,
    enemies: &[String],
    at_war: &[String],
    now: GameHour,
) -> Vec<String> {
    let ratio = op["opening"]["ratio"].as_f64().unwrap_or(2.0);
    let mut spent: Vec<String> = Vec::new();
    for e in enemies {
        let sk = key(id, &format!("spent:{e}"));
        let fk = key(id, &format!("spentseen:{e}"));
        let war0 = state.done.get(&key(id, &format!("war0:{e}"))).copied();
        let others = enemies
            .iter()
            .any(|o| o != e && at_war.contains(o) && !spent.contains(o));
        if !at_war.contains(e) || war0.is_none_or(|w| now < w + DAY) || !others {
            state.done.remove(&fk);
            continue;
        }
        let facing = facing_divisions(units, roster, e);
        let seen = seen_on_border(wars, e);
        if state.done.contains_key(&sk) {
            // it fights back: what faces it is under the ratio's force again
            if facing > 0 && (facing as f64) < ratio * seen {
                state.done.remove(&sk);
                state.done.remove(&fk);
                state.op_notes.remove(&format!("{id}:spent:{e}"));
                continue;
            }
            spent.push(e.clone());
            continue;
        }
        if !spent_reading(land_lost(wars, e), facing, seen, ratio) {
            state.done.remove(&fk);
            continue;
        }
        let first = *state.done.entry(fk).or_insert(now);
        if now < first + DAY / 2 {
            continue;
        }
        state.done.insert(sk, now);
        spent.push(e.clone());
        state.op_notes.insert(
            format!("{id}:spent:{e}"),
            format!(
                "operation {id}: {e} is spent: land lost, {seen:.0} division(s) seen against {facing} facing it (the ratio {ratio} asks {:.0}): its states on the line count as taken, its units turn on the next enemy, its fronts stay",
                ratio * seen.max(1.0)
            ),
        );
    }
    spent
}

/// The states of `ids` the player controls or that a gone enemy (out or spent) still controls:
/// the line's states that need no more attack.
fn taken_or_gone(tools: &dyn Tools, me: &str, ids: &[i64], gone: &[String]) -> Vec<i64> {
    let mut out = held(tools, me, ids);
    if gone.is_empty() {
        return out;
    }
    for id in ids {
        if out.contains(id) {
            continue;
        }
        let Ok(read) = tools.call("hoi4_states", &json!({"query": id.to_string()})) else {
            continue;
        };
        if list(&read, "states").iter().any(|r| {
            r["state_id"].as_i64() == Some(*id) && gone.iter().any(|g| g == text(&r["controller"]))
        }) {
            out.push(*id);
        }
    }
    out
}

/// THE WRONG BORDER PIECE (orders by the mouse): at war a spearhead or wing army whose every front
/// faces none of its enemy's provinces (by the province graph of its fronts and that enemy's
/// border states) stands on another country's border section: its orders are cleared once a war
/// day, REDRAWS times, and its line's draw counts forgotten, so the reconcile draws its front and
/// spearhead afresh against the enemy now at war. By command a missing piece gets a root of its
/// own instead (`border_fronts`). w101b (28 Nov 2026): Army 7 (Panzergruppe Ost, 24 divisions
/// against 9) had the one front 59 on the French section of the Rhineland (states 978, 42; drawn
/// in peace by a click at Luxembourg's state 8); its spearhead into 8 read back NotApplied four
/// times, "the line 8 does not read back after 4 draws" held it 71 times, Luxembourg fell at W+27.
#[allow(clippy::too_many_arguments)]
fn wrong_piece(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    units: &[Unit],
    roster: &Value,
    wars: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if by_cmd(state, id) {
        return Ok(None);
    }
    let at_war = war_tags(wars);
    for u in units.iter().filter(|u| {
        matches!(u.role, Role::Mobile | Role::Strike | Role::Wing)
            && !u.enemy.is_empty()
            && at_war.contains(&u.enemy)
    }) {
        if state.skipped(now, "opwrongpiece", &u.name) {
            continue;
        }
        state.skip(now, "opwrongpiece", &u.name, DAY);
        let fronts: Vec<Value> = orders(roster, &u.name)
            .iter()
            .filter(|o| text(&o["kind"]) == "front")
            .cloned()
            .collect();
        if fronts.is_empty() {
            continue;
        }
        let wk = key(id, &format!("wrongpiece:{}:{}", u.name, u.enemy));
        let n = state.done.get(&wk).copied().unwrap_or(0);
        if n >= REDRAWS {
            continue;
        }
        let Some(faced) = faced_tags(tools, wars, &fronts, std::slice::from_ref(&u.enemy)) else {
            continue;
        };
        if faced.values().any(|f| f.contains(&u.enemy)) {
            continue;
        }
        state.done.insert(wk, n + 1);
        // the line's draws start afresh on the new front
        for pre in [
            format!("draw:{}:", u.name),
            format!("wdraw:{}:", u.name),
            format!("fronts:{}", u.name),
        ] {
            let p = key(id, &pre);
            state.done.retain(|k, _| !k.starts_with(&p));
        }
        let ids: Vec<String> = fronts
            .iter()
            .filter_map(|f| f["id"].as_i64())
            .map(|f| f.to_string())
            .collect();
        state.op_notes.insert(
            format!("{id}:wrongpiece:{}", u.name),
            format!(
                "{}: front(s) {} face no province of {}: cleared, drawn again against {} at war",
                u.name,
                ids.join(", "),
                u.enemy,
                u.enemy
            ),
        );
        return Ok(Some(order(
            state,
            tools,
            lease,
            id,
            &format!(
                "{}: its front(s) {} lie on another country's border, none faces {}: clear them to draw them again",
                u.name,
                ids.join(", "),
                u.enemy
            ),
            "hoi4_army_plan",
            json!({"army": u.name, "clear_orders": true}),
        )?));
    }
    Ok(None)
}

/// The tags among `tags` whose provinces a front order's own provinces border (province graph of
/// the fronts' states and the tags' border states); None without a graph read.
fn faced_tags(
    tools: &dyn Tools,
    wars: &Value,
    fronts: &[Value],
    tags: &[String],
) -> Option<HashMap<i64, HashSet<String>>> {
    let mut of: HashMap<i64, String> = HashMap::new();
    for b in list(wars, "borders") {
        let t = text(&b["neighbour_tag"]);
        if tags.iter().any(|x| x == t) {
            for st in ints(&b["neighbour_states"]) {
                of.insert(st, t.to_string());
            }
        }
    }
    let mut ask: Vec<i64> = fronts
        .iter()
        .flat_map(|f| ints(&f["line"]["states"]))
        .collect();
    ask.extend(of.keys().copied());
    let mut seen = HashSet::new();
    ask.retain(|s| seen.insert(*s));
    ask.truncate(128);
    if ask.is_empty() {
        return None;
    }
    let g = ground::read_graph(
        &tools
            .call("hoi4_province_graph", &json!({"states": ask}))
            .ok()?,
    );
    if g.is_empty() {
        return None;
    }
    let theirs: HashSet<i64> = g
        .iter()
        .filter(|(_, r)| of.contains_key(&r.state))
        .map(|(p, _)| *p)
        .collect();
    let mut out: HashMap<i64, HashSet<String>> = HashMap::new();
    for f in fronts {
        let Some(fid) = f["id"].as_i64() else {
            continue;
        };
        let entry = out.entry(fid).or_default();
        for p in front_provinces(f, &g, &theirs) {
            for (q, _) in g.get(&p).map(|r| r.borders.as_slice()).unwrap_or(&[]) {
                if let Some(t) = g.get(q).and_then(|r| of.get(&r.state)) {
                    entry.insert(t.clone());
                }
            }
        }
    }
    Some(out)
}

/// The enemy a front order faces: of the unit's enemy and its border enemies, the one whose border
/// (hoi4_wars own border states) shares most states with the front's line; the unit's enemy on a
/// tie or when the line reads no states.
fn front_enemy(wars: &Value, u: &Unit, front: &Value) -> String {
    let mine = ints(&front["line"]["states"]);
    let shared = |tag: &str| {
        list(wars, "borders")
            .iter()
            .filter(|b| text(&b["neighbour_tag"]) == tag)
            .flat_map(|b| ints(&b["own_border_states"]))
            .filter(|s| mine.contains(s))
            .count()
    };
    let mut best = (shared(&u.enemy), u.enemy.clone());
    for t in &u.enemies {
        let n = shared(t);
        if n > best.0 {
            best = (n, t.clone());
        }
    }
    best.1
}

/// The operation's enemy at war (not out) whose border the front's states touch most: the enemy a
/// border front turns on once its own enemy is out. None when its states border none of them.
fn next_front_enemy(
    state: &State,
    id: &str,
    op: &Value,
    u: &Unit,
    wars: &Value,
    front: &Value,
) -> Option<String> {
    let at_war = war_tags(wars);
    let mine = ints(&front["line"]["states"]);
    let mut best: Option<(usize, String)> = None;
    let mut seen: Vec<String> = Vec::new();
    for t in std::iter::once(u.enemy.clone())
        .chain(u.enemies.iter().cloned())
        .chain(strings(op, "enemies"))
    {
        if t.is_empty()
            || seen.contains(&t)
            || !at_war.contains(&t)
            || state.done.contains_key(&key(id, &format!("out:{t}")))
        {
            continue;
        }
        seen.push(t.clone());
        let n = list(wars, "borders")
            .iter()
            .filter(|b| text(&b["neighbour_tag"]) == t.as_str())
            .flat_map(|b| ints(&b["own_border_states"]))
            .filter(|s| mine.contains(s))
            .count();
        if n > 0 && best.as_ref().is_none_or(|(m, _)| n > *m) {
            best = Some((n, t));
        }
    }
    best.map(|(_, t)| t)
}

/// The states of `tag` our country sees: its controlled states (hoi4_states by tag), else its
/// border states (hoi4_wars).
fn enemy_states(tools: &dyn Tools, wars: &Value, tag: &str) -> Vec<i64> {
    let mut out: Vec<i64> = tools
        .call("hoi4_states", &json!({"query": tag}))
        .map(|r| {
            list(&r, "states")
                .iter()
                .filter(|s| s["controller"].as_str().is_none_or(|c| c == tag))
                .filter_map(|s| s["state_id"].as_i64())
                .collect()
        })
        .unwrap_or_default();
    if out.is_empty() {
        out = list(wars, "borders")
            .iter()
            .filter(|b| text(&b["neighbour_tag"]) == tag)
            .flat_map(|b| ints(&b["neighbour_states"]))
            .collect();
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// BORDER FRONTS AND THEIR DIVISIONS (by command). A unit whose front takes several enemies'
/// borders (`front.enemies`) holds one plan root per border section (the front tool posts them
/// together, each with its share); the roots facing another enemy than the unit's are marked as
/// border fronts (`bfront:<unit>:<front id>`, never repathed or deleted for the unit's line) and
/// each gets its own deep offensive toward that enemy's far edge, under that root. Any unit by
/// command with two or more fronts has its divisions spread over them (`hoi4_army_plan
/// distribute`) once per front count, and again whenever a front reads none while another holds
/// some (at most once a game day). ctl92a (28 Nov 2026): one group, two fronts drawn one after the
/// other: Holland's 0 divisions, Belgium's 68; Holland retook two of our states.
#[allow(clippy::too_many_arguments)]
fn border_fronts(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    op: &Value,
    units: &[Unit],
    roster: &Value,
    wars: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if !by_cmd(state, id) {
        return Ok(None);
    }
    for u in units.iter().filter(|u| u.role != Role::Hold) {
        let fronts: Vec<Value> = orders(roster, &u.name)
            .iter()
            .filter(|o| text(&o["kind"]) == "front")
            .cloned()
            .collect();
        if fronts.is_empty() {
            continue;
        }
        // a line army's own fronts are not executed by the operation (attacker(): groups, the
        // armour, wings): standing unexecuted under its executing group they are named
        // (w189a, 4 Dec 2026: Armee West Süd's fronts 17 and 18, 24 divisions, unexecuted in
        // every snapshot W+0..W+35 under Army Group 2's executing front 157)
        if u.role == Role::Line && war_tags(wars).contains(&u.enemy) {
            let nk = format!("{id}:idlefronts:{}", u.name);
            let group = army_row(roster, &u.name)
                .and_then(|r| r["army_group"].as_str())
                .map(str::to_string);
            let idle: Vec<i64> = fronts
                .iter()
                .filter(|f| f["executing"] != json!(true))
                .filter_map(|f| f["id"].as_i64())
                .collect();
            match group.filter(|g| executing(roster, g)) {
                Some(g) if idle.len() == fronts.len() => {
                    let n: i64 = fronts.iter().filter_map(|f| f["divisions"].as_i64()).sum();
                    state.op_notes.insert(
                        nk,
                        format!(
                            "{}: its own fronts {idle:?} ({n} divisions) stand unexecuted under the executing {g}",
                            u.name
                        ),
                    );
                }
                _ => {
                    state.op_notes.remove(&nk);
                }
            }
        }
        // 0a. the border a capitulation opened is the next enemy's front, all of it
        let op_enemies = strings(op, "enemies");
        if let Some(line) =
            capitulation_redraw(state, tools, id, u, &op_enemies, &fronts, wars, lease, now)?
        {
            return Ok(Some(line));
        }
        // 0. A MISSING BORDER PIECE: an enemy of the unit's front whose border lies in its own
        // states and that no root of the unit faces (a root drawn on another country's section,
        // or a piece the front never took) gets a root of its own by command once its war is on
        // (the game binds a root to the section of a country at war), REDRAWS tries. w101a:
        // Panzergruppe Ost's two roots lay on the French and Belgian sections of the Rhineland.
        if !state.skipped(now, "oppiece", &u.name) {
            state.skip(now, "oppiece", &u.name, DAY);
            let tags: Vec<String> = std::iter::once(u.enemy.clone())
                .chain(u.enemies.iter().cloned())
                .filter(|t| !t.is_empty())
                .collect();
            if let Some(faced) = faced_tags(tools, wars, &fronts, &tags) {
                // a root that faces another enemy of the unit and not its own is that enemy's
                // border front (by the provinces it borders, not by the states it shares)
                for (fid, ts) in &faced {
                    if ts.contains(&u.enemy) {
                        continue;
                    }
                    if let Some(t) = u.enemies.iter().find(|t| ts.contains(*t)) {
                        state
                            .done
                            .entry(key(id, &format!("bfront:{}:{fid}", u.name)))
                            .or_insert(now);
                        state
                            .done
                            .insert(key(id, &format!("bftag:{}:{fid}:{t}", u.name)), now);
                    }
                }
                let at_war_tags = war_tags(wars);
                for t in &tags {
                    if faced.values().any(|f| f.contains(t)) {
                        continue;
                    }
                    let border = list(wars, "borders").iter().find(|b| {
                        text(&b["neighbour_tag"]) == t.as_str()
                            && (u.own_states.is_empty()
                                || ints(&b["own_border_states"])
                                    .iter()
                                    .any(|s| u.own_states.contains(s)))
                    });
                    let Some(click) =
                        border.and_then(|b| ints(&b["neighbour_states"]).first().copied())
                    else {
                        continue;
                    };
                    // in peace a root against a country at peace binds to another section (the
                    // front command against Luxembourg made roots on the French and Belgian
                    // sections): noted, drawn once its war is on
                    if !at_war_tags.contains(t) {
                        state.op_notes.insert(
                            format!("{id}:piece:{}:{t}", u.name),
                            format!(
                                "{}: no front of it faces {t} yet: a root of its own is drawn when the war on {t} is on",
                                u.name
                            ),
                        );
                        continue;
                    }
                    state.op_notes.remove(&format!("{id}:piece:{}:{t}", u.name));
                    let pk = key(id, &format!("piece:{}:{t}", u.name));
                    let n = state.done.get(&pk).copied().unwrap_or(0);
                    if n >= REDRAWS {
                        continue;
                    }
                    state.done.insert(pk, n + 1);
                    let mut args = json!({"army": u.name, "state_id": click, "against": t});
                    if !u.own_states.is_empty() {
                        args["own_states"] = json!(u.own_states);
                    }
                    let line = order(
                        state,
                        tools,
                        lease,
                        id,
                        &format!(
                            "{}: no front of it faces {t}: a front of its own on {t}'s border",
                            u.name
                        ),
                        "hoi4_army_front",
                        args,
                    )?;
                    return Ok(Some(line));
                }
            }
        }
        // the roots facing another enemy are the border fronts
        if !u.enemies.is_empty() {
            for f in &fronts {
                if let Some(fid) = f["id"].as_i64() {
                    if front_enemy(wars, u, f) != u.enemy {
                        state
                            .done
                            .entry(key(id, &format!("bfront:{}:{fid}", u.name)))
                            .or_insert(now);
                    }
                }
            }
        }
        // 1. SPREAD: two or more fronts, once per count and whenever one stands empty
        if fronts.len() >= 2 && !state.skipped(now, "opspread", &u.name) {
            let count = |f: &Value| f["divisions"].as_i64().unwrap_or(0);
            let empty = fronts.iter().any(|f| f["divisions"].as_i64() == Some(0))
                && fronts.iter().any(|f| count(f) > 0);
            let sk = key(id, &format!("spread:{}:{}", u.name, fronts.len()));
            if empty || !state.done.contains_key(&sk) {
                state.skip(now, "opspread", &u.name, DAY);
                let counts: Vec<i64> = fronts.iter().map(count).collect();
                // BY CAPACITY: each front's weight is what its stretch can fight with and feed
                // (width, directions, supply, the enemy seen), not its length
                let cap = unit_rooms(state, tools, id, op, u, &fronts, wars, now);
                let (dist, how) = match cap.as_ref().map(|c| &c.rooms) {
                    Some(rooms) => {
                        let weights: serde_json::Map<String, Value> = rooms
                            .iter()
                            .map(|r| (r.id.to_string(), json!(capacity::weight(r))))
                            .collect();
                        (
                            json!({ "weights": weights }),
                            format!(" by capacity: {}", capacity::describe(rooms)),
                        )
                    }
                    None => (json!(true), " by length (no capacity read)".to_string()),
                };
                let line = order(
                    state,
                    tools,
                    lease,
                    id,
                    &format!(
                        "{}: its divisions spread over its {} fronts (now {counts:?}{}){how}",
                        u.name,
                        fronts.len(),
                        if empty { ": a front stands empty" } else { "" }
                    ),
                    "hoi4_army_plan",
                    json!({"army": u.name, "distribute": dist}),
                )?;
                if state.last_ok == Some(true) {
                    state.done.insert(sk, now);
                }
                return Ok(Some(line));
            }
        }
        // CAPACITY: in the prepare a spread far from the rooms is spread again by them; at war
        // the reserve of a battle beyond its engaged moves sideways to a front with room
        if fronts.len() >= 2 && !state.skipped(now, "opcap", &u.name) {
            state.skip(now, "opcap", &u.name, DAY);
            if let Some(line) = capacity_turn(state, tools, id, op, u, &fronts, wars, lease, now)? {
                return Ok(Some(line));
            }
        }
        // 2. each border front's own deep offensive
        // A FRONT WITHOUT AN ATTACK BESIDE ONE THAT HAS IT: at war, a front of the unit holding
        // divisions and no offensive while another of its fronts carries one is given its own
        // offensive like a border front (the game made it, e.g. after a refused redraw).
        // c13w2 (6 Dec 2026): Army Group 3's front 202 over [978 .. 35] held 35-37 divisions with
        // no offensive from 06.09 to 06.21 beside front 163's offensive 167; France stood at 0.0.
        let at_war_now = war_tags(wars);
        let carried = fronts.iter().any(|f| !list(f, "offensives").is_empty());
        let executed = state.done.contains_key(&key(id, "exec"));
        let spare: HashSet<i64> = fronts
            .iter()
            .filter(|f| {
                carried
                    && executed
                    && list(f, "offensives").is_empty()
                    && f["divisions"].as_i64().unwrap_or(0) > 0
                    && strings(op, "enemies")
                        .iter()
                        .any(|e| at_war_now.contains(e))
            })
            .filter_map(|f| f["id"].as_i64())
            .collect();
        if u.enemies.is_empty() && spare.is_empty() {
            continue;
        }
        for f in &fronts {
            let Some(fid) = f["id"].as_i64() else {
                continue;
            };
            if !(border_front(state, id, &u.name, f) || spare.contains(&fid))
                || !list(f, "offensives").is_empty()
                || state.skipped(now, "opbdraw", &format!("{}:{fid}", u.name))
            {
                continue;
            }
            let pre = key(id, &format!("bftag:{}:{fid}:", u.name));
            let tag = state
                .done
                .keys()
                .find_map(|k| k.strip_prefix(&pre).map(str::to_string))
                .unwrap_or_else(|| front_enemy(wars, u, f));
            // THE STANDING FRONT TURNS ON THE NEXT ENEMY: a border front whose enemy is out (it
            // capitulated) keeps its root, which already spans the new border (the game's section
            // runs on along the whole line), and gets its offensive into the operation's enemy at
            // war that its states border, executed in the same turn. c11w/t299p (6 Dec 2026): after
            // Belgium fell on 06.07 Army Group 3's front 164 over [8, 980, 34, 785, 29, 6] held 41
            // divisions with no offensive and not executing to 07.16; the per-enemy redraw was
            // refused ('plan_front_missing': no section of its own for the piece).
            // (before the operation's attack executed, a front's enemy not yet at war keeps it)
            let tag = if state.done.contains_key(&key(id, &format!("out:{tag}")))
                || (!war_tags(wars).contains(&tag)
                    && !pre_executing_op(state, op, now)
                    && state.done.contains_key(&key(id, "exec")))
            {
                match next_front_enemy(state, id, op, u, wars, f) {
                    Some(next) => {
                        state.op_notes.insert(
                            format!("{id}:bturn:{}:{fid}", u.name),
                            format!(
                                "{}: {tag} is out: its standing front {fid} turns on {next} (its offensive from where it stands)",
                                u.name
                            ),
                        );
                        next
                    }
                    None => tag,
                }
            } else {
                tag
            };
            // NO OFFENSIVE AGAINST A COUNTRY NOT AT WAR, outside the declaration's burst: the
            // module never saw it posted, and its failures in peace gave the order up before its
            // war (c11w, 6 Dec 2026: 'offensive of Army Group 3 against BEL from its front 164':
            // inproc_refused six times from 04.10, 'given up after 6 failures' on 05.18, the
            // first war day; drawn at war on 05.23 it read back Verified). The front stays; the
            // offensive is drawn in the burst or the war's first call, with no failures behind it.
            if !war_tags(wars).contains(&tag) && !pre_executing_op(state, op, now) {
                state.op_notes.insert(
                    format!("{id}:bfront:{}:{fid}", u.name),
                    format!(
                        "{}: its front {fid} against {tag}: no offensive before the war with {tag} (drawn in the declaration's burst)",
                        u.name
                    ),
                );
                continue;
            }
            state.skip(now, "opbdraw", &format!("{}:{fid}", u.name), DAY);
            let line = enemy_states(tools, wars, &tag);
            let side = Unit {
                enemy: tag.clone(),
                own_states: ints(&f["line"]["states"]),
                ..u.clone()
            };
            let deep = deep_target(state, tools, id, &side, &line, wars);
            if deep.is_empty() || line.is_empty() {
                state.op_notes.insert(
                    format!("{id}:bfront:{}:{fid}", u.name),
                    format!(
                        "{}: its front {fid} against {tag} has no deep line (no graph read): no offensive by command",
                        u.name
                    ),
                );
                continue;
            }
            let mut args = offensive_order(&u.name, &line, None, false);
            args["target_provinces"] = json!(deep);
            args["parent_order"] = json!(fid);
            let out = order(
                state,
                tools,
                lease,
                id,
                &format!(
                    "offensive of {} against {tag} from its front {fid} on {tag}'s far edge ({} provinces by command)",
                    u.name,
                    deep.len()
                ),
                "hoi4_army_offensive",
                args,
            )?;
            border_draw_rest(state, id, &u.name, fid, now);
            if state.last_ok == Some(true) {
                // the new arrow starts unexecuted: the execute goes in the war's next call
                state.bad.remove(&super::skip_key("opexec", &u.name));
            }
            return Ok(Some(out));
        }
    }
    Ok(None)
}

/// THE NEW BORDER AFTER A CAPITULATION (pure). `held`: own states the out enemy owned that now
/// border the next enemy; `theirs`: the next enemy's states. Over the province graph `g`: the
/// next enemy's provinces that touch the held states (the newly held border) and those the
/// fronts' provinces touch. Some((the front to give the whole new border, its state to click,
/// faced, border)) when part of the new border is faced by no front of the unit: the front that
/// faces most of it (then the one with most divisions); None when the fronts face all of it.
fn capitulation_gap(
    g: &HashMap<i64, ground::Prov>,
    held: &HashSet<i64>,
    theirs: &HashSet<i64>,
    fronts: &[Value],
) -> Option<(i64, i64, usize, usize)> {
    let enemy: HashSet<i64> = g
        .iter()
        .filter(|(_, r)| theirs.contains(&r.state))
        .map(|(p, _)| *p)
        .collect();
    let touched = |own: &mut dyn Iterator<Item = i64>| -> HashSet<i64> {
        own.flat_map(|p| {
            g.get(&p)
                .map(|r| r.borders.iter().map(|(q, _)| *q).collect::<Vec<_>>())
                .unwrap_or_default()
        })
        .filter(|q| enemy.contains(q))
        .collect()
    };
    let border = touched(
        &mut g
            .iter()
            .filter(|(_, r)| held.contains(&r.state))
            .map(|(p, _)| *p),
    );
    if border.is_empty() {
        return None;
    }
    let mut faced: HashSet<i64> = HashSet::new();
    let mut best: Option<(usize, i64, i64)> = None;
    for f in fronts {
        let Some(fid) = f["id"].as_i64() else {
            continue;
        };
        let mine = touched(&mut front_provinces(f, g, &enemy).into_iter());
        let on = mine.intersection(&border).count();
        faced.extend(mine.intersection(&border).copied());
        let rank = (on, f["divisions"].as_i64().unwrap_or(0), -fid);
        if best.is_none_or(|b| rank > b) {
            best = Some(rank);
        }
    }
    if faced.len() >= border.len() {
        return None;
    }
    let fid = -best?.2;
    // the click: the next enemy's state that holds most of the unfaced border
    let mut by_state: HashMap<i64, usize> = HashMap::new();
    for p in border.difference(&faced) {
        if let Some(r) = g.get(p) {
            *by_state.entry(r.state).or_default() += 1;
        }
    }
    let click = by_state
        .into_iter()
        .max_by_key(|(s, n)| (*n, -*s))
        .map(|(s, _)| s)?;
    Some((fid, click, faced.len(), border.len()))
}

/// THE FRONT FOLLOWS THE BORDER A CAPITULATION OPENED (by command). When an enemy of the
/// operation is out (`op:<id>:out:<TAG>`) and its states we now hold border an enemy the unit
/// fights next (its front's enemy, its other border enemies, or another enemy of the operation
/// at war), a front of the unit that faces only part of that new border is widened to the whole
/// of it (`hoi4_army_front against` that enemy on those states with `replace_order`: the game
/// gives a plan root no new path, so the pieces no standing root holds get roots of their own,
/// the divisions shared by length and place); REDRAWS tries per unit and out enemy, once a game
/// day. A root so added does not execute by itself: the unit executes again while the rest of
/// its plan runs. Line armies and groups only (the armour keeps its narrow front). w169a (29 Nov
/// 2026): Holland capitulated at W+6.5; Army Group 1's front 130, drawn against Holland, faced
/// 2-4 of the 7 Belgian provinces on the Dutch-Belgian border with 59 divisions behind 4 engaged
/// until W+14. w187a5/w189a (4 Dec 2026): the redraw by a new path was refused by the game every
/// time (a root is bound to its section); in w189a the Belgian redraw of Army Group 2 waited from
/// W+15.6 to W+21.8 for Luxembourg, its front's enemy, to fall, and the wait while no Dutch state
/// on the Belgian border was ours yet (W+7.6 to W+13.7) left no note.
#[allow(clippy::too_many_arguments)]
fn capitulation_redraw(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    u: &Unit,
    op_enemies: &[String],
    fronts: &[Value],
    wars: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if !matches!(u.role, Role::Group | Role::Line) || u.enemy.is_empty() {
        return Ok(None);
    }
    // the root a redraw added stands unexecuted under an executing plan: execute it
    let ek = key(id, &format!("capexec:{}", u.name));
    if let Some(since) = state.done.get(&ek).copied() {
        let idle = fronts.iter().any(|f| f["executing"] != json!(true));
        let runs = fronts.iter().any(|f| f["executing"] == json!(true));
        if !idle || now.saturating_sub(since) > 2 * DAY {
            state.done.remove(&ek);
        } else if runs && !state.skipped(now, "opcapexec", &u.name) {
            state.skip(now, "opcapexec", &u.name, DAY / 2);
            let line = order(
                state,
                tools,
                lease,
                id,
                &format!(
                    "{}: the front a capitulation opened stands unexecuted beside its executing fronts: execute",
                    u.name
                ),
                "hoi4_army_plan",
                json!({"army": u.name, "execute": true}),
            )?;
            if state.last_ok == Some(true) {
                state.done.remove(&ek);
            }
            return Ok(Some(line));
        }
    }
    let at_war = war_tags(wars);
    let pre = key(id, "out:");
    let outs: Vec<String> = state
        .done
        .keys()
        .filter_map(|k| k.strip_prefix(&pre).map(str::to_string))
        .collect();
    // the enemies the unit fights next: its front's, its other borders', the operation's
    let mut next: Vec<String> = Vec::new();
    for t in std::iter::once(&u.enemy)
        .chain(u.enemies.iter())
        .chain(op_enemies.iter())
    {
        if !t.is_empty() && at_war.contains(t) && !outs.contains(t) && !next.contains(t) {
            next.push(t.clone());
        }
    }
    if outs.is_empty() || next.is_empty() || state.skipped(now, "opcapredraw", &u.name) {
        return Ok(None);
    }
    state.skip(now, "opcapredraw", &u.name, DAY);
    for o in &outs {
        let rk = key(id, &format!("capredraw:{}:{o}", u.name));
        let n = state.done.get(&rk).copied().unwrap_or(0);
        if n >= REDRAWS {
            continue;
        }
        let Ok(read) = tools.call("hoi4_states", &json!({"query": o})) else {
            continue;
        };
        // the out enemy's own states (we hold them once they lie on our side of a border)
        let theirs_once: HashSet<i64> = list(&read, "states")
            .iter()
            .filter(|r| r["owner"].as_str().is_none_or(|w| w == o.as_str()))
            .filter_map(|r| r["state_id"].as_i64())
            .collect();
        let mut waits: Vec<String> = Vec::new();
        for enemy in &next {
            let borders: Vec<&Value> = list(wars, "borders")
                .iter()
                .filter(|b| text(&b["neighbour_tag"]) == enemy.as_str())
                .collect();
            let ours: HashSet<i64> = borders
                .iter()
                .flat_map(|b| ints(&b["own_border_states"]))
                .collect();
            let theirs: HashSet<i64> = borders
                .iter()
                .flat_map(|b| ints(&b["neighbour_states"]))
                .collect();
            let held: HashSet<i64> = theirs_once.intersection(&ours).copied().collect();
            if held.is_empty() {
                if !theirs.is_empty() {
                    waits.push(enemy.clone());
                }
                continue;
            }
            let mut ask: Vec<i64> = held.iter().chain(theirs.iter()).copied().collect();
            ask.extend(fronts.iter().flat_map(|f| ints(&f["line"]["states"])));
            let mut seen = HashSet::new();
            ask.retain(|s| seen.insert(*s));
            ask.sort_unstable();
            ask.truncate(128);
            let Ok(gread) = tools.call("hoi4_province_graph", &json!({"states": ask})) else {
                continue;
            };
            let g = ground::read_graph(&gread);
            let Some((fid, click, faced, border)) = capitulation_gap(&g, &held, &theirs, fronts)
            else {
                state.op_notes.remove(&format!("{id}:capredraw:{}", u.name));
                continue;
            };
            state.done.insert(rk, n + 1);
            let mut own: Vec<i64> = held.into_iter().collect();
            own.sort_unstable();
            let why = format!(
                "{}: {o} is out and its states {own:?} border {enemy}: the fronts face {faced} of the {border} {enemy} provinces there: front {fid} takes the whole new border",
                u.name
            );
            state
                .op_notes
                .insert(format!("{id}:capredraw:{}", u.name), why.clone());
            let line = order(
                state,
                tools,
                lease,
                id,
                &why,
                "hoi4_army_front",
                json!({"army": u.name, "state_id": click, "against": enemy,
                       "own_states": own, "replace_order": fid}),
            )?;
            if state.last_ok == Some(true) {
                state.done.insert(ek.clone(), now);
            }
            return Ok(Some(line));
        }
        if !waits.is_empty() {
            state.op_notes.insert(
                format!("{id}:capredraw:{}", u.name),
                format!(
                    "{}: {o} is out but none of its states on the border of {} is ours yet: the front follows once one is",
                    u.name,
                    waits.join(", ")
                ),
            );
        }
    }
    Ok(None)
}

/// After a border front's own deep offensive was sent: a failed one (w129a, 29 Nov 2026: Armee
/// West Süd's offensive against LUX from front 62 was posted and never executed, ten times, 3.6 s
/// of the war turn each, once a game day; the target line moves a little each day, so the
/// ledger's same-order rest never caught it) rests the front twice as long after each failure in
/// a row, up to `BORDER_DRAW_REST_MAX`; one that went through clears the count. Deferrals (the
/// order was not sent) count nothing.
const BORDER_DRAW_REST_MAX: GameHour = 4 * DAY;
fn border_draw_rest(state: &mut State, id: &str, army: &str, fid: i64, now: GameHour) {
    let fk = key(id, &format!("opbfail:{army}:{fid}"));
    if state.last_ok == Some(true) {
        state.done.remove(&fk);
        return;
    }
    let deferred = state
        .op_notes
        .get(id)
        .is_some_and(|l| l.contains(": false deferred"));
    if deferred {
        return;
    }
    // the count of failures in a row, kept in the done map's value
    let n = state.done.get(&fk).copied().unwrap_or(0) + 1;
    state.done.insert(fk, n);
    let rest = (DAY << n.min(8)).min(BORDER_DRAW_REST_MAX);
    state.skip(now, "opbdraw", &format!("{army}:{fid}"), rest);
}

/// The divisions of a unit (an army, or every army of a group) as a `hoi4_supply` read lists them,
/// with the mean template width of their templates (`widths`, WIDTH_UNKNOWN when unread).
fn unit_divisions(
    read: &Value,
    roster: &Value,
    u: &Unit,
    widths: &HashMap<String, f64>,
) -> (HashSet<String>, f64) {
    let members: HashSet<String> = if u.role == Role::Group {
        list(roster, "armies")
            .iter()
            .filter(|r| r["army_group"].as_str() == Some(u.name.as_str()))
            .map(|r| text(&r["army"]).to_string())
            .chain(u.members.iter().cloned())
            .collect()
    } else {
        HashSet::from([u.name.clone()])
    };
    let mut ids = HashSet::new();
    let (mut w, mut n) = (0.0, 0.0);
    for d in list(read, "divisions") {
        if !members.contains(text(&d["army"])) {
            continue;
        }
        if let Some(id) = d["id"]
            .as_str()
            .map(String::from)
            .or_else(|| d["id"].as_i64().map(|x| x.to_string()))
        {
            ids.insert(id);
        }
        w += widths
            .get(text(&d["template"]))
            .copied()
            .unwrap_or(ground::WIDTH_UNKNOWN);
        n += 1.0;
    }
    (
        ids,
        if n > 0.0 {
            w / n
        } else {
            ground::WIDTH_UNKNOWN
        },
    )
}

/// The own provinces of a front order's line: its province ids when the read carries them, else
/// the provinces of its line's states that touch an enemy province of the graph.
fn front_provinces(f: &Value, g: &HashMap<i64, ground::Prov>, enemy: &HashSet<i64>) -> Vec<i64> {
    let ids = ints(&f["line"]["ids"]);
    if !ids.is_empty() {
        return ids;
    }
    let states = ints(&f["line"]["states"]);
    let mut out: Vec<i64> = g
        .iter()
        .filter(|(_, r)| {
            states.contains(&r.state) && r.borders.iter().any(|(q, _)| enemy.contains(q))
        })
        .map(|(p, _)| *p)
        .collect();
    out.sort_unstable();
    out
}

/// What a unit's fronts can each use (`capacity` module): the rooms and the front each own front
/// province belongs to. None when the supply or the graph cannot be read. Reads only.
#[allow(clippy::too_many_arguments)]
fn unit_rooms(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    op: &Value,
    u: &Unit,
    fronts: &[Value],
    wars: &Value,
    now: GameHour,
) -> Option<CapRead> {
    let read = tools.call("hoi4_supply", &json!({})).ok()?;
    let widths = template_widths(state, tools, now);
    let roster = tools.call("hoi4_armies", &json!({"threat": false})).ok()?;
    let (mine, width) = unit_divisions(&read, &roster, u, &widths);
    let tags: Vec<String> = std::iter::once(u.enemy.clone())
        .chain(u.enemies.iter().cloned())
        .chain(strings(op, "enemies"))
        .filter(|t| !t.is_empty())
        .collect();
    let mut enemy_states: Vec<i64> = list(wars, "borders")
        .iter()
        .filter(|b| tags.iter().any(|t| t == text(&b["neighbour_tag"])))
        .flat_map(|b| ints(&b["neighbour_states"]))
        .collect();
    enemy_states.sort_unstable();
    enemy_states.dedup();
    // NO ROOM FACING WHAT IS LEFT ALONE: a stretch whose only enemy states are those the decisive
    // objective leaves alone (behind forts on every way in) takes no division in the spread or a
    // sideways move; they go where the decisive states are faced. c13w (6 Dec 2026, 07.09): after
    // Belgium fell one theatre section ran from Flanders to the Saar; 58 of the two groups' 139
    // divisions stood fresh in the Saar 978 and the Rhineland 42 facing only the Maginot 28,
    // 50 on the open ground 29/785/34, and the battles took 16 engaged of them.
    let left_alone: Vec<i64> = enemy_states
        .iter()
        .copied()
        .filter(|s| decisive_off(state, id, *s))
        .collect();
    if !left_alone.is_empty() && left_alone.len() < enemy_states.len() {
        enemy_states.retain(|s| !left_alone.contains(s));
        state.op_notes.insert(
            format!("{id}:capacity_off:{}", u.name),
            format!(
                "{}: no room facing {left_alone:?} (left alone by the decisive objective): its divisions go where the decisive states are faced",
                u.name
            ),
        );
    }
    let mut ask: Vec<i64> = fronts
        .iter()
        .flat_map(|f| ints(&f["line"]["states"]))
        .collect();
    ask.extend(enemy_states.iter().copied());
    let mut seen_ids = HashSet::new();
    ask.retain(|s| seen_ids.insert(*s));
    ask.truncate(128);
    if ask.is_empty() {
        return None;
    }
    let g = ground::read_graph(
        &tools
            .call("hoi4_province_graph", &json!({"states": ask}))
            .ok()?,
    );
    let ours: HashSet<i64> = list(&read, "divisions")
        .iter()
        .filter_map(|d| d["province_id"].as_i64())
        .collect();
    let theirs: HashSet<i64> = enemy_states.iter().copied().collect();
    let enemy = ground::enemy_provinces(&g, &theirs, &ours, &HashSet::new());
    let stretches: Vec<capacity::Stretch> = fronts
        .iter()
        .filter_map(|f| {
            Some(capacity::Stretch {
                id: f["id"].as_i64()?,
                provinces: front_provinces(f, &g, &enemy),
                divisions: f["divisions"].as_i64().unwrap_or(0),
            })
        })
        .collect();
    if stretches.len() < 2 || stretches.iter().all(|s| s.provinces.is_empty()) {
        return None;
    }
    let cfg = &op["capacity"];
    let rooms = capacity::rooms(
        &g,
        &stretches,
        &enemy,
        &|_| width,
        &capacity::feed_for(&read, Some(&mine)),
        &ground::hostile_by_state(wars, &tags),
        cfg["supply_floor"]
            .as_f64()
            .filter(|f| *f > 0.0)
            .unwrap_or(capacity::FEED_FLOOR),
        cfg["hold_ratio"]
            .as_f64()
            .filter(|f| *f >= 0.0)
            .unwrap_or(capacity::HOLD_RATIO),
    );
    let mut root_of: HashMap<i64, i64> = HashMap::new();
    for s in &stretches {
        for p in &s.provinces {
            root_of.entry(*p).or_insert(s.id);
        }
    }
    let front: HashSet<i64> = root_of.keys().copied().collect();
    let caps: HashMap<i64, i64> =
        ground::province_caps(&g, &front, &|q| enemy.contains(&q), &|_| width, 0)
            .into_iter()
            .map(|(p, c)| (p, c.cap))
            .collect();
    Some(CapRead {
        rooms,
        root_of,
        g,
        ours,
        enemy,
        caps,
        read,
    })
}

/// A capacity read (see `unit_rooms`).
struct CapRead {
    rooms: Vec<capacity::Room>,
    /// own front province -> the front order it belongs to
    root_of: HashMap<i64, i64>,
    g: HashMap<i64, ground::Prov>,
    /// own provinces where our divisions stand
    ours: HashSet<i64>,
    enemy: HashSet<i64>,
    /// own front province -> the divisions its battles take
    caps: HashMap<i64, i64>,
    /// the hoi4_supply read the rooms came from
    read: Value,
}

/// The divisions a capacity spread may leave unbalanced before it is spread again (`capacity.slack`):
/// a fifth of the unit's divisions on the fronts, at least three.
fn capacity_slack(op: &Value, rooms: &[capacity::Room]) -> i64 {
    op["capacity"]["slack"]
        .as_i64()
        .filter(|s| *s >= 1)
        .unwrap_or_else(|| (rooms.iter().map(|r| r.divisions).sum::<i64>() / 5).max(3))
}

/// The rotation's pick (pure): among `members`, the army with most worn divisions (fighting
/// organisation below `worn_below`), most worn first; among `idle`, the army with most fresh
/// divisions (organisation at or above `fresh_from`), freshest first; K = the smaller count.
/// None when either side has none.
fn rotation_pick(
    read: &Value,
    members: &[String],
    idle: &[String],
    worn_below: f64,
    fresh_from: f64,
) -> Option<(String, Vec<String>, String, Vec<String>)> {
    let org = |d: &Value| d["organisation"].as_f64().unwrap_or(0.0);
    let id_of = |d: &Value| {
        d["id"]
            .as_str()
            .map(String::from)
            .or_else(|| d["id"].as_i64().map(|n| n.to_string()))
    };
    let of = |army: &str, keep: &dyn Fn(f64) -> bool, worn_first: bool| -> Vec<(f64, String)> {
        let mut v: Vec<(f64, String)> = list(read, "divisions")
            .iter()
            .filter(|d| text(&d["army"]) == army && keep(org(d)))
            .filter_map(|d| Some((org(d), id_of(d)?)))
            .collect();
        v.sort_by(|a, b| {
            let o = a.0.total_cmp(&b.0);
            (if worn_first { o } else { o.reverse() }).then(a.1.cmp(&b.1))
        });
        v
    };
    let (mname, worn) = members
        .iter()
        .map(|m| (m.clone(), of(m, &|o| o < worn_below, true)))
        .filter(|(_, w)| !w.is_empty())
        .max_by(|a, b| a.1.len().cmp(&b.1.len()).then(b.0.cmp(&a.0)))?;
    let (rname, fresh) = idle
        .iter()
        .map(|a| (a.clone(), of(a, &|o| o >= fresh_from, false)))
        .filter(|(_, f)| !f.is_empty())
        .max_by(|a, b| a.1.len().cmp(&b.1.len()).then(b.0.cmp(&a.0)))?;
    let k = worn.len().min(fresh.len());
    Some((
        mname,
        worn.into_iter().take(k).map(|x| x.1).collect(),
        rname,
        fresh.into_iter().take(k).map(|x| x.1).collect(),
    ))
}

/// The armies a worn attacker of operation `id` may rotate with: the armies of the roster with
/// divisions that no other running operation owns, with no executing order, in contact with no
/// enemy, not kept by the plan (`lend.keep`) and not this operation's own attackers or holds.
fn idle_for_rotation(
    state: &State,
    plan: &Value,
    id: &str,
    op: &Value,
    roster: &Value,
    wars: &Value,
    own: &HashSet<String>,
) -> Vec<String> {
    let kept: HashSet<String> = list(&plan["lend"], "keep")
        .iter()
        .map(|k| text(&k["army"]).to_string())
        .collect();
    let holds: HashSet<String> = list(op, "holds")
        .iter()
        .flat_map(|h| list(h, "armies").iter())
        .map(|a| text(&a["army"]).to_string())
        .collect();
    let mut out: Vec<String> = list(roster, "armies")
        .iter()
        .filter(|r| r["division_count"].as_i64().unwrap_or(0) > 0)
        .map(|r| text(&r["army"]).to_string())
        .filter(|n| !n.is_empty() && !own.contains(n) && !kept.contains(n) && !holds.contains(n))
        .filter(|n| state.op_owned.get(n).is_none_or(|o| o == id))
        .filter(|n| !executing(roster, n) && !in_contact(roster, wars, n))
        .collect();
    out.sort();
    out
}

/// ROTATION (`rotation: false` switches it off; seat 293 after builder 203's draft): an attacker
/// of a running operation that rests or attacks exhausted (`ready_pace`) gives its worn divisions
/// (fighting organisation below the balanced mode's share of its rested peak) for as many fresh
/// ones (at or above the careful mode's share) of an idle army of the war, in three orders, one a
/// call: (1) the worn leave their army as one new army; (2) the fresh join that army; (3) the
/// worn army goes to the idle army's place to rest. The count on the line stays the same, so a
/// front over its supply gets no deeper. pr193c (4 Dec 2026): Army Group 1 rested at organisation
/// 19 of 41 from 06.09 while Army 2 (16-18 divisions at 46) stood on a hold at home all war ('no
/// executing operation has room on its front'). Every share is the game's own define.
#[allow(clippy::too_many_arguments)]
fn rotate(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    id: &str,
    op: &Value,
    units: &[Unit],
    roster: &Value,
    wars: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if op["rotation"] == json!(false) {
        return Ok(None);
    }
    let own = attacking_armies(units, roster);
    for u in units.iter().filter(|u| attacker(u)) {
        let sk = key(id, &format!("rot:{}", u.name));
        let step = state.done.get(&sk).copied();
        if step.is_none()
            && (!worn(state, id, &u.name)
                || !refine_due(state, id, op, &u.name, now)
                || state.skipped(now, "oprot", &u.name))
        {
            continue;
        }
        state.skip(now, "oprot", &u.name, DAY / 4);
        let Some(defs) = attack_defines(state, tools, now) else {
            return Ok(None);
        };
        let Ok(read) = tools.call("hoi4_supply", &json!({})) else {
            continue;
        };
        let mut members: Vec<String> = unit_members(roster, u).into_iter().collect();
        members.sort();
        let peak = state
            .done
            .get(&key(id, &format!("orgpeak:{}", u.name)))
            .map(|p| *p as f64 / 100.0)
            .unwrap_or(0.0);
        let idp = key(id, &format!("rotid:{}:", u.name));
        let worn_ids: Vec<String> = state
            .done
            .keys()
            .filter_map(|k| k.strip_prefix(idp.as_str()).map(str::to_string))
            .collect();
        let end = |state: &mut State| {
            state.done.remove(&sk);
            state.done.retain(|k, _| !k.starts_with(idp.as_str()));
        };
        let (what, tool, args, next) = match step {
            None => {
                if peak <= 0.0 {
                    continue;
                }
                let idle = idle_for_rotation(state, plan, id, op, roster, wars, &own);
                let Some((mname, worn, rname, _fresh)) = rotation_pick(
                    &read,
                    &members,
                    &idle,
                    defs.org_balanced * peak,
                    defs.org_careful * peak,
                ) else {
                    state.op_notes.insert(
                        format!("{id}:rotation:{}", u.name),
                        format!(
                            "{}: worn, and no idle army of the war ({}) holds a fresh division",
                            u.name,
                            if idle.is_empty() {
                                "none".to_string()
                            } else {
                                idle.join(", ")
                            }
                        ),
                    );
                    continue;
                };
                state.done.retain(|k, _| !k.starts_with(idp.as_str()));
                for w in &worn {
                    state.done.insert(format!("{idp}{w}"), now);
                }
                state.op_notes.insert(
                    format!("{id}:rotpair:{}", u.name),
                    format!("{mname}|{rname}"),
                );
                (
                    format!(
                        "rotation: {} worn division(s) of {mname} (organisation under {:.0}, the balanced share of {peak:.0}) leave the line for as many fresh of {rname}",
                        worn.len(),
                        defs.org_balanced * peak
                    ),
                    "hoi4_army_detach",
                    json!({"army": mname, "divisions": worn}),
                    1,
                )
            }
            Some(1) => {
                let pair = state
                    .op_notes
                    .get(&format!("{id}:rotpair:{}", u.name))
                    .cloned()
                    .unwrap_or_default();
                let (mname, rname) = pair.split_once('|').unwrap_or(("", ""));
                let fresh: Vec<String> = rotation_pick(
                    &read,
                    &[mname.to_string()],
                    &[rname.to_string()],
                    f64::INFINITY,
                    defs.org_careful * peak,
                )
                .map(|p| p.3)
                .unwrap_or_default()
                .into_iter()
                .take(worn_ids.len())
                .collect();
                if fresh.is_empty() || mname.is_empty() {
                    end(state);
                    continue;
                }
                (
                    format!(
                        "rotation: {} fresh division(s) of {rname} into {mname}",
                        fresh.len()
                    ),
                    "hoi4_army_detach",
                    json!({"army": rname, "divisions": fresh, "into": mname}),
                    2,
                )
            }
            Some(2) => {
                let pair = state
                    .op_notes
                    .get(&format!("{id}:rotpair:{}", u.name))
                    .cloned()
                    .unwrap_or_default();
                let (mname, rname) = pair.split_once('|').unwrap_or(("", ""));
                let worn_army = list(&read, "divisions")
                    .iter()
                    .find(|d| {
                        let did = d["id"]
                            .as_str()
                            .map(String::from)
                            .or_else(|| d["id"].as_i64().map(|n| n.to_string()))
                            .unwrap_or_default();
                        worn_ids.contains(&did) && text(&d["army"]) != mname
                    })
                    .map(|d| text(&d["army"]).to_string());
                let station = list(op, "reserve")
                    .iter()
                    .find(|r| text(&r["army"]) == rname)
                    .and_then(|r| r["station"].as_i64())
                    .or_else(|| army_row(roster, rname).and_then(main_state));
                let (Some(w), Some(station)) = (worn_army, station) else {
                    end(state);
                    continue;
                };
                (
                    format!("rotation: the worn {w} back to state {station} to rest"),
                    "hoi4_army_move",
                    json!({"army": w, "state_id": station}),
                    3,
                )
            }
            _ => {
                end(state);
                refined(state, id, &u.name, now);
                continue;
            }
        };
        let line = order(state, tools, lease, id, &what, tool, args)?;
        if line.contains(": false deferred") {
            // the step goes again in the war's next input turn
        } else if state.last_ok == Some(true) {
            state.done.insert(sk, next);
        } else {
            end(state);
            refined(state, id, &u.name, now);
        }
        state
            .op_notes
            .insert(format!("{id}:rotation:{}", u.name), line.clone());
        return Ok(Some(line));
    }
    Ok(None)
}

/// The spearhead's one axis (pure): when some of its `fronts` carry an offensive and some do
/// not, its divisions standing (not marching) on a front with none, for the arrowed front that
/// holds most of its divisions; None otherwise.
fn spear_one_axis(
    fronts: &[Value],
    read: &Value,
    root_of: &HashMap<i64, i64>,
    ours: &HashSet<String>,
) -> Option<(i64, Vec<String>)> {
    let arrowed: Vec<&Value> = fronts
        .iter()
        .filter(|f| !list(f, "offensives").is_empty())
        .collect();
    if arrowed.is_empty() || arrowed.len() == fronts.len() {
        return None;
    }
    let bare: HashSet<i64> = fronts
        .iter()
        .filter(|f| list(f, "offensives").is_empty())
        .filter_map(|f| f["id"].as_i64())
        .collect();
    let to = arrowed
        .iter()
        .max_by_key(|f| {
            (
                f["divisions"].as_i64().unwrap_or(0),
                std::cmp::Reverse(f["id"].as_i64().unwrap_or(0)),
            )
        })
        .and_then(|f| f["id"].as_i64())?;
    let mut ids: Vec<String> = list(read, "divisions")
        .iter()
        .filter(|d| d["heading_province"].is_null())
        .filter(|d| {
            d["province_id"]
                .as_i64()
                .and_then(|p| root_of.get(&p))
                .is_some_and(|r| bare.contains(r))
        })
        .filter_map(|d| {
            d["id"]
                .as_str()
                .map(String::from)
                .or_else(|| d["id"].as_i64().map(|n| n.to_string()))
        })
        .filter(|i| ours.contains(i))
        .collect();
    ids.sort();
    (!ids.is_empty()).then_some((to, ids))
}

/// CAPACITY AT ITS TURN (once a game day per unit with two or more fronts, by command): the rooms
/// in the note; in the prepare a spread that stands far from them (`capacity::unbalanced`) is
/// spread again by them (at most once in `refine_days`); at war the surplus of a battle whose
/// reserve outnumbers its engaged goes SIDEWAYS to the front with most room (`hoi4_army_plan
/// assign`, within the refinement cool-down), with the attack's breadth in the note.
#[allow(clippy::too_many_arguments)]
fn capacity_turn(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    op: &Value,
    u: &Unit,
    fronts: &[Value],
    wars: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if op["capacity"] == json!(false) {
        return Ok(None);
    }
    let Some(read_cap) = unit_rooms(state, tools, id, op, u, fronts, wars, now) else {
        return Ok(None);
    };
    let (rooms, root_of) = (&read_cap.rooms, &read_cap.root_of);
    let nk = format!("{id}:capacity:{}", u.name);
    let mut note = format!(
        "{}: fronts by capacity {}",
        u.name,
        capacity::describe(rooms)
    );
    let at_war = state.done.contains_key(&key(id, "exec"));
    if !at_war {
        let slack = capacity_slack(op, rooms);
        if capacity::unbalanced(rooms, slack) && refine_due(state, id, op, &u.name, now) {
            refined(state, id, &u.name, now);
            state.op_notes.insert(nk, note.clone());
            let weights: serde_json::Map<String, Value> = rooms
                .iter()
                .map(|r| (r.id.to_string(), json!(capacity::weight(r))))
                .collect();
            return Ok(Some(order(
                state,
                tools,
                lease,
                id,
                &format!("{note}: spread again by capacity (more than {slack} off)"),
                "hoi4_army_plan",
                json!({"army": u.name, "distribute": {"weights": weights}}),
            )?));
        }
        state.op_notes.insert(nk, note);
        return Ok(None);
    }
    // what the unit's fronts hold beyond what they take (SURPLUS TO THE NEXT OPERATION limits its
    // release by it)
    let beyond: i64 = rooms.iter().map(|r| r.divisions - r.cap).sum();
    state
        .done
        .insert(key(id, &format!("beyond:{}", u.name)), beyond);
    state
        .done
        .insert(key(id, &format!("beyondat:{}", u.name)), now);
    let Ok(battles) = tools.call("hoi4_battles", &json!({"divisions": true})) else {
        state.op_notes.insert(nk, note);
        return Ok(None);
    };
    let roster = tools
        .call("hoi4_armies", &json!({"threat": false}))
        .unwrap_or(Value::Null);
    let (ours, _) = unit_divisions(&read_cap.read, &roster, u, &HashMap::new());
    // THE ARMOUR ON ONE AXIS: a spearhead's divisions on a front of its own that carries no
    // offensive go to its front that does (pr193c 06.02-06.16: Panzergruppe Ost's 8 Panzer
    // divisions stood 3 on front 150 with its arrow and 5 on front 151 with none)
    if u.spear && refine_due(state, id, op, &u.name, now) {
        if let Some((to, divisions)) = spear_one_axis(fronts, &read_cap.read, root_of, &ours) {
            refined(state, id, &u.name, now);
            let what = format!(
                "{}: the armour on one axis: {} division(s) from its fronts with no offensive onto front {to}",
                u.name,
                divisions.len()
            );
            state.op_notes.insert(nk, format!("{note}; {what}"));
            return Ok(Some(order(
                state,
                tools,
                lease,
                id,
                &what,
                "hoi4_army_plan",
                json!({"army": u.name, "assign": {"order": to, "divisions": divisions}}),
            )?));
        }
    }
    // a front facing no enemy province first: its divisions fight nowhere (p101a: 22 divisions
    // on four such fronts all through the war on Poland); then the battles' reserves beyond
    // their engaged, then the front provinces standing over what their battles take (w96a W+1:
    // 10 divisions in 9522 for 4, 9 in 11470 for 2)
    let mut piles =
        capacity::dead_fronts(&read_cap.read, rooms, &|p| root_of.get(&p).copied(), &ours);
    // a front over its cap gives its surplus too, once the opening's first days are past (its
    // first war turns belong to the attack's own orders); `capacity.over_cap: false` switches it
    // off
    let opened = state
        .done
        .get(&key(id, &format!("war0:{}", u.enemy)))
        .is_some_and(|t| now.saturating_sub(*t) >= OPENING_FIRST);
    if opened && op["capacity"]["over_cap"] != json!(false) {
        piles.extend(capacity::over_rooms(
            &read_cap.read,
            rooms,
            &|p| root_of.get(&p).copied(),
            &ours,
            capacity_slack(op, rooms),
        ));
    }
    piles.extend(capacity::piles(&battles, &ours));
    piles.extend(capacity::overstacked(&read_cap.read, &read_cap.caps, &ours));
    // the breadth of the attack: enemy provinces in reach, attacked, attacked from too few sides
    let (reach, attacked, narrow) =
        capacity::breadth(&read_cap.g, &read_cap.ours, &read_cap.enemy, &battles);
    note.push_str(&format!(
        "; breadth: {attacked} of {reach} enemy provinces in reach attacked, {narrow} from fewer sides than we border them"
    ));
    let mv = capacity::sideways(&piles, rooms, &|p| root_of.get(&p).copied(), 18);
    if mv.is_none() {
        if let Some(p) = piles.first() {
            note.push_str(&format!(
                "; province {} holds {} in reserve behind {} engaged and no other front has room: the line is narrower than the force",
                p.province, p.reserve, p.engaged
            ));
        }
    }
    let Some(mv) = mv.filter(|_| refine_due(state, id, op, &u.name, now)) else {
        state.op_notes.insert(nk, note);
        return Ok(None);
    };
    refined(state, id, &u.name, now);
    state.op_notes.insert(nk, note);
    Ok(Some(order(
        state,
        tools,
        lease,
        id,
        &format!(
            "{}: {} divisions sideways onto front {}: {}",
            u.name,
            mv.divisions.len(),
            mv.to,
            mv.why
        ),
        "hoi4_army_plan",
        json!({"army": u.name, "assign": {"order": mv.to, "divisions": mv.divisions}}),
    )?))
}

/// A front's arguments with the in-process `against` and `own_states` when orders go by command.
fn command_front(state: &State, id: &str, u: &Unit, mut args: Value) -> Value {
    if by_cmd(state, id) && !u.enemy.is_empty() {
        // BORDER FRONTS: every enemy border piece in one call, one root each with its share
        args["against"] = if u.enemies.is_empty() {
            json!(u.enemy)
        } else {
            json!(std::iter::once(u.enemy.clone())
                .chain(u.enemies.iter().cloned())
                .collect::<Vec<_>>())
        };
        if !u.own_states.is_empty() {
            args["own_states"] = json!(u.own_states);
        }
    }
    args
}

/// The provinces the in-process commands take for `u`'s `line`: a formation's axis from its
/// first province in a state of the line to its end, else the line's provinces as one chain.
fn command_provinces(tools: &dyn Tools, u: &Unit, line: &[i64]) -> Vec<i64> {
    if let Some(i) = u.path.iter().position(|(_, s)| line.contains(s)) {
        return u.path[i..].iter().map(|(p, _)| *p).collect();
    }
    let ask: Vec<i64> = line.iter().take(128).copied().collect();
    if ask.is_empty() {
        return Vec::new();
    }
    let Ok(read) = tools.call("hoi4_province_graph", &json!({"states": ask})) else {
        return Vec::new();
    };
    ground::line_provinces(&ground::read_graph(&read), line)
}

/// Of a unit's front orders, the one whose own provinces border the line's first state most (the
/// newest on a tie): the root a spearhead into that state goes under. w101a (28 Nov 2026):
/// Panzergruppe Ost held two roots, 59 along the French border of the Rhineland and 60 facing
/// Belgium and Luxembourg; its spearhead into Luxembourg went under the first root, 59, and read
/// back NotApplied. None without a graph read or a front touching the state.
fn facing_front(tools: &dyn Tools, fronts: &[&Value], line: &[i64]) -> Option<i64> {
    let target = *line.first()?;
    if fronts.len() < 2 {
        return None;
    }
    let mut ask: Vec<i64> = vec![target];
    ask.extend(fronts.iter().flat_map(|f| ints(&f["line"]["states"])));
    let mut seen = HashSet::new();
    ask.retain(|s| seen.insert(*s));
    ask.truncate(128);
    let g = ground::read_graph(
        &tools
            .call("hoi4_province_graph", &json!({"states": ask}))
            .ok()?,
    );
    let theirs: HashSet<i64> = g
        .iter()
        .filter(|(_, r)| r.state == target)
        .map(|(p, _)| *p)
        .collect();
    fronts
        .iter()
        .filter_map(|f| {
            let fid = f["id"].as_i64()?;
            let touching = front_provinces(f, &g, &theirs)
                .iter()
                .filter(|p| {
                    g.get(p)
                        .is_some_and(|r| r.borders.iter().any(|(q, _)| theirs.contains(q)))
                })
                .count();
            (touching > 0).then_some((touching, fid))
        })
        .max()
        .map(|(_, fid)| fid)
}

/// A new spearhead by command: its exact provinces under its front's order id, when both are
/// known; else the painted stroke (`mouse`).
fn command_spear(
    state: &State,
    tools: &dyn Tools,
    id: &str,
    u: &Unit,
    roster: &Value,
    line: &[i64],
    mouse: Value,
) -> Value {
    if !by_cmd(state, id) {
        return mouse;
    }
    let fronts: Vec<&Value> = orders(roster, &u.name)
        .iter()
        .filter(|o| text(&o["kind"]) == "front")
        .collect();
    let front = facing_front(tools, &fronts, line)
        .or_else(|| fronts.first().and_then(|o| o["id"].as_i64()));
    let provinces = command_provinces(tools, u, line);
    match front {
        Some(f) if !provinces.is_empty() => {
            let mut args = mouse;
            args["target_provinces"] = json!(provinces);
            args["parent_order"] = json!(f);
            args
        }
        _ => mouse,
    }
}

/// THE AXIS BY TERRAIN (`axis_by: "terrain"` on a formation's `offensive`, or on the operation
/// for its mobile formations with a front of their own): the formation's path is the cheapest
/// way by the ground model (`ground::axis`: movement, the assault penalty of terrain, rivers and
/// forts, narrow ground, infrastructure, the hostile divisions our country sees at the border;
/// armour pays most for rough, narrow and fortified ground, infantry less) from its front's own
/// states to its objective (the last state of its `target_line`, else of its `axis`, else the
/// enemies' state with the most victory points), through its own states and the operation's
/// enemies' states only. The plan's `axis` stays the fallback when no way is found.
fn axis_by_terrain(op: &Value, f: &Value) -> bool {
    match f["offensive"]["axis_by"].as_str() {
        Some(v) => v == "terrain",
        None => {
            op["axis_by"].as_str() == Some("terrain")
                && f["front"].is_object()
                && text(&f["role"]) == "mobile"
        }
    }
}

fn axis_key(id: &str, f: &Value) -> String {
    key(id, &format!("axis:{}", text(&f["army"])))
}

/// The stored axis states of a formation (deepest last), when the ground model chose one.
fn stored_axis(state: &State, id: &str, f: &Value, op: &Value) -> Option<Vec<i64>> {
    if !axis_by_terrain(op, f) {
        return None;
    }
    let k = axis_key(id, f);
    let n = *state.done.get(&format!("{k}:n"))?;
    let out: Vec<i64> = (0..n)
        .filter_map(|i| state.done.get(&format!("{k}:s{i}")).copied())
        .collect();
    (!out.is_empty()).then_some(out)
}

/// The stored axis provinces of a formation with their states.
fn stored_axis_provinces(state: &State, id: &str, f: &Value) -> Vec<(i64, i64)> {
    let k = axis_key(id, f);
    let n = state.done.get(&format!("{k}:pn")).copied().unwrap_or(0);
    (0..n)
        .filter_map(|i| {
            Some((
                *state.done.get(&format!("{k}:p{i}"))?,
                *state.done.get(&format!("{k}:q{i}"))?,
            ))
        })
        .collect()
}

/// Chooses and stores the axis of every `axis_by: "terrain"` formation that has none yet (one
/// try a game day; reads only).
fn plan_axes(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    id: &str,
    op: &Value,
    wars: &Value,
    now: GameHour,
) {
    let todo: Vec<&Value> = list(op, "formations")
        .iter()
        .filter(|f| axis_by_terrain(op, f))
        .filter(|f| !state.done.contains_key(&format!("{}:n", axis_key(id, f))))
        .collect();
    if todo.is_empty() || state.skipped(now, "opaxis", id) {
        return;
    }
    state.skip(now, "opaxis", id, DAY);
    let enemies = strings(op, "enemies");
    let me = player(tools, plan);
    let mut enemy_states: HashSet<i64> = HashSet::new();
    let mut infra: HashMap<i64, f64> = HashMap::new();
    let mut points: Vec<(i64, f64)> = Vec::new();
    for tag in &enemies {
        let Ok(read) = tools.call("hoi4_states", &json!({"query": tag})) else {
            continue;
        };
        for row in list(&read, "states") {
            let Some(sid) = row["state_id"].as_i64() else {
                continue;
            };
            if !me.is_empty() && text(&row["controller"]) == me {
                continue;
            }
            enemy_states.insert(sid);
            if let Some(l) = row["buildings"]["infrastructure"].as_f64() {
                infra.insert(sid, l);
            }
            let vp = row["victory_points_total"].as_f64().unwrap_or_else(|| {
                list(row, "victory_points")
                    .iter()
                    .filter_map(|v| v["victory_points"].as_f64())
                    .sum()
            });
            points.push((sid, vp));
        }
    }
    let seen = ground::hostile_by_state(wars, &enemies);
    let richest = points
        .iter()
        .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))
        .map(|p| p.0);
    for f in todo {
        let k = axis_key(id, f);
        let own = ints(&f["front"]["own_states"]);
        let goal = ints(&f["offensive"]["target_line"])
            .last()
            .copied()
            .or_else(|| ints(&f["offensive"]["axis"]).last().copied())
            .or(richest);
        let (Some(goal), false) = (goal, own.is_empty()) else {
            state.done.insert(format!("{k}:n"), 0);
            continue;
        };
        let mut ask: Vec<i64> = own.clone();
        let mut theirs: Vec<i64> = enemy_states.iter().copied().collect();
        theirs.sort_unstable();
        ask.extend(theirs);
        ask.push(goal);
        let mut seen_ids = HashSet::new();
        ask.retain(|s| seen_ids.insert(*s));
        ask.truncate(128);
        let Ok(read) = tools.call("hoi4_province_graph", &json!({"states": ask})) else {
            continue;
        };
        let g = ground::read_graph(&read);
        let allowed: HashSet<i64> = ask.iter().copied().collect();
        let starts: Vec<i64> = g
            .iter()
            .filter(|(_, r)| {
                own.contains(&r.state)
                    && r.borders.iter().any(|(q, _)| {
                        g.get(q)
                            .is_some_and(|x| !own.contains(&x.state) && allowed.contains(&x.state))
                    })
            })
            .map(|(p, _)| *p)
            .collect();
        let w = if text(&f["role"]) == "mobile" {
            ground::ARMOUR
        } else {
            ground::INFANTRY
        };
        let gr = ground::Ground {
            g: &g,
            allowed: &|s| allowed.contains(&s),
            infrastructure: &|s| infra.get(&s).copied(),
            enemy: &|s| seen.get(&s).copied().unwrap_or(0.0),
        };
        let goal_set: HashSet<i64> = HashSet::from([goal]);
        let army = text(&f["army"]);
        match ground::axis(&gr, &starts, &goal_set, &w) {
            Some((path, cost)) => {
                let states = ground::path_states(&g, &path, &own);
                state.done.insert(format!("{k}:n"), states.len() as i64);
                for (i, s) in states.iter().enumerate() {
                    state.done.insert(format!("{k}:s{i}"), *s);
                }
                let enemy_path: Vec<(i64, i64)> = path
                    .iter()
                    .filter_map(|p| Some((*p, g.get(p)?.state)))
                    .filter(|(_, s)| !own.contains(s))
                    .collect();
                state
                    .done
                    .insert(format!("{k}:pn"), enemy_path.len() as i64);
                for (i, (p, s)) in enemy_path.iter().enumerate() {
                    state.done.insert(format!("{k}:p{i}"), *p);
                    state.done.insert(format!("{k}:q{i}"), *s);
                }
                let ground_line: Vec<String> = enemy_path
                    .iter()
                    .filter_map(|(p, _)| {
                        let r = g.get(p)?;
                        Some(format!(
                            "{p} {}{}",
                            r.terrain,
                            if r.forts > 0 {
                                format!(" fort {}", r.forts)
                            } else {
                                String::new()
                            }
                        ))
                    })
                    .collect();
                state.op_notes.insert(
                    format!("{id}:axis:{army}"),
                    format!(
                        "operation {id}: {army}'s axis by the ground: states {states:?} (cost {cost:.1}; {})",
                        ground_line.join(", ")
                    ),
                );
            }
            None => {
                state.done.insert(format!("{k}:n"), 0);
                state.op_notes.insert(
                    format!("{id}:axis:{army}"),
                    format!(
                        "operation {id}: no way over land for {army} from {own:?} to state {goal}: the plan's axis stays"
                    ),
                );
            }
        }
    }
}

/// The width of each template (hoi4_template_get), read once a game day and kept in the memory
/// (`opw:<template>` in hundredths).
/// The speed of a template (pure, from a `hoi4_template_get` row): of its combat battalions
/// (the regiment columns), the slowest, each battalion as fast as the fastest equipment it needs
/// (a motorised battalion needs rifles and trucks and moves at the trucks' speed); None without
/// the variants' speeds.
fn template_speed(row: &Value) -> Option<f64> {
    let speed: HashMap<&str, f64> = list(row, "equipment_variants")
        .iter()
        .filter_map(|v| {
            Some((
                v["archetype"].as_str()?,
                v["per_piece_stats"]["maximum_speed"].as_f64()?,
            ))
        })
        .collect();
    let combat: HashSet<&str> = list(row, "columns")
        .iter()
        .flat_map(|c| {
            c.as_array()
                .map(Vec::as_slice)
                .unwrap_or(&[])
                .iter()
                .filter_map(Value::as_str)
        })
        .collect();
    list(row, "units")
        .iter()
        .filter(|u| combat.contains(text(&u["unit"])))
        .map(|u| {
            u["equipment_need"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(a, _)| speed.get(a.as_str()).copied())
                .fold(None, |m: Option<f64>, s| Some(m.map_or(s, |m| m.max(s))))
        })
        .try_fold(None, |m: Option<f64>, s| {
            let s = s?;
            Some(Some(m.map_or(s, |m| m.min(s))))
        })
        .flatten()
}

/// The own templates that move at least FAST_RATIO times as fast as our slowest template (by
/// `template_speed`), read once a day; empty without a read.
fn fast_templates(state: &mut State, tools: &dyn Tools, now: GameHour) -> HashSet<String> {
    if !state.skipped(now, "opfast", "templates") {
        state.skip(now, "opfast", "templates", DAY);
        if let Ok(read) = tools.call("hoi4_template_get", &json!({})) {
            let speeds: Vec<(String, f64)> = list(&read, "templates")
                .iter()
                .filter_map(|r| Some((text(&r["template"]).to_string(), template_speed(r)?)))
                .filter(|(n, s)| !n.is_empty() && *s > 0.0)
                .collect();
            if let Some(slow) = speeds.iter().map(|(_, s)| *s).reduce(f64::min) {
                state.done.retain(|k, _| !k.starts_with("opfast:"));
                for (n, s) in &speeds {
                    if *s >= FAST_RATIO * slow {
                        state.done.insert(format!("opfast:{n}"), 1);
                    }
                }
            }
        }
    }
    state
        .done
        .keys()
        .filter_map(|k| k.strip_prefix("opfast:").map(str::to_string))
        .collect()
}

/// A fast template moves at least this many times as fast as our slowest (motorised 12 against
/// infantry 4; cavalry 6 is not fast).
const FAST_RATIO: f64 = 2.0;

fn template_widths(state: &mut State, tools: &dyn Tools, now: GameHour) -> HashMap<String, f64> {
    if !state.skipped(now, "opwidth", "templates") {
        state.skip(now, "opwidth", "templates", DAY);
        if let Ok(read) = tools.call("hoi4_template_get", &json!({})) {
            for row in list(&read, "templates") {
                let w = row["totals"]["width"].as_f64().unwrap_or(0.0);
                let name = text(&row["template"]);
                if w > 0.0 && !name.is_empty() {
                    state
                        .done
                        .insert(format!("opw:{name}"), (w * 100.0).round() as i64);
                }
            }
        }
    }
    state
        .done
        .iter()
        .filter_map(|(k, v)| Some((k.strip_prefix("opw:")?.to_string(), *v as f64 / 100.0)))
        .collect()
}

/// The ground under a supply read: the graph of the states our line divisions stand in and of
/// the enemies' states touching them (and the line's), the provinces where our divisions stand,
/// the enemy provinces, and the line divisions' mean width per province.
struct FrontGround {
    g: HashMap<i64, ground::Prov>,
    front: HashSet<i64>,
    enemy: HashSet<i64>,
    width: HashMap<i64, f64>,
    /// line divisions per front province
    standing: HashMap<i64, i64>,
}

#[allow(clippy::too_many_arguments)]
fn front_ground(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    op: &Value,
    read: &Value,
    line: &HashSet<String>,
    wars: &Value,
    now: GameHour,
) -> Option<FrontGround> {
    let widths = template_widths(state, tools, now);
    let mut ours: HashSet<i64> = HashSet::new();
    let mut per: HashMap<i64, (f64, f64)> = HashMap::new();
    let mut line_states: HashSet<i64> = HashSet::new();
    for d in list(read, "divisions") {
        let Some(p) = d["province_id"].as_i64() else {
            continue;
        };
        ours.insert(p);
        if !line.contains(text(&d["army"])) {
            continue;
        }
        if let Some(s) = d["state_id"].as_i64() {
            line_states.insert(s);
        }
        let w = widths
            .get(text(&d["template"]))
            .copied()
            .unwrap_or(ground::WIDTH_UNKNOWN);
        let e = per.entry(p).or_default();
        e.0 += w;
        e.1 += 1.0;
    }
    if per.is_empty() {
        return None;
    }
    let enemies = strings(op, "enemies");
    let mut enemy_states: HashSet<i64> = list(wars, "borders")
        .iter()
        .filter(|b| enemies.iter().any(|e| e == text(&b["neighbour_tag"])))
        .flat_map(|b| ints(&b["neighbour_states"]))
        .collect();
    let (_, op_line) = current_line(state, id, op);
    enemy_states.extend(op_line);
    let mut ask: Vec<i64> = line_states.iter().copied().collect();
    ask.sort_unstable();
    let mut theirs: Vec<i64> = enemy_states.iter().copied().collect();
    theirs.sort_unstable();
    ask.extend(theirs);
    let mut seen = HashSet::new();
    ask.retain(|s| seen.insert(*s));
    ask.truncate(128);
    let graph = tools
        .call("hoi4_province_graph", &json!({"states": ask}))
        .ok()?;
    let g = ground::read_graph(&graph);
    let enemy = ground::enemy_provinces(&g, &enemy_states, &ours, &HashSet::new());
    let front: HashSet<i64> = per
        .keys()
        .copied()
        .filter(|p| {
            g.get(p)
                .is_some_and(|r| r.borders.iter().any(|(q, _)| enemy.contains(q)))
        })
        .collect();
    let width: HashMap<i64, f64> = per.iter().map(|(p, (s, n))| (*p, s / n)).collect();
    let standing: HashMap<i64, i64> = per.iter().map(|(p, (_, n))| (*p, *n as i64)).collect();
    Some(FrontGround {
        g,
        front,
        enemy,
        width,
        standing,
    })
}

/// The width cap of every front province of the operation's line (see `by_width`), with a note.
#[allow(clippy::too_many_arguments)]
fn width_caps(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    op: &Value,
    read: &Value,
    line: &HashSet<String>,
    wars: &Value,
    now: GameHour,
) -> HashMap<i64, i64> {
    let Some(fg) = front_ground(state, tools, id, op, read, line, wars, now) else {
        return HashMap::new();
    };
    let keep = op["stacking"]["keep"].as_i64().unwrap_or(0);
    let caps = ground::province_caps(
        &fg.g,
        &fg.front,
        &|q| fg.enemy.contains(&q),
        &|p| fg.width.get(&p).copied().unwrap_or(ground::WIDTH_UNKNOWN),
        keep,
    );
    let total: i64 = caps.values().map(|c| c.cap).sum();
    let on: i64 = fg
        .front
        .iter()
        .map(|p| fg.standing.get(p).copied().unwrap_or(0))
        .sum();
    // the room the lend rule reads (LEND THE IDLE): what the battles take beyond what stands there
    state.done.insert(key(id, "room"), total - on);
    state.done.insert(key(id, "room_at"), now);
    let over: Vec<String> = {
        let mut v: Vec<(i64, i64, i64)> = caps
            .iter()
            .map(|(p, c)| (*p, fg.standing.get(p).copied().unwrap_or(0), c.cap))
            .filter(|(_, n, c)| n > c)
            .collect();
        v.sort_by(|a, b| (b.1 - b.2).cmp(&(a.1 - a.2)).then(a.0.cmp(&b.0)));
        v.into_iter()
            .take(4)
            .map(|(p, n, c)| format!("{p}: {n} of {c}"))
            .collect()
    };
    state.op_notes.insert(
        format!("{id}:width"),
        format!(
            "operation {id}: the front's battles take {total} line divisions in {} provinces, {on} stand there{}",
            fg.front.len(),
            if over.is_empty() {
                String::new()
            } else {
                format!("; over the width: {}", over.join(", "))
            }
        ),
    );
    caps.into_iter().map(|(p, c)| (p, c.cap)).collect()
}

/// Before the war, by width: what the drawn line's battles will take against what stands on it,
/// as a note (no order).
fn width_forecast(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    op: &Value,
    units: &[Unit],
    wars: &Value,
    now: GameHour,
) {
    let line: HashSet<String> = units
        .iter()
        .filter(|u| matches!(u.role, Role::Line | Role::Wing | Role::Mobile))
        .map(|u| u.name.clone())
        .collect();
    if line.is_empty() {
        return;
    }
    let Ok(read) = tools.call("hoi4_supply", &json!({})) else {
        return;
    };
    let _ = width_caps(state, tools, id, op, &read, &line, wars, now);
}

/// The battle read's reserves beyond `stacking.battle_reserve` join the surplus (see `by_width`).
fn battle_reserves(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    op: &Value,
    read: &Value,
    pick: &HashSet<String>,
    seen: &mut StackRead,
) {
    let Ok(battles) = tools.call("hoi4_battles", &json!({"divisions": true})) else {
        return;
    };
    let army_of: HashMap<String, String> = list(read, "divisions")
        .iter()
        .filter_map(|d| {
            let id = d["id"]
                .as_str()
                .map(String::from)
                .or_else(|| d["id"].as_i64().map(|n| n.to_string()))?;
            Some((id, text(&d["army"]).to_string()))
        })
        .collect();
    let keep = op["stacking"]["battle_reserve"].as_i64().unwrap_or(0);
    let (extra, worst) = ground::battle_surplus(&battles, &army_of, pick, keep);
    let mut added = 0;
    for (army, ids) in extra {
        let pos = seen.surplus.iter().position(|(a, _)| *a == army);
        let row = match pos {
            Some(i) => &mut seen.surplus[i].1,
            None => {
                seen.surplus.push((army, Vec::new()));
                let last = seen.surplus.len() - 1;
                &mut seen.surplus[last].1
            }
        };
        for d in ids {
            if !row.contains(&d) {
                row.push(d);
                added += 1;
            }
        }
    }
    seen.total += added;
    seen.surplus.retain(|(_, ids)| !ids.is_empty());
    seen.surplus
        .sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(&b.0)));
    if let Some((p, engaged, reserve)) = worst {
        let k = format!("{id}:width");
        let note = state.op_notes.get(&k).cloned().unwrap_or_default();
        state.op_notes.insert(
            k,
            format!("{note}; battles: the fullest reserve {reserve} behind {engaged} engaged at {p}, {added} waiting beyond the width"),
        );
    }
}

/// FLANK GUARD (`flank_guard: true`): an echelon's station is the deepest state of a spearhead's
/// axis (or line) we hold behind it, so the corridor behind the armour is held. None without a
/// spearhead or a held state on its way.
#[allow(clippy::too_many_arguments)]
fn flank_station(
    state: &State,
    tools: &dyn Tools,
    plan: &Value,
    _id: &str,
    op: &Value,
    units: &[Unit],
    roster: &Value,
    own: &[i64],
) -> Option<i64> {
    if op["flank_guard"] != json!(true) {
        return None;
    }
    let me = player(tools, plan);
    for u in units.iter().filter(|u| u.spear || u.role == Role::Mobile) {
        let mut way: Vec<i64> = Vec::new();
        for (_, s) in &u.path {
            if !way.contains(s) {
                way.push(*s);
            }
        }
        if way.is_empty() {
            way = u.line.clone();
        }
        let at = army_row(roster, &u.name).and_then(main_state);
        let have = held(tools, &me, &way);
        let deepest = way
            .iter()
            .rev()
            .find(|s| have.contains(s) && Some(**s) != at && own.contains(s))
            .copied();
        if deepest.is_some() {
            let _ = state;
            return deepest;
        }
    }
    None
}

/// The planning bonus the declaration waits for (PLANNING_MAX in the defines; doctrines and the
/// marshal raise it, the plateau below then counts as the cap).
const PLANNING_CAP: f64 = 0.3;

/// PLANNING KEPT (`planning_gate: true` or `{"share": 0.9, "cap": 0.3, "max_wait_days": 7}`):
/// the operation reads as ready (and its declaration goes out) only once its attacking armies'
/// planning bonus, weighted by their divisions, has reached `share` of `cap` or stopped growing
/// for two game days (its real cap); a dated declaration waits for it at most `max_wait_days`
/// past its date. The fronts and arrows are drawn from `prepare_from`, so a prepare that starts
/// early enough gains the cap long before the date (PLANNING_GAIN 0.02 a day). Some(note) while
/// it waits. An unread planning bonus does not hold anything.
fn planning_held(
    state: &mut State,
    id: &str,
    op: &Value,
    units: &[Unit],
    roster: &Value,
    now: GameHour,
) -> Option<String> {
    let cfg = &op["planning_gate"];
    if cfg.is_null() || *cfg == json!(false) {
        return None;
    }
    let share = cfg["share"].as_f64().unwrap_or(0.9);
    let cap = cfg["cap"].as_f64().unwrap_or(PLANNING_CAP);
    // builder 283c: the bonus is built BEFORE the date; with no `max_wait_days` named it never
    // holds the declaration past it (pr9b, 5 Dec 2026: "planning 0.26 against 0.27 wanted: the
    // declaration waits (1 of at most 7 days past its date)" held Poland from 09.03 to 09.06)
    let wait = cfg["max_wait_days"].as_i64();
    let (mut sum, mut n) = (0.0, 0.0);
    for u in units
        .iter()
        .filter(|u| matches!(u.role, Role::Line | Role::Mobile | Role::Wing))
    {
        let Some(row) = army_row(roster, &u.name) else {
            continue;
        };
        let d = row["division_count"].as_f64().unwrap_or(0.0);
        if let Some(p) = row["planning"]["mean"].as_f64() {
            sum += p * d;
            n += d;
        }
    }
    if n <= 0.0 {
        return None;
    }
    let mean = sum / n;
    let mk = key(id, "plan_mean");
    let rk = key(id, "plan_rise");
    let milli = (mean * 1000.0).round() as i64;
    if state.done.get(&mk).is_none_or(|l| milli > *l + 4) {
        state.done.insert(mk, milli);
        state.done.insert(rk.clone(), now);
    }
    let since = state.done.get(&rk).copied().unwrap_or(now);
    // A GATE MUST BE WORTH ITS WAIT (coordinator 9, J2o: 'planning 0.26 against 0.27 wanted' and
    // op_france's plan_mean 0.296 had not risen since 04.01): the game does not store an army's
    // planning cap (the division's cap is computed from PLANNING_MAX, generals, technology and
    // the HQ distance, armies.rs DIVISION_PLANNING), so the wanted value is the plan's share of
    // its cap and the gate waits only while the bonus still rises: not risen for a game day, it
    // ends with the value it has; nor does it wait for a value it cannot reach at PLANNING_GAIN a
    // day before its limit
    let flat = mean > 0.0 && now - since >= DAY;
    let due_at = state.done.get(&key(id, "due")).copied();
    let forced = match wait {
        Some(w) => due_at.is_some_and(|d| now - d >= w * DAY),
        None => due_at.is_some() || pre_executing_op(state, op, now),
    };
    let wanted = share * cap;
    let unreachable = match (wait, due_at) {
        (Some(w), Some(d)) => {
            let left = (w * DAY - (now - d)).max(0) as f64 / DAY as f64;
            mean + PLANNING_GAIN_A_DAY * left + 1e-9 < wanted
        }
        _ => false,
    };
    if mean + 1e-9 >= wanted || flat || forced || unreachable {
        if mean + 1e-9 < wanted {
            let why = if flat {
                format!("not risen since {}", super::hour_ymd(since))
            } else if unreachable {
                "it cannot reach the wanted value within the wait".to_string()
            } else {
                "the declaration's date has come".to_string()
            };
            state.op_notes.insert(
                format!("{id}:planning_went"),
                format!(
                    "operation {id}: the declaration goes with planning {mean:.2} ({why}; {wanted:.2} wanted; judged {})",
                    super::hour_ymd(now)
                ),
            );
        }
        return None;
    }
    state.op_notes.remove(&format!("{id}:planning_went"));
    let wait = wait.unwrap_or(0);
    Some(format!(
        "operation {id}: planning {mean:.2} against {wanted:.2} wanted, rising: the declaration waits{} (judged {})",
        due_at.map_or(String::new(), |d| format!(
            " ({} of at most {wait} days past its date)",
            (now - d) / DAY
        )),
        super::hour_ymd(now)
    ))
}

/// The planning bonus a standing line gains a game day (the game's PLANNING_GAIN).
const PLANNING_GAIN_A_DAY: f64 = 0.02;

/// The ground gate's step: one hoi4_weather read a day for the states the attack goes into
/// (the units' lines and the offensive's target), judged by `weather_gate::judge`; the hold
/// or the cost goes into the operation's notes.
fn weather_held(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    op: &Value,
    units: &[Unit],
    now: GameHour,
) -> Option<String> {
    let cfg = &op["weather_gate"];
    if *cfg == json!(false) {
        return None;
    }
    // builder 283c: bad ground holds the declaration past its date only as long as the plan names
    // (`max_wait_days`); with none named the date counts more than the ground
    let wait = cfg["max_wait_days"]
        .as_i64()
        .or_else(|| op["planning_gate"]["max_wait_days"].as_i64())
        .unwrap_or(0);
    let nk = format!("{id}:ground");
    let rk = key(id, "ground_read");
    let hk = key(id, "ground_hold");
    if state.done.get(&rk).is_some_and(|t| now - *t < DAY) {
        return state
            .done
            .contains_key(&hk)
            .then(|| state.op_notes.get(&nk).cloned().unwrap_or_default());
    }
    let mut states: Vec<i64> = units.iter().flat_map(|u| u.line.iter().copied()).collect();
    states.extend(ints(&op["offensive"]["target"]["states"]));
    states.sort_unstable();
    states.dedup();
    states.truncate(64);
    state.done.insert(rk, now);
    if states.is_empty() {
        return None;
    }
    let answer = tools
        .call(
            "hoi4_weather",
            &json!({"states": states, "days": wait.clamp(0, 120)}),
        )
        .unwrap_or(Value::Null);
    let waited = state
        .done
        .get(&key(id, "due"))
        .map_or(0, |d| ((now - *d) / DAY).max(0));
    let (hold, note) = weather_gate::judge(&answer, wait, waited);
    match hold.as_ref().or(note.as_ref()) {
        Some(line) => {
            state.op_notes.insert(nk, format!("operation {id}: {line}"));
        }
        None => {
            state.op_notes.remove(&nk);
        }
    }
    if hold.is_some() {
        state.done.insert(hk, now);
    } else {
        state.done.remove(&hk);
    }
    hold.map(|h| format!("operation {id}: {h}"))
}

/// The sky gate's step (`air.superiority: true`, air_gate.rs): one read a day of our fighters per
/// region (hoi4_air) and of the enemy's where the region window has not shown them within a
/// week (hoi4_air_region_probe), judged by `air_gate::judge`. The hold lasts from the operation's
/// date (or the first hold before it) for the plan's bound; the hold or the note goes into the
/// operation's notes.
fn air_held(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    id: &str,
    op: &Value,
    lease: &str,
    now: GameHour,
) -> Option<String> {
    let air = &op["air"];
    let regions = ints(&air["regions"]);
    let nk = format!("{id}:sky");
    if air["superiority"] != json!(true)
        || regions.is_empty()
        || state.done.contains_key(&key(id, "exec"))
    {
        state.op_notes.remove(&nk);
        return None;
    }
    let rk = key(id, "sky_read");
    let hk = key(id, "sky_hold");
    if state.done.get(&rk).is_some_and(|t| now - *t < DAY) {
        return state
            .done
            .contains_key(&hk)
            .then(|| state.op_notes.get(&nk).cloned().unwrap_or_default());
    }
    state.done.insert(rk, now);
    let ratio = plan["air_situation"]["fighter_ratio"]
        .as_f64()
        .filter(|r| *r > 0.0)
        .unwrap_or(1.5);
    let wings = tools.call("hoi4_air", &json!({})).unwrap_or(Value::Null);
    let mut probes = plan["air_situation"]["probe_regions"].as_u64().unwrap_or(2);
    let mut sights = Vec::new();
    for r in &regions {
        let ours: f64 = list(&wings, "wings")
            .iter()
            .filter(|w| w["region"]["id"].as_i64() == Some(*r))
            .filter(|w| !text(&w["aircraft_type"]).to_lowercase().starts_with("cv_"))
            .filter(|w| super::war_mission(text(&w["aircraft_type"])) == Some("air_superiority"))
            .map(|w| w["aircraft"].as_f64().unwrap_or(0.0))
            .sum();
        let mut enemy = state
            .military
            .air_seen
            .get(r)
            .filter(|(_, at)| now.saturating_sub(*at) < 7 * DAY)
            .map(|(e, _)| *e);
        if enemy.is_none() && probes > 0 {
            probes -= 1;
            let seen = tools
                .call(
                    "hoi4_air_region_probe",
                    &json!({"region": r.to_string(), "lease_token": lease}),
                )
                .unwrap_or(Value::Null);
            if let Some(e) = seen["enemy_active"]["fighters"].as_f64() {
                state.military.air_seen.insert(*r, (e, now));
                enemy = Some(e);
            }
        }
        sights.push(super::plan_air_rules::Sight {
            region: *r,
            enemy_fighters: enemy,
            our_fighters: ours,
            ..Default::default()
        });
    }
    let mut unread = Vec::new();
    let lost = air_gate::judge(&sights, ratio, &mut unread);
    let wait = air["max_wait_days"]
        .as_i64()
        .or_else(|| op["planning_gate"]["max_wait_days"].as_i64())
        .or_else(|| op["weather_gate"]["max_wait_days"].as_i64())
        .map_or_else(|| patience(plan, op), |d| d.max(0) * DAY);
    let since = match state.done.get(&key(id, "due")).copied() {
        Some(d) => d,
        None => *state.done.entry(key(id, "sky_since")).or_insert(now),
    };
    let unread_note = (!unread.is_empty()).then(|| unread.join(", "));
    let (hold, note) = match lost {
        Some(why) if now.saturating_sub(since) < wait => (
            Some(format!(
                "operation {id}: the plan wants the sky: {why}; the start waits (at most {} days)",
                wait / DAY
            )),
            None,
        ),
        Some(why) => (
            None,
            Some(format!(
                "operation {id}: the sky is not ours past the plan's {}-day wait: {why}; the attack starts",
                wait / DAY
            )),
        ),
        None => (None, unread_note.map(|u| format!("operation {id}: sky: {u}"))),
    };
    match hold.as_ref().or(note.as_ref()) {
        Some(line) => {
            state.op_notes.insert(nk, line.clone());
        }
        None => {
            state.op_notes.remove(&nk);
        }
    }
    if hold.is_some() {
        state.done.insert(hk, now);
    } else {
        state.done.remove(&hk);
    }
    hold
}

/// SPEARHEAD POCKETS (`spear_pockets: true`; `pockets: false` switches every pocket off): the
/// pocket order of the strike formations for the spearheads, off the same state-control read
/// (`hoi4_encirclement_candidates`, one neck state): the two spearheads nearest the neck are
/// painted to it (their line becomes the neck state; the reconcile re-aims them, by command a
/// new path on the same order), the ring is held while the group's plan reduces it (the arms keep
/// their orders), and the pocket is given up when not closed in time, as for the strike
/// formations. Not with strike formations in the operation (they own the pocket memory).
#[allow(clippy::too_many_arguments)]
fn spear_pockets(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    op: &Value,
    units: &mut [Unit],
    roster: &Value,
    enemies: &[String],
    at_war: &[String],
    now: GameHour,
) -> Result<()> {
    if op["spear_pockets"] != json!(true)
        || op["pockets"] == json!(false)
        || units.iter().any(|u| u.role == Role::Strike)
    {
        return Ok(());
    }
    let names: Vec<String> = units
        .iter()
        .filter(|u| u.spear && army_row(roster, &u.name).is_some())
        .map(|u| u.name.clone())
        .collect();
    let fighting: HashSet<String> = enemies
        .iter()
        .filter(|e| at_war.contains(e))
        .cloned()
        .collect();
    if names.len() < 2 || fighting.is_empty() {
        return Ok(());
    }
    let me = player(tools, plan);
    let best: HashMap<i64, (i64, f64)> = HashMap::new();
    let Some(pk) = pocket_step_with(
        state, tools, roster, &names, &fighting, &best, &me, now, false,
    )?
    else {
        return Ok(());
    };
    let neck = state.done.get("pocket:neck").copied();
    for u in units.iter_mut().filter(|u| pk.arms.contains(&u.name)) {
        if pk.closed {
            u.ring = true;
        }
        if let Some(n) = neck {
            u.line = vec![n];
            u.anchor = Some(n);
        }
    }
    Ok(())
}

/// THE OPENING (`opening: {"deadline_days": {"<TAG>": days, ...}, "ratio": 2}`): several small
/// enemies declared in one window each get a deadline from the day their war began and a force:
/// while the armies facing one (its wing, its armour, the group's line armies when the group
/// faces it) have fewer than `ratio` times the hostile divisions our country sees in its border
/// states, or its deadline has passed with the enemy still in the war, the operation's largest
/// second echelon goes to the army facing it with the most room under its commander's limit
/// (merged whole, else the part that fits). At most two such sends per enemy, one a game day. The
/// main weight stays where the plan put it (the group's front); an enemy that falls hands its
/// armour on at once (`hand_over_out`). Each enemy's state is in the operation's notes.
#[allow(clippy::too_many_arguments)]
fn opening(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    op: &Value,
    units: &[Unit],
    roster: &Value,
    wars: &Value,
    at_war: &[String],
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    opening_at(
        state, tools, id, op, units, roster, wars, at_war, lease, now, false,
    )
}

/// The opening in the prepare: the enemies not yet at war, by what can stand there.
#[allow(clippy::too_many_arguments)]
fn opening_prewar(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    op: &Value,
    units: &[Unit],
    roster: &Value,
    wars: &Value,
    at_war: &[String],
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    opening_at(
        state, tools, id, op, units, roster, wars, at_war, lease, now, true,
    )
}

#[allow(clippy::too_many_arguments)]
fn opening_at(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    op: &Value,
    units: &[Unit],
    roster: &Value,
    wars: &Value,
    at_war: &[String],
    lease: &str,
    now: GameHour,
    prewar: bool,
) -> Result<Option<String>> {
    let cfg = &op["opening"];
    let Some(deadlines) = cfg["deadline_days"].as_object() else {
        return Ok(None);
    };
    let ratio = cfg["ratio"].as_f64().unwrap_or(2.0);
    let mut tags: Vec<(&String, i64)> = deadlines
        .iter()
        .filter_map(|(t, d)| Some((t, d.as_i64()?)))
        .collect();
    tags.sort_by_key(|(_, d)| *d);
    let mut need: i64 = 0;
    let out = opening_tags(
        state, tools, id, op, units, roster, wars, at_war, lease, now, tags, ratio, prewar,
        &mut need,
    );
    state.done.insert(key(id, "need"), need);
    state.done.insert(key(id, "need_at"), now);
    out
}

/// An infantry division's game hours over a province link of movement cost 1 (about 48 km at
/// 4 km/h): the arrival estimate of the bar the opening notes; the force is sized by the divisions
/// in reach whatever the hour.
const MARCH_HOURS_PER_COST: f64 = 12.0;

/// One ally of a small enemy that can walk into it: its tag, its border state with us, the hostile
/// divisions our country sees there, and the hours to the small enemy's nearest province.
#[derive(Clone, Debug, PartialEq)]
struct Reach {
    tag: String,
    state: i64,
    divisions: f64,
    hours: f64,
}

/// THE ALLIES IN REACH of a small enemy (pure): every state of another country our country sees
/// divisions in (`seen`: state -> (tag, divisions)) that borders one of the small enemy's provinces
/// (`theirs`: its states) in the province graph, with the hours to step in (the entered province's
/// movement cost x MARCH_HOURS_PER_COST, the cheapest entry); within `hours` only. Nearest first.
fn allies_in_reach(
    g: &HashMap<i64, ground::Prov>,
    theirs: &HashSet<i64>,
    seen: &HashMap<i64, (String, f64)>,
    hours: f64,
) -> Vec<Reach> {
    let mut best: HashMap<i64, f64> = HashMap::new();
    for row in g.values() {
        if !seen.contains_key(&row.state) {
            continue;
        }
        for (q, _) in &row.borders {
            let Some(to) = g.get(q).filter(|r| theirs.contains(&r.state)) else {
                continue;
            };
            let h = to.movement * MARCH_HOURS_PER_COST;
            let e = best.entry(row.state).or_insert(f64::INFINITY);
            if h < *e {
                *e = h;
            }
        }
    }
    let mut out: Vec<Reach> = best
        .into_iter()
        .filter(|(_, h)| *h <= hours)
        .filter_map(|(s, h)| {
            let (tag, n) = seen.get(&s)?;
            (*n > 0.0).then(|| Reach {
                tag: tag.clone(),
                state: s,
                divisions: *n,
                hours: h,
            })
        })
        .collect();
    out.sort_by(|a, b| a.hours.total_cmp(&b.hours).then(a.state.cmp(&b.state)));
    out
}

/// The hostile divisions of the countries at war with us (not `tag`) per border state of theirs,
/// as our country sees them (`hoi4_wars` borders spread over their border states).
fn hostile_states_but(wars: &Value, tag: &str) -> HashMap<i64, (String, f64)> {
    let mut out: HashMap<i64, (String, f64)> = HashMap::new();
    for b in list(wars, "borders") {
        let t = text(&b["neighbour_tag"]);
        if t == tag || b["hostile"] != json!(true) {
            continue;
        }
        let states = ints(&b["neighbour_states"]);
        let n = b["hostile_divisions_in_border_states"]
            .as_f64()
            .unwrap_or(0.0);
        if states.is_empty() || n <= 0.0 {
            continue;
        }
        for s in &states {
            let e = out.entry(*s).or_insert((t.to_string(), 0.0));
            e.1 += n / states.len() as f64;
        }
    }
    out
}

/// BEFORE THE DECLARATION: what can stand against a small enemy of the opening within its deadline
/// (what our country sees of it, plus its would-be allies' divisions that border it), with the
/// note's words. One graph read.
fn prewar_threat(tools: &dyn Tools, wars: &Value, tag: &str, days: i64) -> (f64, Vec<Reach>) {
    let own = list(wars, "borders")
        .iter()
        .find(|b| text(&b["neighbour_tag"]) == tag)
        .and_then(|b| {
            b["hostile_divisions_in_border_states"]
                .as_f64()
                .filter(|n| *n > 0.0)
                .or(b["neighbour_divisions_in_border_states"].as_f64())
        })
        .unwrap_or(0.0);
    let seen = hostile_states_but(wars, tag);
    let theirs: HashSet<i64> = enemy_states(tools, wars, tag).into_iter().collect();
    if seen.is_empty() || theirs.is_empty() {
        return (own, Vec::new());
    }
    let mut ask: Vec<i64> = theirs.iter().copied().collect();
    ask.sort_unstable();
    let mut others: Vec<i64> = seen.keys().copied().collect();
    others.sort_unstable();
    ask.extend(others);
    ask.truncate(128);
    let Ok(read) = tools.call("hoi4_province_graph", &json!({"states": ask})) else {
        return (own, Vec::new());
    };
    let g = ground::read_graph(&read);
    (
        own,
        allies_in_reach(&g, &theirs, &seen, (days * DAY) as f64),
    )
}

/// The opening's enemies one by one (see `opening`); `need` gathers what the short ones lack.
#[allow(clippy::too_many_arguments)]
fn opening_tags(
    state: &mut State,
    tools: &dyn Tools,
    id: &str,
    op: &Value,
    units: &[Unit],
    roster: &Value,
    wars: &Value,
    at_war: &[String],
    lease: &str,
    now: GameHour,
    tags: Vec<(&String, i64)>,
    ratio: f64,
    prewar: bool,
    need: &mut i64,
) -> Result<Option<String>> {
    for (tag, days) in tags {
        // before the declaration the opening's enemies not yet at war are sized by what can
        // arrive; at war the ones at war by what stands there
        if prewar == at_war.contains(tag)
            || state.done.contains_key(&key(id, &format!("out:{tag}")))
        {
            continue;
        }
        // before the war the threat is read four times a game day (one graph read each)
        let lack_key = key(id, &format!("opening:prelack:{tag}"));
        if prewar && state.skipped(now, "oppre", tag) {
            *need += state.done.get(&lack_key).copied().unwrap_or(0);
            continue;
        }
        if prewar {
            state.skip(now, "oppre", tag, DAY / 4);
            state.done.remove(&lack_key);
        }
        let since = if prewar {
            now
        } else {
            *state
                .done
                .entry(key(id, &format!("opening:since:{tag}")))
                .or_insert(now)
        };
        let mut armies: Vec<String> = Vec::new();
        // an army whose front takes this enemy's piece among others (a wing on a border state of
        // several enemies) faces it too, with the divisions of its roots there
        let mut shares: HashMap<String, i64> = HashMap::new();
        for u in units
            .iter()
            .filter(|u| attacker(u) && u.enemy != *tag && u.enemies.contains(tag))
        {
            if u.role == Role::Group {
                continue;
            }
            let pre = key(id, &format!("bftag:{}:", u.name));
            let roots: HashSet<i64> = state
                .done
                .keys()
                .filter_map(|k| {
                    let (fid, t) = k.strip_prefix(&pre)?.split_once(':')?;
                    (t == tag.as_str()).then(|| fid.parse().ok()).flatten()
                })
                .collect();
            let n: i64 = orders(roster, &u.name)
                .iter()
                .filter(|o| o["id"].as_i64().is_some_and(|f| roots.contains(&f)))
                .filter_map(|o| o["divisions"].as_i64())
                .sum();
            armies.push(u.name.clone());
            shares.insert(u.name.clone(), n);
        }
        // the front's other enemies are faced by the same armies (w10f: op_lowlands' one front
        // faces HOL and BEL; the opening read '0 divisions facing' BEL and sized nothing for it)
        let primary = units.iter().any(|u| attacker(u) && u.enemy == *tag);
        for u in units
            .iter()
            .filter(|u| attacker(u) && (u.enemy == *tag || (!primary && u.enemies.contains(tag))))
        {
            if u.role == Role::Group {
                armies.extend(
                    units
                        .iter()
                        .filter(|l| l.role == Role::Line)
                        .filter(|l| {
                            army_row(roster, &l.name).and_then(|r| r["army_group"].as_str())
                                == Some(u.name.as_str())
                        })
                        .map(|l| l.name.clone()),
                );
            } else {
                armies.push(u.name.clone());
            }
        }
        let ours: i64 = armies
            .iter()
            .filter_map(|a| {
                shares
                    .get(a)
                    .copied()
                    .or_else(|| army_row(roster, a)?["division_count"].as_i64())
            })
            .sum();
        // the room the armies facing it still have (their commanders' limits)
        let room_of = |a: &String| {
            army_row(roster, a).map_or(0, |r| {
                let limit = r["division_limit"]
                    .as_i64()
                    .filter(|l| *l > 0)
                    .unwrap_or(24);
                (limit - r["division_count"].as_i64().unwrap_or(0)).max(0)
            })
        };
        let (theirs, reach) = if prewar {
            // A SMALL ENEMY IS TAKEN ON DAY ONE: before the declaration the force is sized by what
            // can stand against it within its deadline: what our country sees of it and its
            // would-be allies' divisions across its other borders (w101b, 28 Nov 2026: Luxembourg
            // showed 1 division at W+0, so 8 against 1 sent nothing; the French walked in, 7 by
            // W+1.5, 15 by W+6, and the echelon joined at W+2.6; Luxembourg fell at W+27)
            let (own, reach) = prewar_threat(tools, wars, tag, days);
            (own + reach.iter().map(|r| r.divisions).sum::<f64>(), reach)
        } else {
            (seen_on_border(wars, tag), Vec::new())
        };
        let day = (now - since) / DAY;
        let short = theirs > 0.0 && (ours as f64) < ratio * theirs;
        if short {
            // what the opening lacks against this enemy: the lending of idle armies counts it as
            // room (lend_idle), whatever the width of the operation's other fronts reads; before
            // the war at most what the armies facing it can still take
            let lack = (ratio * theirs - ours as f64).ceil() as i64;
            // before the war at most what the army made for this enemy (else all facing it) can
            // still take
            let made_for = units
                .iter()
                .find(|u| {
                    u.enemy == *tag && u.role != Role::Group && army_row(roster, &u.name).is_some()
                })
                .map(|u| room_of(&u.name));
            let lack = if prewar {
                let l = lack.min(made_for.unwrap_or_else(|| armies.iter().map(room_of).sum()));
                state.done.insert(lack_key, l);
                l
            } else {
                lack
            };
            *need += lack;
        }
        let overdue = !prewar && now - since >= days * DAY;
        let bar = reach
            .first()
            .map(|r| {
                format!(
                    "; {} of {} can step in from state {} in about {:.0} h: the bar is {tag} out before them",
                    reach.iter().map(|r| r.divisions).sum::<f64>().round(),
                    reach
                        .iter()
                        .map(|r| r.tag.as_str())
                        .collect::<Vec<_>>()
                        .join("/"),
                    r.state,
                    r.hours
                )
            })
            .unwrap_or_default();
        if let Some(r) = reach.first() {
            state.done.insert(
                key(id, &format!("opening:bar:{tag}")),
                r.hours.round() as i64,
            );
        }
        state.op_notes.insert(
            format!("{id}:opening:{tag}"),
            if prewar {
                format!(
                    "operation {id}: {tag} before the war: {ours} divisions facing it against {theirs:.0} that can stand there within {days} days ({}){bar}{}",
                    armies.join(", "),
                    if short { " SHORT: the army is filled before the declaration" } else { "" }
                )
            } else {
                format!(
                    "operation {id}: {tag} day {day} of {days}: {ours} divisions facing it against {theirs:.0} seen ({}){}",
                    armies.join(", "),
                    if overdue {
                        " OVERDUE"
                    } else if short {
                        " SHORT"
                    } else {
                        ""
                    }
                )
            },
        );
        if !(short || overdue) || armies.is_empty() {
            continue;
        }
        let rk = key(
            id,
            &format!("opening:{}:{tag}", if prewar { "presend" } else { "sent" }),
        );
        let sent = state.done.get(&rk).copied().unwrap_or(0);
        if sent >= 2 || state.skipped(now, "opopen", tag) {
            continue;
        }
        // an army the width thinned is full where it stands: its echelon goes back by the feed
        // forward when its battles have room, never by the opening (t1939n, 27 Nov 2026: six of
        // Army 3's divisions were taken out for width and merged back by the opening in the same
        // hour, then again on 13, 17, 18, 19 and 22 May, Belgium's piece two provinces wide)
        let mut thinned: HashSet<String> = echelons(state, id)
            .into_iter()
            .map(|(s, _)| s)
            .chain(
                armies
                    .iter()
                    .filter(|a| state.done.contains_key(&key(id, &format!("thinned:{a}"))))
                    .cloned(),
            )
            .collect();
        // BEFORE THE WAR the start line is one: once the stacking thinned any army of the
        // operation there (its provinces over their supply and width), every echelon is the
        // start line's surplus, and a fill into another army facing the same enemy stands on the
        // same provinces again; the echelon goes forward by the feed at war. w169b (29 Nov 2026):
        // 8 of Armee West Süd's divisions formed Army 5 at W-36.0, the opening merged Army 5 into
        // Army 4 at W-30.5, and 9575/11435 held 19-24 divisions at 22-36% supply until W0.
        if prewar && opening_line_full(state, id) {
            thinned.extend(armies.iter().cloned());
        }
        // infantry joins an infantry army first: a Panzergruppe sends other templates out again
        let mobile = |a: &str| {
            units
                .iter()
                .any(|u| u.name == a && matches!(u.role, Role::Mobile | Role::Strike))
        };
        // before the war the army made for this enemy is filled whole (the armour's own army
        // takes the infantry once its assembly is done: the joined divisions stay with it)
        let own_army = units
            .iter()
            .find(|u| {
                prewar
                    && u.enemy == *tag
                    && u.role != Role::Group
                    && army_row(roster, &u.name).is_some()
                    && (!matches!(u.role, Role::Mobile | Role::Strike)
                        || state
                            .done
                            .contains_key(&key(id, &format!("asm:{}", u.name))))
            })
            .map(|u| u.name.clone())
            .filter(|a| !thinned.contains(a) && room_of(a) > 0);
        let target = armies
            .iter()
            .filter(|a| own_army.as_ref().is_none_or(|o| o == *a))
            .filter(|a| !thinned.contains(*a) && refine_due(state, id, op, a, now))
            .filter_map(|a| {
                let r = army_row(roster, a)?;
                let limit = r["division_limit"]
                    .as_i64()
                    .filter(|l| *l > 0)
                    .unwrap_or(24);
                let n = r["division_count"].as_i64().unwrap_or(0);
                Some((!mobile(a) && limit > n, limit - n, a.clone()))
            })
            .max_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(b.2.cmp(&a.2)))
            .map(|(_, room, a)| (room, a));
        let source = echelons(state, id)
            .into_iter()
            .filter(|(_, e)| !armies.contains(e))
            .filter_map(|(s, e)| Some((army_row(roster, &e)?["division_count"].as_i64()?, s, e)))
            .filter(|(n, _, _)| *n > 0)
            .max_by(|a, b| a.0.cmp(&b.0).then(b.2.cmp(&a.2)));
        let (Some((room, target)), Some((size, src, e))) = (target.clone(), source.clone()) else {
            let why = if target.is_none() {
                "every army facing it stands full for width: the force waits for frontage (another stretch of its border, or the line moving)"
            } else {
                "no second echelon to send"
            };
            let nk = format!("{id}:opening:{tag}");
            let line = if prewar {
                format!(
                    "{}: {why}",
                    state.op_notes.get(&nk).cloned().unwrap_or_default()
                )
            } else {
                format!(
                    "operation {id}: {tag} day {day} of {days}: {ours} facing it against {theirs:.0}: {why}"
                )
            };
            state.op_notes.insert(nk, line);
            continue;
        };
        if room <= 0 {
            continue;
        }
        state.skip(now, "opopen", tag, DAY);
        let why = if overdue {
            format!("{tag} still in the war on day {day} of {days}")
        } else if prewar {
            format!(
                "before the war: {ours} against the {theirs:.0} that can stand in {tag} within {days} days: under {ratio}:1"
            )
        } else {
            format!("{ours} against {theirs:.0} of {tag}: under {ratio}:1")
        };
        if size <= room {
            let line = order(
                state,
                tools,
                lease,
                id,
                &format!("opening: echelon {e} joins {target} ({why})"),
                "hoi4_army_merge",
                json!({"source": e, "target": target}),
            )?;
            if state.last_ok == Some(true) {
                state.layout.remove(&format!("echelon:{id}:{src}"));
            }
            opening_sent(state, id, tag, &rk, sent, &target, &line, now);
            return Ok(Some(line));
        }
        let Ok(read) = tools.call("hoi4_supply", &json!({})) else {
            continue;
        };
        let mut rows: Vec<(String, f64)> = list(&read, "divisions")
            .iter()
            .filter(|d| text(&d["army"]) == e.as_str())
            .filter_map(|d| {
                Some((
                    d["id"].as_str()?.to_string(),
                    d["organisation"].as_f64().unwrap_or(0.0),
                ))
            })
            .collect();
        rows.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        let ids: Vec<String> = rows
            .into_iter()
            .take((room as usize).min(18))
            .map(|(i, _)| i)
            .collect();
        if ids.is_empty() {
            continue;
        }
        let line = order(
            state,
            tools,
            lease,
            id,
            &format!(
                "opening: {} of echelon {e} join {target} ({why})",
                ids.len()
            ),
            "hoi4_army_detach",
            json!({"army": e, "divisions": ids, "into": target}),
        )?;
        opening_sent(state, id, tag, &rk, sent, &target, &line, now);
        return Ok(Some(line));
    }
    Ok(None)
}

/// The stacking thinned an army of the operation (`op:<id>:thinned:<army>`): its start line
/// stands over its supply and width.
fn opening_line_full(state: &State, id: &str) -> bool {
    let p = key(id, "thinned:");
    state.done.keys().any(|k| k.starts_with(&p))
}

/// After an opening fill's order: only an order that took counts as sent and marks its target
/// refined. A deferred one (the war's next input turn) goes again in the next tick; a refused
/// one rests in the failure ledger and its reason stands in the enemy's opening note. Before,
/// both were counted and the target marked refined before the order went, so the next look at
/// the enemy found no target and wrote "every army facing it stands full for width" (w126a,
/// 28 Nov 2026: Luxembourg's fill of 16 from Army 1 deferred once, then that note for 5 months
/// and the 16 joined only after the declaration; p126a: Panzergruppe Nord's assembly the same).
#[allow(clippy::too_many_arguments)]
fn opening_sent(
    state: &mut State,
    id: &str,
    tag: &str,
    rk: &str,
    sent: i64,
    target: &str,
    line: &str,
    now: GameHour,
) {
    if state.last_ok == Some(true) {
        state.done.insert(rk.to_string(), sent + 1);
        refined(state, id, target, now);
        return;
    }
    if line.contains(": false deferred") {
        state.bad.remove(&super::skip_key("opopen", tag));
        return;
    }
    let nk = format!("{id}:opening:{tag}");
    let note = state.op_notes.get(&nk).cloned().unwrap_or_default();
    let note = note.split(" | refused: ").next().unwrap_or("").to_string();
    let why = line.split(": false ").nth(1).unwrap_or(line);
    state
        .op_notes
        .insert(nk, format!("{note} | refused: {target}'s fill: {why}"));
}

/// The operations' status lines for the digest.
pub(super) fn digest(state: &State) -> Option<Value> {
    if state.op_notes.is_empty() && state.op_owned.is_empty() {
        return None;
    }
    let mut owned: Vec<(&String, &String)> = state.op_owned.iter().collect();
    owned.sort();
    Some(
        json!({"notes": state.op_notes, "owned": owned.into_iter().map(|(a, o)| json!([a, o])).collect::<Vec<_>>()}),
    )
}

#[cfg(test)]
#[path = "plan_operation/tests.rs"]
mod tests;
