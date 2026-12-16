//! PIECE 5: SCALE AND KINDS.
//! - Multi-axis offensives: an operation carries any number of axes, each with its own army
//!   group, armies and objectives (`operations[].axes` rows; [`super::ops::from_plan`]); army
//!   groups are made as the armies need them (alloc::structure, no cap of two).
//! - Supply-limited advance: an axis whose segments' supply falls below the operation's floor
//!   stops its plans and resumes above the floor plus a band ([`axis_wishes`]).
//! - Mud and winter from the game's weather data, never a calendar: an axis whose ground's
//!   expected attack factor (hoi4_weather, the map's weather tables and the weather_* static
//!   modifiers) is at or below `bad_ground` does not start and stops while it lasts
//!   ([`axis_wishes`], [`ground_ready`]).
//! - Combined sea operations ([`SeaOp`]): air superiority and sea control as gates, several
//!   landings at once onto ports, the build-up through the taken port, the break-out as the
//!   land axis of the same operation.
//! - Strategic redeployment: control.rs `Intent::Rail` when the allocation moves a force further
//!   than `rail_hops` (the direct order is a NEED to the bridge; a move stands in for it).
//! - Paratroopers ([`paradrops`]): optional, when the air over the target is ours and the target
//!   lies behind the enemy line.
//! - Port guards ([`port_guards`]): a reserve division on each own port the enemy can land on.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use super::control::{Intent, OpIntents};
use super::core_draft::{GameHour, Order};
use super::front::{FrontModel, Relation};
use super::ops::{Operation, Phase};
use super::world::{ProvId, StateId, World};

#[derive(Clone, Debug, PartialEq)]
pub struct TheatreParams {
    /// the expected army attack factor at or below which the ground is bad (mud: -0.4 attack on
    /// 1.20; snow likewise): the weather gate of plan_operation uses the same reading
    pub bad_ground: f64,
    pub supply_band: f64,
    /// air share over a landing or a drop zone that gates it
    pub air_gate: f64,
    /// own naval strength against the enemy's in the crossing's sea regions that gates a landing
    pub sea_gate: f64,
}

impl Default for TheatreParams {
    fn default() -> Self {
        TheatreParams {
            bad_ground: -0.3,
            supply_band: 0.1,
            air_gate: 0.6,
            sea_gate: 1.2,
        }
    }
}

/// The ground on an axis: the worst expected attack factor of its segments.
pub fn axis_ground(op: &Operation, axis: usize, m: &FrontModel) -> f64 {
    op.axes[axis]
        .from_states
        .iter()
        .flat_map(|s| m.by_state.get(s).into_iter().flatten())
        .filter(|i| op.enemies.contains(&m.segments[**i].tag))
        .map(|i| m.segments[*i].weather)
        .fold(0.0, f64::min)
}

/// May the operation start on this ground? (mud and winter from the weather read)
pub fn ground_ready(op: &Operation, m: &FrontModel, p: &TheatreParams) -> Result<(), String> {
    for k in 0..op.axes.len() {
        let g = axis_ground(op, k, m);
        if g <= p.bad_ground {
            return Err(format!(
                "axis {k}: expected attack factor {g:+.2} at or below {:+.2} (mud or snow)",
                p.bad_ground
            ));
        }
    }
    Ok(())
}

