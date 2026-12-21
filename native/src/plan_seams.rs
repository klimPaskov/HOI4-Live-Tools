//! Executor steps written ahead of their game action: the plan key, its judgement and its
//! digest exist, the tool that carries the order out is still to be built against the live game.
//! A child module of `plan_run` (declared there with `#[path]`) like plan_military.rs: one-shot
//! work is kept in `State::done`, the timers in `State::bad`, every order goes through
//! `State::act` and its failure ledger. All cadences are game time.
//!
//! The seam: each step works out the order it would send and sends it only when its tool is in
//! `plan_run::RECEIPT_TOOLS` (a tool is listed there once its handler answers with a terminal
//! receipt, and a test checks every listed tool is served). Until then nothing is sent, nothing
//! is marked done, and the digest (`seams`) says what waits on which tool and why, so the plan
//! acts the day the tool lands without another change here. The gap register row of each step
//! stays "not executable" until then.
//!
//! Hook in plan_run.rs: [`step`] is the last domain (`seams`) of the scheduler; `run` adds
//! [`digest`] as `seams`.
//!
//! Plan keys:
//!   defense_lines [{"id","army","kind":"fallback"|"area_defense","states":[own state ids],
//!                 "settings"?:[..],"when"?,"until"?}] (gap register orders.defensive_lines):
//!                 a defensive order from the battle-plan toolbar for `army` (an army name, or an
//!                 army_layout name_hint: the army playing that role). `fallback` is the fallback
//!                 line (toolbar button btn_order_draw_fallback, key C): a line drawn through
//!                 `states`, behind the front, that the army mans and digs in on (rivers and
//!                 forts in those states are the point). `area_defense` is the area defence order
//!                 (btn_area_defense, key V): the army spreads over `states` and covers what
//!                 `settings` names, the toggles of the order's settings window
//!                 (battleplantools_area_defense_config_window: victory_points, ports,
//!                 coastlines, airbases, borders, forts, rail, facility; none given = the game's
//!                 default). Once `when` holds and the army exists (hoi4_armies) the order is
//!                 sent once (hoi4_army_fallback / hoi4_army_area_defense {army, states,
//!                 settings?}); once `until` holds it is deleted (the toolbar's delete order,
//!                 btn_order_delete, key DEL: hoi4_army_orders_delete {army, order}). The war step
//!                 still drives an army that is not in `war.reserve` (or a guard): the lint asks
//!                 for that (orders.defense_reserve). A standing fallback line is manned when
//!                 the front ahead breaks (the enemy holds land in a state the army stands in, or
//!                 its supply is under war.supply_hold or its organisation under a quarter of its best): the army's
//!                 plan is executed once (hoi4_army_plan execute; `fall_back: false` keeps it on
//!                 its front). Built: the fallback and area tools; not yet: the area settings
//!                 (UNBUILT_ARGS) and the delete tool. One action per tick, judged once a game
//!                 day. Done-memory `dl:<id>:on`, `dl:<id>:back`, `dl:<id>:off`
//!   garrison_template {"template"} (gap register occupation.garrison_template): the template the
//!                 Occupied Territories view puts on garrison duty (its garrison_template_button,
//!                 MAIN_GARRISON_TEMPLATE; the per-state garrison entries of the same view follow
//!                 it). `template` is a templates[] id (its `name`) or a template name. Once the
//!                 player occupies a state (hoi4_occupation role occupied_by_player) and the
//!                 template exists (hoi4_division_templates) it is set once
//!                 (hoi4_occupation_garrison {template}). Done-memory `gt:<name>`
//!   xp_budget.army[] purpose "exercise" (gap register training.exercises): army exercises,
//!                 the battle-plan toolbar's exercise button (btn_exercise, key K; Shift+K stops at
//!                 the maximum, icn_exercise_stop_at_max). Divisions train toward
//!                 NDefines.NMilitary.TRAINING_MAX_LEVEL (Regular) at UNIT_EXPERIENCE_PER_TRAINING_DAY
//!                 and the country earns army XP up to TRAINING_MAX_DAILY_COUNTRY_EXP a day; it
//!                 costs TRAINING_ATTRITION extra attrition (equipment) and fuel
//!                 (ARMY_TRAINING_FUEL_MULT; out of fuel OUT_OF_FUEL_TRAINING_XP_GAIN_MULT of the
//!                 XP). Once `when` holds at peace the entry's `armies` (names or army_layout
//!                 roles; none = every own army) start exercising, stopping at the maximum
//!                 (hoi4_army_exercise {armies, on: true, stop_at_max: true}); when a war starts
//!                 they stop (on: false). Built: hoi4_army_exercise (card readback). Done-memory
//!                 `ex:<id>:on`, `ex:<id>:off`
//!   production_priority [equipment keys] (gap register production.line_priority_order): the lines
//!                 whose equipment starts with these keys go to the top of the production view's
//!                 priority order, in the plan's order (a higher line gets resources and factories
//!                 first; shortages and lost factories hit the bottom lines). Once a week the
//!                 matching lines (hoi4_production_lines) are compared with the last round; when
//!                 the set changed (a line added or gone) a round sends hoi4_production_priority
//!                 {line, equipment, to: top} for each, last first, one per tick, so the first
//!                 key ends on top. Done-memory `po:<handles>` (the round), `po:<handles>:<n>`
//!   commanders [{"general","promote":bool,"traits":[trait keys or names]}] (promote:
//!                 G004: field marshal first, hoi4_general_trait promote:true, done-memory
//!                 `cpm:<general>`), manage.cp_trait_prefer [trait keys
//!                 or names], manage.command_power_max (rule cp_spend, manage.off "cp_spend"):
//!                 command power near its cap buys assignable unit-leader traits
//!                 (hoi4_general_trait), the plan's picks first, then the first trait the tree
//!                 offers the generals leading the most divisions. Done-memory
//!                 `cps:<general>:<trait>`
use super::{item_id, list, strings, text, GameHour, State, Tools, DAY, RECEIPT_TOOLS};
use crate::error::Result;
use crate::plan_predicate::Truth;
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// What these steps keep (this server life).
#[derive(Default)]
pub(super) struct Memory {
    /// exercise lane: army -> (its division ids at our start order, the game hour of the order)
    ex_started: std::collections::HashMap<String, (Vec<String>, GameHour)>,
    /// exercise lane: army -> (its division ids, the game hour) when the game stopped it at the
    /// training maximum (or refused it, exercise_unavailable)
    ex_at_max: std::collections::HashMap<String, (Vec<String>, GameHour)>,
    /// The last status line per step and item (the run result's `seams`).
    notes: BTreeMap<String, String>,
    /// army -> the highest organisation_mean seen (organisation is absolute, not a percent: the
    /// fall-back compares against the army's own best)
    org_peak: std::collections::HashMap<String, f64>,
    /// Wake alarms raised since the last run result (cp_spend).
    alarms: Vec<Value>,
    /// cp_spend: why each general / general:trait could not be given a trait last time.
    cp_why: BTreeMap<String, String>,
    /// cp_spend: how many times in a row each pick was refused with the same answer.
    cp_same: BTreeMap<String, u32>,
    /// cp_spend LEARN-1: a pick the game refused for the general's level (no free slot, every
    /// entry locked, not assignable or offered yet): (the refusal, his level then, from
    /// hoi4_commanders). Not asked again until his level reads otherwise.
    cp_level_fact: BTreeMap<String, (String, i64)>,
    /// cp_spend: whether the last reading was at war (the first war reading clears the rests).
    cp_war: bool,
}

/// Assigns a unit-leader trait for command power (the trait tree window).
pub(super) const TRAIT_TOOL: &str = "hoi4_general_trait";
/// NDefines.NCountry.BASE_MAX_COMMAND_POWER of 1.19.4, used when `manage.command_power_max` does
/// not give the cap (a mod or a raised cap sets it) and the power held is below it.
const BASE_MAX_COMMAND_POWER: f64 = 80.0;
/// NDefines.NMilitary.UNIT_LEADER_ASSIGN_TRAIT_COST of 1.19.4: below it nothing is tried (the
/// tool reads the install's own value and refuses insufficient_command_power).
const TRAIT_COST: f64 = 15.0;

/// The fallback-line order (battle-plan toolbar).
pub(super) const FALLBACK_TOOL: &str = "hoi4_army_fallback";
/// The area-defence order (battle-plan toolbar).
pub(super) const AREA_DEFENSE_TOOL: &str = "hoi4_army_area_defense";
/// Deletes an army's order of one kind (battle-plan toolbar delete).
pub(super) const DELETE_ORDER_TOOL: &str = "hoi4_army_orders_delete";
/// Sets the default garrison template (Occupied Territories view).
pub(super) const GARRISON_TOOL: &str = "hoi4_occupation_garrison";
/// Moves a production line in the priority order (production view arrows).
pub(super) const PRIORITY_TOOL: &str = "hoi4_production_priority";
/// Starts or stops army exercises (battle-plan toolbar exercise button).
pub(super) const EXERCISE_TOOL: &str = "hoi4_army_exercise";
/// The area-defence settings the order's window offers (its toggle buttons, btn_setting_<name>).
pub(super) const AREA_SETTINGS: &[&str] = &[
    "victory_points",
    "ports",
    "coastlines",
    "airbases",
    "borders",
    "forts",
    "rail",
    "facility",
];

/// Whether the live build has delivered `tool` (it answers with receipts and is served).
pub(super) fn built(tool: &str) -> bool {
    RECEIPT_TOOLS.contains(&tool)
}

/// The last status of each step (the run result's `seams`), or None when nothing ran.
pub(super) fn digest(state: &State) -> Option<Value> {
    (!state.seams.notes.is_empty()).then(|| json!(state.seams.notes))
}

/// A seam step's last status line (the omissions read quotes cp_spend).
/// Every note of these rules (the lane-turn record reads them).
pub(super) fn notes(state: &State) -> &BTreeMap<String, String> {
    &state.seams.notes
}

pub(super) fn note_of<'a>(state: &'a State, key: &str) -> Option<&'a str> {
    state.seams.notes.get(key).map(String::as_str)
}

fn note(state: &mut State, key: &str, line: impl Into<String>) {
    state.seams.notes.insert(key.to_string(), line.into());
}

/// The wake alarms raised since the last call (the run result's `alarms`).
pub(super) fn take_alarms(state: &mut State) -> Vec<Value> {
    std::mem::take(&mut state.seams.alarms)
}

/// Raise a `wake_player` alarm for `reason` when its situation is new (plan_manage `wake_due`).
fn wake(state: &mut State, plan: &Value, now: GameHour, rule: &str, reason: &str, message: String) {
    if !super::plan_manage::wake_due(state, plan, now, reason, &message, &json!({})) {
        return;
    }
    state.seams.alarms.retain(|a| a["reason"] != json!(reason));
    state.seams.alarms.push(
        json!({"code": "wake_player", "rule": rule, "reason": reason,
        "message": message, "evidence": {}}),
    );
}

/// THE EXERCISES IN ANY TICK: the exercise lanes (`exercise_step`, then
/// `exercise_default_step`) offered from the tick itself, not only when the seams lane gets its
/// pass: their own timers (a read a game day, each army looked at once a week) keep it cheap.
/// pr7a: no seams pass from 1936.10 to 1937.01 and pr7b none from 1939.03 to 09 ([lanes]), so
/// no army was asked again after the game's stop at the maximum (Armee Pommern stopped 1936.08.15,
/// due again 11.13; Armee Süd 1939.01.19, due 04.19) and new armies never started.
pub(super) fn exercise_tick(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if let Some(done) = exercise_step(state, tools, plan, lease, now)? {
        return Ok(Some(done));
    }
    exercise_default_step(state, tools, plan, lease, now)
}

/// The seam steps in order, at most one action.
pub(super) fn step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if let Some(done) = defense_lines_step(state, tools, plan, lease, now)? {
        return Ok(Some(done));
    }
    if let Some(done) = garrison_step(state, tools, plan, lease, now)? {
        return Ok(Some(done));
    }
    if let Some(done) = exercise_step(state, tools, plan, lease, now)? {
        return Ok(Some(done));
    }
    if let Some(done) = exercise_default_step(state, tools, plan, lease, now)? {
        return Ok(Some(done));
    }
    if let Some(done) = cp_spend_step(state, tools, plan, lease, now)? {
        return Ok(Some(done));
    }
    production_order_step(state, tools, plan, lease, now)
}

/// Whether command power is high enough to spend: within 20 of the cap, or at 80% of it, and
/// at least one trait's cost; pure.
pub(super) fn cp_should_spend(cp: f64, max: f64) -> bool {
    // a trait is bought the day its cost is on hand (land research I4: command power buys
    // traits and promotions; power kept near the cap buys nothing); `max` stays for the note
    let _ = max;
    cp >= TRAIT_COST
}

/// Generals by the divisions of the armies they lead, most first (ties by name); pure.
pub(super) fn generals_by_divisions(armies: &[Value]) -> Vec<String> {
    let mut led: BTreeMap<String, u64> = BTreeMap::new();
    for a in armies {
        let general = text(&a["commander"]);
        if general.is_empty() {
            continue;
        }
        *led.entry(general.to_string()).or_default() += a["division_count"].as_u64().unwrap_or(0);
    }
    let mut out: Vec<(String, u64)> = led.into_iter().collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    out.into_iter().map(|(g, _)| g).collect()
}

/// The command power cap: `manage.command_power_max` when the plan sets it, else the 1.19.4
/// define; never below the power held (the game caps command power, so a reading above the define
/// proves the cap is at least that: a raised cap from laws, advisors or a mod). No tool reads the
/// cap itself yet.
fn command_power_max(plan: &Value, held: f64) -> f64 {
    plan["manage"]["command_power_max"]
        .as_f64()
        .filter(|m| *m > 0.0)
        .unwrap_or(BASE_MAX_COMMAND_POWER)
        .max(held)
}

/// How long the rule rests after the trait tree window was not found: longer than any campaign,
/// since the same binary finds it no better later.
const CP_WINDOW_REST_DAYS: i64 = 20 * 365;

/// Refusals that mean "this general (or this trait) cannot take a trait now": the pick waits a
/// month and the next one is tried next week.
/// Game days a general with no free trait slot or no enabled trait is left alone.
const CP_GENERAL_REST_DAYS: i64 = 180;
/// The same rest at war: combat earns parent traits and skill within weeks.
const CP_WAR_REST_DAYS: i64 = 14;
/// The rest key of the generals picked by division count (no plan trait), as one.
const CP_AUTO: &str = "(any general)";
/// answers of the trait tool whose input lost its target (a click that reached the
/// map, a selection or window that did not follow): a screen fault, not the general's.
const CP_INPUT_FAULTS: &[&str] = &[
    "input_readback_failed",
    "army_card_not_drawn",
    "action_uncertain",
    "gui_target_unavailable",
    "gui_geometry_unavailable",
];
/// A game month: the trait tool is asked at most this often per general after an input fault.
const CP_INPUT_REST_DAYS: i64 = 30;
const CP_PICK_REFUSALS: &[&str] = &[
    "unknown_commander",
    "general_not_listed",
    "wrong_leader",
    "trait_unknown",
    "trait_not_assignable",
    "trait_not_offered",
    "trait_unavailable",
    "trait_not_visible",
    "no_free_trait_slot",
    "no_enabled_trait",
];

/// Trait refusals that hold until the general's level changes (LEARN-1).
const CP_LEVEL_REFUSALS: &[&str] = &[
    "no_free_trait_slot",
    "no_enabled_trait",
    "trait_not_assignable",
    "trait_not_offered",
];

/// A general's level as hoi4_commanders reads it: skill and the traits he holds (either moving
/// opens or fills a trait slot). None when he is not listed. Pure.
pub(super) fn general_level(read: &Value, general: &str) -> Option<i64> {
    let c = list(read, "commanders")
        .iter()
        .find(|c| text(&c["name"]) == general)?
        .clone();
    let skill = c["skill"].as_i64()?;
    let traits = c["traits"].as_array().map_or(0, Vec::len) as i64;
    Some(skill * 100 + traits)
}

/// What a promotion's answer means for the next decision.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum PromotionAnswer {
    /// promoted, or the game's own check says there is nothing to promote (already a field marshal)
    Done,
    /// short command power: the whole rule waits until it has grown
    WaitPower,
    /// this launch cannot post a promotion (no module family): no promotion is tried again
    NoRoute,
    /// anything else (an unknown name, a module refusal): this general waits a month
    RestGeneral,
}

/// What the game's own trait list says of one of the plan's picks (see [`plan_trait_answer`]).
#[derive(Debug, PartialEq)]
enum PlanTrait {
    /// assignable and not held: sent
    Ask,
    /// not among the assignable traits (the game grants it, or no such trait)
    NotAssignable,
    /// the general holds it already
    Held,
}

/// The plan's trait `t` (a key or a shown name) for `general` against hoi4_general_trait
/// list:true without a general (`assignable_traits` key/name, `generals` name/traits); pure. An
/// empty trait list (unread) sends it.
fn plan_trait_answer(catalog: &Value, general: &str, t: &str) -> PlanTrait {
    let rows = list(catalog, "assignable_traits");
    let row = rows.iter().find(|r| {
        text(&r["key"]).eq_ignore_ascii_case(t) || text(&r["name"]).eq_ignore_ascii_case(t)
    });
    let Some(row) = row else {
        return if rows.is_empty() {
            PlanTrait::Ask
        } else {
            PlanTrait::NotAssignable
        };
    };
    let key = text(&row["key"]);
    let held = list(catalog, "generals").iter().any(|g| {
        text(&g["name"]).trim().eq_ignore_ascii_case(general.trim())
            && g["traits"]
                .as_array()
                .is_some_and(|a| a.iter().any(|x| x.as_str() == Some(key)))
    });
    if held {
        PlanTrait::Held
    } else {
        PlanTrait::Ask
    }
}

/// [`PromotionAnswer`] of a hoi4_general_trait promote:true answer; pure.
pub(super) fn promotion_answer(ok: bool, code: &str) -> PromotionAnswer {
    match code {
        _ if ok => PromotionAnswer::Done,
        "promotion_refused" => PromotionAnswer::Done,
        "insufficient_command_power" => PromotionAnswer::WaitPower,
        "in_process_unavailable" => PromotionAnswer::NoRoute,
        _ => PromotionAnswer::RestGeneral,
    }
}

/// A8: whether command power sits at its cap: the last two weekly readings, a day or
/// more apart, are the same (the game stops the gain at the cap; record_cp keeps them), or the
/// plan's own `manage.command_power_max` is reached. The cap itself is not read by any tool.
fn cp_at_cap(state: &State, plan: &Value, cp: f64) -> bool {
    super::plan_omissions::cp_stuck(&state.manage.cp_samples).is_some()
        || plan["manage"]["command_power_max"]
            .as_f64()
            .is_some_and(|m| m > 0.0 && cp + 0.5 >= m)
}

/// A8: the assignable traits a leader can be seen to take from the game's own trait
/// scripts (hoi4_general_trait list:true without a general: `parents`, `mutually_exclusive`,
/// `conditional`), before any window opens: every parent group held, none of its exclusions held,
/// not held already, no trigger the scripts cannot judge, of an army leader's type (a field
/// marshal's traits only for a field marshal; admirals' never: the tool serves army leaders).
/// A trait with no parent is not predicted (the trees show them locked in peace: film179, every
/// general's 'Offensive Doctrine (locked)'). Ordered by `prefer` (keys or shown names), then the
/// scripts' order; pure.
pub(super) fn ready_traits(
    catalog: &Value,
    held: &[String],
    field_marshal: bool,
    prefer: &[String],
) -> Vec<String> {
    let rows = list(catalog, "assignable_traits");
    let excluded_by_held = |key: &str| {
        rows.iter().any(|r| {
            held.iter().any(|h| h == text(&r["key"]))
                && strings(r, "mutually_exclusive").iter().any(|x| x == key)
        })
    };
    let mut out: Vec<(usize, usize, String)> = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        let key = text(&r["key"]);
        let kind = text(&r["type"]);
        let parents = list(r, "parents");
        if key.is_empty()
            || kind == "navy"
            || (kind == "field_marshal" && !field_marshal)
            || r["conditional"] == json!(true)
            || parents.is_empty()
            || held.iter().any(|h| h == key)
            || strings(r, "mutually_exclusive")
                .iter()
                .any(|x| held.contains(x))
            || excluded_by_held(key)
        {
            continue;
        }
        let ok = parents.iter().all(|g| {
            let needed = g["needed"].as_u64().unwrap_or(1) as usize;
            strings(g, "traits")
                .iter()
                .filter(|t| held.contains(t))
                .count()
                >= needed.max(1)
        });
        if !ok {
            continue;
        }
        let rank = prefer
            .iter()
            .position(|p| p.eq_ignore_ascii_case(key) || p.eq_ignore_ascii_case(text(&r["name"])))
            .unwrap_or(usize::MAX);
        out.push((rank, i, key.to_string()));
    }
    out.sort();
    out.into_iter().map(|(_, _, k)| k).collect()
}

/// A8: the generals the plan's army groups will need as field marshals and who are
/// not yet: per `army_group` row in order, the first of its `marshal` names no earlier row took;
/// one already a field marshal (hoi4_commanders rank) needs nothing; a name the read does not
/// list is left out (unknown). Bought ahead only with power that would otherwise be lost at the
/// cap: the promotion is paid on the day the group forms anyway (hoi4_army_commander promotes);
/// pure.
pub(super) fn marshals_to_promote(plan: &Value, commanders: &Value) -> Vec<String> {
    let rows = list(commanders, "commanders");
    let mut claimed: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for g in list(plan, "army_group") {
        let names: Vec<String> = match &g["marshal"] {
            Value::String(s) => vec![s.trim().to_string()],
            Value::Array(a) => a
                .iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_string())
                .collect(),
            _ => Vec::new(),
        };
        let Some(name) = names
            .into_iter()
            .find(|n| !n.is_empty() && !claimed.contains(n))
        else {
            continue;
        };
        claimed.push(name.clone());
        match rows.iter().find(|c| text(&c["name"]).trim() == name) {
            Some(c) if text(&c["rank"]) != "field_marshal" => out.push(name),
            _ => {}
        }
    }
    out
}

pub(super) const ABILITY_TOOL: &str = "hoi4_army_abilities";

/// The situation an army's ability is chosen for, from its hoi4_armies row (pure): a division in
/// combat with an offensive of its own is attacking, in combat without one defending; an
/// offensive and no combat is an attack being prepared. None: the row does not show it.
pub(super) fn army_situation(row: &Value) -> Option<&'static str> {
    fn combat(v: &Value) -> Option<bool> {
        match v {
            Value::Object(m) => {
                let mut seen = m.get("in_combat").and_then(Value::as_bool);
                for x in m.values() {
                    match combat(x) {
                        Some(true) => return Some(true),
                        Some(false) => seen = Some(seen.unwrap_or(false)),
                        None => {}
                    }
                }
                seen
            }
            Value::Array(a) => a
                .iter()
                .filter_map(combat)
                .fold(None, |s, c| Some(s.unwrap_or(false) || c)),
            _ => None,
        }
    }
    let offensive = row["offensives"].as_array().is_some_and(|a| !a.is_empty());
    match (combat(row), offensive) {
        (Some(true), true) => Some("attack"),
        (Some(true), false) => Some("defend"),
        (_, true) => Some("prepare_attack"),
        _ => None,
    }
}

