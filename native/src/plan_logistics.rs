//! Logistics (`logistics`, off unless the plan has the key): trains made from the start and the
//! supply hubs of attacking or starving armies motorised before they need it.
//!
//! ```json
//! "logistics": {"trains": {"factories": 1}, "hubs": true, "floor": 50, "why": "..."}
//! ```
//!
//! `trains`: a train line from the first day. A country starts with exactly the trains its
//! network needs (DEFAULT_STARTING_TRAIN_RATIO 1): every railway province a front adds between
//! the capital and a hub (NUM_RAILWAYS_TRAIN_FACTOR), every captured network and every train a
//! logistics strike kills is a shortage, and short trains cut supply by up to half
//! (MIN_TRAIN_SUPPLY_FACTOR 0.5). A train line is opened with `factories` (1 by default: a
//! train costs tens of military factory days, so one factory makes a steady trickle without
//! taking the army's guns) when no line makes trains. Its growth belongs to the stockpile rule:
//! `stockpile_targets.train_equipment` raises the line when the stock falls.
//!
//! `hubs`: the supply-hub motorisation of each army (hoi4_army_motorization: 0 none, 1
//! partial, 2 full; the hubs the army draws from carry supply farther with trucks,
//! SUPPLY_HUB_FULL_MOTORIZATION_BONUS on top of the hub's flow, for
//! SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST trucks a hub). The wanted level of an army:
//! - full when an operation under way (prepared and not ended) names it in its `formations`,
//!   or that operation's `supply.motorization` when it names a level: the trucks stand before
//!   the operation executes, never after the advance has outrun the railways;
//! - full when its divisions' mean supply is below `floor` (default `war.supply_floor`, else
//!   half): trucks are the one lever that acts at once, railways and hubs take months;
//! - otherwise the plan's standing level (`war.motorization`, else none): trucks on a quiet
//!   hub are trucks a starving front lacks, and every level costs trucks from the stockpile.
//!
//! A raise waits until the truck stock covers it (half a hub's full cost a level for each state
//! the army's divisions stand in, a hub per state at most); while it waits the manage digest
//! says how many trucks are missing. A lowering is held back while the army plans or executes
//! an attack. One change per army in a week, one action per tick.

use super::{list, text, GameHour, State, Tools, DAY};
use crate::error::Result;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// The levels of the motorisation setting (none, partial, full: hoi4_army_motorization's range).
const FULL: u64 = 2;

/// The trucks a hub takes for full motorisation, as the running game loads its defines
/// (hoi4_supply `defines`, SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST); None when unread: the
/// executor carries no number of its own for it (a mod may change it).
fn hub_full_trucks(supply: &Value) -> Option<f64> {
    supply["defines"]["SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST"]
        .as_f64()
        .filter(|v| *v >= 0.0)
}

/// What one army is wanted at and why.
#[derive(Debug, PartialEq)]
pub(super) struct Want {
    pub army: String,
    pub level: u64,
    pub wanted: u64,
    /// the trucks the raise takes (None: the game's cost per hub is unread)
    pub trucks: Option<f64>,
    pub why: String,
    /// the states its divisions stand in (the place a raise for low supply was made for)
    pub states: BTreeSet<i64>,
}

/// Mean supply percent and the states of each army's divisions (`hoi4_supply` divisions).
fn army_supply(read: &Value) -> BTreeMap<String, (f64, BTreeSet<i64>)> {
    let mut sum: BTreeMap<String, (f64, usize, BTreeSet<i64>)> = BTreeMap::new();
    for d in list(read, "divisions") {
        let name = text(&d["army"]);
        let Some(pct) = d["supply_percent"].as_f64() else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let e = sum.entry(name.to_string()).or_default();
        e.0 += pct;
        e.1 += 1;
        if let Some(s) = d["state_id"].as_i64() {
            e.2.insert(s);
        }
    }
    sum.into_iter()
        .map(|(k, (t, n, s))| (k, (t / n as f64, s)))
        .collect()
}

