//! Airborne (plan key `airborne`): a standing opportunity rule for the paratroopers.
//!
//! {"army":"<the paratrooper army>","from_states":[air base states]?,"targets":[{"province","state","why"?,
//!  "when"?}],"min_air_share":0.7,"link_up_km":300,"cooldown_days":14,"min_transports":50,
//!  "transports_per_division":45,"enabled"?}
//! The plan's `drops[]` rows ({"target_province","target_state","when"?}) are read as targets after `targets[]`;
//! `raids[]` (the raid rows, each with its own rule switch) are not drops and are not read here.
//!
//! At war, once a day, while the transport planes carry the army (at least min_transports and transports_per_division
//! a division: the game's MIN_PLANE_COUNT_PARADROP and BASE_UNIT_WEIGHT_IN_TRANSPORT_PLANES, which the strategist
//! copies from the defines of the game and mod in use): the first target whose `when` holds, which a transport wing reaches from one of the own air
//! bases (the transport variant's air range against the distance between the base state's centre and the target
//! state's, at hoi4_air km_per_pixel), whose region the enemy does not hold in the air (the region window's estimate
//! of the enemy share, hoi4_air_region_probe, at most 1 - min_air_share; an unread region waits; one window a turn,
//! each read kept a week), gets hoi4_paradrop with the army; then the rule rests `cooldown_days`. FAIR (the plan's
//! mode): the target must lie within `link_up_km` of one of our battles, a drop the front can reach (MX12 bans capital
//! snipes without a supportable operation, MX43 the retreat trick); META lifts it. The game's own checks
//! (paratroopers, transports, PARADROP_AIR_SUPERIORITY_RATIO) still decide. The strategist writes the targets
//! (victory points, ports, air fields) from the game files for any country; a roleplay goal switches the rule off
//! (`enabled: false`). Drops are off by default in FAIR (the owner's rule of 28 Nov) and on in META; in FAIR a player's
//! request (`roleplay_request: true`) turns them on. hoi4_paradrop itself is off in auto until S21-PARADROP passes.
//!
//! Seat 301: staging, in peace and at war while a drop is ahead (one order every 3 days): the army is formed from the
//! divisions of its templates (`templates`, its army_layout row, the training rows that name it) and bound to its
//! hint; transport wings (`transport_type`, default "transport") are rebased to the from_states base holding most of
//! them, or founded there from reserve planes (hoi4_air_wing_create `transport_aircraft`, default "transport"); the
//! army marches to that base's state. Each drop is tried ONCE: taken, refused or failed, the target is logged and
//! skipped; the tool's own refusals (paradrop_unvalidated, in_process_unavailable, a FAIR rule) end the rule for the
//! run. No operation gate waits for a drop.

use std::collections::{HashMap, HashSet};

use serde_json::{json, Value};

use super::{list, text, GameHour, State, Tools, DAY};
use crate::error::Result;

/// A drop candidate.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Target {
    pub province: i64,
    pub state: i64,
    pub region: Option<i64>,
}

fn km(centers: &HashMap<i32, (f64, f64)>, scale: f64, a: i64, b: i64) -> Option<f64> {
    let p = centers.get(&(a as i32))?;
    let q = centers.get(&(b as i32))?;
    Some(((p.0 - q.0).powi(2) + (p.1 - q.1).powi(2)).sqrt() * scale)
}

/// What a drop is judged by.
pub(super) struct Sky<'a> {
    pub centers: &'a HashMap<i32, (f64, f64)>,
    pub km_per_pixel: f64,
    pub transport_km: f64,
    /// Enemy share of the air per region (the region window's estimate).
    pub enemy_share: &'a HashMap<i64, f64>,
    pub battle_states: &'a [i64],
    pub min_air_share: f64,
    /// FAIR: the most a target may lie from our nearest battle; None in META.
    pub link_up_km: Option<f64>,
}

/// The first target that passes, with the departure state; and the reasons the others did not.
pub(super) fn pick_drop(
    targets: &[Target],
    bases: &[i64],
    sky: &Sky<'_>,
) -> (Option<(Target, i64)>, Vec<String>) {
    let mut why = Vec::new();
    for t in targets {
        let Some((d, base)) = bases
            .iter()
            .filter_map(|b| km(sky.centers, sky.km_per_pixel, *b, t.state).map(|d| (d, *b)))
            .min_by(|a, b| a.0.total_cmp(&b.0))
        else {
            why.push(format!(
                "province {}: no base or target position",
                t.province
            ));
            continue;
        };
        if d > sky.transport_km {
            why.push(format!(
                "province {}: {d:.0} km from state {base}, transports reach {:.0}",
                t.province, sky.transport_km
            ));
            continue;
        }
        match t.region.and_then(|r| sky.enemy_share.get(&r)) {
            None => {
                why.push(format!(
                    "province {}: the air over its region is not read",
                    t.province
                ));
                continue;
            }
            Some(e) if 1.0 - e < sky.min_air_share => {
                why.push(format!(
                    "province {}: our air share {:.0}% below {:.0}%",
                    t.province,
                    (1.0 - e) * 100.0,
                    sky.min_air_share * 100.0
                ));
                continue;
            }
            _ => {}
        }
        if let Some(link) = sky.link_up_km {
            let near = sky
                .battle_states
                .iter()
                .filter_map(|s| km(sky.centers, sky.km_per_pixel, *s, t.state))
                .fold(f64::MAX, f64::min);
            if near > link {
                why.push(format!(
                    "province {}: {near:.0} km from our nearest battle (FAIR: a drop the front can reach, {link:.0} km)",
                    t.province
                ));
                continue;
            }
        }
        return (Some((t.clone(), base)), why);
    }
    (None, why)
}

/// Whether the rule may drop: the plan's rule sets decide (fair_guard `paradrops`: off by default in FAIR, on in META,
/// on when `_rules.roleplay.paradrops` is true and the multiplayer rules do not forbid it); `roleplay_request` on the
/// rule itself also turns drops on in FAIR.
pub(super) fn drops_allowed(run: &crate::fair_guard::Run, cfg: &Value) -> bool {
    run.allows("paradrops")
        || (cfg["roleplay_request"].as_bool() == Some(true)
            && run
                .switches
                .get("paradrops")
                .is_none_or(|(_, layer)| *layer != "multiplayer"))
}

/// Transport planes a drop of `divisions` needs: the game's minimum, else the weight of each division.
pub(super) fn transports_needed(divisions: u64, min: u64, per_division: u64) -> u64 {
    (divisions * per_division).max(min)
}

/// The army the rule drops: the layout's army for the `army` hint once one is bound, else the
/// name as written.
pub(super) fn army_of(state: &State, cfg: &Value) -> String {
    let hint = text(&cfg["army"]);
    state
        .layout
        .get(hint)
        .filter(|a| !a.is_empty())
        .cloned()
        .unwrap_or_else(|| hint.to_string())
}

/// Whether `army` is the plan's airborne army (it gets a general whatever its size).
pub(super) fn is_airborne_army(state: &State, plan: &Value, army: &str) -> bool {
    let cfg = &plan["airborne"];
    cfg.is_object()
        && cfg["enabled"] != json!(false)
        && !text(&cfg["army"]).is_empty()
        && army_of(state, cfg) == army
}

/// The templates the airborne army is made of: the rule's `templates`, the army_layout row
/// whose name_hint is the army, and the training rows that send their divisions to it.
pub(super) fn airborne_templates(plan: &Value, hint: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |t: &str| {
        if !t.is_empty() && !out.iter().any(|o| o == t) {
            out.push(t.to_string());
        }
    };
    for t in list(&plan["airborne"], "templates") {
        add(text(t));
    }
    for e in list(plan, "army_layout")
        .iter()
        .filter(|e| text(&e["name_hint"]) == hint)
    {
        for t in list(e, "templates") {
            add(text(t));
        }
    }
    let rows: Vec<&Value> = match &plan["training"] {
        Value::Array(a) => a.iter().collect(),
        v @ Value::Object(_) => vec![v],
        _ => Vec::new(),
    };
    for r in rows {
        if list(r, "armies").iter().any(|a| text(a) == hint) {
            add(text(&r["template"]));
        }
    }
    out
}