/// Per axis army wishes for supply and ground: army -> (execute, cause). An executing axis on bad
/// ground or short of supply stops; it resumes above the floor plus the band. `was` = the
/// armies' current executing flags.
pub fn axis_wishes(
    op: &Operation,
    m: &FrontModel,
    w: &World,
    p: &TheatreParams,
) -> BTreeMap<String, (bool, String)> {
    let mut out = BTreeMap::new();
    if !matches!(
        op.phase,
        Phase::Breakthrough | Phase::Exploit | Phase::Close
    ) {
        return out;
    }
    for (k, axis) in op.axes.iter().enumerate() {
        let segs: Vec<usize> = axis
            .from_states
            .iter()
            .flat_map(|s| m.by_state.get(s).into_iter().flatten().copied())
            .filter(|i| op.enemies.contains(&m.segments[*i].tag))
            .collect();
        let ground = axis_ground(op, k, m);
        for a in &axis.armies {
            let Some(&ai) = w.army_index.get(a) else {
                continue;
            };
            let executing = w.armies[ai].executing;
            // THE ARMY'S OWN SUPPLY, as hoi4_supply weighs it (each division by its need when
            // read): the lowest per-state mean over the states the axis started from measured
            // whatever stood there after reshaping (a live bed stopped all six armies at 0.16
            // while the armies read 96 to 100%); an overdrawn stack is the front line's to
            // spread, never a stop for the army
            let (sw, ww) = w.armies[ai]
                .divs
                .iter()
                .map(|d| &w.divs[*d])
                .filter(|d| d.read)
                .fold((0.0, 0.0), |(s, n), d| {
                    let k = d.supply_need.filter(|x| *x > 0.0).unwrap_or(1.0);
                    (s + d.supply * k, n + k)
                });
            let supply = if ww > 0.0 { sw / ww } else { 1.0 };
            let _ = &segs;
            let floor = op.params.min_supply + if executing { 0.0 } else { p.supply_band };
            let (go, why) = if supply < floor {
                (false, format!("{}:axis{k}:supply {supply:.2} below {floor:.2} (army mean; from states {:?})", op.id, axis.from_states))
            } else if ground <= p.bad_ground {
                (false, format!("{}:axis{k}:ground {ground:+.2}", op.id))
            } else {
                (true, format!("{}:axis{k}:advance", op.id))
            };
            out.insert(a.clone(), (go, why));
        }
    }
    out
}

/// A combined sea operation's inputs beyond the picture.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SeaOp {
    /// (landing army, departure own state, beach state, port province aimed at)
    pub landings: Vec<(String, StateId, StateId, Option<ProvId>)>,
    /// armies that follow through a taken port
    pub follow: Vec<String>,
    /// fallback sea gate when hoi4_invasion_gates is not read: own / enemy naval strength in the
    /// crossing's regions (planned or read)
    pub sea_ratio: Option<f64>,
    /// air share over the beaches (read or planned)
    pub air_share: Option<f64>,
    /// preparation days the plan wants done before a launch (the game's need is not read:
    /// hoi4_invasion_gates `preparation_days_needed` is null)
    pub prep_days: Option<f64>,
    pub drawn: bool,
    pub launched: bool,
}

impl SeaOp {
    /// From a plan row's `sea` object: {landings: [{army, from_state, state, province}],
    /// follow: [army], sea_ratio, air_share, prep_days}.
    pub fn from_row(row: &Value) -> SeaOp {
        let s = &row["sea"];
        SeaOp {
            landings: s["landings"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|l| {
                    Some((
                        l["army"].as_str()?.to_string(),
                        l["from_state"].as_u64()? as u32,
                        l["state"].as_u64()? as u32,
                        l["province"].as_u64().map(|p| p as u32),
                    ))
                })
                .collect(),
            follow: s["follow"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|a| a.as_str().map(str::to_string))
                .collect(),
            sea_ratio: s["sea_ratio"].as_f64(),
            air_share: s["air_share"].as_f64(),
            prep_days: s["prep_days"].as_f64(),
            drawn: false,
            launched: false,
        }
    }