/// The armies of the operations under way, with the level each operation asks for.
fn operation_armies(state: &State, plan: &Value) -> BTreeMap<String, (u64, String)> {
    let mut out = BTreeMap::new();
    for op in list(plan, "operations") {
        let id = text(&op["id"]);
        if id.is_empty()
            || !state.done.contains_key(&format!("op:{id}:prep"))
            || state.done.contains_key(&format!("op:{id}:end"))
        {
            continue;
        }
        let level = op["supply"]["motorization"]
            .as_u64()
            .unwrap_or(FULL)
            .min(FULL);
        // the game name of each formation (the layout binds a plan role to the army that took
        // it: t1939n, 27 Nov 2026, op_lowlands named "Armee Pommern", the roster read "Army 3",
        // and no army of the operation was ever motorised)
        for f in list(op, "formations") {
            let army = text(&f["army"]);
            if army.is_empty() {
                continue;
            }
            let bound = state
                .layout
                .get(army)
                .filter(|a| !a.is_empty())
                .map_or(army, String::as_str);
            out.insert(bound.to_string(), (level, id.to_string()));
        }
        // its second echelons follow the line they feed
        let prefix = format!("echelon:{id}:");
        for (k, e) in &state.layout {
            if k.starts_with(&prefix) && !e.is_empty() {
                out.insert(e.clone(), (level, id.to_string()));
            }
        }
    }
    out
}

/// The wanted level of every army of the roster against its current one.
pub(super) fn hub_wants(
    plan: &Value,
    roster: &Value,
    supply: &Value,
    ops: &BTreeMap<String, (u64, String)>,
) -> Vec<Want> {
    let cfg = &plan["logistics"];
    let floor = cfg["floor"]
        .as_f64()
        .or_else(|| plan["war"]["supply_floor"].as_f64())
        .unwrap_or(50.0);
    let standing = plan["war"]["motorization"].as_u64().unwrap_or(0).min(FULL);
    let supplies = army_supply(supply);
    let per_hub = hub_full_trucks(supply);
    let mut out = Vec::new();
    for a in list(roster, "armies") {
        let army = text(&a["army"]).to_string();
        let Some(level) = a["motorization"].as_u64() else {
            continue;
        };
        let attacking =
            a["plan_executing"] == json!(true) || a["battle_plan_orders"].as_u64().unwrap_or(0) > 0;
        let (mean, states) = supplies
            .get(&army)
            .cloned()
            .unwrap_or((100.0, BTreeSet::new()));
        let (wanted, why) = if let Some((l, op)) = ops.get(&army) {
            (*l, format!("{op} is under way"))
        } else if mean < floor {
            (FULL, format!("supply {mean:.0}% below {floor:.0}%"))
        } else {
            (standing, "standing level".to_string())
        };
        if wanted == level || (wanted < level && attacking) {
            continue;
        }
        let hubs = states.len().max(1) as f64;
        let states = states.clone();
        let trucks = if wanted > level {
            per_hub.map(|full| full / FULL as f64 * (wanted - level) as f64 * hubs)
        } else {
            Some(0.0)
        };
        out.push(Want {
            army,
            level,
            wanted,
            trucks,
            why,
            states,
        });
    }
    // raises first, the hungriest (most trucks) last among them so a short stock serves more
    out.sort_by(|a, b| {
        (b.wanted > b.level).cmp(&(a.wanted > a.level)).then(
            a.trucks
                .unwrap_or(f64::MAX)
                .total_cmp(&b.trucks.unwrap_or(f64::MAX)),
        )
    });
    out
}

/// The `done` key prefix of an army raised for low supply, followed by the states it stood in.
const SUPPLY_RAISE: &str = "lgsup:";