/// What forms the airborne army, from the divisions of its templates: (army, ids) groups.
#[derive(Debug, PartialEq)]
pub(super) enum Form {
    /// An army holding only them and no other role: it becomes the airborne army.
    Bind(String),
    /// Out of a larger army into a new one.
    Carve(String, Vec<String>),
    /// Loose in a state where every loose division is one of them: a new army there.
    Create(i64),
    /// Nothing to do now, and why.
    Wait(String),
}

/// The way to the airborne army (pure). `divisions`: (id, template, army or "", state);
/// `sizes`: divisions per army; `loose_in`: loose divisions per state; `taken`: armies other
/// roles hold.
pub(super) fn form_choice(
    templates: &[String],
    divisions: &[(String, String, String, i64)],
    sizes: &HashMap<String, u64>,
    loose_in: &HashMap<i64, u64>,
    taken: &[String],
) -> Form {
    let ours: Vec<&(String, String, String, i64)> = divisions
        .iter()
        .filter(|d| templates.contains(&d.1))
        .collect();
    if ours.is_empty() {
        return Form::Wait(format!("no division of {} yet", templates.join(", ")));
    }
    let mut by_army: Vec<(String, Vec<String>)> = Vec::new();
    for d in ours.iter().filter(|d| !d.2.is_empty()) {
        match by_army.iter_mut().find(|(a, _)| *a == d.2) {
            Some((_, ids)) => ids.push(d.0.clone()),
            None => by_army.push((d.2.clone(), vec![d.0.clone()])),
        }
    }
    if let Some((a, _)) = by_army
        .iter()
        .find(|(a, ids)| sizes.get(a) == Some(&(ids.len() as u64)) && !taken.contains(a))
    {
        return Form::Bind(a.clone());
    }
    if let Some((a, ids)) = by_army
        .iter()
        .find(|(a, ids)| sizes.get(a).is_some_and(|n| *n > ids.len() as u64))
    {
        return Form::Carve(a.clone(), ids.iter().take(18).cloned().collect());
    }
    let mut loose: HashMap<i64, u64> = HashMap::new();
    for d in ours.iter().filter(|d| d.2.is_empty()) {
        *loose.entry(d.3).or_default() += 1;
    }
    let mut states: Vec<(i64, u64)> = loose.into_iter().collect();
    states.sort();
    if let Some((s, _)) = states
        .iter()
        .find(|(s, n)| *s > 0 && loose_in.get(s) == Some(n))
    {
        return Form::Create(*s);
    }
    Form::Wait(format!(
        "{} division(s) of {} stand loose beside other loose divisions or in another role's army: the trainee route or the gather moves them first",
        ours.len(),
        templates.join(", ")
    ))
}

/// The transport staging (pure): the wings to rebase to the drop base, or the reserve planes to
/// found a wing with there. `wings`: (name, planes, base state, in transfer); `bases`: (state,
/// free room) of the rule's own air bases in `from_states` order.
#[derive(Debug, PartialEq)]
pub(super) enum Lift {
    Rebase(Vec<String>, i64),
    Found(i64, i64),
    Ready(i64),
    Wait(String),
}

pub(super) fn lift_choice(
    wings: &[(String, i64, i64, bool)],
    bases: &[(i64, i64)],
    reserve: i64,
    need: i64,
) -> Lift {
    let Some(first) = bases.first() else {
        return Lift::Wait("no own air base in the rule's from_states".into());
    };
    let at = |s: i64| -> i64 { wings.iter().filter(|w| w.2 == s).map(|w| w.1).sum::<i64>() };
    // the drop base: the one holding most transports already, else the roomiest
    let dest = bases
        .iter()
        .max_by_key(|(s, free)| (at(*s), *free))
        .map_or(first.0, |b| b.0);
    let here = at(dest);
    if here >= need {
        return Lift::Ready(dest);
    }
    let free = bases.iter().find(|b| b.0 == dest).map_or(0, |b| b.1);
    let mut room = free;
    let away: Vec<String> = wings
        .iter()
        .filter(|w| w.2 != dest && !w.3)
        .filter(|w| {
            let fits = w.1 <= room;
            if fits {
                room -= w.1;
            }
            fits
        })
        .map(|w| w.0.clone())
        .take(24)
        .collect();
    if !away.is_empty() {
        return Lift::Rebase(away, dest);
    }
    let moving: i64 = wings.iter().filter(|w| w.3).map(|w| w.1).sum();
    let short = need - here - moving;
    if short <= 0 {
        return Lift::Wait(format!(
            "{moving} transport planes on their way to state {dest}"
        ));
    }
    let take = short.min(100);
    if reserve >= take && free >= take {
        return Lift::Found(dest, take);
    }
    Lift::Wait(format!(
        "{here} transport planes at state {dest}, {need} needed: {reserve} in reserve (a wing of {take} wanted), {free} free room there"
    ))
}

