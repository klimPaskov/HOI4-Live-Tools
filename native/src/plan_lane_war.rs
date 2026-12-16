//! The war lane: its step functions, moved unchanged from plan_run.rs. A
//! child module of `plan_run`: it shares the runner's `State`, reads and helpers
//! through `use super::*`; plan_run re-exports it.
#![allow(unused_imports)]

use super::*;

/// Game hours between two stages of one army's war order.
pub(super) const WAR_STAGE_PAUSE: GameHour = 2;
/// Game hours after a direct move before an army with its lines drawn returns to its plan.
pub(super) const MOVE_SETTLES: GameHour = 3 * DAY;
/// Times a stalled offensive is stopped and planned again on one target before the second
/// direction and the direct move.
pub(super) const REPLANS: u32 = 2;

/// Provinces of `states` the player controls (None when the read lists no province).
pub(super) fn provinces_held(tools: &dyn Tools, me: &str, states: &[i32]) -> Option<usize> {
    let mut held = 0;
    let mut listed = 0;
    for id in states {
        let detail = tools
            .call("hoi4_states", &json!({"query": id.to_string()}))
            .ok()?;
        for row in list(&detail, "states") {
            if row["state_id"].as_i64() != Some(i64::from(*id)) {
                continue;
            }
            for province in list(row, "provinces") {
                listed += 1;
                if text(&province["controller"]) == me {
                    held += 1;
                }
            }
        }
    }
    (listed > 0).then_some(held)
}

/// One war decision: at most one action, or None when nothing needs doing.
/// Whether the executor gives land orders at all. `war.land_orders: false` leaves the land war to
/// the armies' own battle plans as drawn (the game's AI wins Poland with one group front, one
/// deep offensive and nothing else, ord1 18 Nov 2026): no war step, no layout marches, no hold
/// posts; declarations, air, supply and the economy still run.
pub(crate) fn land_orders(plan: &Value) -> bool {
    plan["war"]["land_orders"] != json!(false)
}

/// builder 241: a force of ours abroad (volunteers) in its host's war: the host's tag, the host's
/// enemies and the armies of the force. It fights through the war step itself.
pub(crate) struct Abroad {
    pub(super) host: String,
    pub(super) enemies: Vec<String>,
    pub(super) armies: HashSet<String>,
}

/// The war keys a force abroad does NOT take from the plan's own war: they name our war (its
/// enemies, the side we prepare against, axes, the theatre, guard posts, reserves, strikes) or
/// need the army card in our bar (the execution mode, the trucks), which an army abroad lacks.
pub(super) const ABROAD_DROPPED: [&str; 16] = [
    "enemies",
    "prepare_against",
    "axes",
    "theatre",
    "guards",
    "guard_states",
    "reserve",
    "strike",
    "motorization",
    "execution",
    "stall_rush",
    "posture",
    "supply_first",
    "land_orders",
    "vp_targets",
    "min_army",
];

/// builder 241: the plan the war step reads for a force abroad: our plan's war rules (rests,
/// supply limits, planning wait, stall answers, pockets, encirclement), with the host as the side
/// whose land is "own", the host's enemies as the enemies, every army of the force driven (one
/// division is an army too), and no railway or truck lever (the host's network, not ours).
pub(crate) fn abroad_plan(plan: &Value, ab: &Abroad) -> Value {
    let mut cfg = plan["war"].as_object().cloned().unwrap_or_default();
    for k in ABROAD_DROPPED {
        cfg.remove(k);
    }
    cfg.insert("me".into(), json!(ab.host));
    cfg.insert("enemies".into(), json!(ab.enemies));
    cfg.insert("min_army".into(), json!(1));
    cfg.insert("posture".into(), json!("attack"));
    cfg.insert("supply_first".into(), json!(false));
    cfg.insert("supply_relief".into(), json!(false));
    json!({"war": Value::Object(cfg)})
}

/// builder 241: one pass of the war step for a force abroad (plan_volunteers.rs calls it each
/// volunteers pass once the force has arrived). Its orders are the operation's own (the force's
/// ownership lets them through) and are stated on the host's side of the map (`abroad_args`).
pub(crate) fn war_abroad(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
    ab: &Abroad,
) -> Result<Option<String>> {
    let side = abroad_plan(plan, ab);
    let lines_only = std::mem::replace(&mut state.war_lines_only, false);
    let acting = std::mem::replace(&mut state.op_acting, true);
    let host = state
        .war_host
        .replace((ab.host.clone(), ab.enemies.clone()));
    std::mem::swap(&mut state.encircle, &mut state.encircle_abroad);
    let out = war_step_in(state, tools, &side, lease, now, Some(ab));
    std::mem::swap(&mut state.encircle, &mut state.encircle_abroad);
    state.war_host = host;
    state.op_acting = acting;
    state.war_lines_only = lines_only;
    out
}

/// builder 241: a land order of a force abroad, stated on the host's side. The war step names a
/// state; an army abroad has no card in our bar, so its front and offensive go by command:
/// - a front toward state T: along the host's border with T's controller, facing T
///   (`against` + `host`; the tool narrows the line to T when T is that country's);
/// - an offensive into state T: its target line is T's provinces an enemy of the host controls,
///   along the state's longer side (`target_provinces`).
pub(super) fn abroad_args(
    tools: &dyn Tools,
    host: &str,
    enemies: &[String],
    name: &str,
    args: &mut Value,
) {
    let Some(target) = args["state_id"].as_i64() else {
        return;
    };
    let read = || {
        tools
            .call("hoi4_states", &json!({"query": target.to_string()}))
            .ok()
            .and_then(|v| list(&v, "states").first().cloned())
    };
    match name {
        "hoi4_army_front" if args.get("against").is_none() && args.get("provinces").is_none() => {
            let controller = read()
                .map(|r| text(&r["controller"]).to_string())
                .unwrap_or_default();
            args["against"] = if enemies.contains(&controller) {
                json!(controller)
            } else {
                json!(enemies)
            };
            args["host"] = json!(host);
        }
        "hoi4_army_offensive" if args.get("target_provinces").is_none() => {
            if let Some(line) = read().and_then(|r| abroad_line(&r, enemies)) {
                args["target_provinces"] = json!(line);
                if let Some(o) = args.as_object_mut() {
                    o.remove("province_id");
                }
            }
        }
        _ => {}
    }
}

/// The provinces of one state (a `hoi4_states` row of one id) that `enemies` control, in drawing
/// order along the state's longer side; None when no enemy holds any of them.
pub(super) fn abroad_line(row: &Value, enemies: &[String]) -> Option<Vec<i64>> {
    let mut held: Vec<(i64, f64, f64)> = list(row, "provinces")
        .iter()
        .filter(|p| enemies.iter().any(|e| e == text(&p["controller"])))
        .filter_map(|p| {
            Some((
                p["province"].as_i64()?,
                p["x"].as_f64().unwrap_or(0.0),
                p["z"].as_f64().unwrap_or(0.0),
            ))
        })
        .collect();
    if held.is_empty() {
        return None;
    }
    let span = |f: fn(&(i64, f64, f64)) -> f64| {
        let (lo, hi) = held
            .iter()
            .map(f)
            .fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(v), b.max(v)));
        hi - lo
    };
    if span(|p| p.1) >= span(|p| p.2) {
        held.sort_by(|a, b| a.1.total_cmp(&b.1));
    } else {
        held.sort_by(|a, b| a.2.total_cmp(&b.2));
    }
    Some(held.into_iter().map(|p| p.0).collect())
}

pub(super) fn war_step(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if let Some(line) = obliged_stop(state, tools, lease, now)? {
        return Ok(Some(line));
    }
    war_step_in(state, tools, plan, lease, now, None)
}

/// M1 losing exchange: an army the obliged responder marked stops executing its plan (its
/// lines stay) and rests from the war step's orders for `OBLIGED_HOLD`.
pub(super) fn obliged_stop(
    state: &mut State,
    tools: &dyn Tools,
    lease: &str,
    now: GameHour,
) -> Result<Option<String>> {
    if state.oblige.stop.is_empty() {
        return Ok(None);
    }
    let army = state.oblige.stop.remove(0);
    let (ok, why) = state.act(
        tools,
        lease,
        "hoi4_army_plan",
        json!({"army": army, "execute": false}),
        "wr",
    )?;
    state
        .war_cool
        .insert(army.clone(), now + plan_oblige::OBLIGED_HOLD);
    Ok(Some(format!(
        "obliged stop {army}: its losing attack stopped (lines kept): {ok} {why}"
    )))
}