fn states_text(states: &BTreeSet<i64>) -> String {
    states
        .iter()
        .map(|s| s.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

/// A6 (film179: Armee Süd 1 <-> 2 nineteen times, 1936.11-1938.04): a raise for low supply lifts
/// the supply over the floor, and the next pass lowered the army to the standing level, where the
/// supply fell again. The supply read after a raise is the trucks' own effect, not a cure: an
/// army raised for low supply keeps the level while its divisions stand in the same states; it
/// is lowered once it stands elsewhere (moved, or its place grew railways and hubs is a later
/// read) or an operation sets its level.
///
/// "The same states" is most of them, not the exact set: fx193b (4 Dec 2026, cut3) lowered Armee
/// Mitte 2 -> 1 on 1939.01.19, eight days after its raise for 49% supply, and raised it again on
/// 01.27 at 47%: a division stepping into or out of one state made a new set, so the keep and the
/// reversal guard's basis (the same exact set) both let the order through. The raise is kept while
/// at least half of the states the army stands in now are states it was raised in.
fn keeps_supply_raise(state: &State, want: &Want) -> bool {
    if want.wanted >= want.level || want.why != "standing level" {
        return false;
    }
    let prefix = format!("{SUPPLY_RAISE}{}:", want.army);
    state.done.keys().any(|k| {
        let Some(list) = k.strip_prefix(&prefix) else {
            return false;
        };
        let raised: BTreeSet<i64> = list.split(',').filter_map(|s| s.parse().ok()).collect();
        let here = want.states.len();
        let kept = want.states.iter().filter(|s| raised.contains(s)).count();
        here > 0 && 2 * kept >= here
    })
}

/// The truck stock (`hoi4_stockpile` motorized_equipment).
fn trucks(read: &Value) -> Option<f64> {
    list(read, "equipment")
        .iter()
        .find(|r| text(&r["archetype"]).starts_with("motorized_equipment"))
        .and_then(|r| r["stockpile"].as_f64())
}

fn train_line_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    // On by default (owner, 27 Nov 2026: "trains and trucks matter: put one mil on trains in the
    // beginning"); `logistics.trains: false` (with its why) is the plan's way to decline it.
    // t1939n had no `logistics` key: no train line all war, the stock fell 246 -> 216.
    let cfg = &plan["logistics"]["trains"];
    // one writer per pool: the core's factories lane opens the train line of a plan with no
    // production rows
    if crate::exec_owner_lanes::owned_by_core(plan, "factories") {
        return Ok(None);
    }
    if *cfg == json!(false) || state.skipped(now, "logi", "trains") {
        return Ok(None);
    }
    state.skip(now, "logi", "trains", DAY);
    let read = tools.call("hoi4_stockpile", &json!({"equipment": "train_equipment"}))?;
    let Some(row) = list(&read, "equipment")
        .iter()
        .find(|r| text(&r["archetype"]).starts_with("train_equipment"))
    else {
        super::plan_manage::note(
            state,
            "logistics",
            "trains: the stockpile read has no train row",
        );
        return Ok(None);
    };
    let stock = row["stockpile"].as_f64().unwrap_or(0.0);
    // A line makes trains when the stockpile read counts one (`production_lines`) or the
    // production list holds one: a line added this tick has put nothing out yet (g126b day one:
    // the balance step opened train_equipment_1 and this step, reading a field the stockpile
    // reply does not have, opened a second one in the same tick).
    let economy = tools.call("hoi4_economy", &json!({}))?;
    let (military, idle) = super::plan_manage::military_lines(tools, &economy)?;
    let listed = military.iter().any(|m| m.1.starts_with("train_equipment"));
    if row["production_lines"].as_u64().unwrap_or(0) > 0 || listed {
        super::plan_manage::note(
            state,
            "logistics",
            format!(
                "trains: {stock:.0} in stock, a line makes them ({:.2} a day); its growth is the stockpile rule's",
                row["produced_per_day"].as_f64().unwrap_or(0.0)
            ),
        );
        return Ok(None);
    }
    let factories = cfg["factories"].as_u64().unwrap_or(1).max(1);
    // A line asks for factories the game gives only when some are free: with every factory on a
    // line, the new line is fed by one factory taken from the largest line (the smallest share
    // of any output), never from a line the plan's own production entry sizes below that.
    let mut freed = String::new();
    if idle < factories as i64 {
        let donor = largest_line(&military, plan, factories as i64 - idle.max(0));
        let Some((index, equipment, have)) = donor else {
            super::plan_manage::note(
                state,
                "logistics",
                format!("trains: {stock:.0} in stock and no line makes them, no idle military factory and no line large enough to give {factories}: tried again in 3 days"),
            );
            state.skip(now, "logi", "trains", 3 * DAY);
            return Ok(None);
        };
        let take = factories as i64 - idle.max(0);
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_production_set",
            json!({"line": index, "equipment": equipment, "factories": have - take}),
            "lg",
        )?;
        if !ok {
            state.skip(now, "logi", "trains", 3 * DAY);
            super::plan_manage::note(
                state,
                "logistics",
                format!("trains: freeing {take} factory from {equipment} was refused: {why}"),
            );
            return Ok(Some(format!(
                "logistics: {take} factory from {equipment} for a train line: {ok} {why}"
            )));
        }
        freed = format!(" ({take} from {equipment}, {have} -> {})", have - take);
    }
    let (ok, why) = state.act(
        tools,
        lease,
        "hoi4_production_add",
        json!({"equipment": "train_equipment", "factories": factories}),
        "lg",
    )?;
    if !ok {
        state.skip(now, "logi", "trains", 3 * DAY);
    }
    super::plan_manage::note(
        state,
        "logistics",
        format!("trains: line with {factories} factories{freed}: {ok} {why}"),
    );
    Ok(Some(format!(
        "logistics: train line with {factories} factories{freed} ({stock:.0} trains in stock, none made): {ok} {why}"
    )))
}