/// Staging, in peace and at war while a drop is still ahead (one order a call, every 3 days):
/// the airborne army is formed from its templates' divisions (and bound to its layout hint),
/// transport wings are rebased to the drop base (the from_states base holding most of them) or
/// founded there from reserve planes, and the army marches to that base's state. A refusal is
/// logged; the next try waits 3 days and LAYOUT_TRIES failures end that part for the run.
fn stage(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Option<String> {
    let cfg = &plan["airborne"];
    if state.skipped(now, "airborne", "stage") {
        return None;
    }
    state.skip(now, "airborne", "stage", 3 * DAY);
    let hint = text(&cfg["army"]).to_string();
    let roster = tools.call("hoi4_armies", &json!({"threat": false})).ok()?;
    let sizes: HashMap<String, u64> = list(&roster, "armies")
        .iter()
        .map(|a| {
            (
                text(&a["army"]).to_string(),
                a["division_count"].as_u64().unwrap_or(0),
            )
        })
        .collect();
    let mut army = army_of(state, cfg);
    let mut notes: Vec<String> = Vec::new();
    if sizes.get(&army).copied().unwrap_or(0) == 0 && !state.done.contains_key("airborne:noarmy") {
        let templates = airborne_templates(plan, &hint);
        if templates.is_empty() {
            super::plan_manage::note(
                state,
                "airborne",
                format!("{hint}: no template names its divisions (airborne.templates, its army_layout row or a training row)"),
            );
            return None;
        }
        let supply = tools.call("hoi4_supply", &json!({})).ok()?;
        let divisions: Vec<(String, String, String, i64)> = list(&supply, "divisions")
            .iter()
            .filter_map(|d| {
                Some((
                    d["id"].as_str()?.to_string(),
                    text(&d["template"]).to_string(),
                    text(&d["army"]).to_string(),
                    d["state_id"].as_i64().unwrap_or(0),
                ))
            })
            .collect();
        let loose_in: HashMap<i64, u64> = list(&roster, "unassigned_by_state")
            .iter()
            .filter_map(|r| Some((r["state_id"].as_i64()?, r["divisions"].as_u64()?)))
            .collect();
        let taken: Vec<String> = state
            .layout
            .iter()
            .filter(|(h, a)| **h != hint && !a.is_empty())
            .map(|(_, a)| a.clone())
            .collect();
        let before: HashSet<String> = sizes.keys().cloned().collect();
        let choice = form_choice(&templates, &divisions, &sizes, &loose_in, &taken);
        let (sent, what) = match &choice {
            Form::Bind(a) => {
                state.layout.insert(hint.clone(), a.clone());
                return Some(format!(
                    "airborne: {a} is {hint} (all its divisions are {})",
                    templates.join(", ")
                ));
            }
            Form::Wait(why) => {
                // nothing trained yet: read again in 10 days, not every 3
                state.skip(now, "airborne", "stage", 10 * DAY);
                super::plan_manage::note(state, "airborne", format!("{hint}: {why}"));
                return None;
            }
            Form::Carve(from, ids) => {
                // the rule's own carve: the paratroopers leave whatever army the trainee route or
                // the gather put them in (an operation's too: they are not its to attack with)
                let was = state.op_acting;
                state.op_acting = true;
                let r = state.act(
                    tools,
                    lease,
                    "hoi4_army_detach",
                    json!({"army": from, "divisions": ids}),
                    "ab",
                );
                state.op_acting = was;
                (r, format!("{} division(s) out of {from}", ids.len()))
            }
            Form::Create(s) => (
                state.act(
                    tools,
                    lease,
                    "hoi4_army_create",
                    json!({"state_id": s}),
                    "ab",
                ),
                format!("a new army of the loose division(s) in state {s}"),
            ),
        };
        let (ok, why) = sent.unwrap_or_else(|e| (false, e.to_string()));
        if ok {
            let taken: HashSet<String> = taken.into_iter().collect();
            if let Ok(Some(new)) = super::new_army(tools, &before, &taken) {
                state.layout.insert(hint.clone(), new.clone());
                return Some(format!("airborne: {what} -> {new} ({hint}): true {why}"));
            }
            return Some(format!(
                "airborne: {what} for {hint}: true {why} (no new army seen yet)"
            ));
        }
        if !super::held_back(&why) && super::layout_failed(state, &format!("airborne:{hint}")) {
            state.done.insert("airborne:noarmy".into(), now);
            return Some(format!(
                "airborne: {hint} not formed after {} refusals ({why}); no drop this run",
                super::LAYOUT_TRIES
            ));
        }
        return Some(format!("airborne: {what} for {hint}: false {why}"));
    } else if sizes.get(&army).copied().unwrap_or(0) == 0 {
        notes.push(format!("{hint}: not formed (given up)"));
        army.clear();
    }
    // the lift: transports at one of the rule's air bases, enough for the army
    let Ok(air) = tools.call("hoi4_air", &json!({})) else {
        return None;
    };
    let kind = cfg["transport_type"]
        .as_str()
        .unwrap_or("transport")
        .to_lowercase();
    let wings: Vec<(String, i64, i64, bool)> = list(&air, "wings")
        .iter()
        .filter(|w| text(&w["aircraft_type"]).to_lowercase().contains(&kind))
        .map(|w| {
            (
                text(&w["wing"]).to_string(),
                w["aircraft"].as_i64().unwrap_or(0),
                w["air_base"]["state_id"].as_i64().unwrap_or(0),
                !w["transfer_to_base_id"].is_null(),
            )
        })
        .collect();
    let wanted = super::ints(&cfg["from_states"]);
    let bases: Vec<(i64, i64)> = wanted
        .iter()
        .filter_map(|s| {
            list(&air, "air_bases")
                .iter()
                .find(|b| b["state_id"].as_i64() == Some(*s))
                .map(|b| (*s, b["free"].as_i64().unwrap_or(0)))
        })
        .collect();
    let divisions = sizes.get(&army).copied().unwrap_or(0).max(1);
    let weight = if army.is_empty() {
        None
    } else {
        lift_read(tools, &army).weight
    };
    let need = lift_need(cfg, divisions, weight) as i64;
    let reserve: i64 = tools
        .call("hoi4_stockpile", &json!({}))
        .map(|s| {
            list(&s, "equipment")
                .iter()
                .filter(|r| text(&r["archetype"]).to_lowercase().contains(&kind))
                .filter_map(|r| r["stockpile"].as_f64())
                .sum::<f64>()
                .floor() as i64
        })
        .unwrap_or(0);
    let lift = lift_choice(&wings, &bases, reserve, need);
    let (tool, args, what) = match &lift {
        Lift::Rebase(names, s) => (
            "hoi4_air_rebase",
            json!({"wings": names, "state_id": s}),
            format!("transport wing(s) {} to state {s}", names.join(", ")),
        ),
        Lift::Found(s, n) => (
            "hoi4_air_wing_create",
            json!({"state_id": s, "aircraft": cfg["transport_aircraft"].as_str().unwrap_or("transport")}),
            format!("a transport wing of {n} reserve planes at state {s}"),
        ),
        Lift::Wait(why) => {
            notes.push(why.clone());
            ("", Value::Null, String::new())
        }
        Lift::Ready(s) => {
            // the army waits at the drop base's state
            let main = list(&roster, "armies")
                .iter()
                .find(|a| text(&a["army"]) == army)
                .and_then(|a| a["main_state"].as_i64());
            if army.is_empty() || main == Some(*s) || main.is_none() {
                notes.push(format!("{need} transport planes ready at state {s}"));
                ("", Value::Null, String::new())
            } else {
                (
                    "hoi4_army_move",
                    json!({"army": army, "state_id": s}),
                    format!("{army} to the drop base's state {s}"),
                )
            }
        }
    };
    if tool.is_empty() {
        super::plan_manage::note(state, "airborne", notes.join("; "));
        return None;
    }
    let key = format!("airborne:{tool}");
    if state.done.contains_key(&format!("{key}:off")) {
        return None;
    }
    if tool == "hoi4_army_move" && state.skipped(now, "airborne", "march") {
        return None;
    }
    let (ok, why) = state
        .act(tools, lease, tool, args, "ab")
        .unwrap_or_else(|e| (false, e.to_string()));
    if ok && tool == "hoi4_army_move" {
        state.skip(now, "airborne", "march", 20 * DAY);
    }
    if !ok && !super::held_back(&why) && super::layout_failed(state, &key) {
        state.done.insert(format!("{key}:off"), now);
        return Some(format!(
            "airborne: {what}: false {why} (given up for the run)"
        ));
    }
    Some(format!("airborne: {what}: {ok} {why}"))
}

/// The army's divisions as the drop sees them: their summed template weight (hoi4_template_get
/// totals.weight; None when a template is unread) and the provinces they stand in.
pub(super) struct LiftRead {
    pub weight: Option<f64>,
    pub provinces: Vec<i64>,
}

fn lift_read(tools: &dyn Tools, army: &str) -> LiftRead {
    let mut out = LiftRead {
        weight: None,
        provinces: Vec::new(),
    };
    let Ok(sup) = tools.call("hoi4_supply", &json!({"army": army})) else {
        return out;
    };
    let mut cache: HashMap<String, Option<f64>> = HashMap::new();
    let mut sum = Some(0.0);
    let mut n = 0;
    for d in list(&sup, "divisions")
        .iter()
        .filter(|d| text(&d["army"]) == army)
    {
        n += 1;
        if let Some(p) = d["province_id"].as_i64() {
            out.provinces.push(p);
        }
        let t = text(&d["template"]).to_string();
        let w = *cache.entry(t.clone()).or_insert_with(|| {
            tools
                .call("hoi4_template_get", &json!({"template": t}))
                .ok()
                .and_then(|v| {
                    list(&v, "templates")
                        .first()
                        .and_then(|x| x["totals"]["weight"].as_f64())
                })
        });
        sum = sum.zip(w).map(|(a, b)| a + b);
    }
    out.weight = sum.filter(|_| n > 0);
    out
}

/// Transport planes a drop needs: the divisions' weight x `transports_per_weight` (the game's
/// BASE_UNIT_WEIGHT_IN_TRANSPORT_PLANES, 45), at least `min_transports` (MIN_PLANE_COUNT_PARADROP,
/// 50); unread weight: `transports_per_division` a division.
pub(super) fn lift_need(cfg: &Value, divisions: u64, weight: Option<f64>) -> u64 {
    let min = cfg["min_transports"].as_u64().unwrap_or(50);
    match weight.filter(|w| *w > 0.0) {
        Some(w) => {
            ((w * cfg["transports_per_weight"].as_f64().unwrap_or(45.0)).ceil() as u64).max(min)
        }
        None => transports_needed(
            divisions,
            min,
            cfg["transports_per_division"].as_u64().unwrap_or(45),
        ),
    }
}

/// The own fighter wings that may fly air superiority over region `r` for a drop: fighters
/// (`fighter_type`, default the vanilla small_plane_airframe), not over `r` already, not in
/// transfer, attached to no army.
/// The strategic regions the game's paradrop check names as short of the air share (its line
/// "... Air Superiority in next strategic regions: A, B"), as region ids by their names in
/// hoi4_air_regions (the same localisation). Empty when the text names none.
pub(super) fn path_regions(tools: &dyn Tools, says: &str) -> Vec<i64> {
    let Some((_, tail)) = says.rsplit_once(':') else {
        return Vec::new();
    };
    let names: Vec<String> = tail
        .split([',', '|'])
        .map(|n| n.trim().to_lowercase())
        .filter(|n| !n.is_empty())
        .collect();
    if names.is_empty() {
        return Vec::new();
    }
    let regions = tools
        .call("hoi4_air_regions", &json!({}))
        .unwrap_or(Value::Null);
    let mut out: Vec<i64> = Vec::new();
    for n in &names {
        if let Some(id) = list(&regions, "regions")
            .iter()
            .find(|r| text(&r["name"]).to_lowercase() == *n)
            .and_then(|r| r["region_id"].as_i64())
        {
            if !out.contains(&id) {
                out.push(id);
            }
        }
    }
    out
}

/// Our free fighter wings shared over several regions (round robin by name), one air superiority
/// order per region for the wings not already there (every 3 days at most).
fn raise_air_over(
    state: &mut State,
    tools: &dyn Tools,
    cfg: &Value,
    air: &Value,
    regions: &[i64],
    lease: &str,
    now: GameHour,
) -> Option<String> {
    if regions.is_empty() || state.skipped(now, "airborne", "air") {
        return None;
    }
    state.skip(now, "airborne", "air", 3 * DAY);
    let plan = share_fighters(air, cfg, regions);
    if plan.is_empty() {
        super::plan_manage::note(
            state,
            "airborne",
            format!("the air over regions {regions:?} is below the drop's ratio and no fighter wing is free"),
        );
        return None;
    }
    let mut said = Vec::new();
    for (r, wings) in plan {
        let (ok, why) = state
            .act(
                tools,
                lease,
                "hoi4_air_mission",
                json!({"wings": wings, "mission": "air_superiority", "region": r}),
                "ab",
            )
            .unwrap_or_else(|e| (false, e.to_string()));
        said.push(format!("{} to region {r}: {ok} {why}", wings.len()));
    }
    Some(format!(
        "airborne: fighters over the drop's path (the game's check names these regions): {}",
        said.join("; ")
    ))
}

/// The fighter wings each region gets: every free fighter wing (as `fighters_for`, wherever it
/// flies now) dealt round robin over `regions`; a wing already over its region is left alone.
pub(super) fn share_fighters(air: &Value, cfg: &Value, regions: &[i64]) -> Vec<(i64, Vec<String>)> {
    let kind = cfg["fighter_type"]
        .as_str()
        .unwrap_or("small_plane_airframe");
    let mut wings: Vec<(&str, Option<i64>)> = list(air, "wings")
        .iter()
        .filter(|w| text(&w["aircraft_type"]).starts_with(kind))
        .filter(|w| w["transfer_to_base_id"].is_null() && w["attached_army"].is_null())
        .map(|w| (text(&w["wing"]), w["region"]["id"].as_i64()))
        .filter(|(n, _)| !n.is_empty())
        .collect();
    wings.sort();
    let mut out: Vec<(i64, Vec<String>)> = regions.iter().map(|r| (*r, Vec::new())).collect();
    for (i, (name, now_over)) in wings.into_iter().take(48).enumerate() {
        let slot = i % regions.len();
        if now_over != Some(regions[slot]) {
            out[slot].1.push(name.to_string());
        }
    }
    out.retain(|(_, w)| !w.is_empty());
    out
}

pub(super) fn fighters_for(air: &Value, cfg: &Value, r: i64) -> Vec<String> {
    let kind = cfg["fighter_type"]
        .as_str()
        .unwrap_or("small_plane_airframe");
    list(air, "wings")
        .iter()
        .filter(|w| text(&w["aircraft_type"]).starts_with(kind))
        .filter(|w| w["region"]["id"].as_i64() != Some(r))
        .filter(|w| w["transfer_to_base_id"].is_null() && w["attached_army"].is_null())
        .map(|w| text(&w["wing"]).to_string())
        .filter(|n| !n.is_empty())
        .take(24)
        .collect()
}

/// Our fighters to air superiority over the drop's region (every 3 days at most).
fn raise_air(
    state: &mut State,
    tools: &dyn Tools,
    cfg: &Value,
    air: &Value,
    r: i64,
    lease: &str,
    now: GameHour,
) -> Option<String> {
    if state.skipped(now, "airborne", "air") {
        return None;
    }
    state.skip(now, "airborne", "air", 3 * DAY);
    let wings = fighters_for(air, cfg, r);
    if wings.is_empty() {
        super::plan_manage::note(
            state,
            "airborne",
            format!("the air over region {r} is below the drop's ratio and no free fighter wing is left"),
        );
        return None;
    }
    let (ok, why) = state
        .act(
            tools,
            lease,
            "hoi4_air_mission",
            json!({"wings": wings, "mission": "air_superiority", "region": r}),
            "ab",
        )
        .unwrap_or_else(|e| (false, e.to_string()));
    Some(format!(
        "airborne: {} fighter wing(s) to air superiority over region {r} (the drop needs the game's ratio there): {ok} {why}",
        wings.len()
    ))
}

/// A posted drop prepares (NAir.AIR_INVASION_PREPARE_DAYS, 7) and leaves only while the air over
/// its target holds the game's ratio: for 14 days after the order, every 3 days the region is
/// read and our fighters go there when it is short; the order's state is noted.
fn watch(
    state: &mut State,
    tools: &dyn Tools,
    cfg: &Value,
    lease: &str,
    now: GameHour,
) -> Option<String> {
    let open: Vec<(i64, i64)> = state
        .done
        .iter()
        .filter(|(_, at)| now.saturating_sub(**at) < 14 * DAY)
        .filter_map(|(k, _)| {
            let mut it = k.strip_prefix("airborne:watch:")?.split(':');
            Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?))
        })
        .collect();
    let (p, s) = *open.first()?;
    if state.skipped(now, "airborne", "watch") {
        return None;
    }
    state.skip(now, "airborne", "watch", 3 * DAY);
    let army = army_of(state, cfg);
    let row = tools
        .call("hoi4_armies", &json!({}))
        .ok()
        .and_then(|v| {
            list(&v, "armies")
                .iter()
                .find(|a| text(&a["army"]) == army)
                .cloned()
        })
        .unwrap_or(Value::Null);
    let order = list(&row, "plan")
        .iter()
        .find(|o| text(&o["kind"]) == "paradrop")
        .cloned();
    let lift = lift_read(tools, &army);
    // the game's own verdict (the plan button's tooltip, read in-process): what the order waits for
    let ready = order.as_ref().and_then(|o| o["ready"].as_bool());
    let says = order
        .as_ref()
        .map(|o| text(&o["game_says"]).to_string())
        .unwrap_or_default();
    super::plan_manage::note(
        state,
        "airborne",
        format!(
            "drop on {p}: {army} order {} executing {}, divisions in provinces {:?}; the game: ready {} '{}'",
            order.as_ref().map_or(json!(null), |o| o["id"].clone()),
            order
                .as_ref()
                .map_or(json!(null), |o| o["executing"].clone()),
            lift.provinces,
            ready.map_or("unread".to_string(), |r| r.to_string()),
            says
        ),
    );
    if order.is_none() || lift.provinces.contains(&p) {
        // dropped (or the order is gone): nothing to hold up
        state
            .done
            .retain(|k, _| !k.starts_with(&format!("airborne:watch:{p}:")));
        return None;
    }
    if ready == Some(false) {
        // the game names the strategic regions on the path where our share is short: hold the
        // air over each of them, not only the drop's region
        let named = path_regions(tools, &says);
        if !named.is_empty() {
            let air = tools.call("hoi4_air", &json!({})).ok()?;
            state.unskip("airborne", "air");
            return raise_air_over(state, tools, cfg, &air, &named, lease, now);
        }
    }
    let r = state.regions.get(&(s as i32)).copied()?;
    let seen = tools
        .call(
            "hoi4_air_region_probe",
            &json!({"region": r.to_string(), "lease_token": lease}),
        )
        .ok()?;
    let e = seen["enemy_air_superiority_estimate"].as_f64()?;
    state.military.air_share.insert(r, (e, now));
    let min = cfg["min_air_share"].as_f64().unwrap_or(0.7).clamp(0.0, 1.0);
    if 1.0 - e >= min {
        return None;
    }
    let air = tools.call("hoi4_air", &json!({})).ok()?;
    state.unskip("airborne", "air");
    raise_air(state, tools, cfg, &air, r, lease, now)
}