/// The best ability for `situation` in a hoi4_army_abilities read and the days it runs (None:
/// until cancelled or unread); pure.
pub(super) fn ability_for(read: &Value, situation: &str) -> Option<(String, f64, Option<f64>)> {
    let best = &read["best_by_situation"][situation];
    let key = text(&best["ability"]).to_string();
    if key.is_empty() {
        return None;
    }
    let gain = best["gain_per_cost"].as_f64().unwrap_or(0.0);
    let days = list(read, "abilities")
        .iter()
        .find(|a| text(&a["ability"]) == key)
        .and_then(|a| a["duration_days"].as_f64());
    Some((key, gain, days))
}

/// At war: the commander of the largest army without an ability running gets the ability its
/// situation pays most for. Inputs in the line: the army's situation, the ability's gain per
/// command power, the power and its cap. A refusal by the game rests that commander a day with
/// its cause; a route that is not built rests the step a week and names the missing route.
#[allow(clippy::too_many_arguments)]
fn cp_ability_step(
    state: &mut State,
    tools: &dyn Tools,
    lease: &str,
    now: GameHour,
    cp: f64,
    max: f64,
    armies: &[Value],
) -> Result<Option<String>> {
    let mut rows: Vec<&Value> = armies
        .iter()
        .filter(|a| !text(&a["commander"]).is_empty())
        .collect();
    rows.sort_by_key(|a| std::cmp::Reverse(a["division_count"].as_u64().unwrap_or(0)));
    let mut read: Option<Value> = None;
    let mut unknown: Vec<String> = Vec::new();
    for row in rows {
        let general = text(&row["commander"]).to_string();
        if state.skipped(now, "cpa", &general) {
            continue;
        }
        let Some(situation) = army_situation(row) else {
            unknown.push(general);
            continue;
        };
        if read.is_none() {
            match tools.call(ABILITY_TOOL, &json!({})) {
                Ok(r) => read = Some(r),
                Err(e) => {
                    state.skip(now, "cpa", "x", DAY);
                    note(state, "cp_ability", format!("command power {cp:.0} of {max:.0}: abilities unread ({ABILITY_TOOL}: {e}): UNKNOWN, none used"));
                    return Ok(None);
                }
            }
        }
        let Some((ability, gain, days)) = read.as_ref().and_then(|r| ability_for(r, situation))
        else {
            continue;
        };
        let args = json!({"trigger": ability, "leaders": [general]});
        let (ok, why) = state.act(tools, lease, ABILITY_TOOL, args, "ca")?;
        let code = super::plan_military::code(&why).to_string();
        if ok {
            // an ability runs its days, one until cancelled is looked at again in a week
            let rest = days
                .filter(|d| *d > 0.0)
                .map_or(7 * DAY, |d| (d.ceil() as GameHour).max(1) * DAY);
            state.skip(now, "cpa", &general, rest);
        } else if code == "not_yet_built" || code == "tool_without_receipt" {
            state.skip(now, "cpa", "x", 7 * DAY);
        } else {
            state.skip(now, "cpa", &general, DAY);
        }
        return Ok(Some(format!(
            "command power {cp:.0} of {max:.0}: ability {ability} for {general} (situation {situation}, gain {gain:+.2} per command power): {ok} {why}"
        )));
    }
    if !unknown.is_empty() {
        state.skip(now, "cpa", "x", DAY);
        note(state, "cp_ability", format!(
            "command power {cp:.0} of {max:.0}: no ability for {}: the army read shows no combat and no offensive (situation UNKNOWN)",
            unknown.join(", ")
        ));
    }
    Ok(None)
}

/// One promotion (hoi4_general_trait promote:true) and what its answer changes; the line.
fn cp_promote(
    state: &mut State,
    tools: &dyn Tools,
    lease: &str,
    general: &str,
    now: GameHour,
) -> Result<(bool, String)> {
    let args = json!({"general": general, "promote": true});
    let (ok, why) = state.act(tools, lease, TRAIT_TOOL, args, "cp")?;
    let code = super::plan_military::code(&why).to_string();
    match promotion_answer(ok, &code) {
        PromotionAnswer::Done => {
            state.done.insert(format!("cpm:{general}"), now);
            // his traits (or the next promotion) next tick, not next week
            state.skip(now, "cps", "x", DAY);
        }
        PromotionAnswer::WaitPower => {
            let days = super::plan_military::cp_wait_days(&why);
            state.skip(now, "cps", "x", days * DAY);
        }
        PromotionAnswer::NoRoute => state.skip(now, "cpm", "x", CP_WINDOW_REST_DAYS * DAY),
        PromotionAnswer::RestGeneral => state.skip(now, "cpm", general, 30 * DAY),
    }
    Ok((ok, why))
}

/// Rule (manage.off "cp_spend"): command power is not left at its cap. Once a week command
/// power is read (hoi4_country_status fields.command_power.value; the cap from
/// manage.command_power_max, else the 1.19.4 BASE_MAX_COMMAND_POWER 80, never below the power
/// held); when it is within 20 of the cap or at 80% of it, one assignable
/// trait is bought (hoi4_general_trait): first the plan's `commanders` [{general, traits}] in
/// order (each general:trait once, done-memory `cps:<general>:<trait>`), then the first trait
/// the tree lets the general pick for the generals leading the most divisions (hoi4_armies),
/// the earliest of `manage.cp_trait_prefer` (trait keys or names) first. One trait a week. A
/// pick the game refuses waits 30 days (its reason kept for the wake); short command power waits
/// until it has grown. When nothing can be bought (no general, no reading, every pick refused)
/// the rule notes why and wakes the player.
fn cp_spend_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let key = "cp_spend";
    if strings(&plan["manage"], "off").iter().any(|r| r == key) {
        return Ok(None);
    }
    // At war traits unlock as commanders fight (a parent trait earned in combat opens its
    // assignable children) and skill grows: command power is looked at daily, and the first
    // war reading (the tick's cached war read) lifts the peace rests and the weekly wait, so
    // power held for the war is spent the day it starts.
    let war = super::plan_manage::at_war(state, tools, plan, now);
    if war && !state.seams.cp_war {
        state
            .bad
            .retain(|k, _| !k.starts_with("cpp:") && k != "cps:x");
        state.seams.cp_why.clear();
        state.seams.cp_same.clear();
    }
    state.seams.cp_war = war;
    if state.skipped(now, "cps", "x") {
        return Ok(None);
    }
    state.skip(now, "cps", "x", if war { DAY } else { 7 * DAY });
    let Some(cp) = tools
        .call("hoi4_country_status", &json!({}))
        .ok()
        .and_then(|r| r["fields"]["command_power"]["value"].as_f64())
    else {
        note(
            state,
            key,
            "command power unreadable (hoi4_country_status gave no fields.command_power.value)",
        );
        return Ok(None);
    };
    super::plan_omissions::record_cp(state, now, cp);
    let max = command_power_max(plan, cp);
    if !cp_should_spend(cp, max) {
        note(
            state,
            key,
            format!("command power {cp:.0} of {max:.0}: kept"),
        );
        return Ok(None);
    }
    // guide row G004: the plan's promotions before any trait, each once
    // (done-memory `cpm:<general>`): a general marked promote:true is made field marshal
    // (hoi4_general_trait promote:true, the game's own promote command) so his field-marshal traits
    // can follow. Short power waits until it has grown; the game's own refusal (already a field
    // marshal) ends that promotion; a launch without the module's family rests every promotion.
    if built(TRAIT_TOOL) && !state.skipped(now, "cpm", "x") {
        for c in list(plan, "commanders") {
            let general = text(&c["general"]);
            if general.is_empty()
                || c["promote"].as_bool() != Some(true)
                || state.done.contains_key(&format!("cpm:{general}"))
                || state.skipped(now, "cpm", general)
            {
                continue;
            }
            let (ok, why) = cp_promote(state, tools, lease, general, now)?;
            let line = format!("command power {cp:.0} of {max:.0}: promote {general}: {ok} {why}");
            note(state, key, line.clone());
            return Ok(Some(line));
        }
    }
    // the plan's own picks first, in order. The game's own list (common/unit_leader through
    // hoi4_general_trait list:true, no window) drops a trait no player can assign (the game grants
    // it) and one the general holds already, before any input (g141b: the plan's
    // `organizer` sent for two generals, trait_not_assignable each). Unread: every pick is sent.
    // the game's own trait list (no window): the plan's picks are checked against it, and
    // every general's traits whose parents he holds are seen before any window opens
    let catalog = tools.call(TRAIT_TOOL, &json!({"list": true})).ok();
    let at_cap = cp_at_cap(state, plan, cp);
    let mut picks: Vec<(String, Option<String>)> = Vec::new();
    for c in list(plan, "commanders") {
        let general = text(&c["general"]);
        if general.is_empty() {
            continue;
        }
        for t in strings(c, "traits") {
            if state.done.contains_key(&format!("cps:{general}:{t}")) {
                continue;
            }
            match catalog.as_ref().map(|c| plan_trait_answer(c, general, &t)) {
                Some(PlanTrait::NotAssignable) => {
                    let once = format!("cpx:{general}:{t}");
                    if state.done.insert(once, now).is_none() {
                        note(
                            state,
                            key,
                            format!("plan trait {t} for {general} is no assignable trait (the game grants it, or no such trait): never sent; fix the plan's commanders"),
                        );
                    }
                }
                Some(PlanTrait::Held) => {
                    state.done.insert(format!("cps:{general}:{t}"), now);
                }
                _ => picks.push((general.to_string(), Some(t))),
            }
        }
    }
    let prefer = strings(&plan["manage"], "cp_trait_prefer");
    // the generals' levels and ranks, read once when needed (hoi4_commanders, memory)
    let mut levels: Option<Option<Value>> = None;
    // A8: a general whose traits the catalog read has the traits his parents open
    // (ready_traits); None: unread, asked blind as before. film179: every peace ask went to army
    // commanders whose trees were all locked (no parent trait), while Guderian (panzer_leader),
    // Rommel (trickster), Student (commando), Nehring and others held parents and led no army.
    let generals_read: Vec<(String, Vec<String>)> = catalog
        .as_ref()
        .map(|c| {
            list(c, "generals")
                .iter()
                .filter_map(|g| {
                    let traits = g["traits"].as_array()?;
                    Some((
                        text(&g["name"]).trim().to_string(),
                        traits
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect(),
                    ))
                })
                .filter(|(n, _)| !n.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let mut ready_of = |state: &State, general: &str| -> Option<Option<String>> {
        let (_, held_traits) = generals_read.iter().find(|(n, _)| n == general.trim())?;
        let read = levels
            .get_or_insert_with(|| tools.call("hoi4_commanders", &json!({})).ok())
            .as_ref();
        let marshal = read.is_some_and(|r| {
            list(r, "commanders").iter().any(|c| {
                text(&c["name"]).trim() == general.trim() && text(&c["rank"]) == "field_marshal"
            })
        });
        let catalog = catalog.as_ref()?;
        // a trait bought this run counts as held before memory shows it (its exclusions too)
        let prefix = format!("cps:{general}:");
        let mut held: Vec<String> = held_traits.clone();
        held.extend(
            state
                .done
                .keys()
                .filter_map(|k| k.strip_prefix(&prefix))
                .map(str::to_string),
        );
        Some(
            ready_traits(catalog, &held, marshal, &prefer)
                .into_iter()
                .next(),
        )
    };
    let mut held: Vec<String> = Vec::new();
    let mut asked: Vec<String> = picks.iter().map(|(g, _)| g.clone()).collect();
    // the plan's commanders (who are given commands) with an empty trait list: their ready trait
    for c in list(plan, "commanders") {
        let general = text(&c["general"]).trim().to_string();
        if general.is_empty() || !strings(c, "traits").is_empty() || asked.contains(&general) {
            continue;
        }
        if let Some(Some(t)) = ready_of(state, &general) {
            asked.push(general.clone());
            picks.push((general, Some(t)));
        }
    }
    // then the generals leading the most divisions: in peace only a ready trait (an all-locked
    // tree is not opened); at war, or unread, the first enabled trait as before
    let armies = tools.call("hoi4_armies", &json!({"threat": false}));
    let armies_read = armies.is_ok();
    if let Ok(read) = &armies {
        for general in generals_by_divisions(list(read, "armies")) {
            if asked.contains(&general) {
                continue;
            }
            asked.push(general.clone());
            match ready_of(state, &general) {
                Some(Some(t)) => picks.push((general, Some(t))),
                Some(None) if !war => held.push(format!(
                    "{general}: no assignable trait his traits open (the trait scripts' parents); his tree is not opened"
                )),
                _ => picks.push((general, None)),
            }
        }
    }
    // at the cap, power not spent is lost: every other general with a ready trait (the game's
    // traits keep: a general given a command later has it then)
    if at_cap {
        let others: Vec<String> = generals_read
            .iter()
            .map(|(n, _)| n.clone())
            .filter(|n| !asked.contains(n))
            .collect();
        for general in others {
            if let Some(Some(t)) = ready_of(state, &general) {
                picks.push((general, Some(t)));
            }
        }
    }
    for (general, trait_name) in picks {
        let pick = match &trait_name {
            Some(t) => format!("{general}:{t}"),
            None => general.clone(),
        };
        if let Some((code, at)) = state.seams.cp_level_fact.get(&pick).cloned() {
            let read = levels
                .get_or_insert_with(|| tools.call("hoi4_commanders", &json!({})).ok())
                .as_ref();
            match read.and_then(|r| general_level(r, &general)) {
                Some(level) if level == at => {
                    held.push(format!(
                        "{pick}: refused {code} at this level; not asked until he gains one"
                    ));
                    continue;
                }
                Some(_) => {
                    // he gained a level (or a trait): a new situation, asked again now
                    state.seams.cp_level_fact.remove(&pick);
                    state.seams.cp_same.remove(&pick);
                    state.unskip("cpp", &pick);
                }
                None => {}
            }
        }
        if state.skipped(now, "cpp", &pick) {
            let why = state.seams.cp_why.get(&pick).cloned().unwrap_or_default();
            held.push(format!("{pick}: {why}"));
            continue;
        }
        if state.skipped(now, "cpg", &general) {
            held.push(format!(
                "{general}: the trait tool's input failed for him this month; not asked again until then"
            ));
            continue;
        }
        if trait_name.is_none() && state.skipped(now, "cpp", CP_AUTO) {
            let why = state.seams.cp_why.get(CP_AUTO).cloned().unwrap_or_default();
            held.push(format!("{pick}: not asked ({why})"));
            continue;
        }
        let mut args = json!({"general": general});
        match &trait_name {
            Some(t) => args["trait"] = json!(t),
            None if !prefer.is_empty() => args["prefer"] = json!(prefer),
            None => {}
        }
        if !built(TRAIT_TOOL) {
            note(
                state,
                key,
                unbuilt(TRAIT_TOOL, &args, "command_power.traits"),
            );
            return Ok(None);
        }
        let (ok, why) = state.act(tools, lease, TRAIT_TOOL, args, "cp")?;
        let code = super::plan_military::code(&why).to_string();
        if ok {
            if let Some(t) = &trait_name {
                state.done.insert(format!("cps:{general}:{t}"), now);
            }
            state.seams.cp_why.remove(&pick);
        } else if code == "trait_owned" {
            if let Some(t) = &trait_name {
                state.done.insert(format!("cps:{general}:{t}"), now);
            }
            // the next pick next tick, not next week
            state.skip(now, "cps", "x", DAY);
        } else if code == "trait_unknown" {
            // LEARN-1: the trait is not in this general's tree: dropped for the run
            if let Some(t) = &trait_name {
                state.done.insert(format!("cps:{general}:{t}"), now);
            }
            state.skip(now, "cps", "x", DAY);
        } else if code == "insufficient_command_power" {
            let days = super::plan_military::cp_wait_days(&why);
            state.skip(now, "cps", "x", days * DAY);
        } else if code == "window_not_found" {
            // The tool cannot reach the trait tree (a build where the Leader Details window is
            // not at its mapped place; before pp13, every run): no input is spent
            // on it again this run (a yearly retry only repeated the same refusal, g17b, g17c).
            state.skip(now, "cps", "x", CP_WINDOW_REST_DAYS * DAY);
            state.seams.cp_why.insert(pick.clone(), why.clone());
        } else if matches!(
            code.as_str(),
            "events_open" | "event_open" | "popup_interrupt"
        ) {
            // a popup stood over the screen (an event, or one arrived mid-assignment): not an
            // answer about the pick. The turn is blocked (plan_run BLOCK_CODES), the next tick's
            // event step answers first and the same pick is offered again then; never a month's
            // rest (stream run: a trait refused events_open was not asked again after the event);
            // the weekly wait this step set on entry is cut to a day, so the next day asks again
            state.skip(now, "cps", "x", DAY);
            state.seams.cp_why.insert(pick.clone(), why.clone());
        } else if CP_INPUT_FAULTS.contains(&code.as_str()) {
            // the window path lost its target (fx193a and film179, 5 failures each,
            // 16-19 s apiece, clicks on Africa): until that path is proven live the tool is asked
            // at most once per general per game month, whichever trait, and the next general
            // waits a week (the screen that failed one fails the next)
            state.skip(now, "cpg", &general, CP_INPUT_REST_DAYS * DAY);
            state.skip(now, "cps", "x", 7 * DAY);
            state.seams.cp_why.insert(pick.clone(), why.clone());
        } else {
            if CP_PICK_REFUSALS.contains(&code.as_str()) {
                // another pick next tick
                state.skip(now, "cps", "x", DAY);
            }
            // A general with nothing to pick (no free slot, every entry locked) stays so until
            // he gains skill: half a year, not a month (g17e: four army generals refused 5-6
            // times each in two game years until the ledger gave them up).
            // A trait the game does not let this general take (its parent trait, skill or type
            // missing), or a general not in the roster yet, stays so until he gains experience or
            // the game adds him: the same long rest from the first refusal (g129a:
            // trait_not_assignable 21 times and general_not_listed 6 times in half a year)
            let rest = match (
                matches!(
                    code.as_str(),
                    "no_free_trait_slot"
                        | "no_enabled_trait"
                        | "trait_not_assignable"
                        | "trait_not_offered"
                        | "general_not_listed"
                ),
                war,
            ) {
                (true, false) => CP_GENERAL_REST_DAYS,
                (true, true) => CP_WAR_REST_DAYS,
                (false, _) => 30,
            };
            // the same answer again: the rest doubles each time, so an unchanged refusal is not
            // re-sent on a fixed beat (it27a: three generals refused 3-5 times each
            // with the same locked list at war)
            let same = state.seams.cp_why.get(&pick) == Some(&why);
            let repeats = if same {
                let n = state.seams.cp_same.entry(pick.clone()).or_insert(0);
                *n = (*n + 1).min(4);
                *n
            } else {
                state.seams.cp_same.remove(&pick);
                0
            };
            let rest = (rest << repeats).min(CP_GENERAL_REST_DAYS.max(rest));
            state.skip(now, "cpp", &pick, rest * DAY);
            // LEARN-1: a refusal for his level is a fact until his level reads otherwise (the
            // timer above stands only when the level cannot be read)
            if CP_LEVEL_REFUSALS.contains(&code.as_str()) {
                let read = levels
                    .get_or_insert_with(|| tools.call("hoi4_commanders", &json!({})).ok())
                    .as_ref();
                if let Some(level) = read.and_then(|r| general_level(r, &general)) {
                    state
                        .seams
                        .cp_level_fact
                        .insert(pick.clone(), (code.clone(), level));
                }
            }
            state.seams.cp_why.insert(pick.clone(), why.clone());
            // In peace a general whose open slots show only locked traits has none because their
            // parent traits are earned in combat, and so has every other general who has not
            // fought: the next general is not opened for the same answer (bu150b/bu153b:
            // Küchler, List, Weichs, Witzleben, Kesselring... refused 'every entry locked'
            // one after another, 40 answers in two runs). The first war reading lifts it.
            if trait_name.is_none() && !war && code == "no_enabled_trait" {
                state.skip(now, "cpp", CP_AUTO, CP_GENERAL_REST_DAYS * DAY);
                state.seams.cp_why.insert(
                    CP_AUTO.to_string(),
                    format!("{general} showed every assignable trait locked in peace"),
                );
            }
        }
        let line = format!("command power {cp:.0} of {max:.0}: trait for {pick}: {ok} {why}");
        note(state, key, line.clone());
        return Ok(Some(line));
    }
    // A8: power at the cap with no trait to buy pays the promotions the plan's army
    // groups will need (paid at the group's forming otherwise): bought now, none of it is lost
    if at_cap && built(TRAIT_TOOL) && !state.skipped(now, "cpm", "x") {
        let read = levels
            .get_or_insert_with(|| tools.call("hoi4_commanders", &json!({})).ok())
            .clone();
        if let Some(read) = read {
            for general in marshals_to_promote(plan, &read) {
                if state.done.contains_key(&format!("cpm:{general}"))
                    || state.skipped(now, "cpm", &general)
                {
                    continue;
                }
                let (ok, why) = cp_promote(state, tools, lease, &general, now)?;
                let line = format!(
                    "command power {cp:.0} of {max:.0} at the cap: promote {general} ahead (the plan's army group marshal): {ok} {why}"
                );
                note(state, key, line.clone());
                return Ok(Some(line));
            }
        }
    }
    // At war, power the traits and promotions above did not take buys the commander ability the
    // army's situation pays most for (hoi4_army_abilities: its gain per command power from the
    // game's common/abilities), never at the cap and never blind: an army whose situation the
    // read does not show is named and gets none.
    if war && !state.skipped(now, "cpa", "x") {
        if let Ok(read) = &armies {
            if let Some(line) =
                cp_ability_step(state, tools, lease, now, cp, max, list(read, "armies"))?
            {
                note(state, key, line.clone());
                return Ok(Some(line));
            }
        }
    }
    let why = if !armies_read && held.is_empty() {
        "no general to give a trait: no plan commanders and hoi4_armies unreadable".to_string()
    } else if held.is_empty() {
        "no general to give a trait: no plan commanders and no army has a commander".to_string()
    } else {
        format!("no enabled trait for any general: {}", held.join("; "))
    };
    // In peace a general's traits stay locked until combat earns their parent trait and skill
    // opens slots, so command power at its cap with every pick refused is not idle: it is held
    // for the war (the first war day lifts the rests and the rule looks daily). Only a reading
    // with no general at all, or nothing to buy at war, wakes the player.
    if !war && !held.is_empty() {
        note(
            state,
            key,
            format!("command power {cp:.0} of {max:.0} unspent{}: no general has an enabled trait in peace ({why}); nothing else it buys has a tool: recruiting a general (NPolitics ARMY_LEADER_COST per leader held), a preferred tactic (skill 5), raids (not built), commander abilities (hoi4_army_abilities trigger, the module's ability family not live-passed), an attaché (the volunteers rule)", if at_cap { " at the cap" } else { "" }),
        );
        return Ok(None);
    }
    note(
        state,
        key,
        format!("command power {cp:.0} of {max:.0} unspent: {why}"),
    );
    wake(
        state,
        plan,
        now,
        key,
        "cp_spend:nothing_to_buy",
        format!("Command power is {cp:.0} of {max:.0} and nothing can be bought with it ({why}). Give a general a trait by hand (hoi4_general_trait list:true shows what each general can pick), or name traits in the plan's commanders list"),
    );
    Ok(None)
}

/// The lines that go on top, in order: for each `production_priority` key, the own lines whose
/// equipment starts with it, in the read's order (entry_index, handle, equipment).
pub(super) fn priority_round(lines: &[Value], keys: &[String]) -> Vec<(u64, String, String)> {
    let mut out: Vec<(u64, String, String)> = Vec::new();
    for key in keys {
        for l in lines {
            let equipment = text(&l["equipment_id"]);
            let handle = text(&l["line_handle"]);
            if equipment.is_empty() || !equipment.starts_with(key.as_str()) {
                continue;
            }
            if out.iter().any(|(_, h, _)| h == handle) {
                continue;
            }
            if let Some(index) = l["entry_index"].as_u64() {
                out.push((index, handle.to_string(), equipment.to_string()));
            }
        }
    }
    out
}

/// The "to top" moves a priority round needs: the smallest m such that the shown list without
/// the round's first m lines starts with the round's other lines in order (those then need no
/// move; the first m go to the top last-first).
fn moves_needed(lines: &[Value], round: &[(u64, String, String)]) -> usize {
    let mut shown: Vec<(u64, &str)> = lines
        .iter()
        .filter_map(|l| Some((l["entry_index"].as_u64()?, l["line_handle"].as_str()?)))
        .collect();
    shown.sort_unstable();
    let shown: Vec<&str> = shown.into_iter().map(|(_, h)| h).collect();
    for m in 0..=round.len() {
        let moved: Vec<&str> = round[..m].iter().map(|(_, h, _)| h.as_str()).collect();
        let rest: Vec<&str> = shown
            .iter()
            .copied()
            .filter(|h| !moved.contains(h))
            .collect();
        let want: Vec<&str> = round[m..].iter().map(|(_, h, _)| h.as_str()).collect();
        if rest.len() >= want.len() && rest[..want.len()] == want[..] {
            return m;
        }
    }
    round.len()
}

fn production_order_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let keys = strings(plan, "production_priority");
    if keys.is_empty() || state.skipped(now, "spo", "x") {
        return Ok(None);
    }
    let key = "production_priority";
    let lines = match super::plan_manage::all_lines(tools) {
        Ok(read) => read,
        Err(e) => {
            note(state, key, format!("hoi4_production_lines unreadable: {e}"));
            state.skip(now, "spo", "x", DAY);
            return Ok(None);
        }
    };
    // a line the plan removes is not ordered (pr2/pp2: the round moved the hull lines marked
    // `remove` to the top first, and their removal then aimed at a moved index)
    let removed: Vec<String> = list(plan, "production")
        .iter()
        .filter(|l| l["remove"] == json!(true))
        .map(|l| text(&l["equipment"]).to_string())
        .collect();
    let round: Vec<(u64, String, String)> = priority_round(&lines, &keys)
        .into_iter()
        .filter(|(_, _, e)| !removed.contains(e))
        .collect();
    if round.is_empty() {
        note(state, key, "no own line of the priority equipment yet");
        state.skip(now, "spo", "x", 7 * DAY);
        return Ok(None);
    }
    let mut handles: Vec<&str> = round.iter().map(|(_, h, _)| h.as_str()).collect();
    handles.sort_unstable();
    let sig = format!("po:{}", handles.join(","));
    if state.done.contains_key(&sig) {
        note(
            state,
            key,
            format!("{} lines on top in the plan's order", round.len()),
        );
        state.skip(now, "spo", "x", 7 * DAY);
        return Ok(None);
    }
    // A new round moves only what is out of place: with "to top" moves the round's first m
    // lines go up last-first, so m is the smallest count after which the rest of the list
    // already starts with the round's remaining lines in order (pr2 moved every planned line
    // again after each added or removed line: 13 moves a round).
    if !(0..round.len()).any(|n| state.done.contains_key(&format!("{sig}:{n}"))) {
        let m = moves_needed(&lines, &round);
        for n in 0..round.len() - m {
            state.done.insert(format!("{sig}:{n}"), now);
        }
        if m == 0 {
            state.done.insert(sig.clone(), now);
            note(
                state,
                key,
                format!("{} lines already on top in the plan's order", round.len()),
            );
            state.skip(now, "spo", "x", 7 * DAY);
            return Ok(None);
        }
    }
    // the next line of the round: the last one not yet moved
    let Some(n) = (0..round.len()).find(|n| !state.done.contains_key(&format!("{sig}:{n}"))) else {
        state.done.insert(sig, now);
        return Ok(None);
    };
    let (index, _, equipment) = &round[round.len() - 1 - n];
    let args = json!({"line": index, "equipment": equipment, "to": "top"});
    if !built(PRIORITY_TOOL) {
        note(
            state,
            key,
            unbuilt(PRIORITY_TOOL, &args, "production.line_priority_order"),
        );
        state.skip(now, "spo", "x", 7 * DAY);
        return Ok(None);
    }
    let (ok, why) = state.act(tools, lease, PRIORITY_TOOL, args, "po")?;
    if ok {
        state.done.insert(format!("{sig}:{n}"), now);
        if n + 1 == round.len() {
            state.done.insert(sig, now);
        }
    } else {
        state.skip(now, "spo", "x", 2 * DAY);
    }
    let line = format!("priority {equipment} (line {index}) to the top: {ok} {why}");
    note(state, key, line.clone());
    Ok(Some(line))
}

/// The line a seam writes when its tool is still to be built: what it would send.
fn unbuilt(tool: &str, args: &Value, row: &str) -> String {
    format!(
        "would send {tool} {args}, but {tool} is not built yet (gap register {row}): nothing sent"
    )
}

fn garrison_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let want = text(&plan["garrison_template"]["template"])
        .trim()
        .to_string();
    if want.is_empty() || state.skipped(now, "sgt", "x") {
        return Ok(None);
    }
    // a templates[] id stands for the name the template step gives it
    let name = list(plan, "templates")
        .iter()
        .find(|t| text(&t["id"]) == want)
        .map(|t| text(&t["name"]).trim().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or(want);
    if state.done.contains_key(&format!("gt:{name}")) {
        return Ok(None);
    }
    let key = "garrison_template";
    let occupied = match tools.call("hoi4_occupation", &json!({})) {
        Ok(read) => list(&read, "states")
            .iter()
            .any(|s| text(&s["role"]) == "occupied_by_player"),
        Err(e) => {
            note(state, key, format!("hoi4_occupation unreadable: {e}"));
            state.skip(now, "sgt", "x", DAY);
            return Ok(None);
        }
    };
    if !occupied {
        // the Occupied Territories view needs an occupied state to open
        note(state, key, format!("{name}: waits for an occupied state"));
        state.skip(now, "sgt", "x", 7 * DAY);
        return Ok(None);
    }
    let exists = tools
        .call("hoi4_division_templates", &json!({}))
        .is_ok_and(|r| {
            list(&r, "templates")
                .iter()
                .any(|t| text(&t["template"]) == name)
        });
    if !exists {
        note(state, key, format!("waiting for the template {name}"));
        state.skip(now, "sgt", "x", DAY);
        return Ok(None);
    }
    let args = json!({"template": name});
    if !built(GARRISON_TOOL) {
        let line = unbuilt(GARRISON_TOOL, &args, "occupation.garrison_template");
        note(state, key, line);
        state.skip(now, "sgt", "x", 7 * DAY);
        return Ok(None);
    }
    let (ok, why) = state.act(tools, lease, GARRISON_TOOL, args, "gt")?;
    if ok {
        state.done.insert(format!("gt:{name}"), now);
    } else {
        state.skip(now, "sgt", "x", 2 * DAY);
    }
    note(state, key, format!("garrison template {name}: {ok} {why}"));
    Ok(Some(format!("garrison template {name}: {ok} {why}")))
}

/// The exercise lane (FILM-2). Every division that is not in use and is below the
/// training maximum exercises, in peace and at war, where supply and equipment allow; an army at
/// the maximum is not ordered again; an army an operation will use stops in time to get its
/// organisation back; nothing is ordered twice.
///
/// The game rules it relies on, from the 1.20 install's common/defines/00_defines.lua
/// (NDefines.NMilitary) and the wiki's Experience page (archived 2026-07-16 in
/// hoi4-research-private/raw-1128/web/wiki-experience-20260716064125.txt):
/// - TRAINING_MAX_LEVEL = 2 with UNIT_EXP_LEVELS { 0.1, 0.3, 0.75, 0.9 }: exercises raise a
///   division to level 2, Regular, and no further (the wiki: "Exercising units in the field allows
///   them to advance up to regular experience level ... Higher levels can only be gained through
///   combat").
/// - TRAINING_ATTRITION = 0.05 extra attrition (equipment) while exercising, ARMY_TRAINING_FUEL_MULT
///   = 1.0 (fuel at the normal rate), OUT_OF_FUEL_TRAINING_XP_GAIN_MULT = 0.0 (no experience
///   without fuel), TRAINING_MIN_STRENGTH = 0.1 (a division under 10% strength pauses).
/// - TRAINING_MAX_DAILY_COUNTRY_EXP = 0.08: the country's army experience from exercises is capped
///   at 0.08 a day, however many armies exercise.
/// - "Stop at the maximum" is the bar's Shift+click (the tool's stop_at_max): the game ends the
///   army's exercise by itself; the button is disabled (exercise_unavailable) when no division of
///   the army can train.
///
/// The training level of a division is NOT read by any tool yet (hoi4_armies and hoi4_supply carry
/// no division experience). Until it is, the lane takes the game's own word: an army this lane
/// started that later reads not exercising, with no division it did not hold at the order and not
/// taken into use meanwhile, was stopped by the game at the maximum (stop_at_max), and a refusal
/// exercise_unavailable says the same. Such an army is not ordered again until it takes a
/// division it did not hold (a new division is below the maximum), or, because replacing losses
/// and template changes lower experience (wiki; BATALION_CHANGED_EXPERIENCE_DROP 0.5), after
/// EXERCISE_MAX_RECHECK_PEACE / _WAR days. An army row that carries
/// `divisions_below_training_max` (a read to be added) is judged by that number instead.
fn exercise_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let entries: Vec<(String, &Value)> = list(&plan["xp_budget"], "army")
        .iter()
        .enumerate()
        .filter(|(_, e)| text(&e["purpose"]) == "exercise")
        .map(|(i, e)| (item_id(e).unwrap_or_else(|| format!("#{i}")), e))
        .collect();
    if entries.is_empty() || state.skipped(now, "sex", "x") {
        return Ok(None);
    }
    let at_war = match tools.call("hoi4_wars", &json!({})) {
        Ok(r) => r["wars"]["at_war"].as_bool(),
        Err(_) => None,
    };
    let Some(at_war) = at_war else {
        state.skip(now, "sex", "x", DAY);
        return Ok(None);
    };
    for (id, entry) in entries {
        if state.skipped(now, "ex", &id) {
            continue;
        }
        let key = format!("xp_budget.army:{id}");
        let running = state.done.contains_key(&format!("ex:{id}:on"));
        let when = when_holds(state, tools, &entry["when"], now);
        let named: Vec<String> = strings(entry, "armies")
            .iter()
            .map(|a| resolve(state, a))
            .filter(|a| !a.is_empty())
            .collect();
        if running && when == Truth::False {
            // The entry's `when` no longer holds (a plan changed during play, a fuel line
            // crossed): the exercise is paused, not left running. bu141a: a swapped
            // plan gated the exercise on fuel_ratio >= 0.87, yet all eight armies kept exercising
            // and the fuel fell 0.39 -> 0.25 in five months, because only the start read `when`.
            // The entry starts again once `when` holds.
            let Ok(read) = tools.call("hoi4_armies", &json!({"threat": false})) else {
                note(state, &key, "hoi4_armies unreadable");
                state.skip(now, "ex", &id, DAY);
                continue;
            };
            let busy: Vec<String> = list(&read, "armies")
                .iter()
                .filter(|a| a["exercising"].as_bool() == Some(true))
                .map(|a| text(&a["army"]).to_string())
                .filter(|a| !a.is_empty() && (named.is_empty() || named.contains(a)))
                .collect();
            if busy.is_empty() {
                state.done.remove(&format!("ex:{id}:on"));
                note(
                    state,
                    &key,
                    "paused: when no longer holds, no army exercises",
                );
                continue;
            }
            let args = json!({"armies": busy, "on": false});
            let (ok, why) = state.act(tools, lease, EXERCISE_TOOL, args, "ex")?;
            if ok {
                state.done.remove(&format!("ex:{id}:on"));
                for a in &busy {
                    state.seams.ex_started.remove(a);
                }
            } else {
                state.skip(now, "ex", &id, 2 * DAY);
            }
            note(
                state,
                &key,
                format!(
                    "pause exercises, when no longer holds ({} armies): {ok} {why}",
                    busy.len()
                ),
            );
            return Ok(Some(format!(
                "exercise {id}: pause {} armies: {ok} {why}",
                busy.len()
            )));
        }
        if !running {
            if when != Truth::True {
                note(state, &key, format!("waits, when {}", when.label()));
                continue;
            }
            // the entry runs from now: its lane looks at every army at once
            state.done.insert(format!("ex:{id}:on"), now);
            state.unskip("exidle", &id);
        }
        if running {
            if let Some(done) = exercise_fuel_hold(state, tools, plan, lease, now, &id, entry)? {
                return Ok(Some(done));
            }
        }
        if state.skipped(now, "exidle", &id) {
            continue;
        }
        state.skip(now, "exidle", &id, EXERCISE_LANE_DAYS * DAY);
        let fuel = fuel_reason(tools, plan, entry, true);
        let lane = Lane {
            key: &key,
            label: format!("exercise {id}"),
            named: &named,
            fuel,
            at_war,
        };
        if let Some(done) = exercise_lane(state, tools, plan, lease, now, &lane)? {
            return Ok(Some(done));
        }
    }
    state.skip(now, "sex", "x", DAY);
    Ok(None)
}