/// The military line with the most factories that can give `take` and stay at or above the
/// plan's own production entry for its equipment: (entry index, equipment, factories); pure.
pub(super) fn largest_line(
    military: &[super::plan_manage::MilLine],
    plan: &Value,
    take: i64,
) -> Option<(i64, String, i64)> {
    military
        .iter()
        .filter(|(_, equipment, have, _)| {
            let floor: i64 = list(plan, "production")
                .iter()
                .filter(|e| text(&e["equipment"]) == *equipment)
                .filter_map(|e| e["factories"].as_i64())
                .sum::<i64>()
                .max(1);
            *have - take >= floor && !equipment.starts_with("train_equipment")
        })
        .max_by_key(|(_, _, have, _)| *have)
        .map(|(i, e, have, _)| (*i, e.clone(), *have))
}

/// The trucks the hubs rule's wanted raises still take (the armies its read wants motorised
/// above their level), for the production response to a truck shortfall: the stockpile rule
/// counts them with the divisions' own need, so the trucks the hubs wait on are made (engineer
/// 91, 27 Nov 2026: the hubs rule sat on "trucks short" while the trucks rule saw no shortfall).
/// None when the hubs rule is off or its reads fail; pure over the reads.
pub(super) fn hub_raise_trucks(
    state: &State,
    plan: &Value,
    roster: &Value,
    supply: &Value,
) -> Option<f64> {
    if !hubs_on(plan) {
        return None;
    }
    let ops = operation_armies(state, plan);
    // a raise whose cost per hub is unread adds nothing: the stock it needs is unknown
    let need: f64 = hub_wants(plan, roster, supply, &ops)
        .iter()
        .filter(|w| !keeps_supply_raise(state, w))
        .filter(|w| w.wanted > w.level)
        .filter_map(|w| w.trucks)
        .sum();
    Some(need)
}