/// Whether a refusal of hoi4_paradrop ends the rule for the run (the tool cannot drop here at
/// all), rather than this target alone.
pub(super) fn ends_the_rule(why: &str) -> bool {
    [
        "paradrop_unvalidated",
        "in_process_unavailable",
        "capability_unavailable",
        "fair_rule_refused",
        "tool_without_receipt",
    ]
    .iter()
    .any(|c| why.contains(c))
}

/// The lane step (plan_military LANES `airborne`). A drop is tried once: a refusal, an
/// unvalidated tool or a failed order is logged once and the target is skipped (the tool's
/// own refusals end the rule for the run); no gate of any operation waits for a drop.
pub(super) fn airborne_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    let cfg = &plan["airborne"];
    if !cfg.is_object()
        || cfg["enabled"] == json!(false)
        || state.done.contains_key("airborne:off")
        || state.skipped(now, "airborne", "x")
    {
        return Ok(None);
    }
    // the owner's rule (28 Nov): drops are off by default in FAIR, on in META, and on in FAIR when the player asks for
    // them (a roleplay request: `roleplay_request`)
    if !drops_allowed(&crate::fair_guard::Run::from_plan(plan), cfg) {
        return Ok(None);
    }
    if text(&cfg["army"]).is_empty() {
        return Ok(None);
    }
    // every drop done or skipped: nothing to stage or drop
    let pending = list(cfg, "targets")
        .iter()
        .chain(list(cfg, "drops").iter())
        .filter_map(|t| t["province"].as_i64().or(t["target_province"].as_i64()))
        .any(|p| !state.done.contains_key(&format!("airborne:{p}")));
    if let Some(line) = watch(state, tools, cfg, lease, now) {
        return Ok(Some(line));
    }
    if !pending {
        return Ok(None);
    }
    if let Some(line) = stage(state, tools, plan, lease, now) {
        return Ok(Some(line));
    }
    let army = army_of(state, cfg);
    state.skip(now, "airborne", "x", DAY);
    let Ok(wars) = tools.call("hoi4_wars", &json!({})) else {
        return Ok(None);
    };
    let enemies: Vec<String> = list(&wars["wars"], "enemies")
        .iter()
        .filter_map(|t| t.as_str().or_else(|| t["tag"].as_str()))
        .map(str::to_string)
        .collect();
    if enemies.is_empty() {
        return Ok(None);
    }
    let Ok(air) = tools.call("hoi4_air", &json!({})) else {
        return Ok(None);
    };
    let kind = cfg["transport_type"]
        .as_str()
        .unwrap_or("transport")
        .to_lowercase();
    let transports: Vec<&Value> = list(&air, "wings")
        .iter()
        .filter(|w| text(&w["aircraft_type"]).to_lowercase().contains(&kind))
        .collect();
    let transport_km = transports
        .iter()
        .filter_map(|w| w["air_range_km"].as_f64())
        .fold(0.0, f64::max);
    if transport_km <= 0.0 {
        super::plan_manage::note(
            state,
            "airborne",
            "no transport wing with a range read: no drop",
        );
        return Ok(None);
    }
    let divisions = tools
        .call("hoi4_armies", &json!({}))
        .ok()
        .and_then(|v| {
            list(&v, "armies")
                .iter()
                .find(|a| text(&a["army"]) == army)
                .and_then(|a| a["division_count"].as_u64())
        })
        .unwrap_or(0);
    // the game's need: the dropped divisions' weight x BASE_UNIT_WEIGHT_IN_TRANSPORT_PLANES, at
    // least MIN_PLANE_COUNT_PARADROP (S21 V3: 45 a division undercounted the plan's 5.2-weight
    // Fallschirmjäger-Division, 234 planes)
    let lift = lift_read(tools, &army);
    let need = lift_need(cfg, divisions, lift.weight);
    // the planes count where they stand: a drop leaves from the air base holding them
    let mut planes_at: HashMap<i64, u64> = HashMap::new();
    for w in &transports {
        if let (Some(s), Some(n)) = (w["air_base"]["state_id"].as_i64(), w["aircraft"].as_u64()) {
            *planes_at.entry(s).or_default() += n;
        }
    }
    let planes = planes_at.values().copied().max().unwrap_or(0);
    if divisions == 0 || planes < need {
        super::plan_manage::note(
            state,
            "airborne",
            format!(
                "{army}: {divisions} divisions need {need} transport planes at one air base, {planes} at the best: no drop"
            ),
        );
        return Ok(None);
    }
    let me = super::plan_operation::player(tools, plan);
    let mut tags = enemies.clone();
    tags.push(me);
    super::plan_operation::learn_centres(state, tools, &tags);
    let wanted: Vec<i64> = super::ints(&cfg["from_states"]);
    let bases: Vec<i64> = list(&air, "air_bases")
        .iter()
        .filter_map(|b| b["state_id"].as_i64())
        .filter(|s| wanted.is_empty() || wanted.contains(s))
        .filter(|s| planes_at.get(s).is_some_and(|n| *n >= need))
        .collect();
    let mut targets = Vec::new();
    // the plan's `drops[]` rows (target_province / target_state) are targets after `targets[]`
    for t in list(cfg, "targets").iter().chain(list(cfg, "drops").iter()) {
        let province = t["province"].as_i64().or(t["target_province"].as_i64());
        let st = t["state"].as_i64().or(t["target_state"].as_i64());
        let (Some(p), Some(s)) = (province, st) else {
            continue;
        };
        if state.done.contains_key(&format!("airborne:{p}")) {
            continue;
        }
        if !t["when"].is_null()
            && super::judge(state, tools, &t["when"], now) != crate::plan_predicate::Truth::True
        {
            continue;
        }
        targets.push(Target {
            province: p,
            state: s,
            region: state.regions.get(&(s as i32)).copied(),
        });
    }
    if targets.is_empty() {
        return Ok(None);
    }
    let battle_states: Vec<i64> = tools
        .call("hoi4_battles", &json!({}))
        .map(|read| {
            list(&read, "list")
                .iter()
                .filter_map(|b| b["state"].as_i64())
                .collect()
        })
        .unwrap_or_default();
    // the region window's estimate for the targets' regions: one window a turn, each read kept a week
    let mut share: HashMap<i64, f64> = HashMap::new();
    let mut probed = false;
    for t in &targets {
        let Some(r) = t.region else { continue };
        if share.contains_key(&r) {
            continue;
        }
        if let Some((e, at)) = state.military.air_share.get(&r) {
            if now.saturating_sub(*at) < super::plan_military::AIR_SHARE_FRESH {
                share.insert(r, *e);
                continue;
            }
        }
        if probed {
            continue;
        }
        probed = true;
        if let Ok(seen) = tools.call(
            "hoi4_air_region_probe",
            &json!({"region": r.to_string(), "lease_token": lease}),
        ) {
            let e = seen["enemy_air_superiority_estimate"].as_f64().or_else(|| {
                (seen["enemy_active"]["fighters"].as_f64() == Some(0.0)).then_some(0.0)
            });
            if let Some(e) = e {
                share.insert(r, e);
                state.military.air_share.insert(r, (e, now));
            }
        }
    }
    let fair = crate::fair_guard::Run::from_plan(plan).fair;
    let sky = Sky {
        centers: &state.centers,
        km_per_pixel: air["km_per_pixel"].as_f64().unwrap_or(7.114),
        transport_km,
        enemy_share: &share,
        battle_states: &battle_states,
        min_air_share: cfg["min_air_share"].as_f64().unwrap_or(0.7).clamp(0.0, 1.0),
        link_up_km: fair.then(|| cfg["link_up_km"].as_f64().unwrap_or(300.0)),
    };
    let min_air = sky.min_air_share;
    let (pick, why) = pick_drop(&targets, &bases, &sky);
    super::plan_manage::note(state, "airborne", why.join("; "));
    let Some((t, base)) = pick else {
        // the air over a target in reach is short of the game's ratio: our fighters go there
        let low = targets.iter().find_map(|t| {
            let r = t.region?;
            let e = share.get(&r)?;
            (1.0 - e < min_air).then_some(r)
        });
        if let Some(r) = low {
            return Ok(raise_air(state, tools, cfg, &air, r, lease, now));
        }
        return Ok(None);
    };
    // the game drops only divisions standing on the source air base's province: they go there first
    let base_province = list(&air, "air_bases")
        .iter()
        .find(|b| b["state_id"].as_i64() == Some(base))
        .and_then(|b| b["province"].as_i64());
    if let Some(bp) = base_province {
        if lift.provinces.iter().any(|p| *p != bp) {
            if state.skipped(now, "airborne", "onbase") {
                return Ok(None);
            }
            state.skip(now, "airborne", "onbase", DAY);
            let (ok, why) = state
                .act(
                    tools,
                    lease,
                    "hoi4_army_move",
                    json!({"army": army, "state_id": base, "province_id": bp}),
                    "ab",
                )
                .unwrap_or_else(|e| (false, e.to_string()));
            return Ok(Some(format!(
                "airborne: {army} onto the air base's province {bp} (state {base}) before the drop: {ok} {why}"
            )));
        }
    }
    let (ok, reply) = state
        .act(
            tools,
            lease,
            "hoi4_paradrop",
            json!({"army": army, "from_state": base, "target_province": t.province}),
            "pd",
        )
        .unwrap_or_else(|e| (false, e.to_string()));
    if !ok && super::held_back(&reply) {
        // the ledger did not send it: nothing was tried
        return Ok(None);
    }
    // once: a drop taken, refused or failed is not tried again on this target; the tool's own
    // refusals (unvalidated, no module, a FAIR rule) end the rule for the run
    state.done.insert(format!("airborne:{}", t.province), now);
    if ok {
        // the order prepares (AIR_INVASION_PREPARE_DAYS) and drops only while the air holds
        state
            .done
            .insert(format!("airborne:watch:{}:{}", t.province, t.state), now);
    }
    let mut line = format!(
        "airborne: {army} from state {base} onto province {}: {ok} {reply}",
        t.province
    );
    if !ok && ends_the_rule(&reply) {
        state.done.insert("airborne:off".into(), now);
        line.push_str(" (airborne drops off for the run; no operation waits for them)");
    } else if !ok {
        line.push_str(" (the target is skipped; no operation waits for it)");
    }
    let cool = cfg["cooldown_days"].as_u64().unwrap_or(14).max(1) as GameHour * DAY;
    state.skip(now, "airborne", "x", if ok { cool } else { DAY });
    Ok(Some(line))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drop_needs_reach_air_and_in_fair_a_front_to_link_up() {
        // states 1 (base) at x 0, 3 at x 100, 10 at x 100, 20 at x 300 (1 km per pixel)
        let c: HashMap<i32, (f64, f64)> = [
            (1, (0.0, 0.0)),
            (3, (100.0, 0.0)),
            (10, (100.0, 0.0)),
            (20, (300.0, 0.0)),
        ]
        .into_iter()
        .collect();
        let near = Target {
            province: 900,
            state: 3,
            region: Some(6),
        };
        let far = Target {
            province: 901,
            state: 20,
            region: Some(7),
        };
        let mut share = HashMap::new();
        share.insert(6, 0.2);
        share.insert(7, 0.1);
        let sky = |share: &HashMap<i64, f64>,
                   battles: &'static [i64],
                   link: Option<f64>|
         -> (Option<(Target, i64)>, Vec<String>) {
            let s = Sky {
                centers: &c,
                km_per_pixel: 1.0,
                transport_km: 150.0,
                enemy_share: share,
                battle_states: battles,
                min_air_share: 0.7,
                link_up_km: link,
            };
            pick_drop(&[far.clone(), near.clone()], &[1], &s)
        };
        // transports reach 150 km: the far target (300 km) is out of reach, the near one drops
        let (pick, why) = sky(&share, &[10], Some(50.0));
        assert_eq!(pick, Some((near.clone(), 1)));
        assert!(why[0].contains("transports reach"));
        // the enemy holds 40% over region 6: our 60% is below 70%
        share.insert(6, 0.4);
        assert!(sky(&share, &[10], None).0.is_none());
        // FAIR: no battle within 50 km of the target: no drop; META (None) drops
        share.insert(6, 0.1);
        let (pick, why) = sky(&share, &[20], Some(50.0));
        assert!(pick.is_none() && why.iter().any(|w| w.contains("FAIR")));
        assert!(sky(&share, &[20], None).0.is_some());
        // unread air waits
        let (pick, why) = sky(&HashMap::new(), &[10], None);
        assert!(pick.is_none() && why.iter().any(|w| w.contains("not read")));
    }

    #[test]
    fn drops_are_off_in_fair_unless_the_player_asks() {
        use crate::fair_guard::Run;
        let meta = Run::from_plan(&json!({"_meta": {"mode": "meta"}}));
        assert!(drops_allowed(&meta, &json!({})));
        assert!(!drops_allowed(&Run::default_fair(), &json!({})));
        assert!(drops_allowed(
            &Run::default_fair(),
            &json!({"roleplay_request": true})
        ));
        let rp = Run::from_plan(&json!({"_rules": {"roleplay": {"paradrops": true}}}));
        assert!(drops_allowed(&rp, &json!({})));
    }

    #[test]
    fn transports_cover_the_minimum_and_each_division() {
        assert_eq!(transports_needed(1, 50, 45), 50);
        assert_eq!(transports_needed(2, 50, 45), 90);
        assert_eq!(transports_needed(3, 50, 45), 135);
    }

    #[test]
    fn off_unless_named() {
        assert!(!json!({}).get("airborne").is_some_and(Value::is_object));
    }

    fn d(id: &str, t: &str, army: &str, s: i64) -> (String, String, String, i64) {
        (id.into(), t.into(), army.into(), s)
    }

    #[test]
    fn the_airborne_army_is_formed_from_its_templates_only() {
        // cut9w8: L_fj names Fliegerdivision 7 (Fallschirmjäger-Division); the layout binds it only
        // when the trainee stands in Armee West Nord on 1939.9.1, else "" for the run
        let plan = json!({"airborne": {"army": "Fliegerdivision 7"},
            "army_layout": [{"name_hint": "Fliegerdivision 7", "templates": ["FJ"]}],
            "training": [{"template": "FJ2", "armies": ["Fliegerdivision 7"]},
                         {"template": "Inf", "armies": ["Armee Nord"]}]});
        let t = airborne_templates(&plan, "Fliegerdivision 7");
        assert_eq!(t, vec!["FJ".to_string(), "FJ2".to_string()]);
        let sizes: HashMap<String, u64> =
            [("West Nord".to_string(), 12), ("Army 9".to_string(), 1)]
                .into_iter()
                .collect();
        let none = HashMap::new();
        // nothing trained yet
        assert!(matches!(
            form_choice(&t, &[d("1", "Inf", "West Nord", 56)], &sizes, &none, &[]),
            Form::Wait(_)
        ));
        // the trainee went into a strike army: carved out of it
        let divs = [
            d("1", "Inf", "West Nord", 56),
            d("2", "FJ", "West Nord", 56),
        ];
        assert_eq!(
            form_choice(&t, &divs, &sizes, &none, &[]),
            Form::Carve("West Nord".into(), vec!["2".into()])
        );
        // an army of it alone becomes the airborne army, unless another role holds it
        let divs = [d("3", "FJ2", "Army 9", 56)];
        assert_eq!(
            form_choice(&t, &divs, &sizes, &none, &[]),
            Form::Bind("Army 9".into())
        );
        assert!(matches!(
            form_choice(&t, &divs, &sizes, &none, &["Army 9".into()]),
            Form::Wait(_)
        ));
        // loose, alone in its state: a new army there; beside other loose divisions: the route first
        let divs = [d("4", "FJ", "", 56)];
        let loose: HashMap<i64, u64> = [(56, 1)].into_iter().collect();
        assert_eq!(
            form_choice(&t, &divs, &sizes, &loose, &[]),
            Form::Create(56)
        );
        let crowded: HashMap<i64, u64> = [(56, 3)].into_iter().collect();
        assert!(matches!(
            form_choice(&t, &divs, &sizes, &crowded, &[]),
            Form::Wait(_)
        ));
    }

    #[test]
    fn the_airborne_army_is_the_layout_army_of_its_hint() {
        let plan = json!({"airborne": {"army": "Fliegerdivision 7"}});
        let mut state = State::default();
        assert!(is_airborne_army(&state, &plan, "Fliegerdivision 7"));
        state
            .layout
            .insert("Fliegerdivision 7".into(), "Army 12".into());
        assert!(is_airborne_army(&state, &plan, "Army 12"));
        assert!(!is_airborne_army(&state, &plan, "Fliegerdivision 7"));
        let off = json!({"airborne": {"army": "Fliegerdivision 7", "enabled": false}});
        assert!(!is_airborne_army(&state, &off, "Army 12"));
    }

    #[test]
    fn transports_gather_at_one_drop_base_or_are_founded_there() {
        let bases = [(56, 400), (57, 300)];
        // the start wing (80 planes) stands in Berlin: rebased to the roomiest drop base
        let w = |n: &str, p: i64, s: i64, moving: bool| (n.to_string(), p, s, moving);
        assert_eq!(
            lift_choice(&[w("KGzbV 1", 80, 64, false)], &bases, 0, 50),
            Lift::Rebase(vec!["KGzbV 1".into()], 56)
        );
        // on its way: wait; arrived: ready
        assert!(matches!(
            lift_choice(&[w("KGzbV 1", 80, 64, true)], &bases, 0, 50),
            Lift::Wait(_)
        ));
        assert_eq!(
            lift_choice(&[w("KGzbV 1", 80, 57, false)], &bases, 0, 50),
            Lift::Ready(57)
        );
        // none: a wing from the reserve when the reserve holds what is short
        assert_eq!(lift_choice(&[], &bases, 60, 50), Lift::Found(56, 50));
        assert!(matches!(lift_choice(&[], &bases, 20, 50), Lift::Wait(_)));
        // two divisions (90): the 50 at the base and 40 more founded there
        assert_eq!(
            lift_choice(&[w("A", 50, 56, false)], &bases, 45, 90),
            Lift::Found(56, 40)
        );
        // no base in from_states
        assert!(matches!(lift_choice(&[], &[], 100, 50), Lift::Wait(_)));
    }

    #[test]
    fn the_tools_own_refusals_end_the_rule_a_game_refusal_skips_the_target() {
        assert!(ends_the_rule(
            "paradrop_unvalidated: hoi4_paradrop runs through the in-process module only"
        ));
        assert!(ends_the_rule(
            "in_process_unavailable: the module's orders2 family is not serving"
        ));
        assert!(ends_the_rule("fair_rule_refused: fair.paradrops: ..."));
        assert!(!ends_the_rule(
            "paradrop_refused: the game's own check refused the drop province"
        ));
    }

    struct Fake {
        calls: std::cell::RefCell<Vec<String>>,
    }
    impl Tools for Fake {
        fn call(&self, name: &str, _args: &Value) -> Result<Value> {
            self.calls.borrow_mut().push(name.to_string());
            Ok(match name {
                "hoi4_armies" => json!({"armies": [{"army": "FJ Army", "division_count": 1,
                    "main_state": 56}], "unassigned_by_state": []}),
                "hoi4_air" => json!({"wings": [{"wing": "KGzbV 1",
                    "aircraft_type": "transport_plane_equipment_1", "aircraft": 80,
                    "air_base": {"state_id": 56}, "air_range_km": 1000.0}],
                    "air_bases": [{"state_id": 56, "free": 300}], "km_per_pixel": 1.0}),
                "hoi4_wars" => json!({"wars": {"enemies": ["HOL"]}}),
                "hoi4_battles" => json!({"list": [{"state": 7}]}),
                "hoi4_paradrop" => {
                    return Err(crate::error::Error::new(
                        "paradrop_unvalidated",
                        "hoi4_paradrop runs through the in-process module only",
                    ))
                }
                _ => json!({}),
            })
        }
    }

    #[test]
    fn an_unvalidated_drop_is_tried_once_and_ends_the_rule() {
        let plan = json!({"airborne": {"army": "FJ Army", "roleplay_request": true,
            "from_states": [56], "drops": [{"target_province": 9498, "target_state": 7}]}});
        let tools = Fake {
            calls: Default::default(),
        };
        let mut state = State::default();
        state.centers.insert(56, (0.0, 0.0));
        state.centers.insert(7, (200.0, 0.0));
        state.regions.insert(7, 3);
        let now = 1000 * DAY;
        state.military.air_share.insert(3, (0.1, now));
        let mut said = Vec::new();
        for k in 0..10 {
            if let Some(line) =
                airborne_step(&mut state, &tools, &plan, "l", now + k * DAY).unwrap()
            {
                said.push(line);
            }
        }
        let drops = tools
            .calls
            .borrow()
            .iter()
            .filter(|n| *n == "hoi4_paradrop")
            .count();
        assert_eq!(drops, 1, "{said:?}");
        assert!(state.done.contains_key("airborne:off"));
        assert!(
            said.iter().any(|l| l.contains("off for the run")),
            "{said:?}"
        );
        // the rule is silent afterwards: no read, no order
        let before = tools.calls.borrow().len();
        assert_eq!(
            airborne_step(&mut state, &tools, &plan, "l", now + 20 * DAY).unwrap(),
            None
        );
        assert_eq!(tools.calls.borrow().len(), before);
    }

    #[test]
    fn s21v3_the_lift_is_the_weight_of_the_divisions() {
        let cfg = json!({});
        // S21: 3 paratrooper battalions, weight 1.5 -> 68; the plan's FJ (10 para + eng + recon) 5.2 -> 234
        assert_eq!(lift_need(&cfg, 1, Some(1.5)), 68);
        assert_eq!(lift_need(&cfg, 1, Some(5.2)), 234);
        assert_eq!(lift_need(&cfg, 1, Some(0.5)), 50);
        assert_eq!(lift_need(&cfg, 2, None), 90);
    }

    #[test]
    fn s21v3_fighters_free_for_the_drops_region() {
        let air = json!({"wings": [
            {"wing": "JG 136", "aircraft_type": "small_plane_airframe_1", "region": {"id": 7},
             "transfer_to_base_id": null, "attached_army": null},
            {"wing": "JG 53", "aircraft_type": "small_plane_airframe_1", "region": {"id": 5},
             "transfer_to_base_id": null, "attached_army": null},
            {"wing": "StG 1", "aircraft_type": "small_plane_cas_airframe_1", "region": null,
             "transfer_to_base_id": null, "attached_army": null},
            {"wing": "JG 2", "aircraft_type": "small_plane_airframe_1", "region": null,
             "transfer_to_base_id": 4, "attached_army": null},
            {"wing": "LG", "aircraft_type": "transport_plane_equipment_1", "region": null,
             "transfer_to_base_id": null, "attached_army": null}]});
        assert_eq!(
            fighters_for(&air, &json!({}), 5),
            vec!["JG 136".to_string()]
        );
    }

    struct Regions;
    impl Tools for Regions {
        fn call(&self, _: &str, _: &Value) -> Result<Value> {
            Ok(
                json!({"regions": [{"region_id": 5, "name": "Benelux Region"},
                                  {"region_id": 6, "name": "North-West Germany"}]}),
            )
        }
    }

    #[test]
    fn s21v5_the_games_check_names_the_short_regions_on_the_path() {
        // the paradrop check's tooltip (V4: the order sat 13 days with the air held over the drop's
        // region only; the check reads every strategic region on the path from the base)
        let says =
            "To perform a Paradrop operation we must have more than 70% Air Superiority in next \
                    strategic regions: North-West Germany, Benelux Region";
        assert_eq!(path_regions(&Regions, says), vec![6, 5]);
        assert!(path_regions(&Regions, "Paradrop is still preparing 3/7 days.").is_empty());
        assert!(path_regions(&Regions, "").is_empty());
        // the fighters dealt over both regions; a wing already over its share stays
        let air = json!({"wings": [
            {"wing": "JG 1", "aircraft_type": "small_plane_airframe_1", "region": {"id": 5},
             "transfer_to_base_id": null, "attached_army": null},
            {"wing": "JG 2", "aircraft_type": "small_plane_airframe_1", "region": {"id": 5},
             "transfer_to_base_id": null, "attached_army": null},
            {"wing": "JG 3", "aircraft_type": "small_plane_airframe_1", "region": {"id": 5},
             "transfer_to_base_id": null, "attached_army": null},
            {"wing": "LG", "aircraft_type": "transport_plane_equipment_1", "region": null,
             "transfer_to_base_id": null, "attached_army": null}]});
        assert_eq!(
            share_fighters(&air, &json!({}), &[6, 5]),
            vec![(6, vec!["JG 1".to_string(), "JG 3".to_string()])]
        );
    }

    struct Bed {
        province: i64,
        enemy: f64,
        calls: std::cell::RefCell<Vec<(String, Value)>>,
    }
    impl Tools for Bed {
        fn call(&self, name: &str, args: &Value) -> Result<Value> {
            self.calls
                .borrow_mut()
                .push((name.to_string(), args.clone()));
            Ok(match name {
                "hoi4_armies" => json!({"armies": [{"army": "P", "division_count": 1,
                    "main_state": 56, "plan": []}], "unassigned_by_state": []}),
                "hoi4_supply" => json!({"divisions": [{"id": "d1", "army": "P",
                    "template": "Paratroopers", "state_id": 56, "province_id": self.province}]}),
                "hoi4_template_get" => json!({"templates": [{"totals": {"weight": 1.5}}]}),
                "hoi4_air" => json!({"wings": [
                    {"wing": "LG", "aircraft_type": "transport_plane_equipment_1", "aircraft": 100,
                     "air_base": {"state_id": 56}, "air_range_km": 1000.0,
                     "transfer_to_base_id": null, "attached_army": null},
                    {"wing": "JG 136", "aircraft_type": "small_plane_airframe_1", "aircraft": 100,
                     "air_base": {"state_id": 56}, "region": {"id": 7},
                     "transfer_to_base_id": null, "attached_army": null}],
                    "air_bases": [{"state_id": 56, "province": 336, "free": 300}], "km_per_pixel": 1.0}),
                "hoi4_wars" => json!({"wars": {"enemies": ["HOL"]}}),
                "hoi4_battles" => json!({"list": [{"state": 7}]}),
                "hoi4_air_region_probe" => json!({"enemy_air_superiority_estimate": self.enemy}),
                _ => json!({"receipt": {"status": "Verified"}}),
            })
        }
    }

    fn bed_run(province: i64, enemy: f64) -> (Vec<String>, Vec<(String, Value)>) {
        let plan = json!({"airborne": {"army": "P", "roleplay_request": true, "from_states": [56],
            "drops": [{"target_province": 9498, "target_state": 7}]}});
        let tools = Bed {
            province,
            enemy,
            calls: Default::default(),
        };
        let mut state = State::default();
        state.centers.insert(56, (0.0, 0.0));
        state.centers.insert(7, (200.0, 0.0));
        state.regions.insert(7, 5);
        let mut said = Vec::new();
        for k in 0..4 {
            if let Some(l) =
                airborne_step(&mut state, &tools, &plan, "l", 1000 * DAY + k * DAY).unwrap()
            {
                said.push(l);
            }
        }
        let orders = tools
            .calls
            .borrow()
            .iter()
            .filter(|(n, a)| a.get("request_id").is_some() || n == "hoi4_paradrop")
            .cloned()
            .collect();
        (said, orders)
    }

    #[test]
    fn s21v3_no_order_before_the_division_stands_on_the_base_and_the_air_holds() {
        // t301p2: an executing order the game sat on for 8 days
        // off the base province: it marches onto 336 first, no drop yet
        let (said, orders) = bed_run(400, 0.1);
        assert!(
            orders
                .iter()
                .any(|(n, a)| n == "hoi4_army_move" && a["province_id"] == 336),
            "{said:?}"
        );
        assert!(
            !orders.iter().any(|(n, _)| n == "hoi4_paradrop"),
            "{said:?}"
        );
        // the air is the enemy's (60% theirs): our free fighters go over region 5, no drop
        let (said, orders) = bed_run(336, 0.6);
        assert!(
            orders.iter().any(|(n, a)| n == "hoi4_air_mission"
                && a["region"] == 5
                && a["wings"] == json!(["JG 136"])),
            "{said:?}"
        );
        assert!(
            !orders.iter().any(|(n, _)| n == "hoi4_paradrop"),
            "{said:?}"
        );
        // on the base, the air ours: one drop with the weight's lift (68 of 100)
        let (said, orders) = bed_run(336, 0.1);
        assert_eq!(
            orders.iter().filter(|(n, _)| n == "hoi4_paradrop").count(),
            1,
            "{said:?}"
        );
    }
}