/// How often the lane looks at the armies (game days): every day, with one `exercise_day` row per army; a war,
/// an operation's orders and a declaration ahead are seen the day they come.
const EXERCISE_LANE_DAYS: GameHour = 1;
/// After this long an army the game stopped at the maximum is offered one order again, in peace
/// (template changes lower experience) and at war (replacing losses lowers it, wiki Experience).
const EXERCISE_MAX_RECHECK_PEACE: GameHour = 90;
const EXERCISE_MAX_RECHECK_WAR: GameHour = 30;
/// At most this many armies in one order (the tool's own limit).
const EXERCISE_ORDER_MAX: usize = 24;

/// One exercise lane pass: the plan entry (or the default rule) it serves.
struct Lane<'a> {
    /// the note key
    key: &'a str,
    /// the result line's head ("exercise x", "exercises")
    label: String,
    /// the armies it may order (empty: every own army)
    named: &'a [String],
    /// why fuel-burning armies do not start now (None: they may)
    fuel: Option<String>,
    at_war: bool,
}

/// What one army is, for the lane.
#[derive(Debug, PartialEq)]
enum ArmyCase {
    /// exercising and free: left alone
    Running,
    /// exercising and wanted elsewhere: stopped (the reason)
    Stop(String),
    /// not exercising and free, below the maximum as far as is known: started
    Start,
    /// left alone, with the reason
    Leave(String),
}

/// The division ids of an army row (hoi4_armies `divisions`).
fn roster(army: &Value) -> Vec<String> {
    let mut ids: Vec<String> = army["divisions"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string))
                .collect()
        })
        .unwrap_or_default();
    ids.sort();
    ids
}

/// Why an army is in use (it is not taken off its work for an exercise), or None: it holds a
/// front or offensive line, executes its plan, or an operation that is at war or whose
/// declaration is near names it.
///
/// A garrison is not use: an area defence or a fallback line holds no front. The army's own order
/// rows (hoi4_armies `plan`, each with its `kind`) decide when they are read; the counts only
/// without them (on 1.20.1 the station's area defence read as battle_plan_orders 1,
/// defensive_orders 0, and no stationed army exercised in pr193a or pr193b).
///
/// A PEACE LINE IS NO USE EITHER (a chain36 game: the units lane drew every army's share of the
/// borders at peace, and the exercise lane read each front as use: no exercise in 242 days): with
/// no war and no operation near its declaration naming the army (`wanted`), a front row is a
/// station like the area defence; an offensive row stays use. At war a front is use.
fn army_in_use(army: &Value, wanted: &BTreeMap<String, String>, at_war: bool) -> Option<String> {
    let name = text(&army["army"]);
    let rows = list(army, "plan");
    let station = |k: &str| matches!(k, "area_defense" | "fallback") || (!at_war && k == "front");
    let lines = if rows.is_empty() {
        let orders = army["battle_plan_orders"].as_u64().unwrap_or(0);
        let defensive = army["defensive_orders"].as_u64().unwrap_or(0);
        orders > defensive
    } else {
        rows.iter().any(|o| !station(text(&o["kind"])))
    };
    if lines {
        return Some("holds a front or offensive line".into());
    }
    if army["plan_executing"].as_bool() == Some(true) {
        return Some("executes its battle plan".into());
    }
    wanted.get(name).cloned()
}

/// The lane's judgement of one army row (no reads, no input).
fn army_case(
    memory: &Memory,
    army: &Value,
    wanted: &BTreeMap<String, String>,
    fuel: Option<&str>,
    at_war: bool,
    now: GameHour,
) -> ArmyCase {
    let name = text(&army["army"]);
    let in_use = army_in_use(army, wanted, at_war);
    match army["exercising"].as_bool() {
        Some(true) => {
            return match in_use {
                Some(why) => ArmyCase::Stop(why),
                None => ArmyCase::Running,
            }
        }
        Some(false) => {}
        None => return ArmyCase::Leave("exercise state unreadable".into()),
    }
    if army["division_count"].as_u64() == Some(0) {
        return ArmyCase::Leave("no divisions".into());
    }
    if let Some(why) = in_use {
        return ArmyCase::Leave(format!("in use: {why}"));
    }
    if let Some(at_max) = army["experience"]["at_training_max"].as_bool() {
        if at_max {
            return ArmyCase::Leave(
                "every division at the training maximum (hoi4_armies experience)".into(),
            );
        }
    } else if let Some((held, at)) = memory.ex_at_max.get(name) {
        let recheck = if at_war {
            EXERCISE_MAX_RECHECK_WAR
        } else {
            EXERCISE_MAX_RECHECK_PEACE
        };
        let new = roster(army).iter().filter(|d| !held.contains(d)).count();
        if new == 0 && now < *at + recheck * DAY {
            return ArmyCase::Leave(format!(
                "at the training maximum (the game stopped it); asked again after {recheck} days or a new division"
            ));
        }
    }
    if let Some(short) = fuel {
        if burns_fuel(army) {
            return ArmyCase::Leave(format!("burns fuel: {short}"));
        }
    }
    ArmyCase::Start
}

/// The order of the game's experience levels (localisation UNIT_LEVEL_0..4; a mod's further levels `level_N`).
fn level_rank(name: &str) -> Option<usize> {
    ["green", "trained", "regular", "seasoned", "veteran"]
        .iter()
        .position(|l| *l == name)
        .or_else(|| name.strip_prefix("level_")?.parse().ok())
}

/// What an exercise of one army would buy and cost now, per division (pure): `gain` divisions below the training
/// maximum that stand where supply has headroom (they rise toward the maximum), `short` divisions that stand where
/// supply has none (hoi4_supply province_headroom <= 0, or supplied under 99% where the headroom is not read: they
/// pay the exercise's extra attrition, NMilitary TRAINING_ATTRITION, on top of a supply shortage), `idle` divisions
/// with supply at the maximum already (they pay the attrition for nothing), `unread` divisions of `gain` whose
/// training level the lane's read lacks (UNKNOWN, named in the row), and the lowest equipment fill.
#[derive(Clone, Debug, Default, PartialEq)]
struct Drill {
    gain: usize,
    short: usize,
    idle: usize,
    unread: usize,
    total: usize,
    fill: Option<f64>,
}

impl Drill {
    fn json(&self) -> Value {
        json!({"gain": self.gain, "short": self.short, "idle": self.idle, "unread": self.unread,
            "divisions": self.total, "fill_min": self.fill})
    }
}

/// The [`Drill`] of `army` (its hoi4_armies row) from the supply read and the army read's per-division
/// experience (`division_experience`, keyed by division id; the army's `experience.training_max_level` is the
/// level exercises stop at). Pure.
fn drill(supply: &Value, army: &Value, experience: &Value) -> Drill {
    let name = text(&army["army"]);
    let max = level_rank(text(&army["experience"]["training_max_level"]));
    let mut d = Drill::default();
    let mut fill = f64::INFINITY;
    for row in list(supply, "divisions")
        .iter()
        .filter(|r| text(&r["army"]) == name)
    {
        d.total += 1;
        if let Some(f) = row["equipment_fill_min"].as_f64() {
            fill = fill.min(f);
        }
        let supplied = match row["province_headroom"].as_f64() {
            Some(h) => h > 0.0,
            None => row["supply_ratio"].as_f64().is_some_and(|r| r >= 0.99),
        };
        let below = match (max, row["id"].as_str()) {
            (Some(max), Some(id)) => level_rank(text(&experience[id]["level"])).map(|l| l < max),
            _ => None,
        };
        // a division whose own level is unread: the army's summary decides (every division at the maximum, or not)
        let below = below.or_else(|| {
            army["experience"]["at_training_max"]
                .as_bool()
                .map(|at| !at)
        });
        match (supplied, below) {
            (false, _) => d.short += 1,
            (true, Some(true)) => d.gain += 1,
            (true, Some(false)) => d.idle += 1,
            // UNKNOWN in the lane's read: counted as a gain and named in the row; the exercise tool reads the
            // army's experience itself at the order and names an army at the maximum instead of posting it
            (true, None) => {
                d.gain += 1;
                d.unread += 1;
            }
        }
    }
    d.fill = fill.is_finite().then_some(fill);
    d
}

/// Why an exercise of the army is not worth it now (None: it is), from its [`Drill`]: no division of it in the
/// supply read; no division that would rise toward the maximum where supply allows; fewer such divisions than
/// divisions that would pay the exercise's attrition on top of a supply shortage (every exercising division pays
/// TRAINING_ATTRITION; the order buys levels only for the first); or the lowest equipment fill under the plan's
/// floor (manage.exercise_fill, default 0.9: the attrition wears equipment).
fn drill_blocks(d: &Drill, fill_floor: f64) -> Option<String> {
    if d.total == 0 {
        return Some("its divisions are not in the supply read".into());
    }
    if d.gain == 0 {
        return Some(format!(
            "no division below the training maximum stands where supply has headroom ({} of {} where it has none)",
            d.short, d.total
        ));
    }
    if d.gain < d.short {
        return Some(format!(
            "{} of {} divisions stand where supply has no headroom against {} that would gain a level",
            d.short, d.total, d.gain
        ));
    }
    if let Some(fill) = d.fill.filter(|f| *f < fill_floor) {
        return Some(format!(
            "equipment fill {fill:.2} under {fill_floor:.2} (exercises wear equipment)"
        ));
    }
    None
}

/// The game hour of the next dated declaration of the plan that lies ahead (the latest date of each declare
/// entry's `when`; None: none ahead).
fn next_declaration(plan: &Value, now: GameHour) -> Option<GameHour> {
    let mut best: Option<GameHour> = None;
    for d in list(plan, "diplomacy")
        .iter()
        .filter(|d| text(&d["action"]) == "declare")
    {
        let mut at = Vec::new();
        declaration_dates(&d["when"], &mut at);
        if let Some(h) = at.into_iter().max().filter(|h| *h > now) {
            best = Some(best.map_or(h, |b| b.min(h)));
        }
    }
    best
}