fn hubs_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if !hubs_on(plan) || state.skipped(now, "logi", "hubs") {
        return Ok(None);
    }
    state.skip(now, "logi", "hubs", DAY / 2);
    let roster = tools.call("hoi4_armies", &json!({"threat": false}))?;
    let supply = tools.call("hoi4_supply", &json!({}))?;
    let ops = operation_armies(state, plan);
    let mut wants = hub_wants(plan, &roster, &supply, &ops);
    // builder 241: a volunteer force abroad stands on its host's supply network and has no card in
    // our bar (the motorization order is the card's): it is left out, not asked and refused (pr193a:
    // 'Legion Condor II hub motorization 0 -> 1' failed "Army card not shown" 9 times)
    wants.retain(|w| {
        !state
            .op_owned
            .get(&w.army)
            .is_some_and(|o| o.starts_with("volunteers:"))
    });
    let mut kept = Vec::new();
    wants.retain(|w| {
        let keep = keeps_supply_raise(state, w);
        if keep {
            kept.push(format!(
                "{} stays at {} (raised for low supply in states {}; lowered once it stands elsewhere)",
                w.army,
                w.level,
                states_text(&w.states)
            ));
        }
        !keep
    });
    if wants.is_empty() && !kept.is_empty() {
        super::plan_manage::note(state, "logistics", format!("hubs: {}", kept.join("; ")));
        return Ok(None);
    }
    if wants.is_empty() {
        super::plan_manage::note(state, "logistics", "hubs: every army at its wanted level");
        return Ok(None);
    }
    let stock_read = tools.call(
        "hoi4_stockpile",
        &json!({"equipment": "motorized_equipment"}),
    )?;
    let stock = trucks(&stock_read).unwrap_or(0.0);
    let mut short = Vec::new();
    for w in wants {
        if state.skipped(now, "logi-army", &w.army) {
            continue;
        }
        match w.trucks {
            Some(need) if need > stock => {
                short.push(format!(
                    "{} {} -> {} ({}) needs about {need:.0} trucks, {stock:.0} in stock",
                    w.army, w.level, w.wanted, w.why
                ));
                continue;
            }
            Some(_) => {}
            // the cost is the game's: unread, the raise goes out and the game takes what the
            // stock holds (the note says so: the read, not the rule, is missing)
            None => super::plan_manage::note(
                state,
                "logistics",
                format!(
                    "{} {} -> {}: the hub's truck cost is unread (hoi4_supply defines): raised without a stock check ({stock:.0} trucks in stock)",
                    w.army, w.level, w.wanted
                ),
            ),
        }
        // the real state behind the order, for the executor's reversal guard (plan_flip.rs):
        // where the army stands and which operation (if any) sets its level
        let op = ops.get(&w.army).map_or("none", |(_, id)| id.as_str());
        state.act_basis = Some(format!("states {}; operation {op}", states_text(&w.states)));
        let (ok, why) = state.act(
            tools,
            lease,
            "hoi4_army_motorization",
            json!({"army": w.army, "level": w.wanted}),
            "lg",
        )?;
        state.skip(now, "logi-army", &w.army, if ok { 7 * DAY } else { DAY });
        if ok {
            let prefix = format!("{SUPPLY_RAISE}{}:", w.army);
            state.done.retain(|k, _| !k.starts_with(&prefix));
            if w.why.starts_with("supply ") && w.wanted > w.level {
                state
                    .done
                    .insert(format!("{prefix}{}", states_text(&w.states)), now);
            }
        }
        if !short.is_empty() {
            super::plan_manage::note(state, "logistics", short.join("; "));
        }
        return Ok(Some(format!(
            "logistics: {} hub motorization {} -> {} ({}): {ok} {why}",
            w.army, w.level, w.wanted, w.why
        )));
    }
    if !short.is_empty() {
        super::plan_manage::note(
            state,
            "logistics",
            format!("trucks short: {}", short.join("; ")),
        );
    }
    Ok(None)
}

/// The hubs rule runs unless `logistics.hubs: false` keeps it off: a plan that says nothing is
/// no reason to switch the domain off (t1939n, 27 Nov 2026: op_lowlands asked for level 2, the
/// plan had no `logistics`, every army stood at 0 and the divisions past the border starved).
/// What it raises is judged from the reads (an operation's level, an army's supply below the
/// floor), so a quiet army costs no trucks.
pub(super) fn hubs_on(plan: &Value) -> bool {
    plan["logistics"]["hubs"] != json!(false)
}