    /// The gates: air superiority over the beaches, and the game's own readiness test for every
    /// drawn invasion (hoi4_invasion_gates: `can_transfer` = every division at the source, every
    /// sea region of the path controlled by our side, no blocked strait) with the plan's
    /// preparation days; without that read, the planned sea ratio. Unread = closed.
    pub fn gates(&self, w: &World, inv: Option<&Value>, p: &TheatreParams) -> Result<(), String> {
        let air = self.air_share.or_else(|| {
            let v: Vec<f64> = self
                .landings
                .iter()
                .filter_map(|l| w.air_share.get(&l.2).copied())
                .collect();
            (!v.is_empty()).then(|| v.iter().copied().fold(1.0, f64::min))
        });
        match air {
            Some(a) if a >= p.air_gate => {}
            Some(a) => {
                return Err(format!(
                    "air over the beaches {a:.2} below {:.2}",
                    p.air_gate
                ))
            }
            None => return Err("air over the beaches unread".into()),
        }
        if let Some(rows) = inv.and_then(|b| {
            b["orders"]
                .as_array()
                .or(b["invasions"].as_array())
                .or(b.as_array())
        }) {
            let aimed: Vec<ProvId> = self.landings.iter().filter_map(|l| l.3).collect();
            let mine: Vec<&Value> = rows
                .iter()
                .filter(|r| {
                    aimed.is_empty()
                        || r["landing_province"]
                            .as_u64()
                            .is_some_and(|x| aimed.contains(&(x as u32)))
                })
                .collect();
            if mine.len() < self.landings.len() {
                return Err(format!(
                    "{} of {} invasion orders drawn",
                    mine.len(),
                    self.landings.len()
                ));
            }
            if let Some(r) = mine.iter().find(|r| r["can_transfer"] != json!(true)) {
                return Err(format!("invasion order {} cannot transfer yet (the game's own test: divisions at the source, sea control, straits)", r["id"]));
            }
            if let Some(need) = self.prep_days {
                if let Some(r) = mine
                    .iter()
                    .find(|r| r["preparation_days_done"].as_f64().unwrap_or(0.0) < need)
                {
                    return Err(format!(
                        "invasion order {} prepared {} of {need} days",
                        r["id"], r["preparation_days_done"]
                    ));
                }
            }
            return Ok(());
        }
        match self.sea_ratio {
            Some(r) if r >= p.sea_gate => Ok(()),
            Some(r) => Err(format!(
                "sea strength ratio {r:.2} below {:.2} (invasion gates unread)",
                p.sea_gate
            )),
            None => Err(
                "sea control unread (hoi4_invasion_gates and the plan's sea ratio both absent)"
                    .into(),
            ),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn order(
        op_id: &str,
        hour: GameHour,
        what: &str,
        army: &str,
        tool: &str,
        args: Value,
        cause: String,
        value: f64,
    ) -> Order {
        Order {
            id: format!("u:{hour}:sea:{op_id}:{what}:{army}"),
            lane: super::control::LANE,
            tool: tool.into(),
            args,
            objects: vec![format!("army:{army}")],
            cause,
            value,
            expect: None,
            undoes: Vec::new(),
        }
    }

    /// Draw every landing once (preparation starts with the drawing); launch every landing army in
    /// the same hour when `launch` (the operation reached its attack) and the gates are open; then
    /// the build-up: follow armies move to the first beach that is ours.
    pub fn orders(
        &mut self,
        op_id: &str,
        w: &World,
        inv: Option<&Value>,
        p: &TheatreParams,
        launch: bool,
        hour: GameHour,
    ) -> (Vec<Order>, Option<String>) {
        let mut out = Vec::new();
        if !self.drawn {
            for (army, from, state, prov) in &self.landings {
                if !w.army_index.contains_key(army) {
                    continue;
                }
                let mut args = json!({"army": army, "state_id": state, "source_state_id": from});
                if let Some(pr) = prov {
                    args["target_province"] = json!(pr);
                }
                out.push(Self::order(
                    op_id,
                    hour,
                    "draw",
                    army,
                    "hoi4_naval_invasion",
                    args,
                    format!("{op_id}:draw:{state}"),
                    4.0,
                ));
            }
            self.drawn = true;
            return (out, Some("invasions drawn; preparation runs".into()));
        }
        if !self.launched {
            if let Err(why) = self.gates(w, inv, p) {
                return (out, Some(why));
            }
            if !launch {
                return (
                    out,
                    Some("gates open; the operation has not reached its attack".into()),
                );
            }
            for (army, _, state, _) in &self.landings {
                if w.army_index.contains_key(army) {
                    out.push(Self::order(
                        op_id,
                        hour,
                        "launch",
                        army,
                        "hoi4_army_plan",
                        json!({"army": army, "execute": true}),
                        format!("{op_id}:landing:{state}"),
                        5.0,
                    ));
                }
            }
            self.launched = true;
            return (out, None);
        }
        // build-up: a beach that is ours takes the follow armies
        let held: Vec<&(String, StateId, StateId, Option<ProvId>)> =
            self.landings.iter().filter(|l| w.is_own(l.2)).collect();
        if let Some(beach) = held.first() {
            for f in &self.follow {
                let Some(&fi) = w.army_index.get(f) else {
                    continue;
                };
                if w.armies[fi].divs.is_empty() {
                    continue;
                }
                let ids: Vec<String> = w.armies[fi]
                    .divs
                    .iter()
                    .map(|i| w.divs[*i].id.clone())
                    .take(24)
                    .collect();
                let to = beach
                    .3
                    .or_else(|| w.state_provs.get(&beach.2).and_then(|v| v.first().copied()))
                    .unwrap_or(0);
                out.push(Self::order(
                    op_id,
                    hour,
                    "follow",
                    f,
                    "hoi4_army_move",
                    json!({"army": f, "divisions": ids, "province_id": to, "hold": true}),
                    format!("{op_id}:build_up:{}", beach.2),
                    3.0,
                ));
            }
        }
        (out, None)
    }

    /// Is the wave ready? (the lane folds it into the operation's execute condition)
    pub fn ready(&self, w: &World, inv: Option<&Value>, p: &TheatreParams) -> bool {
        self.drawn && self.gates(w, inv, p).is_ok()
    }
}

/// Own ports the enemy can land on, each with one reserve division as a guard. A port is an own
/// coastal province of a state on a hostile coast: the plan names coasts (`units.guard_coasts`:
/// [state]) or, without a row, the own coastal states of the threatened list. Guards come from
/// the reserve nearest first and stay (one order each, never re-sent: control's ledger).
pub fn port_guards(w: &World, m: &FrontModel, reserve: &[String], plan: &Value) -> OpIntents {
    let mut coasts: BTreeSet<StateId> = plan["units"]["guard_coasts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_u64().map(|x| x as u32))
        .collect();
    if coasts.is_empty() {
        // the enemy reader's coasts where the force that could land outnumbers what stands there:
        // its expectation, or its worst case where the reserve could not get there inside the
        // estimate's horizon (the same rule as the land segments)
        for (s, &(exp, worst, horizon)) in &w.coast_threat {
            let here = w.divs.iter().filter(|d| d.state == Some(*s)).count() as f64;
            let reserve_h = w.reserve_state.and_then(|r| w.reserve_hours(r, *s));
            let force = match reserve_h {
                Some(t) if t < horizon as f64 => exp,
                _ => worst,
            };
            if force > here {
                coasts.insert(*s);
            }
        }
    }
    if coasts.is_empty() {
        // own states facing an at-war segment whose map has a coastal province
        for s in &m.segments {
            if s.relation == Relation::War {
                coasts.insert(s.own_state);
            }
        }
    }
    let mut ports: Vec<ProvId> = coasts
        .iter()
        .flat_map(|s| w.state_provs.get(s).into_iter().flatten())
        .filter(|p| w.provs.get(p).is_some_and(|x| x.coastal))
        .copied()
        .collect();
    ports.sort_unstable();
    let guarded: BTreeSet<ProvId> = w.divs.iter().filter_map(|d| d.province).collect();
    let mut out = OpIntents::new();
    let mut free = reserve.iter();
    for p in ports {
        if guarded.contains(&p) {
            continue;
        }
        let Some(d) = free.next() else { break };
        out.insert(d.clone(), (Intent::Guard { at: p }, format!("port:{p}")));
    }
    out
}

/// What `hoi4_front_plan {enemy}` answers that the unit layer uses (a built read no layer called before). Its hold
/// need is NOT used: it is a state-level heuristic without rivers, forts, air or weather, on vanilla
/// files only (its own module doc); the front model's need replaces it. Its ranked attack routes
/// and second lines are used: routes give a computed operation its objectives in order, second
/// lines are where fallback lines are drawn.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrontPlanRead {
    /// enemy tag -> ranked routes (states in order, entry first) with the tool's score
    pub routes: BTreeMap<String, Vec<(Vec<StateId>, f64)>>,
    /// enemy tag -> second-line own states
    pub second_lines: BTreeMap<String, Vec<StateId>>,
}

impl FrontPlanRead {
    pub fn from_body(b: &Value) -> FrontPlanRead {
        let mut out = FrontPlanRead::default();
        let ids = |v: &Value| -> Vec<StateId> {
            v.as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| {
                    x["state_id"]
                        .as_u64()
                        .or(x["id"].as_u64())
                        .or(x["state"].as_u64())
                        .or(x.as_u64())
                        .map(|s| s as u32)
                })
                .collect()
        };
        for f in b["fronts"].as_array().into_iter().flatten() {
            let Some(tag) = f["enemy"].as_str() else {
                continue;
            };
            for a in f["axes"].as_array().into_iter().flatten() {
                let route = ids(&a["route"]);
                if !route.is_empty() {
                    out.routes
                        .entry(tag.to_string())
                        .or_default()
                        .push((route, a["score"].as_f64().unwrap_or(0.0)));
                }
            }
            let second = ids(&f["second_line"]);
            if !second.is_empty() {
                out.second_lines
                    .entry(tag.to_string())
                    .or_default()
                    .extend(second);
            }
        }
        out
    }
}

/// Fallback lines (`hoi4_army_fallback`, built and never called before): an army holding an
/// at-war segment that is not held (thin or empty against its need, or the defence odds under the
/// hold confidence) gets one fallback line behind it, drawn once: through the front plan's second
/// line for that enemy, else through its own states one step back from the border (adjacent to the
/// segment's own state, touching no enemy state). The game moves the army there when the plan
/// executes and the front breaks. Returns (army, states, cause).
pub fn fallback_lines(
    w: &World,
    m: &FrontModel,
    fp: &FrontPlanRead,
    hold_confidence: f64,
) -> Vec<(String, Vec<StateId>, String)> {
    let mut out: BTreeMap<String, (Vec<StateId>, String)> = BTreeMap::new();
    for s in m.segments.iter().filter(|s| s.relation == Relation::War) {
        let weak = s.coverage != super::front::Coverage::Held || s.defend.p < hold_confidence;
        if !weak {
            continue;
        }
        let mut n: BTreeMap<&str, usize> = BTreeMap::new();
        for i in &s.own {
            if let Some(a) = w.divs[*i].army.as_deref() {
                *n.entry(a).or_default() += 1;
            }
        }
        let Some(army) = n.into_iter().max_by_key(|x| x.1).map(|x| x.0.to_string()) else {
            continue;
        };
        if out.contains_key(&army) {
            continue;
        }
        let mut states: Vec<StateId> = fp
            .second_lines
            .get(&s.tag)
            .map(|v| v.iter().copied().filter(|x| w.is_own(*x)).take(8).collect())
            .unwrap_or_default();
        if states.is_empty() {
            states = w
                .adj
                .get(&s.own_state)
                .into_iter()
                .flatten()
                .copied()
                .filter(|x| {
                    w.is_own(*x)
                        && !w
                            .adj
                            .get(x)
                            .into_iter()
                            .flatten()
                            .any(|y| w.hostile.contains(w.controller(*y).unwrap_or("")))
                })
                .take(8)
                .collect();
        }
        if states.is_empty() {
            continue;
        }
        let cause = format!("fallback:{}:{}", s.key, s.coverage.name());
        out.insert(army, (states, cause));
    }
    out.into_iter().map(|(a, (s, c))| (a, s, c)).collect()
}

/// Divisions outside every army as the armies read itself names them (no intent can reach them): one `hoi4_army_assign {state_id}` per
/// state they stand in (the game folds them into an army there, or a new one). The preview read
/// `hoi4_army_assign_plan` is not called: the order refuses with the same typed reasons before any
/// input, so the read would add a call and change no decision.
pub fn unassigned_states(w: &World) -> Vec<(StateId, usize)> {
    let mut n: BTreeMap<StateId, usize> = BTreeMap::new();
    for d in w
        .unassigned
        .iter()
        .filter_map(|i| w.divs.get(*i))
        .filter(|d| d.army.is_none())
    {
        if let Some(s) = d.state {
            *n.entry(s).or_default() += 1;
        }
    }
    n.into_iter().collect()
}

/// Paradrops: own paratrooper divisions (template facts) dropped onto an enemy state behind the
/// line (no own state touches it) next to an axis objective, when the air share there reaches the
/// gate. Optional element: nothing happens without paratroopers and air.
pub fn paradrops(
    w: &World,
    op: &Operation,
    para_armies: &BTreeMap<String, StateId>,
    p: &TheatreParams,
    hour: GameHour,
) -> Vec<Order> {
    let mut out = Vec::new();
    if !matches!(op.phase, Phase::Breakthrough | Phase::Exploit) {
        return out;
    }
    let behind: Vec<StateId> = op
        .axes
        .iter()
        .flat_map(|a| a.objectives.iter().copied())
        .filter(|s| !w.is_own(*s))
        .filter(|s| !w.adj.get(s).into_iter().flatten().any(|n| w.is_own(*n)))
        .filter(|s| w.air_share.get(s).is_some_and(|a| *a >= p.air_gate))
        .collect();
    let Some(target) = behind.first() else {
        return out;
    };
    let Some(prov) = w.state_provs.get(target).and_then(|v| v.first()) else {
        return out;
    };
    for (army, base) in para_armies {
        if !w.army_index.contains_key(army) {
            continue;
        }
        out.push(Order {
            id: format!("u:{hour}:para:{}:{army}", op.id),
            lane: super::control::LANE,
            tool: "hoi4_paradrop".into(),
            args: json!({"army": army, "from_state": base, "target_province": prov, "execute": true}),
            objects: vec![format!("army:{army}")],
            cause: format!("{}:drop:{target}", op.id),
            value: 3.0,
            expect: None,
            undoes: Vec::new(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec_units::front::{FrontModel, FrontParams};
    use crate::exec_units::odds::GroundRules;
    use crate::exec_units::ops::{self, Axis};
    use crate::exec_units::synth;
    use crate::exec_units::world::TemplateBook;

    fn model(w: &World) -> FrontModel {
        FrontModel::build(
            w,
            &TemplateBook::default(),
            &FrontParams::default(),
            &GroundRules::vanilla(),
        )
    }

    fn three_axes(w: &World) -> Operation {
        let axes = (0..3)
            .map(|k| Axis {
                group: Some(format!("G{k}")),
                armies: vec![format!("A{}", k * 5)],
                from_states: vec![1 + k as u32 * 4],
                objectives: vec![1001 + k as u32 * 4],
            })
            .collect();
        let _ = w;
        let mut o = Operation::new("op_multi", vec!["E".into()], axes, 0);
        o.params.attack_line = 0.0;
        o
    }

    #[test]
    fn three_army_groups_three_axes_one_operation() {
        let w = synth::line(12, 360, 2.0);
        assert!(w.groups.len() >= 3);
        let m = model(&w);
        let mut op = three_axes(&w);
        ops::step(&mut op, &w, &m, Some(true), &[], 0);
        assert_eq!(op.phase, Phase::Breakthrough);
        let out = ops::outputs(std::slice::from_ref(&op), &w, &m);
        let armies: BTreeSet<&String> = out.armies_want.keys().collect();
        assert_eq!(armies.len(), 3);
    }

    #[test]
    fn mud_holds_the_start_and_stops_the_axis_without_a_calendar() {
        let mut w = synth::line(4, 96, 2.0);
        for s in [1001, 1002] {
            w.weather_attack.insert(s, -0.4);
        }
        let m = model(&w);
        let mut op = three_axes(&w);
        op.axes.truncate(1);
        assert!(ground_ready(&op, &m, &TheatreParams::default()).is_err());
        op.phase = Phase::Breakthrough;
        let wish = axis_wishes(&op, &m, &w, &TheatreParams::default());
        assert!(wish.values().all(|(go, why)| !go && why.contains("ground")));
        w.weather_attack.clear();
        let m = model(&w);
        assert!(ground_ready(&op, &m, &TheatreParams::default()).is_ok());
        assert!(axis_wishes(&op, &m, &w, &TheatreParams::default())
            .values()
            .all(|(go, _)| *go));
    }

    #[test]
    fn supply_stops_an_axis_and_the_band_holds_it_until_recovered() {
        let mut w = synth::line(4, 96, 2.0);
        for d in w.divs.iter_mut() {
            d.supply = 0.3;
        }
        let m = model(&w);
        let mut op = three_axes(&w);
        op.axes.truncate(1);
        op.phase = Phase::Breakthrough;
        assert!(axis_wishes(&op, &m, &w, &TheatreParams::default())
            .values()
            .all(|(go, _)| !go));
        // supply just above the floor, plans stopped: not yet (the band)
        for d in w.divs.iter_mut() {
            d.supply = 0.45;
        }
        for a in w.armies.iter_mut() {
            a.executing = false;
        }
        let m = model(&w);
        assert!(axis_wishes(&op, &m, &w, &TheatreParams::default())
            .values()
            .all(|(go, _)| !go));
        for d in w.divs.iter_mut() {
            d.supply = 0.9;
        }
        let m = model(&w);
        assert!(axis_wishes(&op, &m, &w, &TheatreParams::default())
            .values()
            .all(|(go, _)| *go));
    }

    /// The axis supply is its army's own (a live bed stopped six armies at 0.16 from the lowest
    /// per-state mean of the states the axes started from, while the armies read 96 to 100%): a
    /// starving stack of other divisions in the axis's start state never stops the army; the
    /// army's own low mean does, each division weighed by its need when read.
    #[test]
    fn the_axis_supply_is_its_armys_own_need_weighted_mean() {
        let mut w = synth::line(4, 96, 2.0);
        let mut op = three_axes(&w);
        op.axes.truncate(1);
        op.phase = Phase::Breakthrough;
        let army = op.axes[0].armies[0].clone();
        let start = op.axes[0].from_states[0];
        // the start state's divisions not of the army starve; the army's own are supplied
        for d in w.divs.iter_mut() {
            if d.army.as_deref() != Some(army.as_str()) && d.state == Some(start) {
                d.supply = 0.05;
            }
        }
        let m = model(&w);
        assert!(
            axis_wishes(&op, &m, &w, &TheatreParams::default())
                .values()
                .all(|(go, _)| *go),
            "a stack not of the army stops nothing"
        );
        // the army's own: one heavy division starving outweighs light supplied ones
        let ai = w.army_index[&army];
        let own: Vec<usize> = w.armies[ai].divs.clone();
        for (k, d) in own.iter().enumerate() {
            let x = &mut w.divs[*d];
            (x.supply, x.supply_need) = if k == 0 {
                (0.1, Some(100.0))
            } else {
                (1.0, Some(1.0))
            };
        }
        let m = model(&w);
        let wish = axis_wishes(&op, &m, &w, &TheatreParams::default());
        assert!(
            wish.values()
                .all(|(go, why)| !go && why.contains("army mean") && why.contains("from states")),
            "{wish:?}"
        );
    }

    #[test]
    fn landings_are_drawn_then_gated_by_the_games_own_test_then_launched_together() {
        let mut w = synth::line(2, 48, 2.0);
        let mut sea = SeaOp {
            landings: vec![
                ("A0".into(), 1, 1001, Some(10010)),
                ("A1".into(), 2, 1002, Some(10020)),
            ],
            air_share: Some(0.9),
            prep_days: Some(5.0),
            ..Default::default()
        };
        let p = TheatreParams::default();
        let (o, _) = sea.orders("sealion", &w, None, &p, false, 1);
        assert_eq!(o.len(), 2);
        assert!(o.iter().all(|x| x.tool == "hoi4_naval_invasion"));
        let gates = |ok: bool, prep: f64| {
            json!({"orders": [
            {"id": 7, "landing_province": 10010, "can_transfer": ok, "preparation_days_done": prep},
            {"id": 8, "landing_province": 10020, "can_transfer": true, "preparation_days_done": prep}]})
        };
        let (o, why) = sea.orders("sealion", &w, Some(&gates(false, 9.0)), &p, true, 2);
        assert!(o.is_empty() && why.unwrap().contains("cannot transfer"));
        let (o, why) = sea.orders("sealion", &w, Some(&gates(true, 2.0)), &p, true, 3);
        assert!(o.is_empty() && why.unwrap().contains("prepared"));
        assert!(sea.ready(&w, Some(&gates(true, 6.0)), &p));
        let (o, why) = sea.orders("sealion", &w, Some(&gates(true, 6.0)), &p, true, 4);
        assert!(why.is_none());
        assert_eq!(o.len(), 2, "every landing in the same hour");
        assert!(o
            .iter()
            .all(|x| x.tool == "hoi4_army_plan" && x.args["execute"] == true));
        // the beach of A0 is ours: a follow army moves through it
        w.states.get_mut(&1001).unwrap().controller = Some(synth::PLAYER.into());
        sea.follow = vec!["A1".into()];
        let (o, _) = sea.orders("sealion", &w, None, &p, true, 30);
        assert_eq!(o.len(), 1);
        assert_eq!(o[0].args["province_id"], 10010);
    }

    #[test]
    fn without_the_gates_read_the_planned_sea_ratio_decides() {
        let w = synth::line(2, 48, 2.0);
        let mut sea = SeaOp {
            landings: vec![("A0".into(), 1, 1001, None)],
            air_share: Some(0.9),
            sea_ratio: Some(0.8),
            drawn: true,
            ..Default::default()
        };
        let p = TheatreParams::default();
        assert!(sea
            .gates(&w, None, &p)
            .unwrap_err()
            .contains("sea strength"));
        sea.sea_ratio = Some(2.0);
        assert!(sea.gates(&w, None, &p).is_ok());
        sea.sea_ratio = None;
        assert!(sea.gates(&w, None, &p).is_err());
    }

    #[test]
    fn a_thin_war_segment_gets_one_fallback_line_behind_it() {
        let mut w = synth::line(4, 8, 20.0);
        // a rear state behind the line, touching no enemy
        w.states.insert(
            500,
            crate::exec_units::world::StateInfo {
                id: 500,
                owner: Some(synth::PLAYER.into()),
                controller: Some(synth::PLAYER.into()),
                ..Default::default()
            },
        );
        for o in 1..=4u32 {
            w.adj.entry(o).or_default().insert(500);
            w.adj.entry(500).or_default().insert(o);
        }
        let m = model(&w);
        let lines = fallback_lines(&w, &m, &FrontPlanRead::default(), 0.6);
        assert!(lines.iter().all(|l| l.1 == vec![500]), "{lines:?}");
        assert!(!lines.is_empty());
        for (_, states, cause) in &lines {
            assert!(states.iter().all(|s| w.is_own(*s)));
            assert!(cause.starts_with("fallback:"));
        }
        let fp = FrontPlanRead::from_body(
            &json!({"fronts": [{"enemy": "E", "second_line": [{"state_id": 2}, {"state_id": 3}],
            "axes": [{"route": [{"state_id": 1001}, {"state_id": 1002}], "score": 4.0}]}]}),
        );
        assert_eq!(fp.routes["E"][0].0, vec![1001, 1002]);
        let lines = fallback_lines(&w, &m, &fp, 0.6);
        assert!(lines.iter().all(|l| l.1 == vec![2, 3]));
    }

    #[test]
    fn divisions_outside_armies_are_found_per_state() {
        let mut w = synth::line(2, 24, 2.0);
        w.divs[0].army = None;
        w.divs[1].army = None;
        // a division another read lists without an army is not unassigned on that alone: only
        // those the armies read names outside every army
        assert!(unassigned_states(&w).is_empty());
        w.unassigned.extend([0, 1]);
        let u = unassigned_states(&w);
        assert_eq!(u.iter().map(|x| x.1).sum::<usize>(), 2);
    }

    #[test]
    fn ports_get_one_guard_each_from_the_reserve() {
        let mut w = synth::line(8, 48, 2.0);
        // move everyone off the coastal provinces
        for d in w.divs.iter_mut() {
            d.province = Some(d.state.unwrap() * 10);
        }
        let m = model(&w);
        let reserve: Vec<String> = vec!["d1".into(), "d2".into(), "d3".into()];
        let g = port_guards(&w, &m, &reserve, &json!({}));
        let ports: BTreeSet<ProvId> = w
            .provs
            .values()
            .filter(|p| p.coastal && w.is_own(p.state))
            .map(|p| p.id)
            .collect();
        assert_eq!(g.len(), ports.len().min(3));
        assert!(g.values().all(|(i, _)| matches!(i, Intent::Guard { .. })));
    }

    #[test]
    fn paratroopers_drop_only_behind_the_line_under_own_air() {
        let mut w = synth::line(3, 72, 2.0);
        // objective 1003 behind the line: cut its link to own states
        for s in [2u32, 3] {
            w.adj.get_mut(&s).unwrap().remove(&1003);
        }
        w.adj.get_mut(&1003).unwrap().retain(|n| *n > 1000);
        let mut op = three_axes(&w);
        op.axes.truncate(1);
        op.axes[0].objectives = vec![1003];
        op.phase = Phase::Exploit;
        let paras: BTreeMap<String, StateId> = [("A2".to_string(), 3u32)].into();
        assert!(
            paradrops(&w, &op, &paras, &TheatreParams::default(), 1).is_empty(),
            "no air"
        );
        w.air_share.insert(1003, 0.8);
        let o = paradrops(&w, &op, &paras, &TheatreParams::default(), 1);
        assert_eq!(o.len(), 1);
        assert_eq!(o[0].tool, "hoi4_paradrop");
    }
}