/// Why a start is not worth it before the next war's lead (None: it is): the lead begins EXERCISE_WAR_GAP_DAYS
/// before the next dated declaration; when the army's first division needs more days of exercise to gain a
/// level (hoi4_armies experience.days_to_next_level, from the defines' UNIT_EXPERIENCE_PER_TRAINING_DAY) than are
/// left, the exercise costs equipment and fuel for no level. Pure.
fn war_lead_blocks(army: &Value, lead_days: Option<GameHour>) -> Option<String> {
    let left = lead_days?;
    let need = army["experience"]["days_to_next_level"].as_i64()?;
    (need > left).then(|| {
        format!(
            "the war's lead begins in {left} days and the first level needs {need} days of exercise"
        )
    })
}

/// One daily row per army of the exercise lane (decision_record.jsonl, `exercise_day`): exercising, started,
/// stopped, or why not, with the inputs it was judged on.
fn exercise_day_rows(
    state: &mut State,
    now: GameHour,
    days: &BTreeMap<String, (String, String, Value)>,
) {
    let mut rows = Vec::new();
    for (army, (status, why, inputs)) in days {
        if state.skipped(now, "exday", army) {
            continue;
        }
        state.skip(now, "exday", army, DAY);
        rows.push(
            json!({"v": 1, "hour": now, "by": "lane:exercise", "kind": "exercise_day",
            "army": army, "status": status, "why": why, "inputs": inputs}),
        );
    }
    if !rows.is_empty() {
        crate::owners::append_records(state.issues.run_dir(), &rows);
    }
}

/// The armies operations will use soon: every army an operation names (formations, holds) while
/// one of its enemies is at war with us and not capitulated, or our dated declaration on it is
/// EXERCISE_WAR_GAP_DAYS or less ahead (or due). Without operations in the plan, `all` says
/// whether every army is wanted (a declaration near, as before operations existed).
fn operation_armies(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    now: GameHour,
) -> (BTreeMap<String, String>, Option<String>) {
    let mut hot: BTreeMap<String, Option<String>> = BTreeMap::new();
    let mut is_hot = |state: &mut State, enemy: &str| -> Option<String> {
        if let Some(h) = hot.get(enemy) {
            return h.clone();
        }
        let truth = |state: &mut State, p: String| when_holds(state, tools, &json!(p), now);
        let h = if truth(state, format!("capitulated:{enemy}")) == Truth::True {
            None
        } else if truth(state, format!("at_war_with:{enemy}")) == Truth::True {
            Some(format!("at war with {enemy}"))
        } else if declaration_near_for(plan, Some(enemy), now) {
            Some(format!("the declaration on {enemy} is near"))
        } else {
            None
        };
        hot.insert(enemy.to_string(), h.clone());
        h
    };
    let ops = list(plan, "operations");
    if ops.is_empty() {
        let targets: Vec<String> = list(plan, "diplomacy")
            .iter()
            .filter(|d| text(&d["action"]) == "declare")
            .map(|d| text(&d["target"]).to_string())
            .collect();
        for t in targets {
            if t.is_empty() {
                if declaration_near(plan, now) {
                    return (BTreeMap::new(), Some("a declaration is near".into()));
                }
                continue;
            }
            if let Some(why) = is_hot(state, &t) {
                if !why.starts_with("at war") {
                    return (BTreeMap::new(), Some(why));
                }
            }
        }
        return (BTreeMap::new(), None);
    }
    let mut wanted = BTreeMap::new();
    for op in ops {
        let Some(why) = strings(op, "enemies").iter().find_map(|e| is_hot(state, e)) else {
            continue;
        };
        let id = text(&op["id"]);
        let mut names: Vec<String> = list(op, "formations")
            .iter()
            .map(|f| text(&f["army"]).to_string())
            .collect();
        for h in list(op, "holds") {
            names.extend(
                list(h, "armies")
                    .iter()
                    .map(|a| text(&a["army"]).to_string()),
            );
        }
        for n in names.iter().filter(|n| !n.is_empty()) {
            wanted
                .entry(resolve(state, n))
                .or_insert_with(|| format!("operation {id}: {why}"));
        }
    }
    (wanted, None)
}

/// One pass of the exercise lane over the armies of `lane`: stop the exercising armies now in
/// use, start the free ones below the maximum where supply and equipment allow, one order each.
fn exercise_lane(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
    lane: &Lane<'_>,
) -> Result<Option<String>> {
    let key = lane.key;
    let read = match tools.call("hoi4_armies", &json!({"threat": false})) {
        Ok(r) => r,
        Err(e) => {
            note(state, key, format!("hoi4_armies unreadable: {e}"));
            return Ok(None);
        }
    };
    let pick = |named: &[String]| -> Vec<Value> {
        list(&read, "armies")
            .iter()
            .filter(|a| {
                let n = text(&a["army"]);
                !n.is_empty() && (named.is_empty() || named.iter().any(|x| x == n))
            })
            .cloned()
            .collect()
    };
    let mut armies = pick(lane.named);
    let mut bound = String::new();
    if armies.is_empty() && !lane.named.is_empty() {
        // the plan names armies the game does not field (another install's names, armies not
        // formed yet): the entry binds to every own army and the lane's own judgement (in use,
        // supply, fuel, the maximum) decides which are free, never a step marked running that
        // orders nothing
        armies = pick(&[]);
        bound = format!(
            "none of the {} armies the plan names is fielded: every own army judged; ",
            lane.named.len()
        );
    }
    if armies.is_empty() {
        note(state, key, "no own army to exercise yet");
        exercise_row(
            state,
            now,
            "hold",
            None,
            format!("{}: {bound}no own army to exercise yet", lane.label),
        );
        return Ok(None);
    }
    let (wanted, all) = operation_armies(state, tools, plan, now);
    let mut wanted = match all {
        Some(why) => armies
            .iter()
            .map(|a| (text(&a["army"]).to_string(), why.clone()))
            .collect(),
        None => wanted,
    };
    // A volunteer force's armies are its own step's alone from the plan's start to the recall
    // (plan_volunteers::own): the lane neither starts nor keeps an exercise on them.
    for (army, owner) in &state.op_owned {
        if owner.starts_with("volunteers:") {
            wanted
                .entry(army.clone())
                .or_insert_with(|| format!("volunteer force {owner}"));
        }
    }
    // The game's word on the armies this lane started: one that reads not exercising, holds no
    // division it did not hold at the order and was not taken into use, was stopped at the
    // maximum.
    for a in &armies {
        let name = text(&a["army"]);
        if a["exercising"].as_bool() != Some(false) {
            continue;
        }
        let Some((held, _)) = state.seams.ex_started.remove(name) else {
            continue;
        };
        let now_held = roster(a);
        if army_in_use(a, &wanted, lane.at_war).is_none()
            && now_held.iter().all(|d| held.contains(d))
        {
            state
                .seams
                .ex_at_max
                .insert(name.to_string(), (now_held, now));
        }
    }
    let mut stop = Vec::new();
    let mut start = Vec::new();
    let mut running = 0;
    let mut left: BTreeMap<String, Vec<String>> = BTreeMap::new();
    // the days left before the next war's lead (the lead starts EXERCISE_WAR_GAP_DAYS before the next dated
    // declaration; None: no dated declaration ahead)
    let lead_days =
        next_declaration(plan, now).map(|h| ((h - now) / DAY - EXERCISE_WAR_GAP_DAYS).max(0));
    // the daily row per army: status, why, the inputs it was judged on
    let mut days: BTreeMap<String, (String, String, Value)> = BTreeMap::new();
    let inputs = |a: &Value| -> Value {
        let x = &a["experience"];
        json!({"division_count": a["division_count"], "states": a["states"],
            "at_training_max": if x["at_training_max"].is_null() { json!("UNKNOWN") } else { x["at_training_max"].clone() },
            "levels": x["levels"], "days_to_next_level": x["days_to_next_level"],
            "days_to_training_max": x["days_to_training_max"], "war_lead_days": lead_days,
            "in_use": army_in_use(a, &wanted, lane.at_war), "fuel_short": lane.fuel, "at_war": lane.at_war})
    };
    for a in &armies {
        let name = text(&a["army"]).to_string();
        if state.skipped(now, "exa", &name) {
            days.insert(
                name.clone(),
                ("not".into(), "waits after a failed order".into(), inputs(a)),
            );
            left.entry("waits after a failed order".into())
                .or_default()
                .push(name);
            continue;
        }
        match army_case(
            &state.seams,
            a,
            &wanted,
            lane.fuel.as_deref(),
            lane.at_war,
            now,
        ) {
            ArmyCase::Running => {
                days.insert(name, ("exercising".into(), String::new(), inputs(a)));
                running += 1
            }
            ArmyCase::Stop(why) => {
                days.insert(name.clone(), ("stop".into(), why.clone(), inputs(a)));
                stop.push((name, why))
            }
            ArmyCase::Start => {
                days.insert(name.clone(), ("start".into(), String::new(), inputs(a)));
                start.push(name)
            }
            ArmyCase::Leave(why) => {
                days.insert(name.clone(), ("not".into(), why.clone(), inputs(a)));
                left.entry(why).or_default().push(name)
            }
        }
    }
    let summary = |left: &BTreeMap<String, Vec<String>>| -> String {
        left.iter()
            .map(|(why, names)| format!("{} {why}", names.len()))
            .collect::<Vec<_>>()
            .join("; ")
    };
    if !built(EXERCISE_TOOL) {
        let args = json!({"armies": start, "on": true, "stop_at_max": true});
        let line = unbuilt(EXERCISE_TOOL, &args, "training.exercises");
        note(state, key, line);
        return Ok(None);
    }
    if !stop.is_empty() {
        for n in &start {
            if let Some(d) = days.get_mut(n) {
                *d = (
                    "not".into(),
                    "waits: the lane's stop order goes first this day".into(),
                    d.2.clone(),
                );
            }
        }
        let names: Vec<String> = stop.iter().map(|(n, _)| n.clone()).collect();
        let why = stop[0].1.clone();
        let (ok, answer) = state.act(
            tools,
            lease,
            EXERCISE_TOOL,
            json!({"armies": names, "on": false}),
            "ex",
        )?;
        for n in &names {
            state.seams.ex_started.remove(n);
            if !ok {
                state.skip(now, "exa", n, 2 * DAY);
            }
        }
        if !ok {
            for n in &names {
                if let Some(d) = days.get_mut(n) {
                    d.0 = "refused".into();
                    d.1 = format!("{}; the stop was refused: {answer}", d.1);
                }
            }
        }
        exercise_day_rows(state, now, &days);
        let line = format!(
            "stop {} armies now in use ({}: {why}): {ok} {answer}",
            names.len(),
            names[0]
        );
        exercise_row(
            state,
            now,
            if ok { "choose" } else { "refused" },
            Some(&names),
            format!("{}: {line}", lane.label),
        );
        note(state, key, line.clone());
        return Ok(Some(format!("{}: {line}", lane.label)));
    }
    if !start.is_empty() {
        let floor = plan["manage"]["exercise_fill"].as_f64().unwrap_or(0.9);
        let row = |n: &str| {
            armies
                .iter()
                .find(|a| text(&a["army"]) == n)
                .cloned()
                .unwrap_or(Value::Null)
        };
        match super::plan_manage::supply(state, tools, now) {
            Some(sup) => start.retain(|n| {
                let army = row(n);
                let d = drill(&sup, &army, &read["division_experience"]);
                let why = drill_blocks(&d, floor).or_else(|| war_lead_blocks(&army, lead_days));
                if let Some(day) = days.get_mut(n) {
                    day.2["drill"] = d.json();
                    if let Some(why) = &why {
                        day.0 = "not".into();
                        day.1 = why.clone();
                    }
                }
                match why {
                    Some(why) => {
                        left.entry(why).or_default().push(n.clone());
                        false
                    }
                    None => true,
                }
            }),
            None => {
                // UNKNOWN supply counts against the start
                for n in &start {
                    if let Some(day) = days.get_mut(n) {
                        day.0 = "not".into();
                        day.1 = "supply unreadable (UNKNOWN)".into();
                    }
                }
                left.entry("supply unreadable (UNKNOWN)".into())
                    .or_default()
                    .append(&mut start);
            }
        }
    }
    if start.is_empty() {
        exercise_day_rows(state, now, &days);
        let mut line = format!("{running} armies exercise");
        if !left.is_empty() {
            line.push_str(&format!("; left: {}", summary(&left)));
        }
        exercise_row(
            state,
            now,
            "hold",
            None,
            format!("{}: {bound}{line}", lane.label),
        );
        note(state, key, line);
        return Ok(None);
    }
    start.truncate(EXERCISE_ORDER_MAX);
    let (ok, answer) = state.act(
        tools,
        lease,
        EXERCISE_TOOL,
        json!({"armies": start, "on": true, "stop_at_max": true}),
        "ex",
    )?;
    for n in &start {
        let held = armies
            .iter()
            .find(|a| text(&a["army"]) == n)
            .map(roster)
            .unwrap_or_default();
        if ok {
            state.seams.ex_started.insert(n.clone(), (held, now));
        } else if answer.contains("exercise_unavailable") || answer.contains("at_training_max") {
            // the game's own button is disabled, or the tool read every division at the maximum: no division of
            // the army can train
            state.seams.ex_at_max.insert(n.clone(), (held, now));
        } else {
            // re-decided the next day with every input read again (another army, a moved one, a cause gone)
            state.skip(now, "exa", n, DAY);
        }
        if !ok {
            if let Some(d) = days.get_mut(n) {
                d.0 = "refused".into();
                d.1 = answer.chars().take(300).collect();
            }
        }
    }
    exercise_day_rows(state, now, &days);
    let mut line = format!(
        "start {} armies ({} already exercise): {ok} {answer}",
        start.len(),
        running
    );
    if !left.is_empty() {
        line.push_str(&format!("; left: {}", summary(&left)));
    }
    exercise_row(
        state,
        now,
        if ok { "choose" } else { "refused" },
        Some(&start),
        format!("{}: {bound}{line}", lane.label),
    );
    note(state, key, line.clone());
    Ok(Some(format!("{}: {line}", lane.label)))
}

/// The exercise lane's decision row of one pass (decision_record.jsonl, `lane:exercise`): the
/// armies ordered (start or stop) or why none, so a later audit counts exercise decisions a day.
fn exercise_row(state: &State, now: GameHour, kind: &str, armies: Option<&[String]>, why: String) {
    let row = json!({"v": 1, "hour": now, "by": "lane:exercise", "kind": kind,
        "chose": {"id": "exercise", "order": EXERCISE_TOOL, "objects": armies.unwrap_or(&[])}, "why": why});
    crate::owners::append_records(state.issues.run_dir(), &[row]);
}

/// The fuel line for army exercises: manage.exercise_fuel (a share of the fuel capacity), else
/// the air training floor (manage.air_training_fuel), the plan's own fuel line for training;
/// `exercise_fuel_resume` (default: the floor) is where held armies start again. None: the plan
/// sets no fuel line, so no army is held for fuel.
fn exercise_fuel(plan: &Value) -> Option<(f64, f64)> {
    let share = |v: &Value| v.as_f64().map(|f| if f > 1.0 { f / 100.0 } else { f });
    let m = &plan["manage"];
    let floor = share(&m["exercise_fuel"]).or_else(|| share(&m["air_training_fuel"]))?;
    let resume = share(&m["exercise_fuel_resume"])
        .unwrap_or(floor)
        .max(floor);
    Some((floor, resume))
}

/// The fuel stock under the exercise line: the ratio read and the line it is under.
#[derive(Clone, Copy, Debug, PartialEq)]
struct FuelShort {
    ratio: f64,
    line: f64,
    resume: bool,
}

impl FuelShort {
    fn label(&self) -> String {
        format!(
            "fuel {:.2} of capacity below the {} {:.2} (manage.{})",
            self.ratio,
            if self.resume {
                "resume level"
            } else {
                "exercise floor"
            },
            self.line,
            if self.resume {
                "exercise_fuel_resume"
            } else {
                "exercise_fuel / air_training_fuel"
            }
        )
    }
}

/// Whether the fuel stock (hoi4_resources fuel.ratio) is under the exercise line: the resume
/// level for armies that would start, the floor for armies already exercising. None when the
/// plan sets no line, the stock is above it, or the read fails (nothing is held on a failed read:
/// the next pass reads again).
fn exercise_fuel_short(tools: &dyn Tools, plan: &Value, starting: bool) -> Option<FuelShort> {
    let (floor, resume) = exercise_fuel(plan)?;
    let ratio = tools
        .call("hoi4_resources", &json!({}))
        .ok()
        .and_then(|r| r["fuel"]["ratio"].as_f64())?;
    let line = if starting { resume } else { floor };
    (ratio < line).then_some(FuelShort {
        ratio,
        line,
        resume: starting && resume > floor,
    })
}

/// An exercise entry with `fuel_free_only`: only armies that burn no fuel exercise under it.
fn fuel_free_only(entry: &Value) -> bool {
    entry["fuel_free_only"].as_bool() == Some(true)
}

/// Why fuel-burning armies do not exercise under this entry now: the entry takes only armies that
/// burn none (`fuel_free_only`), or the stock is under the plan's line (see
/// [`exercise_fuel_short`]). None: every army may exercise.
fn fuel_reason(tools: &dyn Tools, plan: &Value, entry: &Value, starting: bool) -> Option<String> {
    if fuel_free_only(entry) {
        return Some("the entry exercises only armies that burn no fuel (fuel_free_only)".into());
    }
    exercise_fuel_short(tools, plan, starting).map(|s| s.label())
}

/// Whether an army's divisions burn fuel (hoi4_armies fuel_use_base > 0, computed from the held
/// equipment's fuel_consumption). An unreadable figure counts as burning: under the floor only
/// armies known to burn none exercise.
fn burns_fuel(army: &Value) -> bool {
    army["fuel_use_base"].as_f64().is_none_or(|f| f > 0.0)
}

/// While an exercise entry runs: armies whose divisions burn fuel stop exercising when the stock
/// falls under the floor (one order; they start again with the 14-day restart once the stock is
/// back at the resume level). Armies that burn no fuel keep exercising. Checked at most every 7
/// days.
fn exercise_fuel_hold(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
    id: &str,
    entry: &Value,
) -> Result<Option<String>> {
    if (exercise_fuel(plan).is_none() && !fuel_free_only(entry)) || state.skipped(now, "exfuel", id)
    {
        return Ok(None);
    }
    state.skip(now, "exfuel", id, 7 * DAY);
    let Some(short) = fuel_reason(tools, plan, entry, false) else {
        return Ok(None);
    };
    let key = format!("xp_budget.army:{id}");
    let Ok(read) = tools.call("hoi4_armies", &json!({"threat": false})) else {
        note(state, &key, "fuel hold: hoi4_armies unreadable");
        return Ok(None);
    };
    let named: Vec<String> = strings(entry, "armies")
        .iter()
        .map(|a| resolve(state, a))
        .filter(|a| !a.is_empty())
        .collect();
    let burning: Vec<String> = list(&read, "armies")
        .iter()
        .filter(|a| a["exercising"].as_bool() == Some(true) && burns_fuel(a))
        .map(|a| text(&a["army"]).to_string())
        .filter(|a| !a.is_empty() && (named.is_empty() || named.contains(a)))
        .collect();
    if burning.is_empty() {
        note(
            state,
            &key,
            format!("exercising; no exercising army burns fuel ({short})"),
        );
        return Ok(None);
    }
    let args = json!({"armies": burning, "on": false});
    let (ok, why) = state.act(tools, lease, EXERCISE_TOOL, args, "ex")?;
    if !ok {
        state.skip(now, "exfuel", id, 2 * DAY);
    }
    note(
        state,
        &key,
        format!(
            "fuel hold: {} fuel-burning armies stop exercising ({short}): {ok} {why}",
            burning.len()
        ),
    );
    Ok(Some(format!(
        "exercise {id}: fuel hold {} armies: {ok} {why}",
        burning.len()
    )))
}