/// The logistics rule: the train line first, then the hubs.
pub(super) fn logistics_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    // the train line runs without the key; the hubs with `logistics.hubs` or an operation's supply level
    if let Some(line) = train_line_step(state, tools, plan, lease, now)? {
        return Ok(Some(line));
    }
    hubs_step(state, tools, plan, lease, now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const START: GameHour = 1_000_000;

    struct Fake {
        replies: BTreeMap<&'static str, Value>,
        sent: RefCell<Vec<(String, Value)>>,
    }
    impl Tools for Fake {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            if args.get("request_id").is_some() {
                self.sent
                    .borrow_mut()
                    .push((name.to_string(), args.clone()));
                return Ok(json!({"receipt": {"status": "Verified"}}));
            }
            Ok(self.replies.get(name).cloned().unwrap_or(json!({})))
        }
    }

    fn roster() -> Value {
        json!({"armies": [
            {"army": "Ost", "motorization": 1, "battle_plan_orders": 0},
            {"army": "West", "motorization": 2, "battle_plan_orders": 0},
            {"army": "Sud", "motorization": 0, "battle_plan_orders": 0},
            {"army": "Nord", "motorization": 2, "battle_plan_orders": 3}]})
    }

    fn supply() -> Value {
        json!({"divisions": [
            {"army": "Ost", "supply_percent": 80.0, "state_id": 10},
            {"army": "Ost", "supply_percent": 70.0, "state_id": 11},
            {"army": "West", "supply_percent": 90.0, "state_id": 42},
            {"army": "Sud", "supply_percent": 30.0, "state_id": 7},
            {"army": "Nord", "supply_percent": 95.0, "state_id": 5}],
            "defines": {"SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST": 60.0}})
    }

    /// film179 (1936.11-1938.04): Armee Süd's motorisation 1 -> 2 -> 1 ... nineteen orders,
    /// every one Verified: raised for supply under the floor, lowered at the next pass because
    /// the trucks had lifted the supply over it. The raise now stands while the army stands in
    /// the same states, and goes once it stands elsewhere.
    #[test]
    fn a_raise_for_low_supply_is_not_undone_by_its_own_effect() {
        let army = |level: u64| json!({"armies": [{"army": "Armee Süd", "motorization": level, "battle_plan_orders": 0}]});
        let sup = |pct: f64, st: i64| {
            json!({"divisions": [{"army": "Armee Süd", "supply_percent": pct, "state_id": st}],
                "defines": {"SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST": 60.0}})
        };
        let mut f = Fake {
            replies: BTreeMap::from([
                ("hoi4_armies", army(1)),
                ("hoi4_supply", sup(40.0, 64)),
                (
                    "hoi4_stockpile",
                    json!({"equipment": [{"archetype": "motorized_equipment_1", "stockpile": 900.0}]}),
                ),
            ]),
            sent: RefCell::new(Vec::new()),
        };
        let plan = json!({"logistics": {"trains": false, "hubs": true},
            "war": {"supply_floor": 50, "motorization": 1}});
        let mut state = State::default();
        let out = logistics_step(&mut state, &f, &plan, "l", START)
            .unwrap()
            .unwrap();
        assert!(out.contains("1 -> 2 (supply 40% below 50%)"), "{out}");
        // the trucks lift the supply to 80%: the standing level would lower it, it stays
        f.replies.insert("hoi4_armies", army(2));
        f.replies.insert("hoi4_supply", sup(80.0, 64));
        let mut t = START;
        for _ in 0..40 {
            t += 7 * DAY;
            assert_eq!(logistics_step(&mut state, &f, &plan, "l", t).unwrap(), None);
        }
        assert_eq!(f.sent.borrow().len(), 1);
        assert!(super::super::plan_manage::notes(&state)["logistics"].contains("stays at 2"));
        // fx193b: one division steps into a new state: most of the army stands where it was
        // raised, it stays (the exact set used to lower it here)
        f.replies.insert(
            "hoi4_supply",
            json!({"divisions": [
                    {"army": "Armee Süd", "supply_percent": 80.0, "state_id": 64},
                    {"army": "Armee Süd", "supply_percent": 80.0, "state_id": 65}],
                "defines": {"SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST": 60.0}}),
        );
        t += 7 * DAY;
        assert_eq!(logistics_step(&mut state, &f, &plan, "l", t).unwrap(), None);
        assert_eq!(f.sent.borrow().len(), 1);
        // the army stands elsewhere now: the standing level applies
        f.replies.insert("hoi4_supply", sup(80.0, 66));
        t += 7 * DAY;
        let out = logistics_step(&mut state, &f, &plan, "l", t)
            .unwrap()
            .unwrap();
        assert!(out.contains("2 -> 1 (standing level)"), "{out}");
    }

    #[test]
    fn an_operation_and_a_starving_army_get_full_trucks_a_quiet_one_gives_them_back() {
        let plan = json!({"logistics": {"hubs": true}, "war": {"supply_floor": 50, "motorization": 1},
            "operations": [{"id": "op_east", "supply": {"motorization": 2},
                "formations": [{"army": "Ost"}]}]});
        let mut state = State::default();
        state.done.insert("op:op_east:prep".into(), START);
        let ops = operation_armies(&state, &plan);
        let wants = hub_wants(&plan, &roster(), &supply(), &ops);
        let got: Vec<(&str, u64, u64)> = wants
            .iter()
            .map(|w| (w.army.as_str(), w.level, w.wanted))
            .collect();
        // Sud starves (30% < 50%): full; Ost: its operation is under way; West is quiet and
        // goes back to the standing level; Nord attacks and keeps its trucks
        // (raises before lowerings; equal truck needs keep the roster order)
        assert_eq!(got, vec![("Ost", 1, 2), ("Sud", 0, 2), ("West", 2, 1)]);
        assert_eq!(
            wants[0].trucks,
            Some(60.0),
            "two states, half a hub's cost each"
        );
        assert_eq!(wants[1].trucks, Some(60.0), "one state, two levels");
        // the cost is the game's as loaded (a mod's 40 a hub), and unread it is no number
        let mut modded = supply();
        modded["defines"]["SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST"] = json!(40.0);
        let wants = hub_wants(&plan, &roster(), &modded, &ops);
        assert_eq!(wants[0].trucks, Some(40.0));
        let mut unread = supply();
        unread.as_object_mut().unwrap().remove("defines");
        let wants = hub_wants(&plan, &roster(), &unread, &ops);
        assert_eq!(wants[0].trucks, None);
        // the production response counts the raises' trucks (lowerings give none back here)
        assert_eq!(
            hub_raise_trucks(&state, &plan, &roster(), &supply()),
            Some(120.0)
        );
        // a plan that says nothing still feeds the starving army (Sud, one state, two levels);
        // only `logistics.hubs: false` asks nothing
        assert_eq!(
            hub_raise_trucks(&state, &json!({}), &roster(), &supply()),
            Some(60.0)
        );
        assert_eq!(
            hub_raise_trucks(
                &state,
                &json!({"logistics": {"hubs": false}}),
                &roster(),
                &supply()
            ),
            None
        );
        // an ended operation asks nothing
        state.done.insert("op:op_east:end".into(), START);
        let ops = operation_armies(&state, &plan);
        assert!(hub_wants(&plan, &roster(), &supply(), &ops)
            .iter()
            .all(|w| w.army != "Ost"));
    }

    #[test]
    fn an_operation_that_names_its_trucks_gets_them_by_the_armies_game_names() {
        // t1939n (27 Nov 2026): op_lowlands asked for level 2, the plan had no `logistics`, the
        // formations were named by their plan roles, and every army stood at 0
        let plan = json!({"operations": [{"id": "op_west", "supply": {"motorization": 2},
            "formations": [{"army": "Armee Pommern"}]}]});
        assert!(hubs_on(&plan));
        assert!(!hubs_on(&json!({"logistics": {"hubs": false},
            "operations": [{"id": "x", "supply": {"motorization": 2}}]})));
        // a plan that says nothing keeps the rule on: what it raises is judged from the reads
        assert!(hubs_on(&json!({"operations": [{"id": "x"}]})));
        assert!(hubs_on(&json!({})));
        let mut state = State::default();
        state.done.insert("op:op_west:prep".into(), START);
        state.layout.insert("Armee Pommern".into(), "Ost".into());
        state
            .layout
            .insert("echelon:op_west:Ost".into(), "Sud".into());
        let ops = operation_armies(&state, &plan);
        assert_eq!(ops.get("Ost"), Some(&(2, "op_west".to_string())));
        assert_eq!(ops.get("Sud"), Some(&(2, "op_west".to_string())));
        assert!(!ops.contains_key("Armee Pommern"));
    }

    #[test]
    fn a_raise_waits_for_the_trucks_and_says_how_many_are_missing() {
        let plan = json!({"logistics": {"hubs": true}, "war": {"supply_floor": 50}});
        let fake = Fake {
            replies: BTreeMap::from([
                (
                    "hoi4_armies",
                    json!({"armies": [{"army": "Sud", "motorization": 0}]}),
                ),
                ("hoi4_supply", supply()),
                (
                    "hoi4_stockpile",
                    json!({"equipment": [
                    {"archetype": "motorized_equipment", "stockpile": 20.0}]}),
                ),
            ]),
            sent: RefCell::new(Vec::new()),
        };
        let mut state = State::default();
        assert_eq!(
            hubs_step(&mut state, &fake, &plan, "l", START).unwrap(),
            None
        );
        assert!(fake.sent.borrow().is_empty());
        let note = super::super::plan_manage::digest(&state).unwrap()["logistics"].to_string();
        assert!(
            note.contains("needs about 60 trucks, 20 in stock"),
            "{note}"
        );
        // with the trucks in stock the hub is motorised
        let fake = Fake {
            replies: BTreeMap::from([
                (
                    "hoi4_armies",
                    json!({"armies": [{"army": "Sud", "motorization": 0}]}),
                ),
                ("hoi4_supply", supply()),
                (
                    "hoi4_stockpile",
                    json!({"equipment": [
                    {"archetype": "motorized_equipment", "stockpile": 300.0}]}),
                ),
            ]),
            sent: RefCell::new(Vec::new()),
        };
        let line = hubs_step(&mut state, &fake, &plan, "l", START + DAY)
            .unwrap()
            .unwrap();
        assert!(line.contains("Sud hub motorization 0 -> 2"), "{line}");
        let sent = fake.sent.borrow();
        assert_eq!(sent[0].0, "hoi4_army_motorization");
        assert_eq!(sent[0].1["level"], 2);
    }

    #[test]
    fn a_train_line_opens_when_nothing_makes_trains_and_a_full_economy_frees_one_factory() {
        // owner, 27 Nov 2026: "put one mil on trains in the beginning"; t1939n had no
        // `logistics` key, no train line all war, and every factory on a line
        let stock = |lines: u64| json!({"equipment": [{"archetype": "train_equipment", "stockpile": 71.0, "production_lines": lines}]});
        let lines = json!({"lines": [
            {"line_kind": "military", "entry_index": 0, "equipment_id": "infantry_equipment_2",
             "factory_counters": {"requested_factories_raw_signed": 18}},
            {"line_kind": "military", "entry_index": 1, "equipment_id": "artillery_equipment_1",
             "factory_counters": {"requested_factories_raw_signed": 2}}]});
        let economy = |total: i64| json!({"factory_trigger_count": {"military": total}});
        let fake = |total: i64, n: u64| Fake {
            replies: BTreeMap::from([
                ("hoi4_stockpile", stock(n)),
                ("hoi4_production_lines", lines.clone()),
                ("hoi4_economy", economy(total)),
            ]),
            sent: RefCell::new(Vec::new()),
        };
        // every factory on a line: one leaves the largest line, then the train line opens
        let f = fake(20, 0);
        let mut state = State::default();
        let line = logistics_step(&mut state, &f, &json!({}), "l", START)
            .unwrap()
            .unwrap();
        assert!(
            line.contains("1 from infantry_equipment_2, 18 -> 17"),
            "{line}"
        );
        let sent = f.sent.borrow();
        assert_eq!(sent[0].0, "hoi4_production_set");
        assert_eq!(sent[0].1["factories"], 17);
        assert_eq!(sent[1].0, "hoi4_production_add");
        assert_eq!(sent[1].1["equipment"], "train_equipment");
        drop(sent);
        // an idle factory: no line gives one
        let f = fake(21, 0);
        let mut state = State::default();
        logistics_step(&mut state, &f, &json!({}), "l", START)
            .unwrap()
            .unwrap();
        assert_eq!(f.sent.borrow().len(), 1);
        // a line already makes trains, or the plan declines it: nothing sent, a reason noted
        let f = fake(20, 1);
        let mut state = State::default();
        // (the hubs off here: their own note would stand in the train line's place)
        assert_eq!(
            logistics_step(
                &mut state,
                &f,
                &json!({"logistics": {"hubs": false}}),
                "l",
                START
            )
            .unwrap(),
            None
        );
        assert!(f.sent.borrow().is_empty());
        let note = super::super::plan_manage::digest(&state).unwrap()["logistics"].to_string();
        assert!(note.contains("a line makes them"), "{note}");
        // g126b: a train line opened this tick (no output yet, the stockpile counts none) is
        // seen in the production list: no second line
        let listed = json!({"lines": [
            {"line_kind": "military", "entry_index": 0, "equipment_id": "infantry_equipment_2",
             "factory_counters": {"requested_factories_raw_signed": 18}},
            {"line_kind": "military", "entry_index": 2, "equipment_id": "train_equipment_1",
             "factory_counters": {"requested_factories_raw_signed": 1}}]});
        let f = Fake {
            replies: BTreeMap::from([
                ("hoi4_stockpile", stock(0)),
                ("hoi4_production_lines", listed),
                ("hoi4_economy", economy(20)),
            ]),
            sent: RefCell::new(Vec::new()),
        };
        assert_eq!(
            logistics_step(&mut State::default(), &f, &json!({}), "l", START).unwrap(),
            None
        );
        assert!(f.sent.borrow().is_empty());
        let f = fake(20, 0);
        let off = json!({"logistics": {"trains": false}});
        assert_eq!(
            logistics_step(&mut State::default(), &f, &off, "l", START).unwrap(),
            None
        );
        assert!(f.sent.borrow().is_empty());
    }
}