/// The war step; `abroad` names a force of ours in its host's war (`war_abroad`), else the
/// country's own war.
pub(super) fn war_step_in(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    now: GameHour,
    abroad: Option<&Abroad>,
) -> Result<Option<String>> {
    let cfg = &plan["war"];
    if !land_orders(plan) {
        return Ok(None);
    }
    let me = match cfg["me"].as_str() {
        Some(t) => t.to_string(),
        None => text(&tools.call("hoi4_overview", &json!({}))?["player"]).to_string(),
    };
    if me.is_empty() {
        return Ok(None);
    }
    let min_army = cfg["min_army"].as_u64().unwrap_or(6);
    let per_target = cfg["per_target"].as_u64().unwrap_or(2) as usize;
    let cooldown: GameHour = cfg["cooldown_hours"].as_i64().unwrap_or(12);
    let lines_only = state.war_lines_only;
    // The opening pass has work only while an army it may order stands without its lines (a
    // guard holds one, its front; a driven army two): one cheap read decides.
    if lines_only {
        let mut roster = tools.call("hoi4_armies", &json!({"threat": false}))?;
        plan_operation::hide_owned(state, &mut roster);
        let waiting = list(&roster, "armies").iter().any(|a| {
            let name = text(&a["army"]);
            let guard_done = state.war_stage.get(&format!("guard:{name}")) == Some(&2);
            let stage = state.war_stage.get(name).copied().unwrap_or(0);
            a["division_count"].as_u64().unwrap_or(0) >= min_army
                && a["plan_executing"] != json!(true)
                && !guard_done
                && stage < 2
                && !state.war_move.contains(name)
                && !state.war_rest.contains_key(name)
                && !plan_encircle::committed(state, name)
                && !state.war_cool.get(name).is_some_and(|until| *until > now)
        });
        if !waiting {
            return Ok(None);
        }
    }
    // Armies the player ordered directly in the last `player_claim_seconds` (default 300) are
    // left to the player, like `reserve` (the executor never fights the player for an army).
    let mut reserve = strings(cfg, "reserve");
    let claim = cfg["player_claim_seconds"].as_u64().unwrap_or(300);
    reserve.extend(crate::autopilot::autopilot().claimed(Duration::from_secs(claim)));
    // Targets: own states an enemy holds (priority), then enemy-owned states an enemy holds.
    let mine = tools.call("hoi4_states", &json!({"query": me}))?;
    let mut enemies: HashSet<String> = strings(cfg, "enemies").into_iter().collect();
    // The plan's enemies count only while at war with them (live 8 Nov 2026: after the peace
    // the executor still sent "stalled" moves into Ethiopia). Best effort: without a validated
    // war list the plan's names stand.
    // (a force abroad fights its host's enemies: our own war read says nothing of that war)
    let wars_read = if abroad.is_some() {
        None
    } else {
        tools.call("hoi4_wars", &json!({})).ok()
    };
    if let Some(wars) = &wars_read {
        let w = &wars["wars"];
        if w["validated"] == json!(true) {
            let at_war: HashSet<String> = list(w, "enemies")
                .iter()
                .filter_map(|e| {
                    e.as_str()
                        .map(str::to_string)
                        .or_else(|| e["tag"].as_str().map(str::to_string))
                })
                .collect();
            enemies.retain(|t| at_war.contains(t));
        }
    }
    // Before the declaration (`prepare_against`, at peace with all of them and at war with no
    // plan enemy): the armies draw their fronts and offensive lines on the country the war will
    // be declared on, as in a hold phase, and nothing executes. Without it nothing was drawn in
    // peace and the first front came four days after the declaration, one order per tick, while
    // Poland walked into Silesia (g17g2, 18 Nov 2026).
    let pre_war = enemies.is_empty() && !lines_only && {
        let against = strings(cfg, "prepare_against");
        let at_war_with_any = wars_read.as_ref().is_some_and(|w| {
            list(&w["wars"], "enemies").iter().any(|e| {
                let t = e.as_str().or_else(|| e["tag"].as_str()).unwrap_or("");
                against.iter().any(|a| a == t)
            })
        });
        if at_war_with_any {
            false
        } else {
            enemies.extend(against);
            !enemies.is_empty()
        }
    };
    if !lines_only && abroad.is_none() {
        let active = !pre_war && !enemies.is_empty();
        if active != state.war_active {
            state.inputs_changed();
        }
        state.war_active = active;
    }
    // Objective strikes (`war.strike`): once on, the step owns the driven armies and the rest of
    // the war step (battle plans, rests, pocket fall-back, stall answers) does not run.
    if !lines_only && !pre_war && abroad.is_none() {
        if let Some(done) =
            plan_strike::step(state, tools, plan, lease, &me, &enemies, &reserve, now)?
        {
            return Ok(done);
        }
    }
    let mut targets: Vec<(i32, bool)> = Vec::new();
    // Every state an enemy at war controls (the encirclement's pocket and neck).
    let mut enemy_held: HashSet<i32> = HashSet::new();
    // Own states an enemy controls whole: retaken with a front and an offensive like any enemy
    // land, not with whole-army marches (g17g2: Armee Mitte re-sent "move 66" for weeks).
    let mut taken_own: HashSet<i32> = HashSet::new();
    for row in list(&mine, "states") {
        if let (Some(id), Some(x), Some(z)) = (
            row["state_id"].as_i64(),
            row["x"].as_f64(),
            row["z"].as_f64(),
        ) {
            state.centers.insert(id as i32, (x, z));
            if text(&row["owner"]) == me && text(&row["controller"]) != me {
                enemies.insert(text(&row["controller"]).to_string());
                enemy_held.insert(id as i32);
                taken_own.insert(id as i32);
                targets.push((id as i32, true));
            } else if text(&row["owner"]) == me {
                // Part of an own state an enemy holds (w22: Ethiopia took Eritrea province by
                // province around an army standing in it): retake it like an occupied state.
                let held: Vec<String> = list(row, "provinces_held_by_others")
                    .iter()
                    .map(|p| text(&p["controller"]).to_string())
                    .filter(|c| !c.is_empty() && *c != me)
                    .collect();
                if let Some(c) = held.first() {
                    enemies.insert(c.clone());
                    targets.push((id as i32, true));
                }
            }
        }
    }
    for tag in &enemies {
        let theirs = tools.call("hoi4_states", &json!({"query": tag}))?;
        for row in list(&theirs, "states") {
            let (Some(id), Some(x), Some(z)) = (
                row["state_id"].as_i64(),
                row["x"].as_f64(),
                row["z"].as_f64(),
            ) else {
                continue;
            };
            state.centers.insert(id as i32, (x, z));
            let owner = text(&row["owner"]);
            let controller = text(&row["controller"]);
            if enemies.contains(controller) {
                enemy_held.insert(id as i32);
            }
            if owner == tag && controller == tag && !targets.iter().any(|t| t.0 == id as i32) {
                targets.push((id as i32, false));
            }
        }
    }
    // REVIEW H2 (coordinator 9, 09:20): a state an own-soil operation owns is its own, not
    // this lane's target (its orders there would be refused and the army starved)
    let owned = state.oblige.owned_states();
    targets.retain(|t| !owned.contains(&(t.0 as i64)));
    if targets.is_empty() {
        return Ok(None);
    }
    // Fully held own states with their positions: where an army in a pocket falls back to.
    let safe: Vec<(i32, (f64, f64))> = list(&mine, "states")
        .iter()
        .filter(|r| {
            text(&r["owner"]) == me
                && text(&r["controller"]) == me
                && list(r, "provinces_held_by_others").is_empty()
        })
        .filter_map(|r| {
            Some((
                r["state_id"].as_i64()? as i32,
                (r["x"].as_f64()?, r["z"].as_f64()?),
            ))
        })
        .collect();
    // At war, supply comes first in the construction queue: a hub or railway behind another
    // line gets no factories (w23: the Tigray and Wello hubs sat behind industrial complexes
    // with none and the army starved in Wello).
    if !lines_only
        && cfg["supply_first"] != json!(false)
        && !state.skipped(now, "supplyfirst", "queue")
    {
        let queue = tools.call("hoi4_construction_queue", &json!({"limit": 32}))?;
        if let Some(line) = supply_line_to_raise(list(&queue, "lines")) {
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_construction_order",
                json!({"line": line, "action": "top"}),
                "sq",
            )?;
            if !ok {
                state.skip(now, "supplyfirst", "queue", DAY);
            }
            return Ok(Some(format!(
                "supply first: construction line {line} to the top: {ok} {why}"
            )));
        }
    }
    let mut roster = tools.call("hoi4_armies", &json!({}))?;
    // every army that stands, driven or not: the war memory of the others is kept (builder 241: a
    // pass for a force abroad sees only that force, and our own pass hides the owned armies)
    let standing_all: HashSet<String> = list(&roster, "armies")
        .iter()
        .map(|a| text(&a["army"]).to_string())
        .collect();
    match abroad {
        // a force abroad: only its own armies are driven
        Some(ab) => {
            if let Some(rows) = roster["armies"].as_array_mut() {
                rows.retain(|a| ab.armies.contains(text(&a["army"])));
            }
        }
        // the armies an operation owns take no order from the war step (strike, guard, retake)
        None => plan_operation::hide_owned(state, &mut roster),
    }
    let mut vp_rows: HashMap<i64, Value> = HashMap::new();
    // WAR-LANE REVIEW H2 (coordinator 9, 10 Dec): an army that no longer stands (merged,
    // disbanded, destroyed) leaves its assignment, and only the armies this pass drives count
    // as already on a target (an owned or hidden army's old target did block a retake for good)
    state.war_assign.retain(|n, _| standing_all.contains(n));
    let mut load: HashMap<i32, usize> = HashMap::new();
    for (name, target) in &state.war_assign {
        if list(&roster, "armies")
            .iter()
            .any(|a| text(&a["army"]) == name)
        {
            *load.entry(*target).or_default() += 1;
        }
    }
    // Axes: ordered state lists ([[842,843,271],[835,271]]); an army follows the axis whose
    // next enemy-held state is nearest to it. Without axes: the nearest enemy-held state.
    let axes: Vec<Vec<i32>> = list(cfg, "axes")
        .iter()
        .map(|axis| {
            axis.as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_i64().map(|v| v as i32))
                .collect()
        })
        .filter(|axis: &Vec<i32>| !axis.is_empty())
        .collect();
    // `axes: []` (a phase that holds, e.g. the Christmas defence or a retake phase) means no
    // attack on enemy land at all: armies only retake own states (shakedown 10 Nov 2026: the
    // strike armies drew fronts and offensives in the hold phase and were pulled across the
    // theatre). A plan without the key keeps the nearest-target rule.
    // `posture: "attack"` with no axes is an attack phase, not a hold: each army takes its layout
    // axis, its victory-point row or the nearest target (g17g2, 18 Nov 2026: the Poland phase had
    // posture attack and no axes, so not one battle plan was executed in six weeks of war while
    // Poland held seven German states). Before the declaration the step only prepares.
    let hold_only = pre_war
        || (cfg["axes"].as_array().is_some_and(|a| a.is_empty())
            && cfg["posture"] != json!("attack"));
    // A hold phase still prepares the attack that follows it: the armies draw their front and
    // their offensive line toward their own next target (their victory-point row or their
    // layout axis) and plan on them; only the execute order waits for the phase that attacks.
    // Without it the lines were first drawn when the hold ended and the planning wait began
    // then (live 15 Nov 2026: a hold until 16 January, first attack on 23 February).
    // "hold_prepares": false keeps the old hold (no line on enemy land). So does a plan that
    // attacks with direct moves: it has no lines to prepare, and a target kept for it in the
    // hold was attacked with moves.
    // `posture: "defend"` (a defender until its counter-attack phase): a hold phase draws no
    // line on enemy land and retakes nothing either; a retake is an attack. The armies stand on
    // the ground the layout, the guards and the defence lines give them and entrench there
    // (Ethiopia e2/e5, 16 Nov 2026: retake fronts to three lost states and fronts with
    // offensive lines toward Eritrea and Somaliland in the hold phase, casualties 3-5 to 1
    // against an AI that lasted months longer with the same rifles).
    // M1: an enemy on own soil obliged (plan_oblige.rs) lifts the defend posture's "retakes
    // nothing": own land is retaken by the nearest army the war step drives
    let defend = cfg["posture"] == json!("defend") && !state.oblige.soil(now);
    let prepare = hold_only
        && !defend
        && cfg["hold_prepares"] != json!(false)
        && cfg["direct_moves"] != json!(true);
    // Theatre: own states armies must stand in to be driven (armies in enemy land always are);
    // keeps home armies that can never reach the war out of it.
    let theatre: HashSet<i32> = list(cfg, "theatre")
        .iter()
        .filter_map(|v| v.as_i64().map(|v| v as i32))
        .collect();
    let mine_ids: HashSet<i32> = list(&mine, "states")
        .iter()
        .filter(|row| text(&row["owner"]) == me)
        .filter_map(|row| row["state_id"].as_i64().map(|v| v as i32))
        .collect();
    let stall: GameHour = cfg["stall_days"].as_i64().unwrap_or(8) * DAY;
    // Organisation (absolute, or a share of the highest seen) and supply limits (plan_war.rs).
    let limits = plan_war::Limits::of(plan);
    let rest_max: GameHour = cfg["rest_max_days"].as_i64().unwrap_or(20) * DAY;
    let supply_read: Option<Value> = if cfg["rest"] == json!(false) {
        None
    } else {
        tools.call("hoi4_supply", &json!({})).ok()
    };
    // Organisation is judged on the divisions that fight (the more worn half), not on the army
    // mean: fresh divisions behind the attack kept spent ones attacking (plan_war.rs).
    let fighting = plan_war::fighting_organisation(supply_read.as_ref());
    let condition: HashMap<String, (f64, f64)> = supply_read
        .as_ref()
        .map(|supply| {
            list(supply, "armies")
                .iter()
                .filter_map(|a| {
                    let army = text(&a["army"]).to_string();
                    let org = match fighting.get(&army) {
                        Some(org) => *org,
                        None => a["organisation_mean"].as_f64()?,
                    };
                    Some((
                        army,
                        (org, a["supply_percent_mean"].as_f64().unwrap_or(100.0)),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    plan_war::observe(state, &condition);
    let fill = plan_war::army_fill(supply_read.as_ref());
    state.moves.tired = condition
        .iter()
        .filter(|(army, (org, _))| limits.tired(state, army, *org))
        .map(|(army, _)| army.clone())
        .collect();
    // Guards: {"Army 4": 844} holds that own state: the army goes there and draws a front on
    // the nearest border, and never attacks (w15: Ethiopia walked into Eritrea and Somalia
    // after every army had left for the offensive).
    let mut guards: HashMap<String, i32> = cfg["guards"]
        .as_object()
        .map(|g| {
            g.iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_i64()? as i32)))
                .collect()
        })
        .unwrap_or_default();
    // The army_layout guard roles keep their posts across a server restart (war_guard is not
    // persisted: after one, the layout's guards were driven as fighting armies, shakedown 10 Nov
    // 2026: N_guard went to Somaliland).
    let standing_names: HashSet<String> = list(&roster, "armies")
        .iter()
        .map(|a| text(&a["army"]).to_string())
        .collect();
    for e in list(plan, "army_layout") {
        let Some(army) = state.layout.get(text(&e["name_hint"])).cloned() else {
            continue;
        };
        if !army.is_empty()
            && standing_names.contains(&army)
            && !state.war_guard.contains_key(&army)
            && !plan_military::holding(state, &army)
        {
            bind_guard_post(state, e, &army);
        }
    }
    // "guard_states": [ids]: the first army seen standing in such a state guards it (army names
    // depend on the order the armies were made in).
    for post in list(cfg, "guard_states")
        .iter()
        .filter_map(|v| v.as_i64().map(|v| v as i32))
    {
        if state.war_guard.values().any(|p| *p == post) {
            continue;
        }
        // An army the plan's layout gave a role (a strike army) is never taken as a guard here.
        let laid_out: HashSet<&String> = state.layout.values().collect();
        let standing = list(&roster, "armies").iter().find(|a| {
            let n = text(&a["army"]);
            a["main_state"].as_i64() == Some(post as i64)
                && !guards.contains_key(n)
                && !state.war_guard.contains_key(n)
                && !laid_out.contains(&n.to_string())
        });
        if let Some(a) = standing {
            let n = text(&a["army"]).to_string();
            if let Some(old) = state.war_assign.remove(&n) {
                if let Some(c) = load.get_mut(&old) {
                    *c = c.saturating_sub(1);
                }
            }
            state.war_guard.insert(n, post);
        }
    }
    let present = standing_all;
    state.war_guard.retain(|n, _| present.contains(n));
    plan_war::forget_absent(state, &present);
    for (n, p) in &state.war_guard {
        guards.entry(n.clone()).or_insert(*p);
    }
    // A reserve is "ready to move", never "gone": a `war.reserve` army the executor does not
    // drive still holds the sector it stands in, as a guard of that state (a front on the
    // enemy-held land next to it, no move, no attack). In wb3 (18 Nov 2026) the West armies in
    // reserve took no order at all and France walked through the empty Westwall into Baden and
    // Moselland. Armies the player claimed stay the player's.
    for a in list(&roster, "armies") {
        let n = text(&a["army"]);
        if strings(cfg, "reserve").iter().any(|r| r == n) && !guards.contains_key(n) {
            if let Some(here) = a["main_state"].as_i64().map(|s| s as i32) {
                if mine_ids.contains(&here) {
                    guards.insert(n.to_string(), here);
                }
            }
        }
    }
    // A formation laid out for another war holds its own sector until that war comes: an
    // army_layout role whose axis has no state an enemy of this war holds guards its layout state
    // (g17g2: the West armies were drawn toward Poland, and France walked into the empty west).
    for a in list(&roster, "armies") {
        let n = text(&a["army"]);
        if guards.contains_key(n) {
            continue;
        }
        let Some(entry) = layout_entry(state, plan, n) else {
            continue;
        };
        let axis: Vec<i32> = list(entry, "axis")
            .iter()
            .filter_map(|v| v.as_i64().map(|v| v as i32))
            .collect();
        let sector = entry["state"].as_i64().map(|s| s as i32);
        if let Some(sector) = sector.filter(|s| mine_ids.contains(s)) {
            if !axis.is_empty() && !axis.iter().any(|id| targets.iter().any(|t| t.0 == *id)) {
                guards.insert(n.to_string(), sector);
            }
        }
    }
    // The land a guard faces: an enemy-held state that borders its post, else the nearest one
    // within `war.guard_reach` map units of it (default 70, about two states). A guard never
    // faces a far front: a western guard drew nothing toward Poland, and draws its line the
    // day France is at war with it.
    let guard_reach = cfg["guard_reach"].as_f64().unwrap_or(70.0);
    let contacts: Vec<(i32, Vec<i32>)> = wars_read
        .as_ref()
        .map(|w| list(w, "enemy_held_adjacent_states"))
        .unwrap_or_default()
        .iter()
        .filter_map(|c| {
            Some((
                c["state_id"].as_i64()? as i32,
                list(c, "adjacent_own_states")
                    .iter()
                    .filter_map(|x| x.as_i64().map(|v| v as i32))
                    .collect(),
            ))
        })
        .collect();
    let facing_of = |state: &State, post: i32| -> Option<i32> {
        if let Some((id, _)) = contacts.iter().find(|(_, adj)| adj.contains(&post)) {
            return Some(*id);
        }
        let (px, pz) = state.centers.get(&post).copied()?;
        contacts
            .iter()
            .map(|(id, _)| *id)
            .chain(targets.iter().filter(|(_, own)| !*own).map(|(id, _)| *id))
            .filter_map(|id| {
                let (x, z) = state.centers.get(&id).copied()?;
                let d = ((x - px).powi(2) + (z - pz).powi(2)).sqrt();
                (d <= guard_reach).then_some((id, d))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(id, _)| id)
    };
    // A defender's hold: every theatre army without a battle-plan order holds where it stands
    // with a front line toward the nearest enemy-held state, as a guard does (no move, no
    // offensive, never executed). The game then spreads its divisions along the border and they
    // entrench (the game's AI as Ethiopia, study 16 Nov 2026: three to four armies, one front each,
    // two to four divisions a province; ours, with no order, stood ten divisions in one province).
    // The front follows the contact line (plan_war::defender_front): a front drawn toward a
    // state the enemy has since pushed past is drawn again toward the line as it now runs.
    if hold_only && defend {
        let reserve: HashSet<String> = strings(cfg, "reserve").into_iter().collect();
        let contact: Vec<plan_war::Contact> = wars_read
            .as_ref()
            .map(|w| list(w, "enemy_held_adjacent_states"))
            .unwrap_or_default()
            .iter()
            .filter_map(|s| {
                let id = s["state_id"].as_i64()? as i32;
                Some(plan_war::Contact {
                    state: id,
                    at: state.centers.get(&id).copied()?,
                    touching: list(s, "adjacent_own_states").len(),
                    adjacent: list(s, "adjacent_own_states")
                        .iter()
                        .filter_map(|x| x.as_i64().map(|v| v as i32))
                        .collect(),
                })
            })
            .collect();
        let holders: Vec<plan_war::Holder> = list(&roster, "armies")
            .iter()
            .filter_map(|a| {
                let n = text(&a["army"]).to_string();
                let here = a["main_state"].as_i64().map(|s| s as i32)?;
                // a guard still on its way to its post gets its front there (the guard step)
                let post = guards.get(&n).copied();
                if post.is_some_and(|p| p != here)
                    || reserve.contains(&n)
                    || (!theatre.is_empty() && !theatre.contains(&here))
                    || plan_military::holding(state, &n)
                {
                    return None;
                }
                Some(plan_war::Holder {
                    at: state.centers.get(&here).copied()?,
                    divisions: a["division_count"].as_u64().unwrap_or(0),
                    orders: a["battle_plan_orders"].as_u64().unwrap_or(0),
                    post,
                    name: n,
                })
            })
            .collect();
        let cooling: HashSet<String> = state
            .war_cool
            .iter()
            .filter(|(_, until)| **until > now)
            .map(|(n, _)| n.clone())
            .collect();
        let per_state = cfg["defend_per_state"].as_f64().unwrap_or(4.0);
        if let Some((army, target)) = plan_war::defender_front(
            &mut state.war_rules,
            &holders,
            &contact,
            per_state,
            &cooling,
        ) {
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_army_front",
                json!({"army": army, "state_id": target}),
                "wd",
            )?;
            if ok {
                plan_war::front_drawn(&mut state.war_rules, &army, target);
            }
            state
                .war_cool
                .insert(army.clone(), now + if ok { cooldown * 2 } else { cooldown });
            if !war_held_back(&why) {
                return Ok(Some(format!(
                    "war defender front {army} -> state {target}: {ok} {why}"
                )));
            }
        }
    }
    for army in list(&roster, "armies") {
        let name = text(&army["army"]).to_string();
        let Some(&post) = guards.get(&name) else {
            continue;
        };
        if state.war_cool.get(&name).is_some_and(|until| *until > now)
            || state.war_tick.contains(&name)
        {
            continue;
        }
        // An army holding a corridor (plan_military.rs hold_targets) takes no guard order; in a
        // pocket it falls back like the armies this step drives.
        if plan_military::holding(state, &name) {
            if cfg["avoid_pockets"] != json!(false) {
                if let Some(line) =
                    pocket_fall_back(state, tools, plan, lease, army, &safe, cooldown, now)?
                {
                    return Ok(Some(line));
                }
            }
            continue;
        }
        let here = army["main_state"].as_i64().map(|s| s as i32);
        let key = format!("guard:{name}");
        let stage = state.war_stage.get(&key).copied().unwrap_or(0);
        // WAR-LANE REVIEW H3: a guard whose march was taken walks on; the same move goes again
        // only after the stall window (as a driven army's war_move), not every turn
        let sent = format!("guard_move:{name}:{post}");
        if here != Some(post)
            && stage < 2
            && state.done.get(&sent).is_some_and(|at| now - *at < stall)
        {
            continue;
        }
        let (tool, args, label, next) = if here != Some(post) && stage < 2 {
            (
                "hoi4_army_move",
                json!({"army": name, "state_id": post}),
                "guard move",
                1,
            )
        } else if stage < 2 {
            // a defender's hold: the guard's front follows the contact line (defender_front)
            if hold_only && defend {
                continue;
            }
            // The front tool takes an enemy-held state: one bordering the post, else the nearest
            // within reach (the game refuses an own, own-controlled state as a front target, live
            // w16; an own state the enemy holds part of is still own-controlled to the tool, e6,
            // 16 Nov 2026, so only enemy-controlled land is faced).
            let facing = facing_of(state, post);
            // With no enemy-held state placed yet there is no front to draw: the post itself is
            // own and own-controlled, which the tool refuses (e2/e5, 16 Nov 2026: ten refused
            // guard fronts to own states 835, 836, 842 counted against the order).
            let Some(facing) = facing else {
                continue;
            };
            (
                "hoi4_army_front",
                json!({"army": name, "state_id": facing}),
                "guard front",
                2,
            )
        } else {
            continue;
        };
        let (ok, why) = state.act(tools, lease, tool, args, "wg")?;
        if ok && next == 2 {
            state.war_stage.insert(key, 2);
        }
        if ok && next == 1 {
            state.done.insert(sent, now);
        }
        state
            .war_cool
            .insert(name.clone(), now + if ok { cooldown * 2 } else { cooldown });
        // An order the ledger holds back was not sent: the other armies still get theirs (a
        // held guard front kept every driven army without orders for three game weeks).
        if war_held_back(&why) {
            continue;
        }
        return Ok(Some(format!(
            "war {label} {name} -> state {post}: {ok} {why}"
        )));
    }
    // Encirclement (plan_encircle.rs): a pocket worth closing takes driven armies as its pincers,
    // then holds the ring and reduces it; armies without a role are driven as before.
    let roles: HashMap<String, plan_encircle::Role> = if lines_only {
        HashMap::new()
    } else {
        let cands: Vec<plan_encircle::Cand> = list(&roster, "armies")
            .iter()
            .filter_map(|a| {
                let name = text(&a["army"]).to_string();
                let here = a["main_state"].as_i64().map(|s| s as i32);
                let in_theatre = theatre.is_empty()
                    || here.is_some_and(|s| theatre.contains(&s) || !mine_ids.contains(&s));
                let divisions = a["division_count"].as_u64().unwrap_or(0);
                (!guards.contains_key(&name)
                    && !reserve.contains(&name)
                    && in_theatre
                    && divisions >= min_army)
                    .then(|| plan_encircle::Cand {
                        supply: condition.get(&name).map(|c| c.1),
                        fill: fill.get(&name).copied(),
                        tired: state.moves.tired.contains(&name),
                        target: state.war_assign.get(&name).copied(),
                        name,
                        state: here,
                        divisions,
                    })
            })
            .collect();
        let tags: Vec<String> = enemies.iter().cloned().collect();
        plan_encircle::step(
            state,
            tools,
            plan,
            &plan_encircle::Ctx {
                host: abroad.map(|a| a.host.as_str()),
                enemies: &tags,
                held: &enemy_held,
                armies: &cands,
                limits: &limits,
                hold_only,
                now,
            },
        )?
    };
    // An own state an enemy holds that no army is retaking draws the nearest fighting army off
    // its axis at once: the axes alone left Eritrea and Somalia occupied for months (w15).
    for (lib, _) in targets.iter().filter(|t| t.1) {
        if load.get(lib).copied().unwrap_or(0) > 0 {
            continue;
        }
        let Some(&(lx, lz)) = state.centers.get(lib) else {
            continue;
        };
        let nearest = list(&roster, "armies")
            .iter()
            .filter(|a| {
                let n = text(&a["army"]);
                a["division_count"].as_u64().unwrap_or(0) >= min_army
                    && !reserve.iter().any(|r| r == n)
                    && !guards.contains_key(n)
                    && !roles.contains_key(n)
                    && layout_allows(state, plan, n, *lib)
                    && !state
                        .war_assign
                        .get(n)
                        .is_some_and(|t| targets.iter().any(|x| x.0 == *t && x.1))
            })
            .filter_map(|a| {
                let s = a["main_state"].as_i64()? as i32;
                let (x, z) = state.centers.get(&s).copied()?;
                Some((
                    text(&a["army"]).to_string(),
                    (x - lx).powi(2) + (z - lz).powi(2),
                ))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((name, _)) = nearest {
            if let Some(old) = state.war_assign.insert(name.clone(), *lib) {
                if let Some(n) = load.get_mut(&old) {
                    *n = n.saturating_sub(1);
                }
            }
            *load.entry(*lib).or_default() += 1;
            state.war_stage.remove(&name);
            state.war_move.remove(&name);
            state.war_since.remove(&name);
            state.war_rest.remove(&name);
            state.war_cool.remove(&name);
        }
    }
    // The largest formation first: one order goes out per step, and the main effort must not
    // wait behind the smaller ones (in roster order the strike army got its front a month
    // after the two three-division groups, live 14 Nov 2026).
    let mut driven: Vec<&Value> = list(&roster, "armies").iter().collect();
    driven.sort_by_key(|a| std::cmp::Reverse(a["division_count"].as_u64().unwrap_or(0)));
    for army in driven {
        let name = text(&army["army"]).to_string();
        if guards.contains_key(&name) || state.war_tick.contains(&name) {
            continue;
        }
        let here = army["main_state"].as_i64().map(|s| s as i32);
        let in_theatre = theatre.is_empty()
            || here.is_some_and(|s| theatre.contains(&s) || !mine_ids.contains(&s));
        if army["division_count"].as_u64().unwrap_or(0) < min_army
            || reserve.contains(&name)
            || !in_theatre
            || state.war_cool.get(&name).is_some_and(|until| *until > now)
        {
            continue;
        }
        // An army of a running encirclement is left to the war step: its lines follow its role
        // there (the pass knows no roles, and drew a holding arm an attack front and an
        // offensive line again after every cooldown).
        if lines_only
            && (state.war_stage.get(&name).copied().unwrap_or(0) >= 2
                || army["plan_executing"] == json!(true)
                || state.war_move.contains(&name)
                || state.war_rest.contains_key(&name)
                || plan_encircle::committed(state, &name))
        {
            continue;
        }
        // Trucks for the army's supply hubs (far from railways supply needs them). After the
        // lines: an army plans from the day they stand, and trucks change nothing before it moves.
        if let Some(level) = cfg["motorization"].as_u64().filter(|_| !lines_only) {
            if army["motorization"].as_u64().unwrap_or(0) < level
                && !state.skipped(now, "motor", &name)
                && (state.war_stage.get(&name).copied().unwrap_or(0) >= 2
                    || army["battle_plan_orders"].as_u64().unwrap_or(0) >= 2
                    || army["plan_executing"] == json!(true)
                    || cfg["direct_moves"] == json!(true))
            {
                let (ok, why) = state.act(
                    tools,
                    lease,
                    "hoi4_army_motorization",
                    json!({"army": name, "level": level}),
                    "wz",
                )?;
                state.skip(now, "motor", &name, if ok { 30 * DAY } else { 3 * DAY });
                return Ok(Some(format!(
                    "war motorization {name} level {level}: {ok} {why}"
                )));
            }
        }
        // The plan's execution mode (`war.execution`), once per army: like the trucks after the
        // lines, and before the army's first execute order (which comes further down this pass).
        if !lines_only
            && (state.war_stage.get(&name).copied().unwrap_or(0) >= 2
                || army["battle_plan_orders"].as_u64().unwrap_or(0) >= 2
                || army["plan_executing"] == json!(true))
        {
            if let Some(line) = plan_war::execution_step(state, tools, lease, plan, &name, now)? {
                return Ok(Some(line));
            }
        }
        // An encirclement role: a holding arm draws its front against the outside of the ring
        // and goes no further; a pincer or a reducing arm takes its state as the target.
        let role = roles.get(&name).copied();
        if let Some(plan_encircle::Role::Hold(facing)) = role {
            if cfg["avoid_pockets"] != json!(false) {
                if let Some(line) =
                    pocket_fall_back(state, tools, plan, lease, army, &safe, cooldown, now)?
                {
                    return Ok(Some(line));
                }
            }
            if let Some(old) = state.war_assign.remove(&name) {
                if let Some(n) = load.get_mut(&old) {
                    *n = n.saturating_sub(1);
                }
            }
            state.war_stage.remove(&name);
            state.war_move.remove(&name);
            match plan_encircle::hold(state, tools, lease, army, facing)? {
                Some((ok, why, line)) if !war_held_back(&why) => {
                    state.war_cool.insert(
                        name.clone(),
                        now + if ok { WAR_STAGE_PAUSE } else { cooldown },
                    );
                    return Ok(Some(line));
                }
                _ => {
                    state.war_cool.insert(name.clone(), now + cooldown);
                    continue;
                }
            }
        }
        let forced: Option<i32> = role.and_then(plan_encircle::Role::target);
        if let Some(t) = forced {
            if state.war_assign.get(&name) != Some(&t) {
                if let Some(old) = state.war_assign.insert(name.clone(), t) {
                    if let Some(n) = load.get_mut(&old) {
                        *n = n.saturating_sub(1);
                    }
                }
                *load.entry(t).or_default() += 1;
                // a standing front only needs the new offensive line
                if army["battle_plan_orders"].as_u64().unwrap_or(0) > 0 {
                    state.war_stage.insert(name.clone(), 1);
                } else {
                    state.war_stage.remove(&name);
                }
                state.war_move.remove(&name);
                state.war_since.remove(&name);
            }
        }
        let position = here.and_then(|s| state.centers.get(&s).copied());
        let open = |id: i32| targets.iter().any(|x| x.0 == id);
        // Keep the current target while it is still held by an enemy, unless a state before it
        // on its axis was lost again: that one comes first (w16: Wello fell back to Ethiopia
        // while both armies kept attacking Shewa behind it).
        let behind = |t: i32| {
            axes.iter().any(|axis| {
                axis.iter()
                    .position(|id| *id == t)
                    .is_some_and(|at| axis[..at].iter().any(|id| open(*id)))
            })
        };
        let own = |id: i32| targets.iter().any(|x| x.0 == id && x.1);
        // Without direct moves a victory-point target is the state of the army's next VP
        // province: the battle plan (front, offensive, execute) goes there and stays committed
        // until the province is held. Direct province moves had replaced every offensive of the
        // strike armies (Italy 1936: only fronts and moves were ever sent, no offensive).
        // An entry with a `path` is followed leg by leg (plan_route.rs): the state and province
        // here are then the next waypoint's, not the far target's.
        let direct_mode = cfg["direct_moves"] == json!(true);
        let vp: Option<Vp> = if (hold_only && !prepare) || forced.is_some() {
            None
        } else {
            vp_choice(
                state,
                tools,
                plan,
                &roster,
                army,
                &me,
                &enemies,
                &mut vp_rows,
                now,
            )
        };
        let vp_state: Option<i32> = if direct_mode {
            None
        } else {
            vp.as_ref().map(|v| v.state as i32)
        };
        let mut target = state.war_assign.get(&name).copied().filter(|t| {
            forced == Some(*t)
                || (open(*t) || vp_state == Some(*t))
                    && !behind(*t)
                    && (!hold_only || prepare || (own(*t) && !defend))
        });
        if target.is_none() {
            if let Some(old) = state.war_assign.remove(&name) {
                if let Some(n) = load.get_mut(&old) {
                    *n = n.saturating_sub(1);
                }
                // A target taken with a supply hub, port or railway: the bound pause starts.
                plan_war::captured(
                    state,
                    tools,
                    plan,
                    &name,
                    old,
                    &mine,
                    &me,
                    supply_read.as_ref(),
                    now,
                );
            }
            state.war_stage.remove(&name);
            state.war_move.remove(&name);
            state.war_since.remove(&name);
            let distance = |id: i32| -> Option<f64> {
                let (x, z) = state.centers.get(&id).copied()?;
                Some(position.map_or(0.0, |(px, pz)| ((x - px).powi(2) + (z - pz).powi(2)).sqrt()))
            };
            // An army_layout role with an `axis` follows its own axis while a state on it is
            // open (shakedown 10 Nov 2026: the north strike army was sent across the theatre).
            let own_axis = layout_entry(state, plan, &name)
                .map(|e| {
                    list(e, "axis")
                        .iter()
                        .filter_map(|v| v.as_i64().map(|v| v as i32))
                        .collect::<Vec<i32>>()
                })
                .filter(|axis| axis.iter().any(|id| open(*id)));
            let axes_here: Vec<Vec<i32>> = match own_axis {
                Some(axis) => vec![axis],
                None => axes.clone(),
            };
            let from_axes: Vec<(i32, f64)> = if hold_only && !prepare {
                Vec::new()
            } else {
                axes_here
                    .iter()
                    .filter_map(|axis| axis.iter().copied().find(|id| open(*id)))
                    .filter_map(|id| Some((id, distance(id)?)))
                    .collect()
            };
            let best = if !from_axes.is_empty() {
                from_axes.into_iter().min_by(|a, b| a.1.total_cmp(&b.1))
            } else {
                targets
                    .iter()
                    .filter(|(_, liberate)| !hold_only || (*liberate && !defend))
                    .filter(|(id, liberate)| !*liberate || layout_allows(state, plan, &name, *id))
                    .filter(|(id, _)| load.get(id).copied().unwrap_or(0) < per_target)
                    .filter_map(|(id, liberate)| {
                        let d = distance(*id)?;
                        Some((*id, if *liberate { d * 0.5 } else { d }))
                    })
                    .min_by(|a, b| a.1.total_cmp(&b.1))
            };
            // In a hold that prepares, an army with a victory-point row and no axis plans on
            // that row's state.
            let best = best.or_else(|| {
                vp_state
                    .filter(|_| prepare)
                    .filter(|st| open(*st))
                    .map(|st| (st, 0.0))
            });
            if let Some((id, _)) = best {
                state.war_assign.insert(name.clone(), id);
                *load.entry(id).or_default() += 1;
                target = Some(id);
            }
        }
        let Some(target) = target else { continue };
        let raw_orders = army["battle_plan_orders"].as_u64().unwrap_or(0);
        // The victory-point state replaces an attack target (never a retake of own land).
        let target = match vp_state {
            Some(st) if st != target && !targets.iter().any(|t| t.0 == target && t.1) => {
                if let Some(old) = state.war_assign.insert(name.clone(), st) {
                    if let Some(n) = load.get_mut(&old) {
                        *n = n.saturating_sub(1);
                    }
                }
                *load.entry(st).or_default() += 1;
                // an army that holds a front draws only the new offensive line
                if raw_orders > 0 {
                    state.war_stage.insert(name.clone(), 1);
                } else {
                    state.war_stage.remove(&name);
                }
                state.war_move.remove(&name);
                state.war_since.remove(&name);
                st
            }
            _ => target,
        };
        // `direct_moves`: attack with direct moves, state then province by province, instead of
        // battle plans (w11 and w23: the plans stalled for weeks in the Ethiopian mountains and a
        // direct move broke each stall).
        let direct = cfg["direct_moves"] == json!(true);
        // A retake moves province by province only inside a state the enemy holds part of (the
        // front tool takes no own-controlled state); an own state the enemy controls whole gets
        // the battle plan: front, offensive and execute without a planning wait.
        let liberate = direct
            || (targets.iter().any(|t| t.0 == target && t.1) && !taken_own.contains(&target));
        // Battle plan orders that plan (a planning bonus above zero): a front stands.
        let orders = if army["planning"]["mean"].as_f64().unwrap_or(0.0) > 0.0 {
            army["battle_plan_orders"].as_u64().unwrap_or(0)
        } else {
            0
        };
        let executing = army["plan_executing"] == json!(true);
        // REVIEW-WAR-LANE M6: an army past its lines (stage 2 or 3) whose lines the game dropped
        // (none read, not executing, not on a move: encircled, its target taken by another army,
        // merged) draws them again; before, its execute was refused every cooldown with nothing
        // to run, or verified on nothing and the army stood idle until the stall check
        // (only lines the game was read to hold count as dropped: a read that never shows any
        // is no evidence they went)
        let seen_key = format!("wl_lines:{name}");
        if state.war_stage.get(&name).is_some_and(|s| *s >= 2) && raw_orders > 0 {
            state.done.insert(seen_key.clone(), now);
        }
        if state.war_stage.get(&name).is_some_and(|s| *s >= 2)
            && !executing
            && raw_orders == 0
            && !state.war_move.contains(&name)
            && state.done.remove(&seen_key).is_some()
        {
            state.war_stage.remove(&name);
        }
        let stage = state.war_stage.get(&name).copied().unwrap_or(0);
        let standing_in_target = here == Some(target);
        let org = condition.get(&name).copied();
        // Progress: the army's main state changes, or the target changes. Reset on either,
        // with the ground held then as the mark for the stall check (provinces count too).
        // Ground is measured wherever the army stands, not only in its main state: a front
        // along a whole border advances through the states beside its target too, and ground
        // taken there read as a stall (live 15 Nov 2026: an army with its target in Begemder
        // took Tigray province by province and was stopped three times as stalled).
        let mut measured = vec![target];
        measured.extend(here.filter(|h| *h != target));
        if let Some(stands) = army["states"].as_object() {
            let mut more: Vec<i32> = stands
                .keys()
                .filter_map(|k| k.parse::<i32>().ok())
                .filter(|id| !measured.contains(id))
                .collect();
            more.sort_unstable();
            measured.extend(more);
        }
        let since = match state.war_since.get(&name) {
            Some((t, h, at)) if *t == target && *h == here => *at,
            _ => {
                state.war_since.insert(name.clone(), (target, here, now));
                match provinces_held(tools, &me, &measured) {
                    Some(count) => state.war_held.insert(name.clone(), (target, count)),
                    None => state.war_held.remove(&name),
                };
                now
            }
        };
        if cfg["avoid_pockets"] != json!(false) {
            if let Some(line) =
                pocket_fall_back(state, tools, plan, lease, army, &safe, cooldown, now)?
            {
                return Ok(Some(line));
            }
        }
        let own_target = targets.iter().any(|t| t.0 == target && t.1);
        // A hold phase attacks nothing: a plan still executing on enemy land is stopped. Its
        // lines stay, so the army plans on them until a phase with axes lets it execute.
        let holding_phase = prepare && !own_target && forced.is_none();
        if holding_phase && executing && !lines_only {
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_army_plan",
                json!({"army": name, "execute": false}),
                "wr",
            )?;
            if ok {
                state.war_stage.insert(name.clone(), 2);
                plan_war::replan(state, &name, target, now);
                state.war_since.insert(name.clone(), (target, here, now));
            }
            state.war_cool.insert(name.clone(), now + cooldown);
            return Ok(Some(format!(
                "war hold {name}: plan stopped for the hold phase (its lines stay): {ok} {why}"
            )));
        }
        // The leg of a plan path this army follows now (never while it retakes own land).
        let leg: Option<(i64, plan_route::Leg)> = vp
            .as_ref()
            .filter(|v| !own_target && (direct_mode || v.state as i32 == target))
            .and_then(|v| v.leg.clone().map(|leg| (v.target, leg)));
        // A leg starts at the held waypoint before its objective: the army goes there first.
        if let Some((goal, leg)) = &leg {
            match plan_route::stage(
                state, tools, lease, &name, *goal, leg, here, executing, stall, now,
            )? {
                plan_route::Stage::Ready => {}
                plan_route::Stage::Wait => {
                    state.war_cool.insert(name.clone(), now + cooldown);
                    continue;
                }
                plan_route::Stage::Acted(line) => {
                    state.war_cool.insert(name.clone(), now + cooldown);
                    return Ok(Some(line));
                }
            }
        }
        // A move round to another side of the target (the stall's second direction) runs.
        match plan_war::relocation(state, tools, lease, &name, target, here, stall, now)? {
            plan_war::Relocate::No => {}
            plan_war::Relocate::Wait => {
                state.war_cool.insert(name.clone(), now + cooldown);
                continue;
            }
            plan_war::Relocate::Acted(line) => {
                state.war_cool.insert(name.clone(), now + cooldown);
                return Ok(Some(line));
            }
        }
        // Low supply is acted on, not only waited out: a railway to the nearest node and more
        // trucks first, then a report for a decision (plan_war.rs supply_relief).
        if let Some((_, supply)) = org {
            if let Some(line) = plan_war::supply_relief(
                state,
                tools,
                lease,
                plan,
                army,
                supply_read.as_ref(),
                supply,
                &limits,
                now,
            )? {
                state.war_cool.insert(name.clone(), now + cooldown);
                return Ok(Some(line));
            }
        }
        // Below its organisation, supply or equipment limits (set below): the army may draw its
        // lines, and takes no step into enemy land.
        let mut limited = false;
        // Exhausted (organisation) or starving (supply): stop the plan, attack again when it
        // recovers, or after `rest_max_days` when the supply is above the hard hold (supply where
        // the army stands may never recover). A direct-move army has no plan to stop: it rests by
        // getting no new order (w24 kept pushing at 22-28% supply and organisation 17-27).
        if let Some((org, supply)) = org {
            let tired = limits.tired(state, &name, org);
            let starving = limits.starving(supply);
            // An executing plan is stopped under the fill floor too: the gate held back new
            // orders only, and a plan already executing went on attacking down to a third of
            // its equipment (live 15 Nov 2026).
            let short = limits.underfilled(fill.get(&name).copied()) && executing;
            if (tired || starving || short) && !state.war_rest.contains_key(&name) {
                if executing {
                    let (ok, why) = state.act(
                        tools,
                        lease,
                        "hoi4_army_plan",
                        json!({"army": name, "execute": false}),
                        "wr",
                    )?;
                    if ok {
                        state.war_rest.insert(name.clone(), now);
                    }
                    state.war_cool.insert(name.clone(), now + cooldown);
                    let fill_note = match fill.get(&name) {
                        Some(f) if short => format!(", equipment fill {:.0}%", f * 100.0),
                        _ => String::new(),
                    };
                    return Ok(Some(format!(
                        "war rest {name} (organisation {org:.0}, supply {supply:.0}%{fill_note}): {ok} {why}"
                    )));
                }
                if direct && !own_target {
                    state.war_rest.insert(name.clone(), now);
                }
            }
            let army_fill = fill.get(&name).copied();
            let underfilled = limits.underfilled(army_fill);
            if let Some(&since_rest) = state.war_rest.get(&name) {
                let recovered =
                    limits.fresh(state, &name, org) && limits.supplied(supply) && !underfilled;
                // A rest for organisation or supply ends after rest_max_days whatever they read
                // (they may never recover where the army stands). Equipment does recover, from
                // the lines and from disbanded divisions, so an army under the fill floor stays
                // at rest: sent back in at a third of its equipment it only loses the rest.
                let overdue = now - since_rest >= rest_max && !limits.held(supply) && !underfilled;
                if !recovered && !overdue {
                    if now - since_rest >= rest_max {
                        plan_war::held_note(
                            state,
                            &name,
                            format!("{name} stays in rest past rest_max_days: supply {supply:.0}% is below the hard hold"),
                        );
                    }
                    state.war_cool.insert(name.clone(), now + cooldown);
                    continue;
                }
                state.war_rest.remove(&name);
                state.war_since.insert(name.clone(), (target, here, now));
                let (tool, args, label) = if state.war_move.contains(&name) || direct {
                    (
                        "hoi4_army_move",
                        json!({"army": name, "state_id": target}),
                        "resume move",
                    )
                } else {
                    (
                        "hoi4_army_plan",
                        json!({"army": name, "execute": true}),
                        "resume",
                    )
                };
                let (ok, why) = state.act(tools, lease, tool, args, "wr")?;
                state.war_cool.insert(name.clone(), now + cooldown);
                return Ok(Some(format!(
                    "war {label} {name} -> state {target} (organisation {org:.0}, supply {supply:.0}%): {ok} {why}"
                )));
            }
            // No new attack order below the supply floor or the rest line; below the hard hold
            // not even a move to retake an own state.
            // Drawing a front or an offensive line is not an attack: an army short of
            // organisation, supply or equipment still gets its lines and plans on them while it
            // recovers. The limits hold back what attacks: the execute order and every move.
            let draws_lines =
                stage < 2 && !executing && !direct && !liberate && !state.war_move.contains(&name);
            limited = tired || starving || underfilled;
            let blocked = if own_target {
                limits.held(supply)
            } else {
                limited && !draws_lines
            };
            if blocked {
                let fill_note = army_fill
                    .map(|f| format!(", equipment fill {:.0}%", f * 100.0))
                    .unwrap_or_default();
                plan_war::held_note(
                    state,
                    &name,
                    format!(
                        "{name} gets no attack order: organisation {org:.0}, supply {supply:.0}%{fill_note}"
                    ),
                );
                state.war_cool.insert(name.clone(), now + cooldown);
                continue;
            }
        }
        // The pace of a plan path: after a waypoint falls the next leg waits for supply.
        if let Some((goal, leg)) = &leg {
            let supply = org.map(|o| o.1);
            if let Some(why) =
                plan_route::pace(state, plan, &name, *goal, leg, supply, &limits, now)
            {
                state.war_cool.insert(name.clone(), now + cooldown);
                if executing {
                    let (ok, said) = state.act(
                        tools,
                        lease,
                        "hoi4_army_plan",
                        json!({"army": name, "execute": false}),
                        "wr",
                    )?;
                    if ok {
                        // the execute order is given again when the pace lets the leg start
                        state.war_stage.insert(name.clone(), 2);
                    }
                    return Ok(Some(format!(
                        "war route {name}: plan stopped at the waypoint it took ({why}): {ok} {said}"
                    )));
                }
                continue;
            }
        }
        // After a captured hub, port or railway a direct-move army holds its next advance.
        if direct && !own_target {
            let mean = org.map(|o| o.1);
            if plan_war::bound_wait(state, plan, &name, supply_read.as_ref(), mean, now).is_some() {
                state.war_cool.insert(name.clone(), now + cooldown);
                continue;
            }
        }
        // `vp_targets`: the plan's victory-point provinces in order, each for a named army or any
        // army. The army goes for the first one not yet held (own land to retake comes first).
        // `vp_targets` with `direct_moves`: the army goes for its next victory-point province with
        // a direct move. Without direct moves the province's state is the battle plan's target
        // (chosen above), and the offensive takes the province.
        if !own_target && direct {
            if let Some((st, p)) = vp.as_ref().map(|v| (v.state, v.province)) {
                let on_way = state
                    .war_province
                    .get(&name)
                    .is_some_and(|(q, at)| i64::from(*q) == p && now - at < 3 * DAY);
                if on_way {
                    state.war_cool.insert(name.clone(), now + cooldown);
                    continue;
                }
                state.war_province.insert(name.clone(), (p as i32, now));
                let (ok, why) = state.act(
                    tools,
                    lease,
                    "hoi4_army_move",
                    json!({"army": name, "state_id": st, "province_id": p}),
                    "wv",
                )?;
                state.war_cool.insert(name.clone(), now + cooldown);
                return Ok(Some(format!(
                    "war vp target {name} -> province {p} (state {st}): {ok} {why}"
                )));
            }
        }
        // The offensive line runs through the depth of the army's victory-point province when
        // it lies in the target state (else through the middle of the state).
        let row: Option<i64> = vp
            .as_ref()
            .filter(|v| !own_target && v.state as i32 == target)
            .map(|v| v.province);
        let mut offensive_order = json!({"army": name, "state_id": target});
        if let Some(p) = row {
            offensive_order["province_id"] = json!(p);
        }
        // The line follows the plan's rows: when the row it was drawn for is held (or the
        // army's row changed) and the next row lies in the same state, the line is drawn again
        // at the new row's depth. The front is the same, so the plan keeps executing and no
        // planning wait starts; once per row, a refused order waits a day and under the ledger.
        if let Some(p) =
            row.filter(|_| stage >= 2 && !direct && !liberate && !state.war_move.contains(&name))
        {
            if let Some(old) = plan_war::line_behind(state, &name, target, p) {
                if !state.skipped(now, "line", &name) {
                    let (ok, why) = state.act(
                        tools,
                        lease,
                        "hoi4_army_offensive",
                        offensive_order.clone(),
                        "wl",
                    )?;
                    if !war_held_back(&why) {
                        if ok {
                            plan_war::line_redrawn(state, &name, target, p, executing, now);
                            // a new objective: the stall clock starts again
                            state.war_since.insert(name.clone(), (target, here, now));
                        } else {
                            state.skip(now, "line", &name, plan_war::LINE_RETRY);
                        }
                        state.war_cool.insert(name.clone(), now + cooldown);
                        let stood = if old == 0 {
                            "the middle of the state".to_string()
                        } else {
                            format!("province {old}")
                        };
                        return Ok(Some(format!(
                            "war offensive {name} -> state {target}: line drawn again at province {p}, the next row (it stood at {stood}): {ok} {why}"
                        )));
                    }
                }
            }
        }
        // Stalled: no progress for `stall_days` while ordered. Direct moves into the target
        // advance where battle plans do not (seen in Ethiopia: a plan that never left the
        // start state; moves took Bale and Sidamo).
        let ordered = executing || stage >= 3 || state.war_move.contains(&name);
        // An army inside its target that has not taken it for twice the stall time also gets a
        // direct move: it gathers the divisions on the state's centre instead of a thin plan line
        // (Wello stayed Ethiopian for two months with 12 divisions inside it, live 6 Nov 2026).
        // Backoff: each direct move that did not get the army out of its state doubles the wait
        // before the next one (w17 re-issued one stalled move 18 times, each a full army order,
        // while the army stayed put and scattered).
        let repeats = match state.war_repeat.get(&name) {
            Some((t, h, n)) if *t == target && *h == here => *n,
            _ => 0,
        };
        let stall_now = stall * (1 << repeats.min(3));
        let stuck_inside = standing_in_target && now - since >= 2 * stall_now;
        // A plan that was executing and stands stopped now, its lines still drawn (a rest for
        // organisation, supply or casualties stopped it), is not a stall: nothing was attacking. It goes back before its
        // execute order and through the planning wait, instead of into the stall's direct move
        // (which broke the rest and sent tired divisions forward without a plan).
        //
        // The same holds after a direct move (a stall's last resort, or a rest resumed as a
        // move): once the move is a few days old and the army stands with its front and its
        // offensive line drawn, it returns to its plan. Left in move mode it waited for the
        // next stall move, each twice as late as the last, with full planning bonus and no
        // execute order (live 14 Nov 2026: three armies stood so from June to December).
        let lines = army["battle_plan_orders"].as_u64().unwrap_or(0);
        let settled = state.war_move.contains(&name) && now - since >= MOVE_SETTLES;
        let moved_long_ago = settled && lines >= 2;
        // An army sent on a move because its front could not be drawn (the tool found no
        // highlighted front that time) has no lines at all. It does not stay in move mode
        // either: after the move has settled its front is tried again, so one failed front
        // order does not leave a whole axis without a battle plan (live 15 Nov 2026: the
        // southern army's front failed once in February and it never got a plan; the second
        // front never opened).
        if settled
            && lines < 2
            && army["plan_executing"] == json!(false)
            && !standing_in_target
            && !direct
            && !liberate
        {
            state.war_move.remove(&name);
            state.war_stage.insert(name.clone(), lines.min(1) as u8);
            state.war_since.insert(name.clone(), (target, here, now));
            state.war_cool.insert(name.clone(), now + cooldown);
            continue;
        }
        // A plan the game stopped when its offensive line was drawn again for the next row
        // executes again at once: the front is the same and its planning stands, so it does
        // not go back through the planning wait like a plan stopped for a rest.
        if army["plan_executing"] == json!(false)
            && lines > 0
            && !state.war_move.contains(&name)
            && !direct
            && !liberate
            && !holding_phase
            && plan_war::redrawn_lately(state, &name, now)
        {
            let (ok, why) = state.act(
                tools,
                lease,
                "hoi4_army_plan",
                json!({"army": name, "execute": true}),
                "wr",
            )?;
            if !war_held_back(&why) {
                plan_war::redraw_settled(state, &name);
                if ok {
                    state.war_stage.insert(name.clone(), 3);
                    state.war_since.insert(name.clone(), (target, here, now));
                }
                state.war_cool.insert(name.clone(), now + cooldown);
                return Ok(Some(format!(
                    "war execute {name} -> state {target}: the plan stopped when its line was drawn again, executed again without a planning wait: {ok} {why}"
                )));
            }
        }
        if (stage >= 3 || moved_long_ago)
            && army["plan_executing"] == json!(false)
            && lines > 0
            && (!state.war_move.contains(&name) || moved_long_ago)
            && !direct
            && !liberate
        {
            state.war_move.remove(&name);
            state.war_stage.insert(name.clone(), 2);
            plan_war::replan(state, &name, target, now);
            state.war_since.insert(name.clone(), (target, here, now));
            state.war_cool.insert(name.clone(), now + cooldown);
            continue;
        }
        // Never in a hold phase: the stall's answers end in a direct move into the target, and
        // the phase attacks nothing (an army left in move mode waits the hold out).
        if ordered
            && !holding_phase
            && (!standing_in_target || stuck_inside)
            && now - since >= stall_now
        {
            // Progress is ground taken, not only a new main state: an offensive that takes
            // provinces of its target is advancing, however long the state takes to fall.
            if let Some(count) = provinces_held(tools, &me, &measured) {
                let before = state.war_held.insert(name.clone(), (target, count));
                if matches!(before, Some((t, n)) if t == target && count > n) {
                    // ground was taken since the mark: the next stall plans again first
                    state.war_replan.remove(&name);
                    state.war_since.insert(name.clone(), (target, here, now));
                    state.war_cool.insert(name.clone(), now + cooldown);
                    continue;
                }
            }
            // Where the plan asks for it (`war.stall_rush`), the first answer to an executing
            // plan that stands still is the rush mode: the plan keeps executing and the stall
            // clock starts again (plan_war.rs stall_rush).
            if executing && !direct && !liberate {
                if let Some((ok, line)) = plan_war::stall_rush(
                    state,
                    tools,
                    lease,
                    plan,
                    &name,
                    target,
                    (now - since) / DAY,
                    now,
                )? {
                    if ok {
                        state.war_since.insert(name.clone(), (target, here, now));
                    }
                    state.war_cool.insert(name.clone(), now + cooldown);
                    return Ok(Some(line));
                }
            }
            // A stalled offensive is planned again before anything else: the plan stops, the
            // divisions stand on their line, regain organisation, entrench and build planning
            // bonus, and the execute order waits for the planning gate again. Attacking on
            // without a pause spends the bonus in the first days and never gets it back.
            let replans = match state.war_replan.get(&name) {
                Some((t, n)) if *t == target => *n,
                _ => 0,
            };
            let replans_max = cfg["replans"].as_u64().map_or(REPLANS, |n| n as u32);
            if executing && !direct && !liberate && replans < replans_max {
                let (ok, why) = state.act(
                    tools,
                    lease,
                    "hoi4_army_plan",
                    json!({"army": name, "execute": false}),
                    "wr",
                )?;
                if ok {
                    state.war_stage.insert(name.clone(), 2);
                    plan_war::replan(state, &name, target, now);
                    state.war_replan.insert(name.clone(), (target, replans + 1));
                    state.war_since.insert(name.clone(), (target, here, now));
                }
                state.war_cool.insert(name.clone(), now + cooldown);
                return Ok(Some(format!(
                    "war stalled {name} {} days on state {target}: plan stopped to plan again ({} of {replans_max}): {ok} {why}",
                    (now - since) / DAY,
                    replans + 1
                )));
            }
            // The first stall on a target brings a second direction (plan_war.rs): an idle army
            // beside the target, else this army goes round; the next stall is the direct move.
            // An army on a plan path keeps its route: its stall goes to the direct move.
            if !standing_in_target && !liberate && !state.war_move.contains(&name) && leg.is_none()
            {
                let flanks: HashSet<String> = list(&roster, "armies")
                    .iter()
                    .filter(|a| {
                        let n = text(&a["army"]);
                        let at = a["main_state"].as_i64().map(|s| s as i32);
                        a["division_count"].as_u64().unwrap_or(0) >= min_army
                            && !reserve.iter().any(|r| r == n)
                            && !guards.contains_key(n)
                            && !plan_military::holding(state, n)
                            && (theatre.is_empty()
                                || at.is_some_and(|s| {
                                    theatre.contains(&s) || !mine_ids.contains(&s)
                                }))
                    })
                    .map(|a| text(&a["army"]).to_string())
                    .collect();
                let foes: Vec<String> = enemies.iter().cloned().collect();
                if let Some(line) = plan_war::second_direction(
                    state, tools, plan, lease, &roster, &name, target, here, executing, &flanks,
                    &foes, now,
                )? {
                    state.war_cool.insert(name.clone(), now + cooldown);
                    return Ok(Some(line));
                }
            }
            // On a plan path the direct move goes to the leg's waypoint, not the state's centre;
            // without a path, to the army's victory-point province when it lies in the target:
            // the move gathers the army on the province the plan is after (the state's centre
            // may be days of mountain away from it, and the front spreads the army along the
            // whole border, so the province was never attacked in strength).
            let mut stalled = json!({"army": name, "state_id": target});
            if let Some((_, leg)) = leg.as_ref().filter(|(_, l)| l.state as i32 == target) {
                stalled["province_id"] = json!(leg.province);
            } else if let Some(v) = vp
                .as_ref()
                .filter(|v| !own_target && v.state as i32 == target)
            {
                stalled["province_id"] = json!(v.province);
            }
            let (ok, why) = state.act(tools, lease, "hoi4_army_move", stalled, "wm")?;
            state.war_move.insert(name.clone());
            state.war_since.insert(name.clone(), (target, here, now));
            state
                .war_repeat
                .insert(name.clone(), (target, here, repeats + 1));
            state.war_cool.insert(name.clone(), now + cooldown);
            return Ok(Some(format!(
                "war stalled {name} {} days -> move to state {target}: {ok} {why}",
                (now - since) / DAY
            )));
        }
        if state.war_move.contains(&name) && !(liberate && standing_in_target) {
            // Moving: wait for progress (the stall check above re-issues the move). Inside a
            // state to retake or take, go on province by province below.
            continue;
        }
        let (tool, args, label, next_stage) = if liberate {
            if standing_in_target {
                // Inside the state: go for the nearest province the enemy holds in it (w22: the
                // army waited inside Eritrea while it was taken around it and starved).
                let detail = tools.call("hoi4_states", &json!({"query": target.to_string()}))?;
                let (ax, az) = position.unwrap_or((0.0, 0.0));
                let nearest = list(&detail, "states")
                    .first()
                    .map(|row| list(row, "provinces"))
                    .unwrap_or_default()
                    .iter()
                    .filter(|p| {
                        let c = text(&p["controller"]);
                        !c.is_empty() && c != me
                    })
                    .filter_map(|p| {
                        let id = p["province"].as_i64()? as i32;
                        let (x, z) = (p["x"].as_f64()?, p["z"].as_f64()?);
                        // Victory points first, largest first, then nearest (w24 held four
                        // provinces of Shewa but never Addis Abeba's own, so Ethiopia never
                        // came near capitulation).
                        let vp = p["victory_points"].as_f64().unwrap_or(0.0);
                        Some((id, (x - ax).powi(2) + (z - az).powi(2) - vp * 1.0e9))
                    })
                    .min_by(|a, b| a.1.total_cmp(&b.1));
                let Some((province, _)) = nearest else {
                    state.war_cool.insert(name.clone(), now + cooldown * 3);
                    continue;
                };
                // Still on the way to the same province: let it arrive (no repeated orders).
                if state
                    .war_province
                    .get(&name)
                    .is_some_and(|(p, at)| *p == province && now - at < 3 * DAY)
                {
                    state.war_cool.insert(name.clone(), now + cooldown);
                    continue;
                }
                state.war_province.insert(name.clone(), (province, now));
                (
                    "hoi4_army_move",
                    json!({"army": name, "state_id": target, "province_id": province}),
                    "move",
                    0,
                )
            } else {
                (
                    "hoi4_army_move",
                    json!({"army": name, "state_id": target}),
                    "move",
                    0,
                )
            }
        } else if stage == 0 && !executing {
            (
                "hoi4_army_front",
                json!({"army": name, "state_id": target}),
                "front",
                1,
            )
        } else if stage == 1 {
            (
                "hoi4_army_offensive",
                offensive_order.clone(),
                "offensive",
                2,
            )
        } else if stage == 2 {
            if holding_phase {
                plan_war::held_note(
                    state,
                    &name,
                    format!("{name} holds: its lines on state {target} are drawn and it plans; the phase attacks nothing"),
                );
                state.war_cool.insert(name.clone(), now + cooldown);
                continue;
            }
            // Planning before execution and the bound pause after a captured hub (plan_war.rs).
            // Own land the enemy took is retaken at once: no planning wait.
            let mean = org.map(|o| o.1);
            let planning = army["planning"]["mean"].as_f64();
            if !own_target
                && plan_war::execute_gate(
                    state,
                    plan,
                    &name,
                    target,
                    supply_read.as_ref(),
                    mean,
                    planning,
                    now,
                )
                .is_some()
            {
                state.war_cool.insert(name.clone(), now + cooldown);
                continue;
            }
            // A pincer waits for the other arm so both go in together (plan_encircle.rs).
            if plan_encircle::launch_wait(state, plan, &name, &roster, &limits, now).is_some() {
                state.war_cool.insert(name.clone(), now + cooldown);
                continue;
            }
            (
                "hoi4_army_plan",
                json!({"army": name, "execute": true}),
                "execute",
                3,
            )
        } else {
            state.war_cool.insert(name.clone(), now + cooldown);
            continue;
        };
        let one_province = args.get("province_id").is_some();
        let (ok, why) = state.act(tools, lease, tool, args, "wr")?;
        if !ok && war_held_back(&why) {
            // not sent: this army waits, the next one gets its order
            state.war_cool.insert(name.clone(), now + cooldown);
            continue;
        }
        if ok && label == "front" {
            // The offensive line follows its front in the same step: the two are one order to
            // a player, and apart they were two turns of the war block with other domains in
            // between (and the pause between stages is game time, which stands still in a
            // paused opening).
            state.war_stage.insert(name.clone(), 1);
            let (ok2, why2) = state.act(
                tools,
                lease,
                "hoi4_army_offensive",
                offensive_order.clone(),
                "wr",
            )?;
            if ok2 {
                state.war_stage.insert(name.clone(), 2);
                plan_war::drawn(state, &name, target, now);
                plan_war::line_drawn(state, &name, target, row);
                state.war_cool.insert(name.clone(), now + WAR_STAGE_PAUSE);
                return Ok(Some(format!(
                    "war front and offensive {name} -> state {target}: ok"
                )));
            }
            state.war_cool.insert(name.clone(), now + cooldown);
            if war_held_back(&why2) {
                return Ok(Some(format!("war front {name} -> state {target}: ok")));
            }
            return Ok(Some(format!(
                "war front {name} -> state {target}: ok; offensive: false {why2}"
            )));
        }
        if ok {
            state.war_stage.insert(name.clone(), next_stage);
            state.war_cool.insert(name.clone(), now + WAR_STAGE_PAUSE);
            if next_stage == 3 {
                state.war_since.insert(name.clone(), (target, here, now));
            }
            if next_stage == 2 {
                plan_war::drawn(state, &name, target, now);
                plan_war::line_drawn(state, &name, target, row);
            }
            // A liberation move is a direct move: wait for progress, and let the stall check
            // (with its backoff) re-issue it (live 8 Nov 2026: the same move to an occupied own
            // state went out 13 times in three minutes).
            if label == "move" && !one_province {
                state.war_move.insert(name.clone());
                state.war_since.insert(name.clone(), (target, here, now));
            }
            return Ok(Some(format!("war {label} {name} -> state {target}: ok")));
        }
        // The army has a front already (the game refuses a second one the same way): go on to
        // the offensive instead of stepping into the state.
        if label == "front" && (orders > 0 || raw_orders > 0) {
            state.war_stage.insert(name.clone(), 1);
            state.war_cool.insert(name.clone(), now + WAR_STAGE_PAUSE);
            return Ok(Some(format!(
                "war front {name} -> state {target}: false {why} (it has {} battle plan order(s): the offensive follows)",
                orders.max(raw_orders)
            )));
        }
        // The step into the state below is a move into enemy land. An army below its limits
        // does not take it, and no army does in a hold phase: drawing a line is all they may do
        // there, so the front is tried again after the cooldown.
        if label == "front" && (limited || holding_phase) {
            state.war_cool.insert(name.clone(), now + cooldown);
            return Ok(Some(format!(
                "war front {name} -> state {target}: false {why} (no step into the state: {})",
                if holding_phase {
                    "the phase holds"
                } else {
                    "the army is below its limits"
                }
            )));
        }
        // No foothold for a front line yet: step into the state first.
        if label == "front" {
            let (ok, why2) = state.act(
                tools,
                lease,
                "hoi4_army_move",
                json!({"army": name, "state_id": target}),
                "wm",
            )?;
            if ok {
                state.war_move.insert(name.clone());
                state.war_since.insert(name.clone(), (target, here, now));
            }
            state.war_cool.insert(name.clone(), now + cooldown);
            return Ok(Some(format!(
                "war move {name} -> state {target}: {ok} {why2} (front: {why})"
            )));
        }
        state.war_cool.insert(name.clone(), now + cooldown);
        return Ok(Some(format!(
            "war {label} {name} -> state {target}: false {why}"
        )));
    }
    Ok(None)
}

/// Where an army goes for its next victory point.
pub(super) struct Vp {
    /// the state and province to take now: the next waypoint of a followed path, else the target
    pub(crate) state: i64,
    pub(crate) province: i64,
    /// the victory-point province itself
    pub(crate) target: i64,
    /// the leg of the plan's path, when one is followed
    pub(crate) leg: Option<plan_route::Leg>,
}

/// The army's next `vp_targets` province not yet held: the first entry in plan order that names
/// this army (its army_layout role or its name), or no army. An entry with a `path` is followed
/// waypoint by waypoint (plan_route.rs); without one, or when the path is closed, the entry's own
/// state and province are the target and the war step routes on its own.
#[allow(clippy::too_many_arguments)]
pub(super) fn vp_choice(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    roster: &Value,
    army: &Value,
    me: &str,
    enemies: &HashSet<String>,
    vp_rows: &mut HashMap<i64, Value>,
    now: GameHour,
) -> Option<Vp> {
    let name = text(&army["army"]);
    let vp = plan["vp_targets"].as_array()?;
    let names: Vec<String> = list(roster, "armies")
        .iter()
        .map(|a| text(&a["army"]).to_string())
        .collect();
    let chosen = {
        let by_layout = |t: &Value| state.layout.get(text(&t["army"])).cloned();
        let mine_now = |t: &Value| {
            by_layout(t).is_some_and(|a| a == name)
                || (by_layout(t).is_none() && text(&t["army"]).contains(name))
        };
        let unowned = |t: &Value| {
            by_layout(t).is_none_or(|a| a.is_empty())
                && !names.iter().any(|n| text(&t["army"]).contains(n.as_str()))
        };
        let mut chosen = None;
        for t in vp {
            if !(mine_now(t) || unowned(t)) {
                continue;
            }
            let (Some(p), Some(st)) = (t["province"].as_i64(), t["state"].as_i64()) else {
                continue;
            };
            let row = plan_route::state_row(tools, vp_rows, st);
            let holder = list(&row, "provinces")
                .iter()
                .find(|r| r["province"].as_i64() == Some(p))
                .map(|r| text(&r["controller"]).to_string())
                .unwrap_or_default();
            // A row a country outside the war holds waits for its own war: the armour laid out
            // for Poland took its first western row (Liege, Belgium neutral) and drew its front
            // on Wallonia (g17g2, 18 Nov 2026). An unread holder keeps the row.
            if !holder.is_empty() && holder != me && !enemies.contains(&holder) {
                continue;
            }
            if holder != me {
                chosen = Some((t, st, p));
                break;
            }
        }
        chosen
    };
    let (t, st, p) = chosen?;
    // States searched for the path's waypoints: the target's, the army's, the theatre, then the
    // own and enemy states nearest the target.
    let mut candidates: Vec<i64> = vec![st];
    candidates.extend(army["main_state"].as_i64());
    candidates.extend(
        list(&plan["war"], "theatre")
            .iter()
            .filter_map(Value::as_i64),
    );
    if let Some((tx, tz)) = state.centers.get(&(st as i32)).copied() {
        let mut near: Vec<(i64, f64)> = state
            .centers
            .iter()
            .map(|(id, (x, z))| (i64::from(*id), (x - tx).powi(2) + (z - tz).powi(2)))
            .collect();
        near.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        candidates.extend(near.into_iter().map(|(id, _)| id));
    }
    let mut seen = HashSet::new();
    candidates.retain(|id| seen.insert(*id));
    let leg = match plan_route::choose(
        state,
        tools,
        vp_rows,
        name,
        t,
        me,
        enemies,
        &candidates,
        now,
    ) {
        plan_route::Routing::Path(leg) => Some(leg),
        plan_route::Routing::Own(_) => None,
    };
    Some(match leg {
        Some(leg) => Vp {
            state: leg.state,
            province: leg.province,
            target: p,
            leg: Some(leg),
        },
        None => Vp {
            state: st,
            province: p,
            target: p,
            leg: None,
        },
    })
}

/// A pocket forming: much of the land around the army is held by others. Fall back to the nearest
/// fully held own state (`safe`) once, then re-check (w24: armies were encircled). None when
/// the army is not at risk, fell back less than 3 game days ago, or no other state is safe.
#[allow(clippy::too_many_arguments)]
pub(super) fn pocket_fall_back(
    state: &mut State,
    tools: &dyn Tools,
    plan: &Value,
    lease: &str,
    army: &Value,
    safe: &[(i32, (f64, f64))],
    cooldown: GameHour,
    now: GameHour,
) -> Result<Option<String>> {
    let name = text(&army["army"]).to_string();
    // `war.pocket_share` (0.5) outside safe own land, the game-side flag (0.7) anywhere
    if !plan_war::pocket_risk(plan, army, safe) || state.skipped(now, "pocket", &name) {
        return Ok(None);
    }
    let here = army["main_state"].as_i64().map(|s| s as i32);
    let Some((ax, az)) = here.and_then(|s| state.centers.get(&s).copied()) else {
        return Ok(None);
    };
    // Only a state within `war.pocket_reach` (map units between state centres, default 150:
    // neighbours, never across the sea) and, for an army_layout role, one of its own states
    // (shakedown 10 Nov 2026: Eritrea, a border state with the enemy on three sides, read as a
    // pocket and its armies fell back to Somaliland, 2000 km away by sea).
    let reach = plan["war"]["pocket_reach"].as_f64().unwrap_or(150.0);
    let d = |p: &(f64, f64)| ((p.0 - ax).powi(2) + (p.1 - az).powi(2)).sqrt();
    let Some((safe_id, _)) = safe
        .iter()
        .filter(|(id, _)| Some(*id) != here)
        .filter(|(_, at)| d(at) <= reach)
        .filter(|(id, _)| layout_allows(state, plan, &name, *id))
        .min_by(|a, b| d(&a.1).total_cmp(&d(&b.1)))
        .copied()
    else {
        return Ok(None);
    };
    let (ok, why) = state.act(
        tools,
        lease,
        "hoi4_army_move",
        json!({"army": name, "state_id": safe_id}),
        "wp",
    )?;
    state.skip(now, "pocket", &name, 3 * DAY);
    state.war_move.remove(&name);
    state.war_province.remove(&name);
    state.war_cool.insert(name.clone(), now + cooldown * 2);
    Ok(Some(format!(
        "war pocket {name}: {:.0}% of the land around it is held by others -> back to state {safe_id}: {ok} {why}",
        army["threat"]["share"].as_f64().unwrap_or(0.0) * 100.0
    )))
}