/// Days before a dated declaration (`diplomacy[]` action declare, `when` with "date >= ...") in
/// which the armies an operation against that enemy names do not exercise, so they start the war
/// at full organisation (e1h1: the standing order restarted five armies twelve days
/// before the declaration on the Poland bed; day 7 61:1,832 against 2,483:15,184 with no
/// exercise).
const EXERCISE_WAR_GAP_DAYS: GameHour = 21;
/// Whether our dated declaration on `target` (None: any target) is EXERCISE_WAR_GAP_DAYS or
/// less ahead, or due.
/// The dates (`date >= Y.M.D`) a declaration's `when` names, as game hours.
fn declaration_dates(v: &Value, out: &mut Vec<GameHour>) {
    match v {
        Value::String(s) => {
            if let Some(rest) = s.trim().strip_prefix("date") {
                let rest = rest.trim_start().trim_start_matches(">=").trim();
                if let Some(h) = crate::plan_predicate::date_hour(rest) {
                    out.push(h);
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| declaration_dates(x, out)),
        Value::Object(o) => o.values().for_each(|x| declaration_dates(x, out)),
        _ => {}
    }
}
fn declaration_near_for(plan: &Value, target: Option<&str>, now: GameHour) -> bool {
    list(plan, "diplomacy")
        .iter()
        .filter(|d| text(&d["action"]) == "declare")
        .filter(|d| target.is_none_or(|t| text(&d["target"]) == t))
        .any(|d| {
            let mut at = Vec::new();
            declaration_dates(&d["when"], &mut at);
            at.into_iter()
                .max()
                .is_some_and(|h| now + EXERCISE_WAR_GAP_DAYS * DAY >= h)
        })
}
fn declaration_near(plan: &Value, now: GameHour) -> bool {
    declaration_near_for(plan, None, now)
}
/// The default exercise rule (a plan with no xp_budget.army "exercise" entry, manage.off
/// "exercises" switches it off): the exercise lane over every own army, in peace and at war (see
/// [`exercise_step`]); under the plan's fuel line armies that burn fuel neither keep nor start an
/// exercise (pr3b: no exercise in two years, doctrines waited 412 days on
/// experience).
fn exercise_default_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let planned = list(&plan["xp_budget"], "army")
        .iter()
        .any(|e| text(&e["purpose"]) == "exercise");
    if planned
        || strings(&plan["manage"], "off")
            .iter()
            .any(|r| r == "exercises")
        || state.skipped(now, "exd", "x")
    {
        return Ok(None);
    }
    let Some(at_war) = tools
        .call("hoi4_wars", &json!({}))
        .ok()
        .and_then(|r| r["wars"]["at_war"].as_bool())
    else {
        state.skip(now, "exd", "x", DAY);
        return Ok(None);
    };
    state.skip(now, "exd", "x", EXERCISE_LANE_DAYS * DAY);
    if let Some(short) = exercise_fuel_short(tools, plan, false) {
        let burning: Vec<String> = tools
            .call("hoi4_armies", &json!({"threat": false}))
            .map(|r| {
                list(&r, "armies")
                    .iter()
                    .filter(|a| a["exercising"].as_bool() == Some(true) && burns_fuel(a))
                    .map(|a| text(&a["army"]).to_string())
                    .filter(|a| !a.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        if !burning.is_empty() {
            let (ok, why) = state.act(
                tools,
                lease,
                EXERCISE_TOOL,
                json!({"armies": burning, "on": false}),
                "xd",
            )?;
            for a in &burning {
                state.seams.ex_started.remove(a);
            }
            note(
                state,
                "exercises",
                format!(
                    "fuel hold: {} fuel-burning armies stop exercising ({}): {ok} {why}",
                    burning.len(),
                    short.label()
                ),
            );
            return Ok(Some(format!(
                "exercises fuel hold {} armies: {ok} {why}",
                burning.len()
            )));
        }
    }
    let fuel = exercise_fuel_short(tools, plan, true).map(|s| s.label());
    let lane = Lane {
        key: "exercises",
        label: "exercises".into(),
        named: &[],
        fuel,
        at_war,
    };
    exercise_lane(state, tools, plan, lease, now, &lane)
}

fn when_holds(state: &mut State, tools: &dyn Tools, when: &Value, now: GameHour) -> Truth {
    match when {
        Value::Null => Truth::True,
        Value::String(s) if s.trim().is_empty() => Truth::True,
        _ => super::judge(state, tools, when, now),
    }
}

/// `until` of an item: missing never holds.
fn until_holds(state: &mut State, tools: &dyn Tools, until: &Value, now: GameHour) -> bool {
    match until {
        Value::Null => false,
        Value::String(s) if s.trim().is_empty() => false,
        _ => super::judge(state, tools, until, now) == Truth::True,
    }
}

fn resolve(state: &State, hint: &str) -> String {
    state
        .layout
        .get(hint)
        .filter(|a| !a.is_empty())
        .cloned()
        .unwrap_or_else(|| hint.to_string())
}

/// Why the front ahead of `army`'s fallback line is breaking, or None while it holds: the enemy
/// controls land in a state the army stands in (hoi4_wars occupied_own_states), or the army's
/// supply has fallen under war.supply_hold (35% by default) or its organisation under a quarter of its best
/// (hoi4_supply). Reads only.
fn front_breaking(
    memory: &mut Memory,
    tools: &dyn Tools,
    plan: &Value,
    army: &str,
) -> Option<String> {
    let roster = tools.call("hoi4_armies", &json!({"threat": false})).ok()?;
    let standing: Vec<i64> = list(&roster, "armies")
        .iter()
        .find(|a| text(&a["army"]) == army)
        .and_then(|a| a["states"].as_object())
        .map(|m| m.keys().filter_map(|k| k.parse().ok()).collect())
        .unwrap_or_default();
    if let Ok(wars) = tools.call("hoi4_wars", &json!({})) {
        for row in list(&wars, "occupied_own_states") {
            let id = row["state_id"].as_i64().or(row.as_i64());
            if let Some(id) = id.filter(|id| standing.contains(id)) {
                return Some(format!(
                    "the enemy holds land in state {id}, where it stands"
                ));
            }
        }
    }
    // a percent, or a fraction as plan_war reads it (0.35 is 35%)
    let hold =
        plan["war"]["supply_hold"]
            .as_f64()
            .map_or(35.0, |f| if f <= 1.0 { f * 100.0 } else { f });
    let supply = tools.call("hoi4_supply", &json!({"summary": true})).ok()?;
    let row = list(&supply, "armies")
        .iter()
        .find(|a| text(&a["army"]) == army)
        .cloned()?;
    if let Some(p) = row["supply_percent_mean"].as_f64().filter(|p| *p < hold) {
        return Some(format!("supply {p:.0}% under {hold:.0}%"));
    }
    if let Some(o) = row["organisation_mean"].as_f64() {
        let peak = memory.org_peak.entry(army.to_string()).or_insert(o);
        *peak = peak.max(o);
        if *peak > 0.0 && o < 0.25 * *peak {
            return Some(format!(
                "organisation {o:.1} under a quarter of its best {:.1}",
                *peak
            ));
        }
    }
    None
}

/// The order kind of a defense_lines entry and its tool, None for an unknown kind.
fn order_tool(kind: &str) -> Option<&'static str> {
    match kind {
        "fallback" => Some(FALLBACK_TOOL),
        "area_defense" => Some(AREA_DEFENSE_TOOL),
        _ => None,
    }
}

fn defense_lines_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let entries = list(plan, "defense_lines");
    if entries.is_empty() || state.skipped(now, "sdl", "x") {
        return Ok(None);
    }
    let keyed: Vec<(String, &Value)> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| (item_id(e).unwrap_or_else(|| format!("#{i}")), e))
        .collect();
    let open = |state: &State, id: &str| !state.done.contains_key(&format!("dl:{id}:off"));
    if !keyed.iter().any(|(id, _)| open(state, id)) {
        return Ok(None);
    }
    let mut roster: Option<Value> = None;
    let mut acted = None;
    for (id, entry) in keyed {
        if !open(state, &id) || state.skipped(now, "dl", &id) {
            continue;
        }
        let key = format!("defense_lines:{id}");
        let kind = text(&entry["kind"]).to_string();
        let Some(tool) = order_tool(&kind) else {
            note(
                state,
                &key,
                format!("kind '{kind}' is not fallback or area_defense: never ordered"),
            );
            continue;
        };
        let army = resolve(state, text(&entry["army"]));
        let states: Vec<i64> = list(entry, "states")
            .iter()
            .filter_map(Value::as_i64)
            .collect();
        let on = format!("dl:{id}:on");
        if state.done.contains_key(&on) {
            if !until_holds(state, tools, &entry["until"], now) {
                // A fallback line is manned when the front ahead of it breaks or goes unfed: the
                // army's plan is executed once and it falls back to the line.
                let back = format!("dl:{id}:back");
                if kind == "fallback"
                    && entry["fall_back"] != json!(false)
                    && !state.done.contains_key(&back)
                {
                    if let Some(why) = front_breaking(&mut state.seams, tools, plan, &army) {
                        let (ok, res) = state.act(
                            tools,
                            lease,
                            "hoi4_army_plan",
                            json!({"army": army, "execute": true}),
                            "dl",
                        )?;
                        if ok {
                            state.done.insert(back, now);
                        } else {
                            state.skip(now, "dl", &id, DAY);
                        }
                        note(
                            state,
                            &key,
                            format!("{army} falls back to the line ({why}): {ok} {res}"),
                        );
                        acted = Some(format!(
                            "defense line {id}: {army} falls back ({why}): {ok} {res}"
                        ));
                        break;
                    }
                }
                note(state, &key, format!("{kind} for {army} stands"));
                continue;
            }
            let args = json!({"army": army, "order": kind});
            if !built(DELETE_ORDER_TOOL) {
                note(state, &key, format!(
                    "until holds: would delete the {kind} order of {army} ({DELETE_ORDER_TOOL} {args}), \
                     but {DELETE_ORDER_TOOL} is not built yet (gap register orders.defensive_lines): \
                     nothing sent"
                ));
                state.skip(now, "dl", &id, 7 * DAY);
                continue;
            }
            let (ok, why) = state.act(tools, lease, DELETE_ORDER_TOOL, args, "dl")?;
            if ok {
                state.done.insert(format!("dl:{id}:off"), now);
            } else {
                state.skip(now, "dl", &id, 2 * DAY);
            }
            note(state, &key, format!("{kind} of {army} deleted: {ok} {why}"));
            acted = Some(format!(
                "defense line {id}: delete {kind} of {army}: {ok} {why}"
            ));
            break;
        }
        if until_holds(state, tools, &entry["until"], now) {
            // over before it began: nothing to order, nothing to delete
            state.done.insert(format!("dl:{id}:off"), now);
            note(state, &key, "until held before the order was sent: dropped");
            continue;
        }
        let when = when_holds(state, tools, &entry["when"], now);
        if when != Truth::True {
            note(state, &key, format!("waits, when {}", when.label()));
            continue;
        }
        if army.is_empty() || states.is_empty() {
            note(state, &key, "needs an army and at least one state");
            continue;
        }
        if roster.is_none() {
            match tools.call("hoi4_armies", &json!({"threat": false})) {
                Ok(r) => roster = Some(r),
                Err(e) => {
                    state.skip(now, "sdl", "x", DAY);
                    note(state, &key, format!("hoi4_armies unreadable: {e}"));
                    return Ok(None);
                }
            }
        }
        let exists = roster
            .as_ref()
            .is_some_and(|r| list(r, "armies").iter().any(|a| text(&a["army"]) == army));
        if !exists {
            note(state, &key, format!("waiting for the army {army}"));
            continue;
        }
        let mut args = json!({"army": army, "states": states});
        if kind == "area_defense" {
            // only the toggles the order's window has (an unknown one would be refused)
            let settings: Vec<String> = strings(entry, "settings")
                .into_iter()
                .filter(|s| AREA_SETTINGS.contains(&s.as_str()))
                .collect();
            if !settings.is_empty() && !super::arg_built(AREA_DEFENSE_TOOL, "settings") {
                note(
                    state,
                    &format!("{key}:settings"),
                    format!(
                        "settings {settings:?} held back: the order's toggles are not built yet \
                         (the game's defaults apply)"
                    ),
                );
            } else if !settings.is_empty() {
                args["settings"] = json!(settings);
            }
        }
        if !built(tool) {
            note(
                state,
                &key,
                format!(
                    "would order {kind} for {army} ({tool} {args}), but {tool} is not built yet \
                     (gap register orders.defensive_lines): nothing sent"
                ),
            );
            state.skip(now, "dl", &id, 7 * DAY);
            continue;
        }
        let (ok, why) = state.act(tools, lease, tool, args, "dl")?;
        if ok {
            state.done.insert(on, now);
        } else {
            state.skip(now, "dl", &id, 2 * DAY);
        }
        note(state, &key, format!("{kind} for {army}: {ok} {why}"));
        acted = Some(format!("defense line {id}: {kind} for {army}: {ok} {why}"));
        break;
    }
    if acted.is_none() {
        state.skip(now, "sdl", "x", DAY);
    }
    Ok(acted)
}

#[cfg(test)]
mod tests {
    /// The state at game hour `now` (a direct step call stands for a tick at `now`).
    fn clocked(state: &mut super::State, now: super::GameHour) -> &mut super::State {
        state.clock = now;
        state
    }
    use super::*;
    use crate::error::Error;
    use std::cell::RefCell;
    use std::collections::HashMap;

    const START: GameHour = 1_000_000;

    struct Fake {
        calls: RefCell<Vec<(String, Value)>>,
        replies: HashMap<&'static str, Value>,
        /// tool -> (refusal code, message) for its orders
        refusing: HashMap<&'static str, (&'static str, &'static str)>,
    }
    impl Tools for Fake {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            self.calls
                .borrow_mut()
                .push((name.to_string(), args.clone()));
            if args.get("request_id").is_some() {
                if let Some((code, message)) = self.refusing.get(name) {
                    return Err(Error::new(code, *message));
                }
                return Ok(json!({"receipt": {"status": "Verified"}}));
            }
            // a peace fixture without a supply read: every division of the armies read stands where supply has
            // headroom, fully equipped (the exercise lane counts an unread supply against a start)
            if name == "hoi4_supply"
                && !self.replies.contains_key(name)
                && self
                    .replies
                    .get("hoi4_wars")
                    .is_some_and(|w| w["wars"]["at_war"] == json!(false))
            {
                let divisions: Vec<Value> = list(&self.replies["hoi4_armies"], "armies")
                    .iter()
                    .flat_map(|a| {
                        let mut ids = roster(a);
                        if ids.is_empty() {
                            let n = a["division_count"].as_u64().unwrap_or(0);
                            ids = (0..n).map(|i| format!("{}#{i}", text(&a["army"]))).collect();
                        }
                        ids.into_iter().map(move |id| {
                            json!({"id": id, "army": a["army"], "province_headroom": 1.0, "equipment_fill_min": 1.0})
                        })
                    })
                    .collect();
                return Ok(json!({ "divisions": divisions }));
            }
            self.replies
                .get(name)
                .cloned()
                .ok_or_else(|| Error::new("capability_unavailable", "no fixture"))
        }
    }
    fn game() -> Fake {
        Fake {
            calls: RefCell::new(Vec::new()),
            replies: [
                ("hoi4_overview", json!({"player": "POL"})),
                ("hoi4_armies", json!({"armies": [{"army": "Armia Poznan"}]})),
                (
                    "hoi4_wars",
                    json!({"wars": {"at_war": true, "enemies": ["GER"]}}),
                ),
            ]
            .into_iter()
            .collect(),
            refusing: HashMap::new(),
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

    #[test]
    fn the_order_tools_are_not_built_yet_and_the_settings_match_the_window() {
        // The day the live build lists a tool in RECEIPT_TOOLS this test changes with it.
        assert!(built(FALLBACK_TOOL) && built(AREA_DEFENSE_TOOL));
        assert!(
            !built(DELETE_ORDER_TOOL),
            "delete is built: update the gap register row"
        );
        assert!(!super::super::arg_built(AREA_DEFENSE_TOOL, "settings"));
        assert!(built("hoi4_army_front"));
        assert_eq!(AREA_SETTINGS.len(), 8);
    }

    #[test]
    fn the_defensive_orders_are_sent_once_and_area_settings_wait_for_their_toggles() {
        let f = game();
        let plan = json!({"defense_lines": [
            {"id": "vistula", "army": "Armia Poznan", "kind": "fallback", "states": [10, 11]},
            {"id": "coast", "army": "Armia Poznan", "kind": "area_defense", "states": [85],
             "settings": ["ports", "victory_points", "moats"]}]});
        let mut state = State::default();
        let out = step(clocked(&mut state, START), &f, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(out.contains("fallback for Armia Poznan: true"), "{out}");
        assert!(state.done.contains_key("dl:vistula:on"));
        let out = step(
            clocked(&mut state, START + DAY),
            &f,
            &plan,
            "l",
            START + DAY,
        )
        .unwrap()
        .unwrap();
        assert!(out.contains("area_defense for Armia Poznan: true"), "{out}");
        let sent = actions(&f);
        assert_eq!(sent[0].0, "hoi4_army_fallback");
        assert_eq!(sent[0].1["states"], json!([10, 11]));
        assert_eq!(sent[1].0, "hoi4_army_area_defense");
        assert!(
            sent[1].1.get("settings").is_none(),
            "settings are held back"
        );
        assert!(state.seams.notes["defense_lines:coast:settings"].contains("held back"));
        assert!(digest(&state).is_some());
    }

    #[test]
    fn organisation_is_judged_against_the_armys_best_and_a_fractional_supply_hold_is_a_percent() {
        let mut f = game();
        f.replies.insert(
            "hoi4_armies",
            json!({"armies": [{"army": "Armia Poznan", "states": {"10": 4}}]}),
        );
        // militia: 20 organisation at full strength is not a broken front
        f.replies.insert(
            "hoi4_supply",
            json!({"armies": [{"army": "Armia Poznan", "supply_percent_mean": 60.0,
                "organisation_mean": 20.0}]}),
        );
        let plan = json!({"war": {"supply_hold": 0.5}, "defense_lines": [
            {"id": "v", "army": "Armia Poznan", "kind": "fallback", "states": [11]}]});
        let mut state = State::default();
        step(clocked(&mut state, START), &f, &plan, "l", START).unwrap();
        step(
            clocked(&mut state, START + DAY),
            &f,
            &plan,
            "l",
            START + DAY,
        )
        .unwrap();
        assert_eq!(actions(&f).len(), 1, "only the line itself");
        // worn to 4 of its best 20: it falls back
        f.replies.insert(
            "hoi4_supply",
            json!({"armies": [{"army": "Armia Poznan", "supply_percent_mean": 60.0,
                "organisation_mean": 4.0}]}),
        );
        let out = step(
            clocked(&mut state, START + 2 * DAY),
            &f,
            &plan,
            "l",
            START + 2 * DAY,
        )
        .unwrap()
        .unwrap();
        assert!(out.contains("under a quarter of its best 20.0"), "{out}");
        // supply_hold 0.5 reads as 50%: 40% supply falls back
        let mut state = State::default();
        f.replies.insert(
            "hoi4_supply",
            json!({"armies": [{"army": "Armia Poznan", "supply_percent_mean": 40.0,
                "organisation_mean": 20.0}]}),
        );
        step(clocked(&mut state, START), &f, &plan, "l", START).unwrap();
        let out = step(
            clocked(&mut state, START + DAY),
            &f,
            &plan,
            "l",
            START + DAY,
        )
        .unwrap()
        .unwrap();
        assert!(out.contains("supply 40% under 50%"), "{out}");
    }

    #[test]
    fn an_army_falls_back_to_its_line_once_when_its_front_goes_unfed() {
        let mut f = game();
        f.replies.insert(
            "hoi4_armies",
            json!({"armies": [{"army": "Armia Poznan", "states": {"10": 4}}]}),
        );
        f.replies.insert(
            "hoi4_supply",
            json!({"armies": [{"army": "Armia Poznan", "supply_percent_mean": 20.0,
                "organisation_mean": 60.0}]}),
        );
        let plan = json!({"defense_lines": [
            {"id": "vistula", "army": "Armia Poznan", "kind": "fallback", "states": [11]}]});
        let mut state = State::default();
        step(clocked(&mut state, START), &f, &plan, "l", START).unwrap();
        let out = step(
            clocked(&mut state, START + DAY),
            &f,
            &plan,
            "l",
            START + DAY,
        )
        .unwrap()
        .unwrap();
        assert!(
            out.contains("falls back (supply 20% under 35%): true"),
            "{out}"
        );
        let sent = actions(&f);
        assert_eq!(sent[1].0, "hoi4_army_plan");
        assert_eq!(sent[1].1["execute"], true);
        // once only
        step(
            clocked(&mut state, START + 2 * DAY),
            &f,
            &plan,
            "l",
            START + 2 * DAY,
        )
        .unwrap();
        assert_eq!(actions(&f).len(), 2);
        // fall_back:false keeps the army on its front
        let mut state = State::default();
        let f2 = {
            let mut g = game();
            g.replies = f.replies.clone();
            g
        };
        let plan = json!({"defense_lines": [
            {"id": "v", "army": "Armia Poznan", "kind": "fallback", "states": [11], "fall_back": false}]});
        step(&mut state, &f2, &plan, "l", START).unwrap();
        step(&mut state, &f2, &plan, "l", START + DAY).unwrap();
        assert_eq!(actions(&f2).len(), 1);
    }

    #[test]
    fn a_defense_line_waits_for_when_the_army_and_rejects_an_unknown_kind() {
        let f = game();
        let plan = json!({"defense_lines": [
            {"id": "a", "army": "Armia Poznan", "kind": "fallback", "states": [10],
             "when": "at_war_with:SOV"},
            {"id": "b", "army": "Armia Krakow", "kind": "fallback", "states": [10]},
            {"id": "c", "army": "Armia Poznan", "kind": "trench", "states": [10]},
            {"id": "d", "army": "Armia Poznan", "kind": "fallback", "states": [10],
             "until": "at_war_with:GER"}]});
        let mut state = State::default();
        assert_eq!(
            step(clocked(&mut state, START), &f, &plan, "l", START).unwrap(),
            None
        );
        assert_eq!(state.seams.notes["defense_lines:a"], "waits, when false");
        assert_eq!(
            state.seams.notes["defense_lines:b"],
            "waiting for the army Armia Krakow"
        );
        assert!(state.seams.notes["defense_lines:c"].contains("not fallback or area_defense"));
        assert!(state.done.contains_key("dl:d:off"));
        assert!(actions(&f).is_empty());
    }

    #[test]
    fn the_exercise_tool_is_built_and_the_garrison_tool_not_yet() {
        assert!(built(EXERCISE_TOOL));
        assert!(
            !built(GARRISON_TOOL),
            "{GARRISON_TOOL} is built: update the gap register row"
        );
    }

    #[test]
    fn the_garrison_template_waits_for_an_occupied_state_then_names_what_it_would_set() {
        let mut f = game();
        f.replies.insert(
            "hoi4_occupation",
            json!({"states": [{"state_id": 5, "role": "own_state_held_by_other"}]}),
        );
        f.replies.insert(
            "hoi4_division_templates",
            json!({"templates": [{"template": "Garrison Cavalry", "queued_lines": 0}]}),
        );
        let plan = json!({"garrison_template": {"template": "gar"},
            "templates": [{"id": "gar", "name": "Garrison Cavalry"}]});
        let mut state = State::default();
        assert_eq!(
            step(clocked(&mut state, START), &f, &plan, "l", START).unwrap(),
            None
        );
        assert!(state.seams.notes["garrison_template"].contains("waits for an occupied state"));
        f.replies.insert(
            "hoi4_occupation",
            json!({"states": [{"state_id": 5, "role": "occupied_by_player"}]}),
        );
        let mut state = State::default();
        assert_eq!(
            step(clocked(&mut state, START), &f, &plan, "l", START).unwrap(),
            None
        );
        let line = &state.seams.notes["garrison_template"];
        assert!(
            line.contains("hoi4_occupation_garrison {\"template\":\"Garrison Cavalry\"}")
                && line.contains("occupation.garrison_template"),
            "{line}"
        );
        assert!(actions(&f).is_empty());
        assert!(!state.done.contains_key("gt:Garrison Cavalry"));
    }

    #[test]
    fn idle_armies_exercise_by_default_in_peace_and_at_war_while_the_equipment_holds() {
        let mut f = game();
        f.replies
            .insert("hoi4_wars", json!({"wars": {"at_war": false}}));
        f.replies.insert(
            "hoi4_armies",
            json!({"armies": [
                {"army": "Armee Nord", "exercising": false, "division_count": 2,
                 "divisions": ["1", "2"]},
                {"army": "Armee Sued", "exercising": true, "division_count": 1,
                 "divisions": ["3"]},
                {"army": "Leer", "exercising": false, "division_count": 0}]}),
        );
        let sup = |fill: f64| {
            json!({"divisions": [
                {"army": "Armee Nord", "equipment_fill_min": fill, "province_headroom": 2.0},
                {"army": "Armee Nord", "equipment_fill_min": 0.95, "province_headroom": 1.0},
                {"army": "Armee Sued", "equipment_fill_min": 1.0, "province_headroom": 1.0}]})
        };
        f.replies.insert("hoi4_supply", sup(0.6));
        let plan = json!({});
        let mut state = State::default();
        // Armee Nord's fill 0.6 < 0.9: it waits, no input
        assert_eq!(
            step(clocked(&mut state, START), &f, &plan, "l", START).unwrap(),
            None
        );
        assert!(
            state.seams.notes["exercises"].contains("equipment fill 0.60 under 0.90"),
            "{:?}",
            state.seams.notes
        );
        f.replies.insert("hoi4_supply", sup(1.0));
        let t = START + 8 * DAY;
        let out = step(clocked(&mut state, t), &f, &plan, "l", t)
            .unwrap()
            .unwrap();
        assert!(out.contains("exercises: start 1 armies"), "{out}");
        let sent = actions(&f);
        assert_eq!(sent[0].1["armies"], json!(["Armee Nord"]));
        assert_eq!(sent[0].1["stop_at_max"], json!(true));
        // a war: an army that holds no line keeps exercising ("even at war
        // time you should train units ... the ones not being used")
        f.replies
            .insert("hoi4_wars", json!({"wars": {"at_war": true}}));
        f.replies.insert(
            "hoi4_armies",
            json!({"armies": [
                {"army": "Armee Nord", "exercising": true, "division_count": 2,
                 "divisions": ["1", "2"]},
                {"army": "Armee Sued", "exercising": true, "division_count": 1,
                 "divisions": ["3"]}]}),
        );
        let t = START + 30 * DAY;
        assert_eq!(
            step(clocked(&mut state, t), &f, &plan, "l", t).unwrap(),
            None
        );
        assert_eq!(actions(&f).len(), 1);
        assert!(state.seams.notes["exercises"].starts_with("2 armies exercise"));
        // switched off by the plan
        let off = json!({"manage": {"off": ["exercises"]}});
        let mut state = State::default();
        f.replies
            .insert("hoi4_wars", json!({"wars": {"at_war": false}}));
        assert_eq!(
            step(clocked(&mut state, START), &f, &off, "l", START).unwrap(),
            None
        );
    }

    #[test]
    fn no_exercise_runs_in_the_three_weeks_before_a_dated_declaration() {
        let plan = json!({"diplomacy": [
            {"action": "justify", "target": "CZE", "when": "date >= 1938.1.1"},
            {"action": "declare", "target": "POL",
             "when": {"all": ["date >= 1939.9.1", "focus_completed:GER_danzig_or_war"]}}]});
        let at = |d: &str| crate::plan_predicate::date_hour(d).unwrap();
        assert!(!declaration_near(&plan, at("1939.8.10")));
        assert!(declaration_near(&plan, at("1939.8.12")));
        assert!(declaration_near(&plan, at("1939.8.20")));
        assert!(!declaration_near(
            &json!({"diplomacy": [{"action": "declare", "when": "focus_completed:x"}]}),
            at("1939.8.20")
        ));
    }
    #[test]
    fn a_running_exercise_pauses_when_its_when_stops_holding_and_starts_again_later() {
        let mut f = game();
        f.replies.insert(
            "hoi4_wars",
            json!({"wars": {"at_war": false, "enemies": []}}),
        );
        let plan = json!({"xp_budget": {"army": [
            {"id": "x", "cost": 0, "purpose": "exercise"}]}});
        let mut state = State::default();
        state.done.insert("ex:x:on".into(), START);
        // the plan changed during play: the entry now waits on a date far ahead
        let gated = json!({"xp_budget": {"army": [
            {"id": "x", "cost": 0, "purpose": "exercise", "when": "date >= 1950.1.1"}]}});
        f.replies.insert(
            "hoi4_armies",
            json!({"armies": [
                {"army": "Panzergruppe Ost", "division_count": 6, "exercising": true},
                {"army": "Armee Nord", "division_count": 9, "exercising": false}]}),
        );
        let out = step(
            clocked(&mut state, START + DAY),
            &f,
            &gated,
            "l",
            START + DAY,
        )
        .unwrap()
        .unwrap();
        assert!(out.contains("exercise x: pause 1 armies: true"), "{out}");
        let sent = actions(&f);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].1["armies"], json!(["Panzergruppe Ost"]));
        assert_eq!(sent[0].1["on"], json!(false));
        assert!(!state.done.contains_key("ex:x:on"));
        assert!(!state.done.contains_key("ex:x:off"));
        // while it waits nothing more is sent
        step(
            clocked(&mut state, START + 2 * DAY),
            &f,
            &gated,
            "l",
            START + 2 * DAY,
        )
        .unwrap();
        assert_eq!(actions(&f).len(), 1);
        // the old plan again (no when): the entry starts again
        let out = step(
            clocked(&mut state, START + 3 * DAY),
            &f,
            &plan,
            "l",
            START + 3 * DAY,
        )
        .unwrap()
        .unwrap();
        assert!(out.contains("exercise x: start 1 armies"), "{out}");
        assert!(state.done.contains_key("ex:x:on"));
    }

    #[test]
    fn under_the_fuel_floor_fuel_burning_armies_stop_and_do_not_restart_infantry_keeps_on() {
        let mut f = game();
        f.replies.insert(
            "hoi4_wars",
            json!({"wars": {"at_war": false, "enemies": []}}),
        );
        f.replies
            .insert("hoi4_resources", json!({"fuel": {"ratio": 0.30}}));
        // evaluators 147's measure: a Panzer division 151 a day, infantry 0
        f.replies.insert(
            "hoi4_armies",
            json!({"armies": [
                {"army": "Panzergruppe Ost", "division_count": 6, "exercising": true,
                 "fuel_use_base": 906.0},
                {"army": "Armee Nord", "division_count": 9, "exercising": true,
                 "fuel_use_base": 0.0},
                {"army": "Armee Mitte", "division_count": 9, "exercising": false,
                 "fuel_use_base": 0.0},
                {"army": "Panzergruppe Nord", "division_count": 4, "exercising": false,
                 "fuel_use_base": 604.0},
                {"army": "Unread", "division_count": 4, "exercising": false}]}),
        );
        let plan = json!({"manage": {"air_training_fuel": 0.546},
            "xp_budget": {"army": [{"id": "x", "cost": 0, "purpose": "exercise"}]}});
        let mut state = State::default();
        state.done.insert("ex:x:on".into(), START);
        let out = step(
            clocked(&mut state, START + DAY),
            &f,
            &plan,
            "l",
            START + DAY,
        )
        .unwrap()
        .unwrap();
        assert!(
            out.contains("exercise x: fuel hold 1 armies: true"),
            "{out}"
        );
        let sent = actions(&f);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].1["armies"], json!(["Panzergruppe Ost"]));
        assert_eq!(sent[0].1["on"], json!(false));
        assert!(
            state.done.contains_key("ex:x:on"),
            "the entry keeps running"
        );
        // the lane leaves out the burners and the unreadable army
        let out = step(
            clocked(&mut state, START + 2 * DAY),
            &f,
            &plan,
            "l",
            START + 2 * DAY,
        )
        .unwrap()
        .unwrap();
        assert!(out.contains("start 1 armies"), "{out}");
        let sent = actions(&f);
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1].1["armies"], json!(["Armee Mitte"]));
        // above the floor the idle burners start; Armee Mitte, started on day 2 and read not
        // exercising with the same divisions, was stopped by the game at the maximum
        f.replies
            .insert("hoi4_resources", json!({"fuel": {"ratio": 0.90}}));
        let out = step(
            clocked(&mut state, START + 17 * DAY),
            &f,
            &plan,
            "l",
            START + 17 * DAY,
        )
        .unwrap()
        .unwrap();
        assert!(out.contains("start 2 armies"), "{out}");
        assert_eq!(
            actions(&f)[2].1["armies"],
            json!(["Panzergruppe Nord", "Unread"])
        );
    }

    #[test]
    fn a_new_exercise_under_the_fuel_floor_starts_only_the_armies_that_burn_no_fuel() {
        let mut f = game();
        f.replies.insert(
            "hoi4_wars",
            json!({"wars": {"at_war": false, "enemies": []}}),
        );
        f.replies
            .insert("hoi4_resources", json!({"fuel": {"ratio": 0.40}}));
        f.replies.insert(
            "hoi4_armies",
            json!({"armies": [
                {"army": "Panzergruppe Ost", "division_count": 6, "exercising": false,
                 "fuel_use_base": 906.0},
                {"army": "Armee Nord", "division_count": 9, "exercising": false,
                 "fuel_use_base": 0.0}]}),
        );
        let plan = json!({"manage": {"exercise_fuel": 0.5},
            "xp_budget": {"army": [{"id": "x", "cost": 0, "purpose": "exercise"}]}});
        let mut state = State::default();
        let out = step(clocked(&mut state, START), &f, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(out.contains("exercise x: start"), "{out}");
        assert_eq!(actions(&f)[0].1["armies"], json!(["Armee Nord"]));
        // a plan with no fuel line holds nobody
        let mut f2 = game();
        f2.replies.insert(
            "hoi4_wars",
            json!({"wars": {"at_war": false, "enemies": []}}),
        );
        f2.replies
            .insert("hoi4_resources", json!({"fuel": {"ratio": 0.10}}));
        f2.replies
            .insert("hoi4_armies", f.replies["hoi4_armies"].clone());
        let bare = json!({"xp_budget": {"army": [{"id": "x", "cost": 0, "purpose": "exercise"}]}});
        let mut state = State::default();
        step(clocked(&mut state, START), &f2, &bare, "l", START)
            .unwrap()
            .unwrap();
        assert_eq!(
            actions(&f2)[0].1["armies"],
            json!(["Panzergruppe Ost", "Armee Nord"])
        );
    }

    #[test]
    fn a_fuel_free_only_exercise_takes_every_army_that_burns_no_fuel_whatever_the_stock() {
        // plan 148's ask (bu141b: a game-made 'Army 1' of infantry never exercised because the
        // plan could name only its own formations)
        let mut f = game();
        f.replies.insert(
            "hoi4_wars",
            json!({"wars": {"at_war": false, "enemies": []}}),
        );
        f.replies
            .insert("hoi4_resources", json!({"fuel": {"ratio": 0.95}}));
        f.replies.insert(
            "hoi4_armies",
            json!({"armies": [
                {"army": "Panzergruppe Ost", "division_count": 6, "exercising": false,
                 "fuel_use_base": 906.0},
                {"army": "Army 1", "division_count": 10, "exercising": false,
                 "fuel_use_base": 0.0},
                {"army": "Armee Nord", "division_count": 9, "exercising": false,
                 "fuel_use_base": 0.0}]}),
        );
        let plan = json!({"xp_budget": {"army": [
            {"id": "x", "cost": 0, "purpose": "exercise", "fuel_free_only": true}]}});
        let mut state = State::default();
        let out = step(clocked(&mut state, START), &f, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(out.contains("exercise x: start"), "{out}");
        assert_eq!(actions(&f)[0].1["armies"], json!(["Army 1", "Armee Nord"]));
        // Army 1 takes a Panzer division while it exercises: the hold stops it, with no fuel
        // line in the plan and a full stock
        f.replies.insert(
            "hoi4_armies",
            json!({"armies": [
                {"army": "Panzergruppe Ost", "division_count": 6, "exercising": false,
                 "fuel_use_base": 906.0},
                {"army": "Army 1", "division_count": 11, "exercising": true,
                 "fuel_use_base": 151.0},
                {"army": "Armee Nord", "division_count": 9, "exercising": true,
                 "fuel_use_base": 0.0}]}),
        );
        let out = step(
            clocked(&mut state, START + DAY),
            &f,
            &plan,
            "l",
            START + DAY,
        )
        .unwrap()
        .unwrap();
        assert!(
            out.contains("exercise x: fuel hold 1 armies: true"),
            "{out}"
        );
        let sent = actions(&f);
        assert_eq!(sent[1].1["armies"], json!(["Army 1"]));
        assert_eq!(sent[1].1["on"], json!(false));
    }

    #[test]
    fn exercises_start_at_peace_for_the_named_armies_only() {
        let mut f = game();
        f.replies.insert(
            "hoi4_wars",
            json!({"wars": {"at_war": false, "enemies": []}}),
        );
        let plan = json!({"xp_budget": {"army": [
            {"id": "drill", "cost": 0, "purpose": "exercise", "armies": ["west_guard", "Ghost"]},
            {"id": "later", "cost": 0, "purpose": "exercise", "when": "at_war_with:SOV"},
            {"id": "t", "cost": 50, "purpose": "template", "ref": "template:inf"}]}});
        f.replies.insert(
            "hoi4_armies",
            json!({"armies": [
                {"army": "Armia Poznan", "division_count": 6, "exercising": false},
                {"army": "Armia Krakow", "division_count": 6, "exercising": false}]}),
        );
        let mut state = State::default();
        state
            .layout
            .insert("west_guard".into(), "Armia Poznan".into());
        let out = step(clocked(&mut state, START), &f, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(out.contains("exercise drill: start 1 armies"), "{out}");
        assert!(state.done.contains_key("ex:drill:on"));
        let sent = actions(&f);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "hoi4_army_exercise");
        assert_eq!(sent[0].1["armies"], json!(["Armia Poznan"]));
        assert_eq!(sent[0].1["on"], json!(true));
        assert_eq!(sent[0].1["stop_at_max"], json!(true));
        // the next day: the running entry is left alone, the other still waits
        step(
            clocked(&mut state, START + DAY),
            &f,
            &plan,
            "l",
            START + DAY,
        )
        .unwrap();
        assert!(state.seams.notes["xp_budget.army:later"].starts_with("waits, when"));
        assert!(!state.seams.notes.contains_key("xp_budget.army:t"));
        assert_eq!(actions(&f).len(), 1);
    }

    /// The measured fault: the plan's exercise entry named armies of another install (none
    /// fielded) and was marked running with no order all campaign. The entry binds to the own
    /// armies the lane judges free and orders them.
    #[test]
    fn an_exercise_entry_whose_named_armies_are_not_fielded_exercises_the_free_own_armies() {
        let mut f = game();
        f.replies.insert(
            "hoi4_wars",
            json!({"wars": {"at_war": false, "enemies": []}}),
        );
        let plan = json!({"xp_budget": {"army": [
            {"id": "drill", "cost": 0, "purpose": "exercise", "armies": ["Ghost One", "Ghost Two"]}]}});
        f.replies.insert(
            "hoi4_armies",
            json!({"armies": [
                {"army": "Armia Poznan", "division_count": 6, "exercising": false},
                {"army": "Armia Krakow", "division_count": 6, "exercising": false}]}),
        );
        let mut state = State::default();
        let out = step(clocked(&mut state, START), &f, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(out.contains("exercise drill: start 2 armies"), "{out}");
        let sent = actions(&f);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].1["armies"], json!(["Armia Poznan", "Armia Krakow"]));
    }

    /// pr7b (ex217.jsonl, decisions.jsonl, mcp.stderr [lanes]): Armee Süd exercised with
    /// stop_at_max from 1938.09.06, the game stopped it on 1939.01.19 (no division came), and it
    /// was due again 90 days later; no seams pass ran from 1939.03 to 09, so it never was asked.
    /// The tick offers the exercise lane itself: it waits out the 90 days, then asks once.
    #[test]
    fn pr7b_a_capped_army_is_asked_again_after_its_recheck_from_the_tick() {
        let mut f = game();
        f.replies.insert(
            "hoi4_wars",
            json!({"wars": {"at_war": false, "enemies": []}}),
        );
        let army = |exercising: bool| {
            json!({"armies": [{"army": "Armee Süd", "exercising": exercising,
                "division_count": 2, "divisions": ["s1", "s2"],
                "plan": [{"kind": "area_defense"}, {"kind": "area_defense"}]}]})
        };
        f.replies.insert("hoi4_armies", army(false));
        let plan = json!({"xp_budget": {"army": [
            {"id": "x", "cost": 0, "purpose": "exercise", "armies": ["Armee Süd"]}]}});
        let mut state = State::default();
        // a widened station (two area defences) is no use: it starts
        let out = exercise_tick(clocked(&mut state, START), &f, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(out.contains("start 1 armies"), "{out}");
        // the game stops it at the maximum; for 90 days nothing more
        let mut t = START;
        for _ in 0..12 {
            t += 7 * DAY;
            exercise_tick(clocked(&mut state, t), &f, &plan, "l", t).unwrap();
        }
        assert_eq!(actions(&f).len(), 1);
        // after the recheck (90 days from the stop) the tick asks once
        let mut asked = None;
        for _ in 0..4 {
            t += 7 * DAY;
            if let Some(line) = exercise_tick(clocked(&mut state, t), &f, &plan, "l", t).unwrap() {
                asked = Some(line);
                break;
            }
        }
        assert!(asked.is_some_and(|l| l.contains("start 1 armies")));
        assert_eq!(actions(&f).len(), 2);
    }

    /// bu193fa / bu193fb: the standing order restarted every army that read not
    /// exercising every 14 days (1938.12.01 and 12.15 NotApplied, 12.31 Verified; 20 orders in
    /// two legs, all 'posted' by the module), and the armies read not exercising again 19-91 s
    /// later, the verified ones included: the game had stopped them at the maximum. An army the
    /// game stopped is not ordered again until it takes a division it did not hold.
    #[test]
    fn an_army_the_game_stopped_at_the_maximum_is_not_ordered_again_until_a_new_division_joins() {
        let mut f = game();
        f.replies.insert(
            "hoi4_wars",
            json!({"wars": {"at_war": false, "enemies": []}}),
        );
        let army = |exercising: bool, divisions: &[&str]| {
            json!({"armies": [{"army": "Armee Mitte", "exercising": exercising,
                "division_count": divisions.len(), "divisions": divisions}]})
        };
        f.replies
            .insert("hoi4_armies", army(false, &["11", "12", "13"]));
        let plan = json!({"xp_budget": {"army": [
            {"id": "x", "cost": 0, "purpose": "exercise", "armies": ["Armee Mitte"]}]}});
        let mut state = State::default();
        let out = step(clocked(&mut state, START), &f, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(out.contains("start 1 armies"), "{out}");
        // the game ends the exercise at the maximum: the card reads not exercising, no
        // division came or went
        let mut t = START;
        for _ in 0..12 {
            t += 3 * DAY;
            step(clocked(&mut state, t), &f, &plan, "l", t).unwrap();
        }
        assert_eq!(actions(&f).len(), 1, "{:?}", actions(&f));
        assert!(
            state.seams.notes["xp_budget.army:x"].contains("at the training maximum"),
            "{:?}",
            state.seams.notes
        );
        // a division it lost changes nothing (the others are still at the maximum)
        f.replies.insert("hoi4_armies", army(false, &["11", "12"]));
        t += 8 * DAY;
        step(clocked(&mut state, t), &f, &plan, "l", t).unwrap();
        assert_eq!(actions(&f).len(), 1);
        // a new division (below the maximum) joins: one order
        f.replies
            .insert("hoi4_armies", army(false, &["11", "12", "14"]));
        t += 8 * DAY;
        let out = step(clocked(&mut state, t), &f, &plan, "l", t)
            .unwrap()
            .unwrap();
        assert!(out.contains("start 1 armies"), "{out}");
        assert_eq!(actions(&f).len(), 2);
        // the game refuses an army whose divisions are all at the maximum: not asked again
        let mut g = game();
        g.replies.insert(
            "hoi4_wars",
            json!({"wars": {"at_war": false, "enemies": []}}),
        );
        g.replies.insert("hoi4_armies", army(false, &["21"]));
        g.refusing.insert(
            EXERCISE_TOOL,
            ("exercise_unavailable", "no division of the army can train"),
        );
        let mut state = State::default();
        let mut t = START;
        for _ in 0..10 {
            step(clocked(&mut state, t), &g, &plan, "l", t).unwrap();
            t += 4 * DAY;
        }
        assert_eq!(actions(&g).len(), 1, "{:?}", actions(&g));
    }

    #[test]
    fn at_war_idle_armies_exercise_where_supply_allows_and_armies_in_use_stop() {
        let mut f = game();
        f.replies.insert(
            "hoi4_wars",
            json!({"wars": {"at_war": true, "enemies": ["POL"]}}),
        );
        f.replies.insert(
            "hoi4_armies",
            json!({"armies": [
                {"army": "Front", "exercising": true, "division_count": 2, "divisions": ["1", "2"],
                 "battle_plan_orders": 2, "defensive_orders": 0},
                {"army": "Reserve", "exercising": false, "division_count": 1, "divisions": ["3"],
                 "battle_plan_orders": 0, "defensive_orders": 0},
                {"army": "Hungry", "exercising": false, "division_count": 1, "divisions": ["4"],
                 "battle_plan_orders": 0, "defensive_orders": 0},
                {"army": "Garrison", "exercising": false, "division_count": 1, "divisions": ["5"],
                 "battle_plan_orders": 1, "defensive_orders": 1}]}),
        );
        // bu193fd 1938.12.29: 13 divisions in province 3545 at headroom -4.3
        f.replies.insert(
            "hoi4_supply",
            json!({"divisions": [
                {"army": "Reserve", "province_headroom": 3.2, "equipment_fill_min": 1.0},
                {"army": "Hungry", "province_headroom": -4.3, "equipment_fill_min": 1.0},
                {"army": "Garrison", "province_headroom": 0.8, "equipment_fill_min": 0.97}]}),
        );
        let plan = json!({"xp_budget": {"army": [{"id": "x", "cost": 0, "purpose": "exercise"}]}});
        let mut state = State::default();
        // first the army now on a front line stops
        let out = step(clocked(&mut state, START), &f, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(out.contains("stop 1 armies now in use (Front"), "{out}");
        let sent = actions(&f);
        assert_eq!(sent[0].1["armies"], json!(["Front"]));
        assert_eq!(sent[0].1["on"], json!(false));
        // then the idle armies standing where supply has headroom start; the hungry one waits
        let mut armies = f.replies["hoi4_armies"].clone();
        armies["armies"][0]["exercising"] = json!(false);
        f.replies.insert("hoi4_armies", armies);
        let t = START + 8 * DAY;
        let out = step(clocked(&mut state, t), &f, &plan, "l", t)
            .unwrap()
            .unwrap();
        assert!(out.contains("start 2 armies"), "{out}");
        assert_eq!(actions(&f)[1].1["armies"], json!(["Reserve", "Garrison"]));
        assert!(
            state.seams.notes["xp_budget.army:x"].contains(
                "no division below the training maximum stands where supply has headroom (1 of 1"
            ),
            "{:?}",
            state.seams.notes
        );
        // at war an unreadable supply holds the start
        let mut g = game();
        g.replies
            .insert("hoi4_wars", f.replies["hoi4_wars"].clone());
        g.replies.insert(
            "hoi4_armies",
            json!({"armies": [{"army": "Reserve", "exercising": false, "division_count": 1,
                "divisions": ["3"]}]}),
        );
        let mut state = State::default();
        assert_eq!(
            step(clocked(&mut state, START), &g, &plan, "l", START).unwrap(),
            None
        );
        assert!(actions(&g).is_empty());
    }

    #[test]
    fn the_armies_of_an_operation_stop_before_its_declaration_the_others_keep_on() {
        let at = |d: &str| crate::plan_predicate::date_hour(d).unwrap();
        let mut f = game();
        f.replies.insert(
            "hoi4_wars",
            json!({"wars": {"at_war": false, "enemies": []}}),
        );
        f.replies.insert(
            "hoi4_armies",
            json!({"armies": [
                {"army": "Armee Nord", "exercising": true, "division_count": 1, "divisions": ["1"]},
                {"army": "Armee West", "exercising": true, "division_count": 1, "divisions": ["2"]},
                {"army": "Armee Rhein", "exercising": false, "division_count": 1, "divisions": ["3"]}]}),
        );
        let plan = json!({
            "xp_budget": {"army": [{"id": "x", "cost": 0, "purpose": "exercise"}]},
            "diplomacy": [{"action": "declare", "target": "POL",
                "when": {"all": ["date >= 1939.9.1", "focus_completed:GER_danzig_or_war"]}}],
            "operations": [{"id": "op_poland", "enemies": ["POL"],
                "formations": [{"army": "Armee Nord"}],
                "holds": [{"armies": [{"army": "Armee West"}]}]}]});
        // a month ahead: nobody is wanted, Armee Rhein starts
        let mut state = State::default();
        let t = at("1939.8.1");
        let out = step(clocked(&mut state, t), &f, &plan, "l", t)
            .unwrap()
            .unwrap();
        assert!(out.contains("start 1 armies"), "{out}");
        assert_eq!(actions(&f)[0].1["armies"], json!(["Armee Rhein"]));
        // 21 days before: the operation's armies stop (one order), Armee Rhein keeps on
        let t = at("1939.8.15");
        let out = step(clocked(&mut state, t), &f, &plan, "l", t)
            .unwrap()
            .unwrap();
        assert!(out.contains("stop 2 armies now in use"), "{out}");
        assert!(out.contains("operation op_poland"), "{out}");
        assert_eq!(
            actions(&f)[1].1["armies"],
            json!(["Armee Nord", "Armee West"])
        );
        assert_eq!(actions(&f)[1].1["on"], json!(false));
    }

    #[test]
    fn priority_lines_go_to_the_top_last_first_and_a_new_line_starts_a_new_round() {
        let mut f = game();
        let lines = |extra: bool| {
            let mut l = vec![
                json!({"entry_index": 0, "line_handle": "0xa", "equipment_id": "fighter_equipment_0"}),
                json!({"entry_index": 1, "line_handle": "0xb", "equipment_id": "artillery_equipment_1"}),
                json!({"entry_index": 2, "line_handle": "0xc", "equipment_id": "infantry_equipment_1"}),
            ];
            if extra {
                l.push(json!({"entry_index": 3, "line_handle": "0xd", "equipment_id": "infantry_equipment_2"}));
            }
            json!({"lines": l})
        };
        f.replies.insert("hoi4_production_lines", lines(false));
        let plan = json!({"production_priority": ["infantry_equipment", "artillery_equipment"]});
        let round = priority_round(
            list(&lines(true), "lines"),
            &strings(&plan, "production_priority"),
        );
        let order: Vec<&str> = round.iter().map(|(_, h, _)| h.as_str()).collect();
        assert_eq!(order, ["0xc", "0xd", "0xb"]);
        let mut state = State::default();
        let mut t = START;
        let mut out = Vec::new();
        for _ in 0..4 {
            if let Some(line) = step(clocked(&mut state, t), &f, &plan, "l", t).unwrap() {
                out.push(line);
            }
            t += DAY;
        }
        let sent = actions(&f);
        assert_eq!(sent.len(), 2, "{out:?}");
        assert!(sent
            .iter()
            .all(|(n, a)| n == "hoi4_production_priority" && a["to"] == "top"));
        // the last of the round first, so the first key ends on top
        assert_eq!(sent[0].1["equipment"], "artillery_equipment_1");
        assert_eq!(sent[1].1["equipment"], "infantry_equipment_1");
        assert!(state.seams.notes["production_priority"].contains("on top"));
        // a new rifle line: a new round of three
        f.replies.insert("hoi4_production_lines", lines(true));
        for _ in 0..12 {
            step(clocked(&mut state, t), &f, &plan, "l", t).unwrap();
            t += DAY;
        }
        let sent = actions(&f);
        assert_eq!(sent.len(), 5);
        assert_eq!(sent[4].1["line"], json!(2));
    }

    #[test]
    fn a_round_moves_only_the_lines_out_of_place_and_skips_removed_ones() {
        let line = |i: u64, h: &str, e: &str| json!({"entry_index": i, "line_handle": h, "equipment_id": e});
        let keys = vec![
            "infantry_equipment".to_string(),
            "artillery_equipment".to_string(),
            "support_equipment".to_string(),
        ];
        // already in order on top: no move
        let lines = vec![
            line(0, "0xa", "infantry_equipment_1"),
            line(1, "0xb", "artillery_equipment_1"),
            line(2, "0xc", "support_equipment_1"),
            line(3, "0xd", "ship_hull_light_2"),
        ];
        let round = priority_round(&lines, &keys);
        assert_eq!(moves_needed(&lines, &round), 0);
        // only the rifles fell below: one move
        let lines = vec![
            line(0, "0xb", "artillery_equipment_1"),
            line(1, "0xc", "support_equipment_1"),
            line(2, "0xa", "infantry_equipment_1"),
        ];
        let round = priority_round(&lines, &keys);
        assert_eq!(moves_needed(&lines, &round), 1);
        // the support line first: art and rifles move
        let lines = vec![
            line(0, "0xc", "support_equipment_1"),
            line(1, "0xa", "infantry_equipment_1"),
            line(2, "0xb", "artillery_equipment_1"),
        ];
        let round = priority_round(&lines, &keys);
        assert_eq!(moves_needed(&lines, &round), 2);
        // another line above all of them: all three move
        let lines = vec![
            line(0, "0xd", "ship_hull_light_2"),
            line(1, "0xa", "infantry_equipment_1"),
            line(2, "0xb", "artillery_equipment_1"),
            line(3, "0xc", "support_equipment_1"),
        ];
        let round = priority_round(&lines, &keys);
        assert_eq!(moves_needed(&lines, &round), 3);
        // a removed hull is never ordered
        let mut f = game();
        f.replies.insert(
            "hoi4_production_lines",
            json!({"lines": [
            line(0, "0xa", "infantry_equipment_1"), line(1, "0xh", "ship_hull_heavy_2")]}),
        );
        let plan = json!({"production_priority": ["infantry_equipment", "ship_hull_heavy"],
            "production": [{"equipment": "ship_hull_heavy_2", "remove": true}]});
        let mut state = State::default();
        assert_eq!(
            step(clocked(&mut state, START), &f, &plan, "l", START).unwrap(),
            None
        );
        assert!(actions(&f).is_empty());
    }

    #[test]
    fn a_layout_role_names_the_army() {
        let f = game();
        let plan = json!({"defense_lines": [
            {"id": "v", "army": "west_guard", "kind": "fallback", "states": [10]}]});
        let mut state = State::default();
        state
            .layout
            .insert("west_guard".into(), "Armia Poznan".into());
        step(clocked(&mut state, START), &f, &plan, "l", START).unwrap();
        assert!(state.seams.notes["defense_lines:v"].contains("for Armia Poznan"));
    }

    fn cp_game(cp: f64) -> Fake {
        let mut f = game();
        f.replies.insert(
            "hoi4_country_status",
            json!({"fields": {"command_power": {"value": cp}}}),
        );
        f.replies.insert(
            "hoi4_armies",
            json!({"armies": [
                {"army": "Armee 1", "commander": "Erwin Rommel", "division_count": 10},
                {"army": "Armee 2", "commander": "Gerd von Rundstedt", "division_count": 24},
                {"army": "Armee 3", "commander": "Gerd von Rundstedt", "division_count": 2},
                {"army": "Armee 4", "division_count": 30}]}),
        );
        f
    }

    /// The trait scripts as hoi4_general_trait list:true gives them (1.20.1 common/unit_leader).
    fn trait_catalog(generals: Value) -> Value {
        json!({"assignable_traits": [
            {"key": "logistics_wizard", "name": "Logistics Wizard", "type": "field_marshal",
             "parents": [{"traits": ["organizer"], "needed": 1}]},
            {"key": "offensive_doctrine", "name": "Offensive Doctrine", "type": "field_marshal", "parents": []},
            {"key": "panzer_expert", "name": "Panzer Expert", "type": "corps_commander",
             "parents": [{"traits": ["panzer_leader"], "needed": 1}],
             "mutually_exclusive": ["combined_arms_expert", "cavalry_expert"]},
            {"key": "combined_arms_expert", "name": "Combined Arms Expert", "type": "corps_commander",
             "parents": [{"traits": ["cavalry_leader", "panzer_leader"], "needed": 1}],
             "mutually_exclusive": ["panzer_expert", "cavalry_expert"]},
            {"key": "silent_hunter", "name": "Silent Hunter", "type": "navy",
             "parents": [{"traits": ["seawolf"], "needed": 1}]}],
            "generals": generals})
    }

    #[test]
    fn a_ready_trait_needs_its_parent_and_no_exclusion_and_matches_the_rank() {
        let c = trait_catalog(json!([]));
        let held = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // Guderian (panzer_leader): both armour traits, preferred first
        assert_eq!(
            ready_traits(&c, &held(&["panzer_leader", "trickster"]), false, &[]),
            ["panzer_expert", "combined_arms_expert"]
        );
        assert_eq!(
            ready_traits(
                &c,
                &held(&["panzer_leader"]),
                false,
                &["Combined Arms Expert".into()]
            ),
            ["combined_arms_expert", "panzer_expert"]
        );
        // one held excludes the other
        assert!(
            ready_traits(&c, &held(&["panzer_leader", "panzer_expert"]), false, &[]).is_empty()
        );
        // no parent: nothing (Kluge in peace); a field marshal trait only for a field marshal
        assert!(ready_traits(&c, &held(&["career_officer"]), false, &[]).is_empty());
        assert!(ready_traits(&c, &held(&["organizer"]), false, &[]).is_empty());
        assert_eq!(
            ready_traits(&c, &held(&["organizer"]), true, &[]),
            ["logistics_wizard"]
        );
        // an admiral's trait is never an army leader's
        assert!(ready_traits(&c, &held(&["seawolf"]), true, &[]).is_empty());
    }

    #[test]
    fn the_marshals_the_army_groups_need_are_promoted_once_each_never_one_already_a_field_marshal()
    {
        let plan = json!({"army_group": [
            {"id": "ag_ost", "marshal": ["Fedor von Bock", "Gerd von Rundstedt"]},
            {"id": "ag_west", "marshal": ["Fedor von Bock", "Gerd von Rundstedt"]},
            {"id": "ag_nord", "marshal": "Ghost General"}]});
        let read = json!({"commanders": [
            {"name": "Fedor von Bock", "rank": "field_marshal"},
            {"name": "Gerd von Rundstedt", "rank": null}]});
        assert_eq!(marshals_to_promote(&plan, &read), ["Gerd von Rundstedt"]);
    }

    #[test]
    fn in_peace_a_general_with_a_parent_trait_is_asked_for_it_and_a_locked_tree_is_never_opened() {
        // film179: 1936.09-1937.10 at 100 of 100, every ask an army commander with every entry
        // locked (Kluge, List, Witzleben) while Guderian (panzer_leader) led no army
        let mut f = cp_game(100.0);
        f.replies.insert(
            "hoi4_wars",
            json!({"wars": {"at_war": false, "enemies": []}}),
        );
        f.replies.insert(
            TRAIT_TOOL,
            trait_catalog(json!([
                {"name": "Erwin Rommel", "traits": ["career_officer"]},
                {"name": "Gerd von Rundstedt", "traits": ["brilliant_strategist"]},
                {"name": "Heinz Guderian", "traits": ["panzer_leader", "armor_officer"]},
                {"name": "Kurt Student", "traits": ["commando"]}])),
        );
        f.replies.insert(
            "hoi4_commanders",
            json!({"commanders": [
                {"name": "Gerd von Rundstedt", "rank": null, "skill": 4, "traits": ["brilliant_strategist"]},
                {"name": "Fedor von Bock", "rank": "field_marshal", "skill": 4, "traits": []}]}),
        );
        let plan = json!({"commanders": [{"general": "Heinz Guderian", "traits": []}],
            "army_group": [{"id": "ag", "marshal": ["Fedor von Bock"]},
                           {"id": "ag2", "marshal": ["Gerd von Rundstedt"]}]});
        let mut state = State::default();
        let out = step(clocked(&mut state, START), &f, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(
            out.contains("trait for Heinz Guderian:panzer_expert: true"),
            "{out}"
        );
        let sent = actions(&f);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].1["trait"], json!("panzer_expert"));
        // the army commanders' locked trees are not opened; below the cap (the power moved since
        // the last reading) nothing else is bought
        f.replies.insert(
            "hoi4_country_status",
            json!({"fields": {"command_power": {"value": 99.0}}}),
        );
        let mut now = START + DAY;
        for _ in 0..8 {
            let _ = step(clocked(&mut state, now), &f, &plan, "l", now).unwrap();
            now += DAY;
        }
        assert_eq!(actions(&f).len(), 1, "{:?}", actions(&f));
        assert!(!state.seams.notes["cp_spend"].contains("at the cap"));
        assert!(
            state.seams.notes["cp_spend"]
                .contains("Erwin Rommel: no assignable trait his traits open"),
            "{}",
            state.seams.notes["cp_spend"]
        );
        assert!(
            take_alarms(&mut state).is_empty(),
            "peace: the power is held, no wake"
        );
        // at the cap (two weekly readings the same): the army group's marshal is promoted ahead,
        // once, and Bock (already a field marshal) never
        now += 7 * DAY;
        let out = step(clocked(&mut state, now), &f, &plan, "l", now)
            .unwrap()
            .unwrap();
        assert!(out.contains("promote Gerd von Rundstedt ahead"), "{out}");
        let promotions: Vec<_> = actions(&f)
            .into_iter()
            .filter(|(_, a)| a["promote"] == json!(true))
            .collect();
        assert_eq!(promotions.len(), 1);
        assert_eq!(promotions[0].1["general"], json!("Gerd von Rundstedt"));
        assert!(state.done.contains_key("cpm:Gerd von Rundstedt"));
        // Student (commando) leads nothing: his trait waits for the cap, then nothing ready is
        // left (the catalog's other traits need parents nobody holds)
        assert!(actions(&f)
            .iter()
            .all(|(_, a)| a["general"] != json!("Kurt Student")));
    }

    #[test]
    fn a_trait_refused_by_an_open_event_is_asked_again_once_the_event_is_answered() {
        // stream run: a trait order refused events_open rested a month and was
        // never sent again after the event closed
        let mut f = cp_game(100.0);
        f.replies.insert(
            TRAIT_TOOL,
            trait_catalog(json!([
                {"name": "Heinz Guderian", "traits": ["panzer_leader"]}])),
        );
        f.refusing.insert(
            TRAIT_TOOL,
            ("events_open", "Answer the open event(s) first: germany.14"),
        );
        let plan = json!({"commanders": [{"general": "Heinz Guderian", "traits": []}]});
        let mut state = State::default();
        let _ = step(clocked(&mut state, START), &f, &plan, "l", START).unwrap();
        let asked = |f: &Fake| {
            actions(f)
                .iter()
                .filter(|(n, a)| n == TRAIT_TOOL && a.get("list") != Some(&json!(true)))
                .count()
        };
        assert_eq!(asked(&f), 1);
        // the event is answered: the refusal is gone and the next day's turn asks again
        f.refusing.remove(TRAIT_TOOL);
        let _ = step(
            clocked(&mut state, START + DAY),
            &f,
            &plan,
            "l",
            START + DAY,
        )
        .unwrap();
        assert_eq!(asked(&f), 2, "{:?}", actions(&f));
    }

    #[test]
    fn a_trait_call_whose_input_lost_its_target_is_asked_again_for_that_general_a_month_later() {
        // fx193a and film179: input_readback_failed 5 times each, 16-19 s apiece, clicks on Africa
        let mut f = cp_game(100.0);
        f.replies.insert(
            TRAIT_TOOL,
            trait_catalog(json!([
                {"name": "Heinz Guderian", "traits": ["panzer_leader"]}])),
        );
        f.refusing.insert(
            TRAIT_TOOL,
            (
                "input_readback_failed",
                "select army: expected game change not observed",
            ),
        );
        let plan = json!({"commanders": [{"general": "Heinz Guderian", "traits": []}]});
        let mut state = State::default();
        let mut now = START;
        for _ in 0..29 {
            let _ = step(clocked(&mut state, now), &f, &plan, "l", now).unwrap();
            now += DAY;
        }
        let asked = |f: &Fake| {
            actions(f)
                .iter()
                .filter(|(n, a)| n == TRAIT_TOOL && a["general"] == json!("Heinz Guderian"))
                .count()
        };
        assert_eq!(asked(&f), 1, "{:?}", actions(&f));
        assert!(state.seams.notes["cp_spend"]
            .contains("Heinz Guderian: the trait tool's input failed for him this month"));
        for _ in 0..8 {
            let _ = step(clocked(&mut state, now), &f, &plan, "l", now).unwrap();
            now += DAY;
        }
        assert_eq!(asked(&f), 2, "a month later he is asked once more");
    }

    #[test]
    fn a_plan_trait_the_game_grants_or_the_general_holds_is_never_sent() {
        let catalog = json!({"assignable_traits": [
                {"key": "panzer_expert", "name": "Panzer Expert"},
                {"key": "offensive_doctrine", "name": "Offensive Doctrine"}],
            "generals": [{"name": "Erwin Rommel", "traits": ["panzer_expert"]},
                         {"name": "Hermann Hoth", "traits": null}]});
        use super::PlanTrait::*;
        assert_eq!(
            super::plan_trait_answer(&catalog, "Hermann Hoth", "organizer"),
            NotAssignable
        );
        assert_eq!(
            super::plan_trait_answer(&catalog, "Erwin Rommel", "panzer_expert"),
            Held
        );
        assert_eq!(
            super::plan_trait_answer(&catalog, "Hermann Hoth", "Panzer Expert"),
            Ask
        );
        assert_eq!(
            super::plan_trait_answer(&json!({}), "Hermann Hoth", "organizer"),
            Ask
        );
        let mut f = cp_game(70.0);
        f.replies.insert(TRAIT_TOOL, catalog);
        let plan = json!({"commanders": [{"general": "Hermann Hoth", "traits": ["organizer", "offensive_doctrine"]}]});
        let mut state = State::default();
        let out = step(clocked(&mut state, START), &f, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(
            out.contains("trait for Hermann Hoth:offensive_doctrine"),
            "{out}"
        );
        assert!(!actions(&f)
            .iter()
            .any(|(n, a)| n == TRAIT_TOOL && a["trait"] == json!("organizer")));
        assert!(state.done.contains_key("cpx:Hermann Hoth:organizer"));
    }

    #[test]
    fn the_trait_tool_is_built() {
        assert!(built(TRAIT_TOOL));
    }

    #[test]
    fn command_power_is_spent_near_its_cap_and_the_cap_comes_from_a_tooltip() {
        assert!(cp_should_spend(60.0, 80.0));
        assert!(cp_should_spend(64.0, 80.0));
        assert!(
            cp_should_spend(20.0, 80.0),
            "one trait's cost on hand is spent"
        );
        assert!(cp_should_spend(85.0, 100.0));
        assert!(!cp_should_spend(10.0, 20.0), "below one trait's cost");
        assert_eq!(command_power_max(&json!({}), 50.0), 80.0);
        assert_eq!(
            command_power_max(&json!({}), 210.0),
            210.0,
            "power above the define proves a raised cap (g17n read '210 of 80')"
        );
        assert_eq!(
            command_power_max(&json!({"manage": {"command_power_max": 110}}), 50.0),
            110.0
        );
        let armies = list(&cp_game(0.0).replies["hoi4_armies"], "armies").to_vec();
        assert_eq!(
            generals_by_divisions(&armies),
            ["Gerd von Rundstedt", "Erwin Rommel"]
        );
    }

    #[test]
    fn a_plan_promotion_goes_first_once_then_the_generals_traits() {
        let f = cp_game(70.0);
        let plan = json!({"commanders": [{"general": "Fedor von Bock", "promote": true,
            "traits": ["offensive_doctrine"]}]});
        let mut state = State::default();
        let out = step(clocked(&mut state, START), &f, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(out.contains("promote Fedor von Bock: true"), "{out}");
        let sent = actions(&f);
        assert_eq!(sent[0].0, TRAIT_TOOL);
        assert_eq!(sent[0].1["promote"], json!(true));
        assert!(sent[0].1.get("trait").is_none());
        assert!(state.done.contains_key("cpm:Fedor von Bock"));
        // the next tick: his trait, no second promotion
        let out = step(
            clocked(&mut state, START + DAY),
            &f,
            &plan,
            "l",
            START + DAY,
        )
        .unwrap()
        .unwrap();
        assert!(
            out.contains("trait for Fedor von Bock:offensive_doctrine"),
            "{out}"
        );
        assert_eq!(actions(&f).len(), 2);
        assert!(actions(&f)[1].1.get("promote").is_none());
    }

    #[test]
    fn a_promotion_answer_changes_the_next_decision() {
        assert_eq!(promotion_answer(true, ""), PromotionAnswer::Done);
        assert_eq!(
            promotion_answer(false, "promotion_refused"),
            PromotionAnswer::Done
        );
        assert_eq!(
            promotion_answer(false, "insufficient_command_power"),
            PromotionAnswer::WaitPower
        );
        assert_eq!(
            promotion_answer(false, "in_process_unavailable"),
            PromotionAnswer::NoRoute
        );
        assert_eq!(
            promotion_answer(false, "unknown_commander"),
            PromotionAnswer::RestGeneral
        );
    }

    #[test]
    fn an_armys_situation_is_read_from_its_combat_and_offensives_and_unknown_gets_no_ability() {
        let attacking = json!({"commander": "A", "offensives": [{"to": 1}],
            "divisions": {"d1": {"in_combat": true}, "d2": {"in_combat": false}}});
        assert_eq!(army_situation(&attacking), Some("attack"));
        let held = json!({"commander": "A", "divisions": {"d1": {"in_combat": true}}});
        assert_eq!(army_situation(&held), Some("defend"));
        let planning = json!({"commander": "A", "offensives": [{"to": 1}],
            "divisions": {"d1": {"in_combat": false}}});
        assert_eq!(army_situation(&planning), Some("prepare_attack"));
        assert_eq!(army_situation(&json!({"commander": "A"})), None);
    }

    #[test]
    fn at_war_command_power_buys_the_ability_the_armys_situation_pays_most_for() {
        let mut f = cp_game(150.0);
        f.replies.insert(
            ABILITY_TOOL,
            json!({"command_power": 150.0,
            "abilities": [{"ability": "assault_tactics", "duration_days": 5.0}],
            "best_by_situation": {"attack": {"ability": "assault_tactics", "gain_per_cost": 0.4},
                                  "prepare_attack": null}}),
        );
        let armies = vec![
            json!({"army": "Armee 1", "commander": "Erwin Rommel", "division_count": 10}),
            json!({"army": "Armee 2", "commander": "Gerd von Rundstedt", "division_count": 24,
                   "offensives": [{"to": 7}], "divisions": {"d": {"in_combat": true}}}),
        ];
        let mut state = State::default();
        let out = cp_ability_step(
            clocked(&mut state, START),
            &f,
            "l",
            START,
            150.0,
            200.0,
            &armies,
        )
        .unwrap()
        .unwrap();
        assert!(
            out.contains("assault_tactics for Gerd von Rundstedt (situation attack"),
            "{out}"
        );
        let sent = actions(&f);
        assert_eq!(sent[0].0, ABILITY_TOOL);
        assert_eq!(sent[0].1["trigger"], json!("assault_tactics"));
        assert_eq!(sent[0].1["leaders"], json!(["Gerd von Rundstedt"]));
        // the ability runs its days: not sent again the next day; the unknown army gets none
        let again = cp_ability_step(
            clocked(&mut state, START + DAY),
            &f,
            "l",
            START + DAY,
            150.0,
            200.0,
            &armies,
        )
        .unwrap();
        assert_eq!(again, None);
        assert_eq!(actions(&f).len(), 1);
        assert!(note_of(&state, "cp_ability")
            .is_some_and(|n| n.contains("Erwin Rommel") && n.contains("UNKNOWN")));
    }

    #[test]
    fn command_power_buys_the_plans_traits_first_then_for_the_largest_command() {
        let f = cp_game(70.0);
        let plan = json!({"commanders": [{"general": "Erwin Rommel", "traits": ["panzer_expert"]}],
            "manage": {"cp_trait_prefer": ["logistics_wizard"]}});
        let mut state = State::default();
        let out = step(clocked(&mut state, START), &f, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(
            out.contains("trait for Erwin Rommel:panzer_expert: true"),
            "{out}"
        );
        let sent = actions(&f);
        assert_eq!(sent[0].0, TRAIT_TOOL);
        assert_eq!(sent[0].1["general"], json!("Erwin Rommel"));
        assert_eq!(sent[0].1["trait"], json!("panzer_expert"));
        assert!(state.done.contains_key("cps:Erwin Rommel:panzer_expert"));
        // one trait a week
        assert_eq!(
            step(
                clocked(&mut state, START + DAY),
                &f,
                &plan,
                "l",
                START + DAY
            )
            .unwrap(),
            None
        );
        assert_eq!(actions(&f).len(), 1);
        // the plan's list is done: the general leading the most divisions, preferences passed on
        let out = step(
            clocked(&mut state, START + 8 * DAY),
            &f,
            &plan,
            "l",
            START + 8 * DAY,
        )
        .unwrap()
        .unwrap();
        assert!(out.contains("trait for Gerd von Rundstedt: true"), "{out}");
        let sent = actions(&f);
        assert_eq!(sent[1].1["general"], json!("Gerd von Rundstedt"));
        assert_eq!(sent[1].1["prefer"], json!(["logistics_wizard"]));
        assert!(sent[1].1.get("trait").is_none());
    }

    #[test]
    fn a_trait_the_game_does_not_let_him_take_rests_half_a_year_in_peace_from_the_first_refusal() {
        let mut f = cp_game(70.0);
        f.replies.insert(
            "hoi4_wars",
            json!({"wars": {"at_war": false, "enemies": []}}),
        );
        f.refusing.insert(
            TRAIT_TOOL,
            ("trait_not_assignable", "the parent trait is missing"),
        );
        let plan =
            json!({"commanders": [{"general": "Erwin Rommel", "traits": ["panzer_expert"]}]});
        let mut state = State::default();
        let mut now = START;
        for _ in 0..170 {
            let _ = step(clocked(&mut state, now), &f, &plan, "l", now).unwrap();
            now += DAY;
        }
        let asked = actions(&f)
            .iter()
            .filter(|(n, a)| n == TRAIT_TOOL && a["trait"] == json!("panzer_expert"))
            .count();
        assert_eq!(asked, 1);
    }

    #[test]
    fn command_power_below_one_trait_is_kept_and_the_rule_can_be_switched_off() {
        let cap = json!({"manage": {"command_power_max": 120}});
        let f = cp_game(10.0);
        let mut state = State::default();
        assert_eq!(step(&mut state, &f, &cap, "l", START).unwrap(), None);
        assert!(state.seams.notes["cp_spend"].contains("10 of 120: kept"));
        // far from the cap, one trait's cost on hand is spent
        let f = cp_game(50.0);
        let mut state = State::default();
        assert!(step(&mut state, &f, &cap, "l", START).unwrap().is_some());
        // no tool reads the cap: nothing asks a tool the server does not have
        assert!(f
            .calls
            .borrow()
            .iter()
            .all(|(n, _)| n.as_str() != "hoi4_tooltip"));
        // the plan's cap without a tooltip
        let f = cp_game(50.0);
        let plan = json!({"manage": {"command_power_max": 60}});
        let mut state = State::default();
        assert!(step(clocked(&mut state, START), &f, &plan, "l", START)
            .unwrap()
            .is_some());
        assert_eq!(actions(&f).len(), 1);
        // switched off
        let f = cp_game(80.0);
        let off = json!({"manage": {"off": ["cp_spend"]}});
        let mut state = State::default();
        assert_eq!(
            step(clocked(&mut state, START), &f, &off, "l", START).unwrap(),
            None
        );
        assert!(actions(&f).is_empty());
        assert!(!state.seams.notes.contains_key("cp_spend"));
    }

    /// film179 (T173-2): Manstein refused no_free_trait_slot 1936.10, 1937.04, 1937.10, each when a
    /// half-year rest ran out, his level unchanged. LEARN-1: the refusal is a fact until his level
    /// reads otherwise; the lane moves on to the next general; a level gained asks him again at once.
    #[test]
    fn a_general_refused_for_his_level_is_not_asked_again_until_his_level_changes() {
        let mut f = cp_game(75.0);
        f.refusing.insert(
            TRAIT_TOOL,
            ("no_free_trait_slot", "the general has no free trait slot"),
        );
        f.replies.insert(
            "hoi4_commanders",
            json!({"commanders": [
                {"name": "Gerd von Rundstedt", "skill": 3, "traits": ["a"]},
                {"name": "Erwin Rommel", "skill": 2, "traits": []}]}),
        );
        let plan = json!({});
        let mut state = State::default();
        let mut now = START;
        for _ in 0..400 {
            let _ = step(clocked(&mut state, now), &f, &plan, "l", now).unwrap();
            now += DAY;
        }
        let asked = |f: &Fake, g: &str| {
            actions(f)
                .iter()
                .filter(|(n, a)| n == TRAIT_TOOL && a["general"] == json!(g))
                .count()
        };
        // each general once in 400 days (the old rests re-asked every half year)
        assert_eq!(asked(&f, "Gerd von Rundstedt"), 1);
        assert_eq!(asked(&f, "Erwin Rommel"), 1);
        assert!(state.seams.cp_level_fact.contains_key("Gerd von Rundstedt"));
        // Rundstedt gains a level: asked again, the next day
        f.replies.insert(
            "hoi4_commanders",
            json!({"commanders": [
                {"name": "Gerd von Rundstedt", "skill": 4, "traits": ["a"]},
                {"name": "Erwin Rommel", "skill": 2, "traits": []}]}),
        );
        for _ in 0..3 {
            let _ = step(clocked(&mut state, now), &f, &plan, "l", now).unwrap();
            now += DAY;
        }
        assert_eq!(asked(&f, "Gerd von Rundstedt"), 2);
        assert_eq!(asked(&f, "Erwin Rommel"), 1);
    }

    #[test]
    fn nothing_to_buy_wakes_the_player_and_short_power_waits_until_it_has_grown() {
        let mut f = cp_game(75.0);
        f.refusing.insert(
            TRAIT_TOOL,
            ("no_enabled_trait", "No assignable trait can be picked now"),
        );
        f.replies
            .insert("hoi4_wars", json!({"wars": {"enemies": ["POL"]}}));
        let plan = json!({"war": {"enemies": ["POL"]}});
        let mut state = State::default();
        // at war: both generals are refused, a day apart
        let out = step(clocked(&mut state, START), &f, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(
            out.contains("Gerd von Rundstedt: false no_enabled_trait"),
            "{out}"
        );
        let out = step(
            clocked(&mut state, START + DAY + 1),
            &f,
            &plan,
            "l",
            START + DAY + 1,
        )
        .unwrap()
        .unwrap();
        assert!(out.contains("Erwin Rommel: false"), "{out}");
        assert!(take_alarms(&mut state).is_empty());
        // then nothing is left to try: a note and one wake naming why
        assert_eq!(
            step(
                clocked(&mut state, START + 2 * DAY + 2),
                &f,
                &plan,
                "l",
                START + 2 * DAY + 2
            )
            .unwrap(),
            None
        );
        assert!(state.seams.notes["cp_spend"].contains("no enabled trait for any general"));
        let alarms = take_alarms(&mut state);
        assert_eq!(alarms.len(), 1);
        assert_eq!(alarms[0]["reason"], json!("cp_spend:nothing_to_buy"));
        assert_eq!(actions(&f).len(), 2);

        // in peace the same refusals hold the power for the war: a note with the amount, no wake
        let mut f = cp_game(75.0);
        f.refusing.insert(
            TRAIT_TOOL,
            ("no_enabled_trait", "No assignable trait can be picked now"),
        );
        let peace = json!({"war": {"enemies": ["POL"]}});
        let mut state = State::default();
        step(clocked(&mut state, START), &f, &peace, "l", START).unwrap();
        // the first general's 'every entry locked' answers for the others in peace: no second ask
        assert_eq!(
            step(
                clocked(&mut state, START + DAY + 1),
                &f,
                &peace,
                "l",
                START + DAY + 1,
            )
            .unwrap(),
            None
        );
        assert_eq!(actions(&f).len(), 1);
        assert_eq!(
            step(
                clocked(&mut state, START + 2 * DAY + 2),
                &f,
                &peace,
                "l",
                START + 2 * DAY + 2
            )
            .unwrap(),
            None
        );
        assert!(
            state.seams.notes["cp_spend"].contains("75 of 80 unspent")
                && state.seams.notes["cp_spend"]
                    .contains("no general has an enabled trait in peace"),
            "{}",
            state.seams.notes["cp_spend"]
        );
        assert!(take_alarms(&mut state).is_empty());
        // the first war reading lifts the peace rests: the generals are tried again that day
        f.replies
            .insert("hoi4_wars", json!({"wars": {"enemies": ["POL"]}}));
        state.pcache = None;
        let out = step(
            clocked(&mut state, START + 9 * DAY),
            &f,
            &peace,
            "l",
            START + 9 * DAY,
        )
        .unwrap()
        .unwrap();
        assert!(out.contains("false no_enabled_trait"), "{out}");
        // at war the same refusal again doubles the rest (14 then 28 days), never a fixed beat
        let pick = out
            .split("trait for ")
            .nth(1)
            .and_then(|r| r.split(": ").next())
            .unwrap()
            .to_string();
        let first = state.bad[&super::super::skip_key("cpp", &pick)];
        assert_eq!(first - (START + 9 * DAY), CP_WAR_REST_DAYS * DAY);
        let later = first + 1;
        state.bad.retain(|k, _| !k.starts_with("cps:"));
        for g in state.seams.cp_why.clone().keys() {
            if g != &pick {
                state
                    .bad
                    .insert(super::super::skip_key("cpp", g), later + 365 * DAY);
            }
        }
        state.pcache = None;
        // the same refusal after the game moved on (the unchanged hold is not what this tests)
        state.inputs_changed();
        let again = step(clocked(&mut state, later), &f, &peace, "l", later)
            .unwrap()
            .unwrap();
        assert!(
            again.contains(&format!("trait for {pick}: false")),
            "{again}"
        );
        let second = state.bad[&super::super::skip_key("cpp", &pick)];
        assert_eq!(second - later, 2 * CP_WAR_REST_DAYS * DAY);

        // short command power: the rule waits until it has grown (15 - 4 at 0.4 a day)
        let mut f = cp_game(75.0);
        f.refusing.insert(
            TRAIT_TOOL,
            (
                "insufficient_command_power",
                "A unit-leader trait costs 15 command power and 4 are held",
            ),
        );
        let mut state = State::default();
        assert!(step(clocked(&mut state, START), &f, &plan, "l", START)
            .unwrap()
            .is_some());
        assert_eq!(
            step(
                clocked(&mut state, START + 20 * DAY),
                &f,
                &plan,
                "l",
                START + 20 * DAY
            )
            .unwrap(),
            None
        );
        assert_eq!(actions(&f).len(), 1);
        assert!(step(
            clocked(&mut state, START + 29 * DAY),
            &f,
            &plan,
            "l",
            START + 29 * DAY
        )
        .unwrap()
        .is_some());
    }

    /// Seat A meets seat B (cut4): an army that only holds its peace station by
    /// one area defence (not executed; the reader counts it in battle_plan_orders and in
    /// defensive_orders alike) is not in use: a garrison order in peace is not use, so it still
    /// exercises. A front or offensive line above the defensive orders keeps it in use.
    #[test]
    fn an_army_holding_only_its_peace_station_still_exercises() {
        let row = |orders: u64, defensive: u64| {
            json!({"army": "1. Armee", "battle_plan_orders": orders, "defensive_orders": defensive,
                "plan_executing": false, "exercising": false, "division_count": 12,
                "divisions_below_training_max": 12, "divisions": ["1", "2"]})
        };
        let free = BTreeMap::new();
        let memory = Memory::default();
        assert_eq!(
            army_case(&memory, &row(1, 1), &free, None, false, 0),
            ArmyCase::Start
        );
        assert_eq!(
            army_case(&memory, &row(0, 0), &free, None, false, 0),
            ArmyCase::Start
        );
        assert!(matches!(
            army_case(&memory, &row(2, 1), &free, None, false, 0),
            ArmyCase::Leave(why) if why.contains("in use")
        ));
    }

    /// pr193b (1.20.1, 1939.03.05 hoi4_armies): every stationed army read battle_plan_orders 1,
    /// defensive_orders 0, its one plan row an area defence; the lane took it for a front and no
    /// stationed army exercised from 1938.09.22 on. Its order rows decide: the area defence is no
    /// use, a front or an offensive is.
    #[test]
    fn a_stationed_army_read_as_one_line_and_no_defensive_order_still_exercises() {
        let row = |kind: &str| {
            json!({"army": "Armee Mitte", "battle_plan_orders": 1, "defensive_orders": 0,
                "plan": [{"divisions": 23, "executing": false, "id": 3, "kind": kind,
                          "states": [66, 68, 64]}],
                "plan_executing": false, "exercising": false, "division_count": 23,
                "divisions": ["00000033:00000017", "00001269:000012be"]})
        };
        let free = BTreeMap::new();
        let memory = Memory::default();
        assert_eq!(
            army_case(&memory, &row("area_defense"), &free, None, false, 0),
            ArmyCase::Start
        );
        assert_eq!(
            army_case(&memory, &row("fallback"), &free, None, false, 0),
            ArmyCase::Start
        );
        for kind in ["front", "offensive"] {
            assert!(matches!(
                army_case(&memory, &row(kind), &free, None, true, 0),
                ArmyCase::Leave(why) if why.contains("in use")
            ));
        }
        // chain36 (fd9d9670): at peace the units lane's border-share front is a station; the army
        // exercises on its line. An offensive at peace, and a front an operation near its
        // declaration names, stay use
        assert_eq!(
            army_case(&memory, &row("front"), &free, None, false, 0),
            ArmyCase::Start
        );
        assert!(matches!(
            army_case(&memory, &row("offensive"), &free, None, false, 0),
            ArmyCase::Leave(why) if why.contains("in use")
        ));
        let lead: BTreeMap<String, String> = [(
            "Armee Mitte".to_string(),
            "operation op_poland declares in 20 days".to_string(),
        )]
        .into();
        assert!(matches!(
            army_case(&memory, &row("front"), &lead, None, false, 0),
            ArmyCase::Leave(why) if why.contains("op_poland")
        ));
        // exercising and stationed: left running, not stopped as "in use" (1938.09.22 stopped 3)
        let mut running = row("area_defense");
        running["exercising"] = json!(true);
        assert_eq!(
            army_case(&memory, &running, &free, None, false, 0),
            ArmyCase::Running
        );
    }

    /// Seat D meets seat B (cut4): a volunteer force's armies are its own step's
    /// alone (plan_volunteers::own puts them in op_owned): the lane starts no exercise on them
    /// and stops one that runs; the other idle armies still exercise.
    #[test]
    fn a_volunteer_force_army_is_not_exercised_by_the_lane() {
        let mut f = game();
        f.replies
            .insert("hoi4_wars", json!({"wars": {"at_war": false}}));
        f.replies.insert(
            "hoi4_armies",
            json!({"armies": [
                {"army": "Armee Nord", "exercising": false, "division_count": 2,
                 "divisions": ["1", "2"]},
                {"army": "Legion Condor", "exercising": false, "division_count": 2,
                 "divisions": ["3", "4"]},
                {"army": "Legion Sued", "exercising": true, "division_count": 1,
                 "divisions": ["5"]}]}),
        );
        f.replies.insert(
            "hoi4_supply",
            json!({"divisions": [
                {"army": "Armee Nord", "equipment_fill_min": 1.0, "province_headroom": 2.0},
                {"army": "Legion Condor", "equipment_fill_min": 1.0, "province_headroom": 2.0},
                {"army": "Legion Sued", "equipment_fill_min": 1.0, "province_headroom": 2.0}]}),
        );
        let plan = json!({});
        let mut state = State::default();
        for a in ["Legion Condor", "Legion Sued"] {
            state
                .op_owned
                .insert(a.to_string(), "volunteers:spain".to_string());
        }
        let names = |a: &Value| -> Vec<String> {
            a["armies"]
                .as_array()
                .map(|l| {
                    l.iter()
                        .filter_map(|v| v.as_str())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default()
        };
        // first pass: the running exercise on the force's army is stopped (a stop is the pass's
        // one order)
        let _ = step(clocked(&mut state, START), &f, &plan, "l", START).unwrap();
        let sent = actions(&f);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0].1["on"], json!(false), "{sent:?}");
        assert_eq!(
            names(&sent[0].1),
            vec!["Legion Sued".to_string()],
            "{sent:?}"
        );
        // the game reads it stopped: the next pass starts the free army only
        f.replies.insert(
            "hoi4_armies",
            json!({"armies": [
                {"army": "Armee Nord", "exercising": false, "division_count": 2,
                 "divisions": ["1", "2"]},
                {"army": "Legion Condor", "exercising": false, "division_count": 2,
                 "divisions": ["3", "4"]},
                {"army": "Legion Sued", "exercising": false, "division_count": 1,
                 "divisions": ["5"]}]}),
        );
        let t = START + 8 * DAY;
        let _ = step(clocked(&mut state, t), &f, &plan, "l", t).unwrap();
        let sent = actions(&f);
        assert_eq!(sent.len(), 2, "{sent:?}");
        assert_eq!(sent[1].1["stop_at_max"], json!(true), "{sent:?}");
        assert_eq!(
            names(&sent[1].1),
            vec!["Armee Nord".to_string()],
            "{sent:?}"
        );
    }

    /// Stream run (W/c10b-e646c24c-2151p70082-1, 1937.02.17): Army 3 stood 19 of 23 divisions where
    /// supply had no headroom, Army 1 9 of 22, Army 2 13 of 13 at the training maximum. The old rule held an army
    /// for ONE short division and sent Army 2, which the game took without effect. Now: an army is exercised when
    /// its divisions that would gain a level where supply allows are at least as many as those short of supply,
    /// an army at the maximum is named, not sent, and an army whose first level needs more days than are left
    /// before the next war's lead waits.
    #[test]
    fn an_army_exercises_where_its_gain_outweighs_its_supply_shortage_and_never_at_the_maximum() {
        let mut f = game();
        f.replies
            .insert("hoi4_wars", json!({"wars": {"at_war": false}}));
        let xp = |at_max: bool| json!({"at_training_max": at_max, "training_max_level": "regular"});
        f.replies.insert(
            "hoi4_armies",
            json!({"armies": [
                {"army": "Army 1", "exercising": false, "division_count": 3, "divisions": ["a1", "a2", "a3"],
                 "experience": xp(false)},
                {"army": "Army 2", "exercising": false, "division_count": 2, "divisions": ["b1", "b2"],
                 "experience": xp(true)},
                {"army": "Army 3", "exercising": false, "division_count": 3, "divisions": ["c1", "c2", "c3"],
                 "experience": xp(false)}],
             "division_experience": {
                "a1": {"level": "trained"}, "a2": {"level": "regular"}, "a3": {"level": "trained"},
                "b1": {"level": "regular"}, "b2": {"level": "seasoned"},
                "c1": {"level": "trained"}, "c2": {"level": "trained"}, "c3": {"level": "trained"}}}),
        );
        let div = |id: &str, army: &str, headroom: f64| json!({"id": id, "army": army, "province_headroom": headroom, "equipment_fill_min": 1.0});
        f.replies.insert(
            "hoi4_supply",
            json!({"divisions": [
                // Army 1: a1 gains with supply, a2 at the maximum, a3 short: 1 gain against 1 short -> exercises
                div("a1", "Army 1", 2.0), div("a2", "Army 1", 2.0), div("a3", "Army 1", -1.0),
                div("b1", "Army 2", 2.0), div("b2", "Army 2", 2.0),
                // Army 3: stacked, two of three short -> waits (the spread lane moves it to supply)
                div("c1", "Army 3", 1.0), div("c2", "Army 3", -3.0), div("c3", "Army 3", -3.0)]}),
        );
        let plan = json!({});
        let mut state = State::default();
        let out = step(clocked(&mut state, START), &f, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(out.contains("start 1 armies"), "{out}");
        assert_eq!(actions(&f)[0].1["armies"], json!(["Army 1"]));
        assert!(
            out.contains("every division at the training maximum"),
            "{out}"
        );
        assert!(
            out.contains("2 of 3 divisions stand where supply has no headroom against 1"),
            "{out}"
        );
        // pure parts: the drill of each army, and the war lead
        let sup = f.replies["hoi4_supply"].clone();
        let read = f.replies["hoi4_armies"].clone();
        let d = drill(&sup, &read["armies"][0], &read["division_experience"]);
        assert_eq!(
            (d.gain, d.short, d.idle, d.unread, d.total),
            (1, 1, 1, 0, 3)
        );
        assert_eq!(drill_blocks(&d, 0.9), None);
        let d = drill(&sup, &read["armies"][1], &read["division_experience"]);
        assert_eq!((d.gain, d.idle), (0, 2));
        assert!(drill_blocks(&d, 0.9)
            .unwrap()
            .starts_with("no division below the training maximum"));
        let army = json!({"experience": {"days_to_next_level": 40}});
        assert_eq!(war_lead_blocks(&army, None), None);
        assert_eq!(war_lead_blocks(&army, Some(60)), None);
        assert!(war_lead_blocks(&army, Some(30))
            .unwrap()
            .contains("needs 40 days"));
        let plan = json!({"diplomacy": [{"action": "declare", "target": "X", "when": "date >= 1939.9.1"}]});
        let h = crate::plan_predicate::date_hour("1939.9.1").unwrap();
        assert_eq!(next_declaration(&plan, h - 100 * DAY), Some(h));
        assert_eq!(next_declaration(&plan, h + 1), None);
    }

    /// The stream run's refused exercise (NotApplied, 1937.02.17) was held 246 game days on an army row that
    /// never changes at peace. A refused order is decided again: its hold doubles from a day to at most
    /// REDECIDE_MAX_DAYS, and at each re-decision any change of the object's whole row (an army moved to other
    /// states, its experience risen) ends it; an unchanged row holds it again, never resent unchanged.
    #[test]
    fn a_refused_exercise_is_decided_again_when_the_armys_row_moves_and_never_held_for_the_run() {
        use super::super::plan_refusal::{redecide_after, REDECIDE_MAX_DAYS};
        assert_eq!(redecide_after(1), DAY);
        assert_eq!(redecide_after(2), 2 * DAY);
        assert_eq!(redecide_after(4), 8 * DAY);
        assert_eq!(redecide_after(40), REDECIDE_MAX_DAYS * DAY);
        let mut f = game();
        let row = |states: Value| {
            json!({"armies": [{"army": "Army 2", "exercising": false, "stop_at_max": false,
                "divisions": ["b1"], "states": states}]})
        };
        f.replies.insert("hoi4_armies", row(json!({"56": 1})));
        f.refusing.insert(
            "hoi4_army_exercise",
            ("action_not_applied", "the card did not change"),
        );
        let order = json!({"armies": ["Army 2"], "on": true, "stop_at_max": true});
        let mut state = State::default();
        fn sent(f: &Fake, state: &mut State, at: GameHour, order: &Value) -> usize {
            clocked(state, at);
            let _ = state.act(f, "l", EXERCISE_TOOL, order.clone(), "ex");
            actions(f).len()
        }
        assert_eq!(sent(&f, &mut state, START, &order), 1);
        // the same day and the next days on an unchanged row: held (the re-decision reads the whole row again)
        assert_eq!(sent(&f, &mut state, START + 2, &order), 1);
        assert_eq!(sent(&f, &mut state, START + 3 * DAY, &order), 1);
        // the army moved: the row changed, the order is decided again and goes once more
        f.replies.insert("hoi4_armies", row(json!({"58": 1})));
        assert_eq!(sent(&f, &mut state, START + 40 * DAY, &order), 2);
    }
}
