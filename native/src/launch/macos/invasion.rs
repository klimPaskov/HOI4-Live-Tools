//! `hoi4_naval_invasion` (UNVALIDATED, built offline from `interface/battleplantools.gui` and the
//! localisation): one deliberate naval invasion order for land units, drawn with the ordinary
//! battle plan tools.
//!
//! The game's own text describes the route (`theater_l_english.yml`): the battle plan toolbar has
//! `btn_order_draw_naval_inv` (and `btn_order_draw_naval_inv_with_harbor`); then "Click to select the
//! invasion source" (a coastal province where the units start), "Right-click to select the invasion
//! destination" (a marked coastal province), "RETURN to confirm order", "ESCAPE to delete order and
//! cancel". The game needs convoys for the transports (`NAVAL_INVASION_LACK_TRANSPORT`), time to
//! prepare (`NAVAL_INVASION_LACK_PREPARATION`) and naval dominance on the sea route; none of that
//! is decided here, the game reports it on the army card and the plan stays a plan until prepared.
//!
//! Aiming: the Find view centres the source state and the destination state; each click goes to the
//! screen centre plus an optional pixel offset (`source_offset`, `landing_offset`, within 350 px). A state
//! whose centre province is not a valid port or coast needs an offset; with the wrong point the
//! order does not appear, the drawing is cancelled with Escape and `input_readback_failed` says so.
//! One call places one order: no probing and no repetition.
//!
//! Readback (memory): the army's battle plan order count (`armies::plan_nodes`) must grow, or at least one
//! of the selected divisions must head for a province of the destination state (division +0x2ac).
use super::{
    armies::{self, division_states},
    diplomacy_state, front_plan,
    journal::Outcome,
    kit, mapdata, naval,
    settle::Verdict,
    ui::{clear_notices, find_state, read, settled, wait},
    wars,
};
use crate::{
    error::{Error, Result},
    gui_tree::{self, Rect},
    memory::Reader,
    platform::{
        game_input::{GameInput, Key},
        Process,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::{collections::BTreeSet, time::Duration};

pub(super) const TOOL: &str = "hoi4_naval_invasion";
/// `CBattlePlansTools` (the view that owns `battleplantools_window`), image offset from the RTTI map.
pub(super) const BATTLE_PLAN_TOOLS: u64 = 0x36424c8;
const OFFSET_LIMIT: i64 = 350;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) enum Selector {
    Army(String),
    /// Division ids that are exactly the own divisions standing in `state`.
    Divisions {
        state: i32,
        ids: Vec<String>,
    },
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Plan {
    pub selector: Selector,
    pub source_state: i32,
    pub target_state: i32,
    pub target_provinces: Vec<i32>,
    pub harbor: bool,
    pub source_offset: (i32, i32),
    pub landing_offset: (i32, i32),
    /// Battle plan order nodes of the army before (army selector).
    pub nodes_before: usize,
    /// The order was attempted while the target is not at war with us (`before_war`).
    #[serde(default)]
    pub before_war: bool,
    /// The landing province the caller names (a coastal province of the target state): aimed
    /// at first, then the state's other coastal provinces nearest it.
    #[serde(default)]
    pub target_province: Option<i32>,
    /// F93: the invasion orders the in-process route made for named divisions, (orders group, order id), one per
    /// army the divisions belong to; empty until posted.
    #[serde(default)]
    pub orders: Vec<(u64, i32)>,
}
/// Everything the refusals are computed from (all reads, no input).
pub(super) struct Facts {
    pub player: String,
    pub armies: Value,
    pub division_states: std::collections::BTreeMap<String, Option<i32>>,
    /// (owner, controller) of the target state.
    pub target_holder: Option<(String, String)>,
    pub enemies: BTreeSet<String>,
    pub target_coastal: Option<bool>,
    pub source_coastal: Option<bool>,
    pub target_provinces: Vec<i32>,
    pub convoys: i64,
    pub nodes_before: usize,
}
pub(super) struct Request {
    pub army: Option<String>,
    pub divisions: Vec<String>,
    pub target_state: i32,
    pub source_state: Option<i32>,
    pub harbor: bool,
    pub source_offset: (i32, i32),
    pub landing_offset: (i32, i32),
    /// Probe (seat 297, 5 Dec 2026): attempt the order onto a coast whose owner is not at war
    /// with us; the game's read-back decides (players prepare landings in peace and execute
    /// them at the declaration; not yet seen in this game build).
    pub before_war: bool,
    pub target_province: Option<i32>,
}

fn army_row<'a>(view: &'a Value, name: &str) -> Option<&'a Value> {
    view["armies"]
        .as_array()?
        .iter()
        .find(|a| a["army"].as_str().is_some_and(|n| kit::same_name(n, name)))
}
/// Typed refusals before any input.
pub(super) fn plan(req: &Request, facts: &Facts) -> Result<Plan> {
    // The destination first: it is the same for both selectors.
    let Some((owner, controller)) = &facts.target_holder else {
        return Err(Error::new(
            "invalid_target",
            format!("State {} is not known", req.target_state),
        ));
    };
    if *owner == facts.player || *controller == facts.player {
        return Err(Error::new(
            "own_state",
            format!("State {} is held by the player; an invasion lands on enemy coast (use hoi4_army_move)", req.target_state),
        ));
    }
    let at_war = facts.enemies.contains(owner) || facts.enemies.contains(controller);
    if !at_war && !req.before_war {
        return Err(Error::new(
            "enemy_required",
            format!(
                "State {} is held by {owner}/{controller}, neither at war with the player (enemies: {}); declare a war first",
                req.target_state,
                if facts.enemies.is_empty() { "none".to_string() } else { facts.enemies.iter().cloned().collect::<Vec<_>>().join(", ") }
            ),
        ));
    }
    if facts.target_coastal == Some(false) {
        return Err(Error::new(
            "not_coastal",
            format!("State {} has no coast to land on", req.target_state),
        ));
    }
    if facts.convoys <= 0 {
        return Err(Error::new(
            "no_transports",
            "No convoys: the invasion needs convoys as transports (hoi4_convoys); build convoy_1 lines first",
        ));
    }
    let (selector, source_state) = match (&req.army, req.divisions.is_empty()) {
        (Some(_), false) | (None, true) => {
            return Err(Error::new(
                "invalid_arguments",
                "Give exactly one of army or divisions",
            ));
        }
        (Some(name), true) => {
            let Some(row) = army_row(&facts.armies, name) else {
                return Err(Error::new(
                    "no_such_army",
                    format!("No own army named {name:?} (hoi4_armies)"),
                ));
            };
            if row["division_count"].as_u64().unwrap_or(0) == 0 {
                return Err(Error::new(
                    "no_own_divisions",
                    format!("{name} has no divisions"),
                ));
            }
            let source = req
                .source_state
                .or_else(|| row["main_state"].as_i64().map(|s| s as i32));
            let Some(source) = source else {
                return Err(Error::new(
                    "army_location_unknown",
                    format!("{name} is on the move; wait until it stands somewhere or pass source_state"),
                ));
            };
            (
                Selector::Army(row["army"].as_str().unwrap_or(name).to_string()),
                source,
            )
        }
        (None, false) => {
            let mut states = BTreeSet::new();
            for id in &req.divisions {
                match facts.division_states.get(id) {
                    None => {
                        return Err(Error::new(
                            "no_such_division",
                            format!("No own division {id} (hoi4_armies)"),
                        ))
                    }
                    Some(None) => {
                        return Err(Error::new(
                            "army_location_unknown",
                            format!("Division {id} is on the move"),
                        ))
                    }
                    Some(Some(s)) => {
                        states.insert(*s);
                    }
                }
            }
            if states.len() != 1 {
                return Err(Error::new(
                    "divisions_not_together",
                    format!("The divisions stand in several states ({states:?}); invade with the ones in one port state"),
                ));
            }
            // F93: the divisions go by id in the game's own command (no box selection), so other divisions
            // standing in the same state no longer matter
            let state = *states.iter().next().unwrap();
            (
                Selector::Divisions {
                    state,
                    ids: req.divisions.clone(),
                },
                req.source_state.unwrap_or(state),
            )
        }
    };
    if source_state == req.target_state {
        return Err(Error::new(
            "invalid_target",
            "Source and destination are the same state",
        ));
    }
    if facts.source_coastal == Some(false) {
        return Err(Error::new(
            "source_not_coastal",
            format!("State {source_state} has no port to start from; give a coastal source_state"),
        ));
    }
    Ok(Plan {
        selector,
        source_state,
        target_state: req.target_state,
        target_provinces: facts.target_provinces.clone(),
        harbor: req.harbor,
        source_offset: req.source_offset,
        landing_offset: req.landing_offset,
        nodes_before: facts.nodes_before,
        before_war: !at_war,
        target_province: req
            .target_province
            .filter(|p| facts.target_provinces.is_empty() || facts.target_provinces.contains(p)),
        orders: Vec::new(),
    })
}

/// F93: the settlement of the by-id route: every army's invasion order is still in its plan. `found[k]`: whether
/// group k of `plan.orders` holds a naval invasion order (kind 3) with that id; None when unreadable.
pub(super) fn settle_orders(found: &[Option<bool>]) -> Verdict {
    if found.is_empty() || found.iter().any(Option::is_none) {
        Verdict::Diverged
    } else if found.iter().all(|f| *f == Some(true)) {
        Verdict::Reached
    } else {
        Verdict::Diverged
    }
}

/// Settlement: the order exists (more plan nodes, or divisions heading for the destination).
/// `nodes_now` and `heading` are `None` when unreadable.
pub(super) fn settle(plan: &Plan, nodes_now: Option<usize>, heading: Option<usize>) -> Verdict {
    let army = matches!(plan.selector, Selector::Army(_));
    match (army, nodes_now, heading) {
        (_, _, Some(h)) if h > 0 => Verdict::Reached,
        // A new order proves the order was placed; its landing province is not read, so the
        // receipt carries landing_verified:false (the landing is aimed at a projected coastal
        // province of the target state). An unresolved verdict here blocked the whole journal.
        (true, Some(n), _) if n > plan.nodes_before => Verdict::Reached,
        (true, Some(n), _) if n < plan.nodes_before => Verdict::Diverged,
        (true, Some(_), Some(0)) | (false, _, Some(0)) => Verdict::Unchanged,
        (true, Some(_), None) => Verdict::Unchanged,
        // Nothing readable (e.g. the army's orders include an invasion order of another class):
        // close the intent as diverged rather than leave the journal blocked.
        _ => Verdict::Diverged,
    }
}

// ---- reads ----------------------------------------------------------------------------------------
fn gather(process: &dyn Process, req: &Request) -> Result<Facts> {
    let exe = &process
        .identity()
        .ok_or_else(|| Error::new("map_data_unavailable", "Game identity unavailable"))?
        .exe;
    let dir = mapdata::game_dir(exe)?;
    let map = front_plan::static_map(&dir)?;
    let snapshot = read(process, wars::snapshot)?;
    let target_holder = snapshot
        .states
        .iter()
        .find(|s| s.id == req.target_state)
        .map(|s| (s.owner.clone(), s.controller.clone()));
    let enemies = diplomacy_state::player_wars(process)?.enemies;
    let armies_view = armies::armies(process)?;
    let division_states = read(process, division_states)?;
    let convoys = naval::convoys_tool(process, &Map::new())?["convoys"]["total"]
        .as_i64()
        .unwrap_or(0);
    let source_hint = req.source_state.or_else(|| {
        req.army
            .as_deref()
            .and_then(|a| army_row(&armies_view, a))
            .and_then(|row| row["main_state"].as_i64())
            .map(|s| s as i32)
    });
    let nodes_before = match &req.army {
        Some(a) => read(process, |r, i| armies::plan_nodes(r, i, a)).unwrap_or(0),
        None => 0,
    };
    Ok(Facts {
        player: snapshot.player.clone(),
        armies: armies_view,
        division_states,
        target_holder,
        enemies,
        target_coastal: map.info.get(&req.target_state).map(|i| i.coastal),
        source_coastal: source_hint
            .and_then(|s| map.info.get(&s))
            .map(|i| i.coastal),
        target_provinces: mapdata::state_provinces(&dir, req.target_state).unwrap_or_default(),
        convoys,
        nodes_before,
    })
}
fn progress(process: &dyn Process, plan: &Plan) -> Result<(Option<usize>, Option<usize>)> {
    read(process, |r, i| {
        let nodes = match &plan.selector {
            Selector::Army(a) => armies::plan_nodes(r, i, a).ok(),
            Selector::Divisions { .. } => None,
        };
        let heading = match &plan.selector {
            Selector::Army(a) if !plan.target_provinces.is_empty() => {
                armies::heading_for(r, i, a, &plan.target_provinces)
                    .ok()
                    .map(|h| h.0)
            }
            Selector::Divisions { ids, .. } if !plan.target_provinces.is_empty() => {
                armies::divisions_heading_for(r, i, ids, &plan.target_provinces)
                    .ok()
                    .map(|h| h.0)
            }
            _ => None,
        };
        Ok((nodes, heading))
    })
}

// ---- driving --------------------------------------------------------------------------------------
/// A battle plan toolbar button: rectangle and state (3 disabled).
pub(super) fn plan_button(r: &Reader<'_>, image: u64, name: &str) -> Result<(Rect, i32)> {
    let view = kit::find_view(r, image, BATTLE_PLAN_TOOLS)?.ok_or_else(|| {
        Error::new(
            "gui_target_unavailable",
            "The battle plan tools view was not found",
        )
    })?;
    let window = kit::find_window(r, image, view, "battleplantools_window")?.ok_or_else(|| {
        Error::new(
            "gui_target_unavailable",
            "The battle plan toolbar window was not found",
        )
    })?;
    if !gui_tree::visible(r, window)? {
        return Err(Error::new(
            "gui_target_unavailable",
            "The battle plan toolbar is not shown (no land units selected?)",
        ));
    }
    kit::rect_deep(r, image, window, name)
}
#[track_caller]
fn pause(ms: u64) {
    crate::phase::sleep(Duration::from_millis(ms));
}
fn aim(centre: (f64, f64), offset: (i32, i32)) -> (f64, f64) {
    (
        centre.0 + f64::from(offset.0),
        centre.1 + f64::from(offset.1),
    )
}
/// Cancel the drawing mode (Escape deletes a drawn order) and close the game menu a stray Escape
/// may have opened.
fn cancel_drawing(process: &dyn Process, keys: &dyn GameInput) {
    let _ = keys.press(Key::Escape);
    pause(300);
    let _ = super::ui::close_menu(process, keys);
}
/// How many landing provinces one call aims at before it reports order_not_kept: a right click
/// the game does not take as a landing leaves a drawing that the Escape deletes, so the next
/// aim is no second order (t297l3/t297m, 6 Dec 2026: Oslo 110 at war, the aim nearest the
/// screen centre not kept from 56 or 58; t297m2: the same order aimed 80 px south, at province
/// 3171, kept).
const LANDING_AIMS: usize = 6;
/// A coastal province on screen: id, map position (x, z), screen point.
type OnScreen = (i32, (f64, f64), (f64, f64));
/// Screen points of the target state's coastal provinces to aim at, in order: the named
/// `target_province` and the coastal provinces nearest it (map distance), else the nearest the
/// screen centre first (unit position from map/unitstacks.txt, coastal flag from
/// map/definition.csv). At most LANDING_AIMS, each on screen.
fn landing_points(process: &dyn Process, plan: &Plan) -> Result<Vec<(i32, (f64, f64))>> {
    let exe = &process
        .identity()
        .ok_or_else(|| Error::new("map_data_unavailable", "Game identity unavailable"))?
        .exe;
    let dir = mapdata::game_dir(exe)?;
    let coastal = mapdata::coastal_provinces(&dir)?;
    let positions = mapdata::positions(&dir)?;
    let provinces = mapdata::state_provinces(&dir, plan.target_state)?;
    let points: Vec<(i32, (f64, f64))> = provinces
        .iter()
        .filter(|p| coastal.contains(p))
        .filter_map(|p| positions.get(p).map(|xz| (*p, *xz)))
        .collect();
    let named = plan
        .target_province
        .and_then(|t| points.iter().find(|(p, _)| *p == t).map(|(_, xz)| *xz));
    let on_screen: Vec<OnScreen> = read(process, |r, i| {
        let mut out = Vec::new();
        for (p, (x, z)) in &points {
            if let Some((sx, sy)) = super::screenmap::to_screen(r, i, *x, *z)? {
                if (470.0..1450.0).contains(&sx) && (120.0..820.0).contains(&sy) {
                    out.push((*p, (*x, *z), (sx, sy)));
                }
            }
        }
        Ok(out)
    })?;
    Ok(order_aims(on_screen, named))
}
/// The aim order of `landing_points` (pure): by map distance to the named province, else by
/// screen distance to the centre.
fn order_aims(mut on_screen: Vec<OnScreen>, named: Option<(f64, f64)>) -> Vec<(i32, (f64, f64))> {
    let key = |(_, (x, z), (sx, sy)): &OnScreen| match named {
        Some((nx, nz)) => (x - nx).powi(2) + (z - nz).powi(2),
        None => (sx - 960.0).powi(2) + (sy - 540.0).powi(2),
    };
    on_screen.sort_by(|a, b| key(a).total_cmp(&key(b)));
    on_screen
        .into_iter()
        .take(LANDING_AIMS)
        .map(|(p, _, s)| (p, s))
        .collect()
}
/// The landing provinces of the army's invasion order onto the target state: the line of its
/// battle-plan rows (hoi4_armies `plan[].line`) that lie in the target state; empty when the
/// selector is a division box or nothing reads (t297m2, 6 Dec 2026: the row read 'line 3171,
/// state 110' while the receipt said the landing province was not read).
fn landing_provinces(process: &dyn Process, plan: &Plan) -> Vec<i64> {
    let Selector::Army(name) = &plan.selector else {
        return Vec::new();
    };
    let Ok(view) = armies::armies(process) else {
        return Vec::new();
    };
    army_row(&view, name)
        .map(|row| landing_line(row, plan.target_state, &plan.target_provinces))
        .unwrap_or_default()
}
/// [`landing_provinces`] of one army row (pure).
fn landing_line(row: &Value, target_state: i32, provinces: &[i32]) -> Vec<i64> {
    let mut out = Vec::new();
    for order in row["plan"].as_array().into_iter().flatten() {
        let line = &order["line"];
        let on_target = line["states"].as_array().is_some_and(|s| {
            s.iter()
                .any(|v| v.as_i64() == Some(i64::from(target_state)))
        });
        for id in line["ids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_i64)
        {
            if (on_target || provinces.iter().any(|p| i64::from(*p) == id)) && !out.contains(&id) {
                out.push(id);
            }
        }
    }
    out
}
/// The landing is verified when the order's line lies in the target state (the named
/// province, if any, among it).
fn landing_verified(plan: &Plan, landing: &[i64]) -> bool {
    !landing.is_empty()
        && plan
            .target_province
            .is_none_or(|p| landing.contains(&i64::from(p)))
}
/// Centre of the solid cyan patch (invasion highlight, about R<90, G>170, B>170) nearest the
/// screen centre, outside the panels; None when the screen shows none.
fn nearest_cyan(c: &crate::platform::game_input::Capture) -> Option<(f64, f64)> {
    let cyan = |x: f64, y: f64| {
        c.rgb(x, y).is_some_and(|(r, g, b)| {
            r < 90 && g > 170 && b > 170 && (i32::from(g) - i32::from(b)).abs() < 70
        })
    };
    let mut best: Option<(f64, f64, f64)> = None;
    let mut y = 100.0;
    while y < 820.0 {
        let mut x = 460.0;
        while x < 1540.0 {
            if cyan(x, y) && (0..5).all(|d| cyan(x + f64::from(d), y) && cyan(x, y + f64::from(d)))
            {
                let d = (x - 960.0).powi(2) + (y - 540.0).powi(2);
                if best.is_none_or(|b| d < b.0) {
                    best = Some((d, x + 2.0, y + 2.0));
                }
            }
            x += 4.0;
        }
        y += 4.0;
    }
    best.map(|b| (b.1, b.2))
}
/// The naval invasion order kind (1.20.1.0 COrderSetInvasionSourceCommand exec: CreateOrder(group, 3)).
const INVASION_KIND: i32 = 3;
/// The landing province of the by-id route: the named one, else the target state's lowest coastal province.
pub(super) fn landing_province(
    target: Option<i32>,
    state_provinces: &[i32],
    coastal: &dyn Fn(i32) -> bool,
) -> Option<i32> {
    target.or_else(|| {
        state_provinces
            .iter()
            .copied()
            .filter(|p| coastal(*p))
            .min()
    })
}
/// The divisions per orders group, in the order first named.
pub(super) fn by_group(divisions: &[u64], groups: &[u64]) -> Vec<(u64, Vec<u64>)> {
    let mut out: Vec<(u64, Vec<u64>)> = Vec::new();
    for (d, g) in divisions.iter().zip(groups) {
        match out.iter_mut().find(|(k, _)| k == g) {
            Some((_, v)) => v.push(*d),
            None => out.push((*g, vec![*d])),
        }
    }
    out
}
fn invasion_ids(process: &dyn Process, group: u64) -> Result<Vec<i32>> {
    Ok(
        read(process, |r, i| armies::orders::group_orders(r, i, group))?
            .into_iter()
            .filter(|(_, n)| n.kind == INVASION_KIND)
            .map(|(_, n)| n.id)
            .collect(),
    )
}
fn posted(reply: &Value, what: &str) -> Result<()> {
    if super::inproc::game_refused(reply) {
        return Err(Error::new(
            "invasion_refused",
            format!(
                "the game's own check refused the {what}: {}",
                reply["reason"].as_str().unwrap_or("?")
            ),
        ));
    }
    if !super::inproc::all_posted(reply) {
        return Err(Error::new(
            "inproc_refused",
            format!(
                "the module did not post the {what}: {}",
                reply["reason"]
                    .as_str()
                    .or(reply["error"].as_str())
                    .unwrap_or("?")
            ),
        ));
    }
    Ok(())
}
/// F93: the named divisions go by the game's own battle-plan commands with their ids (in-process module, family
/// orders2), never by screen boxes: per army they belong to, `orders2.invasion_source` (order 0: a new naval
/// invasion order of that army with exactly these divisions, the departure port, the port flag), then
/// `orders2.invasion_target` (the landing province). Returns the reply and the (group, order id) pairs made.
pub(super) fn drive_by_ids(
    process: &dyn Process,
    plan: &Plan,
    ids: &[String],
) -> Result<(Value, Vec<(u64, i32)>)> {
    let mut ch = super::inproc::route("orders2").ok_or_else(|| {
        Error::new(
            "in_process_unavailable",
            "named divisions invade through the game's own commands (in-process module, family orders2), which is not serving; nothing was ordered",
        )
    })?;
    let exe = &process
        .identity()
        .ok_or_else(|| Error::new("map_data_unavailable", "Game identity unavailable"))?
        .exe;
    let dir = mapdata::game_dir(exe)?;
    let source = armies::state_port(process, plan.source_state).ok_or_else(|| {
        Error::new(
            "source_not_coastal",
            format!("State {} has no own naval base to start the invasion from; give a source_state_id with a port", plan.source_state),
        )
    })?;
    let coastal = mapdata::coastal_provinces(&dir)?;
    let landing = landing_province(plan.target_province, &plan.target_provinces, &|p| {
        coastal.contains(&p)
    })
    .ok_or_else(|| {
        Error::new(
            "not_coastal",
            format!(
                "State {} has no coastal province to land on",
                plan.target_state
            ),
        )
    })?;
    let divisions = read(process, |r, i| armies::division_ptrs(r, i, ids))?;
    let groups = read(process, |r, _| armies::division_groups(r, &divisions))?;
    if let Some(k) = groups.iter().position(|g| *g == 0) {
        return Err(Error::new(
            "no_such_army",
            format!("Division {} belongs to no army; assign it first", ids[k]),
        ));
    }
    let mut made: Vec<(u64, i32)> = Vec::new();
    let mut replies = Vec::new();
    for (group, divs) in by_group(&divisions, &groups) {
        let before = invasion_ids(process, group)?;
        let req = super::inproc_orders::request2(
            "orders2.invasion_source",
            group,
            &[0, i64::from(source), i64::from(plan.harbor)],
            &[],
            &divs,
            None,
        )?;
        let first = ch
            .orders_post(req)
            .and_then(|r| posted(&r, "invasion order (source)").map(|_| r));
        let first = match first {
            Ok(r) => r,
            Err(e) if made.is_empty() => return Err(e),
            Err(e) => {
                return Err(Error::new(
                    e.code,
                    format!("{} (orders already made, kept: {made:?})", e.message),
                ));
            }
        };
        let order = match first["order_id"].as_i64().filter(|id| *id > 0) {
            Some(id) => Some(id as i32),
            None => {
                let mut found = None;
                for _ in 0..30 {
                    found = invasion_ids(process, group)?
                        .into_iter()
                        .filter(|id| !before.contains(id))
                        .max();
                    if found.is_some() {
                        break;
                    }
                    pause(100);
                }
                found
            }
        }
        .ok_or_else(|| {
            Error::new(
                "order_not_kept",
                format!("no new naval invasion order appeared in the army (orders made: {made:?})"),
            )
        })?;
        let req = super::inproc_orders::request2(
            "orders2.invasion_target",
            group,
            &[i64::from(order), i64::from(landing)],
            &[],
            &[],
            None,
        )?;
        let second = ch.orders_post(req)?;
        posted(&second, "landing province (target)")?;
        made.push((group, order));
        replies.push(json!({"group":format!("{group:#x}"),"divisions":divs.len(),"order_id":order,"source":first,"target":second}));
    }
    Ok((
        json!({"selector":plan.selector,"route":"in_process","source_state":plan.source_state,"source_province":source,
            "target_state":plan.target_state,"landing_province":landing,"harbor":plan.harbor,"before_war":plan.before_war,
            "orders":replies,"validated":false,
            "note":"one naval invasion order per army the divisions belong to, made by the game's own commands with the division ids; it needs convoys, preparation days and naval dominance on the route (the army card)"}),
        made,
    ))
}
pub(super) fn drive(process: &dyn Process, keys: &dyn GameInput, plan: &Plan) -> Result<Value> {
    // One order per call: an aim the game does not take leaves nothing (the Escape deletes the
    // drawing), so the next coastal province is tried, at most LANDING_AIMS, before the refusal.
    let aims = if plan.landing_offset == (0, 0) && !plan.before_war {
        LANDING_AIMS
    } else {
        1
    };
    let mut missed: Vec<String> = Vec::new();
    for k in 0..aims {
        match draw(process, keys, plan, k) {
            Ok(mut out) => {
                out["aims_missed"] = json!(missed);
                return Ok(out);
            }
            Err(e)
                if k + 1 < aims && matches!(e.code, "order_not_kept" | "input_readback_failed") =>
            {
                missed.push(format!("{}: {}", e.code, e.message));
            }
            Err(e) => return Err(e),
        }
    }
    Err(Error::new("order_not_kept", "no landing aim was left"))
}
/// One drawing aimed at the `k`-th landing province of `landing_points`.
fn draw(process: &dyn Process, keys: &dyn GameInput, plan: &Plan, k: usize) -> Result<Value> {
    clear_notices(process, keys)?;
    match &plan.selector {
        Selector::Army(name) => {
            armies::select_army(process, keys, name)?;
        }
        // F93: named divisions never go by screen boxes (drive_by_ids)
        Selector::Divisions { .. } => {
            return Err(Error::new(
                "invalid_arguments",
                "named divisions invade by the game's own commands (in-process), not by drawing",
            ))
        }
    }
    let button = if plan.harbor {
        "btn_order_draw_naval_inv_with_harbor"
    } else {
        "btn_order_draw_naval_inv"
    };
    let (rect, state) = settled(process, "invasion button", |r, i| plan_button(r, i, button))?;
    if state == 3 {
        return Err(Error::new(
            "button_disabled",
            "The game disables the naval invasion order for this selection (no coast reachable, or units not able to embark)",
        ));
    }
    let mut aimed: Option<i32> = None;
    let drawn = (|| -> Result<()> {
        kit::click(keys, rect)?;
        pause(400);
        // The source: the game highlights the provinces an invasion can start from in cyan
        // (seen live 2 November 2026); click the highlighted patch nearest the source state's
        // centre, else the centre plus the offset.
        find_state(process, keys, plan.source_state)?;
        pause(400);
        let source = if plan.source_offset == (0, 0) {
            nearest_cyan(&keys.capture(kit::GAME)?)
        } else {
            None
        };
        let (sx, sy) = source.unwrap_or_else(|| aim((960.0, 540.0), plan.source_offset));
        keys.click(kit::GAME, sx, sy)?;
        pause(500);
        // The destination: a right click on the destination state's centre plus the offset.
        // (The cyan highlight marks source ports, not landing provinces: aiming at it landed
        // an order on an own port, seen live 2 November 2026.)
        find_state(process, keys, plan.target_state)?;
        pause(400);
        // Without an explicit offset, aim at the named landing province, else the target
        // state's coastal province nearest the screen centre, projected through the live
        // camera; the k-th aim is the k-th nearest
        let landing = if plan.landing_offset == (0, 0) {
            let points = landing_points(process, plan).unwrap_or_default();
            if k > 0 && k >= points.len() {
                return Err(Error::new(
                    "order_not_kept",
                    format!(
                        "no coastal province of state {} left to aim at ({} on screen)",
                        plan.target_state,
                        points.len()
                    ),
                ));
            }
            points.get(k).copied()
        } else {
            None
        };
        aimed = landing.map(|l| l.0);
        let (tx, ty) = landing
            .map(|l| l.1)
            .unwrap_or_else(|| aim((960.0, 540.0), plan.landing_offset));
        keys.right_click(kit::GAME, tx, ty)?;
        pause(600);
        keys.press(Key::Return)?;
        pause(500);
        Ok(())
    })();
    if let Err(error) = drawn {
        cancel_drawing(process, keys);
        return Err(error);
    }
    let expect = plan.clone();
    let seen = wait(process, "invasion order", |r, i| {
        let nodes = match &expect.selector {
            Selector::Army(a) => armies::plan_nodes(r, i, a).ok(),
            _ => None,
        };
        let heading = match &expect.selector {
            Selector::Army(a) => armies::heading_for(r, i, a, &expect.target_provinces)
                .ok()
                .map(|h| h.0),
            Selector::Divisions { ids, .. } => {
                armies::divisions_heading_for(r, i, ids, &expect.target_provinces)
                    .ok()
                    .map(|h| h.0)
            }
        };
        Ok(settle(&expect, nodes, heading) == Verdict::Reached)
    });
    if seen.is_err() && plan.before_war {
        cancel_drawing(process, keys);
        return Err(Error::new(
            "before_war_not_taken",
            format!(
                "No invasion order appeared for state {} (source state {}) while its owner is not at war with us: the game did not take a \
                 pre-war order (or the aim missed the coast). The drawing was cancelled with Escape; nothing was repeated",
                plan.target_state, plan.source_state
            ),
        ));
    }
    if seen.is_err() {
        cancel_drawing(process, keys);
        return Err(Error::new(
            "input_readback_failed",
            format!(
                "No invasion order appeared for state {} (source state {}). The aim points were the state centres plus the offsets; a centre that is \
                 not a valid port/coast needs source_offset / landing_offset. The drawing was cancelled with Escape; nothing was repeated",
                plan.target_state, plan.source_state
            ),
        ));
    }
    // The order must STAY: leave the drawing (Escape, the menu closed if it opened) and read the
    // plan again. An order the game did not commit is deleted by that Escape ("ESCAPE to delete
    // order and cancel"), so it is not counted as placed (297P, t297p 5 Dec 2026: nodes 0 -> 1 at
    // the Return, the target highlight still on the map, and hoi4_armies 0 orders two seconds
    // later, after the next tool's Escape).
    cancel_drawing(process, keys);
    pause(300);
    let (nodes, heading) = progress(process, plan)?;
    if settle(plan, nodes, heading) != Verdict::Reached {
        return Err(Error::new(
            if plan.before_war {
                "before_war_not_taken"
            } else {
                "order_not_kept"
            },
            format!(
                "The invasion order for state {} appeared while it was drawn but was gone after the drawing was left (plan nodes {} before, {:?} after): \
                 the game did not keep it{}. Nothing was repeated",
                plan.target_state,
                plan.nodes_before,
                nodes,
                if plan.before_war { " while the target is not at war with us" } else { "" }
            ),
        ));
    }
    Ok(
        json!({"selector":plan.selector,"kept_after_leaving_the_drawing":true,"source_state":plan.source_state,"target_state":plan.target_state,"harbor":plan.harbor,
        "battle_plan_nodes_before":plan.nodes_before,"battle_plan_nodes_now":nodes,"divisions_heading_for_target":heading,
        "before_war":plan.before_war,"aimed_province":aimed,"target_province":plan.target_province,
        "landing_provinces":landing_provinces(process, plan),
        "note":"An invasion needs convoys, preparation time and naval dominance on the route; read the army card and hoi4_armies for the preparation progress"}),
    )
}

// ---- dispatch -------------------------------------------------------------------------------------
fn pair(args: &Map<String, Value>, key: &str) -> Result<(i32, i32)> {
    let Some(v) = args.get(key) else {
        return Ok((0, 0));
    };
    let a = v.as_array().filter(|a| a.len() == 2);
    let n = |i: usize| {
        a.and_then(|a| a[i].as_i64())
            .filter(|n| n.abs() <= OFFSET_LIMIT)
    };
    match (n(0), n(1)) {
        (Some(x), Some(y)) => Ok((x as i32, y as i32)),
        _ => Err(Error::new(
            "invalid_arguments",
            format!("{key} must be [dx, dy] within +-{OFFSET_LIMIT} pixels"),
        )),
    }
}
pub(super) fn call(args: &Map<String, Value>, env: kit::Env<'_>) -> Result<Value> {
    super::allowed(
        args,
        &[
            "state_id",
            "army",
            "divisions",
            "source_state_id",
            "with_harbor",
            "source_offset",
            "landing_offset",
            "before_war",
            "target_province",
            "request_id",
            "lease_token",
        ],
    )?;
    let target_state = args
        .get("state_id")
        .and_then(Value::as_i64)
        .filter(|s| (1..=4095).contains(s))
        .ok_or_else(|| Error::new("invalid_arguments", "state_id must be an integer 1..4095"))?
        as i32;
    let source_state = match args.get("source_state_id") {
        None => None,
        Some(v) => Some(
            v.as_i64()
                .filter(|s| (1..=4095).contains(s))
                .ok_or_else(|| {
                    Error::new(
                        "invalid_arguments",
                        "source_state_id must be an integer 1..4095",
                    )
                })? as i32,
        ),
    };
    let divisions: Vec<String> = match args.get("divisions") {
        None => Vec::new(),
        Some(v) => v
            .as_array()
            .filter(|a| !a.is_empty() && a.len() <= 40)
            .and_then(|a| {
                a.iter()
                    .map(|d| d.as_str().filter(|d| d.len() == 17).map(str::to_string))
                    .collect()
            })
            .ok_or_else(|| {
                Error::new(
                    "invalid_arguments",
                    "divisions must be 1..40 division ids from hoi4_armies",
                )
            })?,
    };
    let req = Request {
        army: kit::opt_text_arg(args, "army", 128)?,
        divisions,
        target_state,
        source_state,
        harbor: args
            .get("with_harbor")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        source_offset: pair(args, "source_offset")?,
        landing_offset: pair(args, "landing_offset")?,
        before_war: args
            .get("before_war")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        target_province: args
            .get("target_province")
            .and_then(Value::as_i64)
            .filter(|p| (1..=20000).contains(p))
            .map(|p| p as i32),
    };
    let id = super::string(args, "request_id")?.to_string();
    let token = super::string(args, "lease_token")?.to_string();
    // round 31 (research-1210 NAVAL-INVASION-GATES): the console toggle that makes invasion orders skip the dominance
    // check must read 0; set, or unreadable on a build where it is mapped, the order is refused before any input.
    if crate::builds::current().is_some_and(|b| b.game_version.starts_with("1.20.")) {
        let set = super::ui::read(env.process, super::invasion_gates::skip_dominance_set)?;
        if set {
            return Err(Error::new(
                "debug_dominance_skip_set",
                "The console toggle that makes naval invasions ignore the dominance check is on: no invasion is ordered while it is set (a campaign never sets it)",
            ));
        }
    }
    let action = json!({"kind":"naval_invasion","state_id":target_state,"army":req.army,"divisions":req.divisions,
        "source_state_id":source_state,"with_harbor":req.harbor,"before_war":req.before_war,"target_province":req.target_province,"source_offset":req.source_offset,"landing_offset":req.landing_offset});
    kit::run(
        env,
        kit::Request {
            id: &id,
            token: &token,
            seconds: 150,
            action,
            // named divisions go by the game's own commands only (drive_by_ids)
            keyless: !req.divisions.is_empty(),
        },
        &|p| {
            let facts = gather(p, &req)?;
            let planned = plan(&req, &facts)?;
            kit::remember(&id, &planned);
            Ok(planned)
        },
        &|p, planned| {
            let Some(pl) = planned.cloned().or_else(|| kit::recall::<Plan>(&id)) else {
                // No stored or remembered plan (an intent from before plans were journaled):
                // nothing can be settled, so the intent is closed as diverged instead of
                // blocking every later action.
                return Ok(Outcome::Diverged(
                    json!({"reason":"no stored plan to settle against"}),
                ));
            };
            // F93: the by-id route settles by its orders (each army still holds its naval invasion order)
            let pl = kit::recall::<Plan>(&id)
                .filter(|r| !r.orders.is_empty())
                .unwrap_or(pl);
            if !pl.orders.is_empty() {
                let found: Vec<Option<bool>> = pl
                    .orders
                    .iter()
                    .map(|(g, o)| invasion_ids(p, *g).ok().map(|ids| ids.contains(o)))
                    .collect();
                return Ok(settle_orders(&found).outcome(json!({"orders":pl.orders.iter().map(|(g, o)| json!({"group":format!("{g:#x}"),"order_id":o})).collect::<Vec<_>>(),
                    "held":found})));
            }
            let (nodes, heading) = progress(p, &pl)?;
            let landing = landing_provinces(p, &pl);
            let verified = heading.is_some_and(|h| h > 0) || landing_verified(&pl, &landing);
            Ok(settle(&pl, nodes, heading).outcome(json!({"nodes":nodes,"heading":heading,
                "landing_provinces":landing,"landing_verified":verified,
                "note":"landing_provinces: the line of the army's invasion order onto the target state, read from the army's battle plan"})))
        },
        &|p, keys, planned| match &planned.selector {
            Selector::Divisions { ids, .. } => {
                let (out, made) = drive_by_ids(p, planned, ids)?;
                let mut kept = planned.clone();
                kept.orders = made;
                kit::remember(&id, &kept);
                Ok(out)
            }
            Selector::Army(_) => drive(p, keys, planned),
        },
    )
}

pub(super) fn tool() -> Value {
    json!({"name":TOOL,"description":format!("{}Order ONE naval invasion of an enemy coastal state for land units: the army's card selects it, the battle plan toolbar's naval invasion button (with_harbor:true picks the harbour variant), a left click on the source state's centre, a right click on the destination state's centre, Return. Named `divisions` (ids from hoi4_armies, standing in one state) never go by screen boxes: the game's own commands take them by id (in-process module, family orders2): per army they belong to, one new naval invasion order with exactly those divisions from the source state's naval base, landing on target_province (else the target state's lowest coastal province); with_harbor sets the order's port flag; settled when every army holds its order (in_process_unavailable when the module does not serve orders2; invasion_refused when the game's own check refuses). One deliberate order per call: target_province names the landing province (aimed first); an aim the game does not keep leaves no order, so the next coastal provinces nearest it are tried, at most 6 (aims_missed in the receipt). Aim: the Find view centres each state and the click goes to the centre plus an optional pixel offset ([dx,dy], within 350); a centre that is not a valid port or coast needs an offset. The game needs convoys, preparation days and naval dominance (read the army card). Typed refusals before input: own_state, enemy_required (the state's owner or controller is not at war with us; before_war:true attempts the order anyway, a probe: the game's read-back decides and before_war_not_taken says it did not take it), not_coastal, source_not_coastal, no_transports (no convoys), no_such_army, no_such_division, divisions_not_together, army_location_unknown, invalid_target; while driving button_disabled, input_readback_failed (the drawing is cancelled with Escape). Verified by more battle plan orders on the army or divisions heading for a province of the state, read again after the drawing is left with Escape (an order the game did not keep is order_not_kept, or before_war_not_taken for a pre-war order). The preparation is not read from memory: the army card's plan button shows it. Result has validated:false.", kit::UNVALIDATED),
        "inputSchema":{"type":"object","properties":{"state_id":{"type":"integer","minimum":1,"maximum":4095},
            "army":{"type":"string","maxLength":128},
            "divisions":{"type":"array","items":{"type":"string"},"minItems":1,"maxItems":40},
            "source_state_id":{"type":"integer","minimum":1,"maximum":4095},
            "with_harbor":{"type":"boolean"},
            "before_war":{"type":"boolean"},
            "target_province":{"type":"integer","minimum":1,"maximum":20000},
            "source_offset":{"type":"array","items":{"type":"integer","minimum":-350,"maximum":350},"minItems":2,"maxItems":2},
            "landing_offset":{"type":"array","items":{"type":"integer","minimum":-350,"maximum":350},"minItems":2,"maxItems":2},
            "request_id":{"type":"string"},"lease_token":{"type":"string"}},
            "required":["state_id","request_id","lease_token"],"additionalProperties":false}})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn facts() -> Facts {
        Facts {
            player: "GER".into(),
            armies: json!({"armies":[
                {"army":"Landungsarmee","division_count":6,"main_state":64,"divisions":["00000001:00000001"]},
                {"army":"Reiter","division_count":0,"main_state":null}]}),
            division_states: BTreeMap::from([
                ("00000001:00000001".to_string(), Some(64)),
                ("00000001:00000002".to_string(), Some(64)),
                ("00000001:00000003".to_string(), Some(11)),
                ("00000001:00000004".to_string(), None),
            ]),
            target_holder: Some(("DEN".into(), "DEN".into())),
            enemies: BTreeSet::from(["DEN".to_string()]),
            target_coastal: Some(true),
            source_coastal: Some(true),
            target_provinces: vec![1, 2, 3],
            convoys: 40,
            nodes_before: 2,
        }
    }
    fn request() -> Request {
        Request {
            army: Some("landungsarmee".into()),
            divisions: Vec::new(),
            target_state: 12,
            source_state: None,
            harbor: false,
            source_offset: (0, 0),
            landing_offset: (10, -20),
            before_war: false,
            target_province: None,
        }
    }
    #[test]
    fn the_named_landing_province_is_aimed_first_then_its_neighbours() {
        let on = vec![
            (14, (0.0, 0.0), (960.0, 540.0)),
            (6115, (100.0, 100.0), (1300.0, 700.0)),
            (3007, (110.0, 100.0), (1320.0, 700.0)),
            (9103, (300.0, 300.0), (500.0, 200.0)),
        ];
        let ids = |v: Vec<(i32, (f64, f64))>| v.into_iter().map(|a| a.0).collect::<Vec<_>>();
        assert_eq!(
            ids(order_aims(on.clone(), Some((100.0, 100.0)))),
            vec![6115, 3007, 14, 9103]
        );
        assert_eq!(ids(order_aims(on, None)), vec![14, 6115, 3007, 9103]);
        let mut r = request();
        r.target_province = Some(2);
        assert_eq!(plan(&r, &facts()).unwrap().target_province, Some(2));
        r.target_province = Some(99);
        assert_eq!(
            plan(&r, &facts()).unwrap().target_province,
            None,
            "not of the state"
        );
    }
    #[test]
    fn the_landing_province_is_read_from_the_armys_plan_line() {
        let row = json!({"army": "Army 2", "plan": [{"id": 162, "kind": "kind_3",
            "line": {"ends": [3171, 3171], "ids": [3171], "states": [110]}},
            {"id": 9, "kind": "kind_1", "line": {"ids": [55], "states": [64]}}]});
        assert_eq!(landing_line(&row, 110, &[]), vec![3171]);
        assert!(landing_line(&row, 142, &[]).is_empty());
        let mut p = plan(&request(), &facts()).unwrap();
        p.target_province = Some(3171);
        assert!(landing_verified(&p, &[3171]));
        assert!(!landing_verified(&p, &[6115]));
        assert!(!landing_verified(&p, &[]));
    }
    #[test]
    fn plans_an_army_invasion() {
        let p = plan(&request(), &facts()).unwrap();
        assert_eq!(p.selector, Selector::Army("Landungsarmee".into()));
        assert_eq!(
            (p.source_state, p.target_state, p.nodes_before),
            (64, 12, 2)
        );
        assert_eq!(p.landing_offset, (10, -20));
    }
    #[test]
    fn refuses_before_input() {
        let code = |req: Request, f: Facts| plan(&req, &f).unwrap_err().code;
        let mut f = facts();
        f.target_holder = Some(("GER".into(), "GER".into()));
        assert_eq!(code(request(), f), "own_state");
        let mut f = facts();
        f.target_holder = Some(("DEN".into(), "GER".into()));
        assert_eq!(code(request(), f), "own_state");
        let mut f = facts();
        f.enemies.clear();
        assert_eq!(code(request(), f), "enemy_required");
        // the pre-war probe passes the guard and says so in its plan
        let mut f = facts();
        f.enemies.clear();
        let mut r = request();
        r.before_war = true;
        assert!(plan(&r, &f).unwrap().before_war);
        let mut r = request();
        r.before_war = true;
        assert!(
            !plan(&r, &facts()).unwrap().before_war,
            "at war: an ordinary order"
        );
        let mut f = facts();
        f.target_coastal = Some(false);
        assert_eq!(code(request(), f), "not_coastal");
        let mut f = facts();
        f.convoys = 0;
        assert_eq!(code(request(), f), "no_transports");
        let mut f = facts();
        f.source_coastal = Some(false);
        assert_eq!(code(request(), f), "source_not_coastal");
        let mut f = facts();
        f.target_holder = None;
        assert_eq!(code(request(), f), "invalid_target");
        let mut r = request();
        r.army = Some("Nope".into());
        assert_eq!(code(r, facts()), "no_such_army");
        let mut r = request();
        r.army = Some("Reiter".into());
        assert_eq!(code(r, facts()), "no_own_divisions");
        let mut r = request();
        r.target_state = 64;
        assert_eq!(code(r, facts()), "invalid_target");
        let mut r = request();
        r.divisions = vec!["00000001:00000001".into()];
        assert_eq!(code(r, facts()), "invalid_arguments");
        let mut r = request();
        r.army = None;
        assert_eq!(code(r, facts()), "invalid_arguments");
    }
    #[test]
    fn army_on_the_move_needs_a_source() {
        let mut f = facts();
        f.armies =
            json!({"armies":[{"army":"Landungsarmee","division_count":3,"main_state":null}]});
        assert_eq!(
            plan(&request(), &f).unwrap_err().code,
            "army_location_unknown"
        );
        let mut r = request();
        r.source_state = Some(64);
        assert_eq!(plan(&r, &f).unwrap().source_state, 64);
    }
    #[test]
    fn by_id_route_groups_divisions_per_army_in_named_order() {
        let g = by_group(&[1, 2, 3, 4], &[0xa, 0xb, 0xa, 0xb]);
        assert_eq!(g, vec![(0xa, vec![1, 3]), (0xb, vec![2, 4])]);
        assert_eq!(by_group(&[], &[]), vec![]);
    }

    #[test]
    fn by_id_route_lands_on_the_named_or_the_lowest_coastal_province() {
        let coastal = |p: i32| p == 30 || p == 20;
        assert_eq!(
            landing_province(Some(30), &[10, 20, 30], &coastal),
            Some(30)
        );
        assert_eq!(landing_province(None, &[10, 30, 20], &coastal), Some(20));
        assert_eq!(landing_province(None, &[10], &coastal), None);
    }

    #[test]
    fn by_id_route_settles_when_every_army_holds_its_order() {
        assert_eq!(settle_orders(&[Some(true), Some(true)]), Verdict::Reached);
        assert_eq!(settle_orders(&[Some(true), Some(false)]), Verdict::Diverged);
        assert_eq!(settle_orders(&[Some(true), None]), Verdict::Diverged);
        assert_eq!(settle_orders(&[]), Verdict::Diverged);
    }

    #[test]
    fn division_selection_must_be_exactly_those_standing_in_one_state() {
        let mut r = request();
        r.army = None;
        r.divisions = vec!["00000001:00000001".into(), "00000001:00000002".into()];
        let p = plan(&r, &facts()).unwrap();
        assert_eq!(
            p.selector,
            Selector::Divisions {
                state: 64,
                ids: r.divisions.clone()
            }
        );
        // F93: by id, a part of the divisions standing in a state is a valid choice (no box selection)
        r.divisions = vec!["00000001:00000001".into()];
        assert!(plan(&r, &facts()).is_ok());
        r.divisions = vec!["00000001:00000001".into(), "00000001:00000003".into()];
        assert_eq!(
            plan(&r, &facts()).unwrap_err().code,
            "divisions_not_together"
        );
        r.divisions = vec!["00000001:00000004".into()];
        assert_eq!(
            plan(&r, &facts()).unwrap_err().code,
            "army_location_unknown"
        );
        r.divisions = vec!["00000001:000000ff".into()];
        assert_eq!(plan(&r, &facts()).unwrap_err().code, "no_such_division");
    }
    #[test]
    fn settlement_reads_orders_and_heading() {
        let p = plan(&request(), &facts()).unwrap();
        assert_eq!(settle(&p, Some(3), None), Verdict::Reached);
        assert_eq!(settle(&p, Some(2), Some(0)), Verdict::Unchanged);
        assert_eq!(settle(&p, Some(2), None), Verdict::Unchanged);
        assert_eq!(settle(&p, Some(1), Some(0)), Verdict::Diverged);
        assert_eq!(settle(&p, Some(2), Some(4)), Verdict::Reached);
        assert_eq!(settle(&p, None, None), Verdict::Diverged);
        let mut r = request();
        r.army = None;
        r.divisions = vec!["00000001:00000001".into(), "00000001:00000002".into()];
        let d = plan(&r, &facts()).unwrap();
        assert_eq!(settle(&d, None, Some(2)), Verdict::Reached);
        assert_eq!(settle(&d, None, Some(0)), Verdict::Unchanged);
        assert_eq!(settle(&d, None, None), Verdict::Diverged);
    }
    #[test]
    fn offsets_are_bounded_pairs() {
        let args = json!({"a":[10,-20],"b":[400,0],"c":[1]});
        let args = args.as_object().unwrap();
        assert_eq!(pair(args, "a").unwrap(), (10, -20));
        assert_eq!(pair(args, "zz").unwrap(), (0, 0));
        assert_eq!(pair(args, "b").unwrap_err().code, "invalid_arguments");
        assert_eq!(pair(args, "c").unwrap_err().code, "invalid_arguments");
        assert_eq!(aim((960.0, 540.0), (10, -20)), (970.0, 520.0));
    }
    #[test]
    fn tool_schema_is_marked_unvalidated() {
        let t = tool();
        assert!(t["description"]
            .as_str()
            .unwrap()
            .starts_with("UNVALIDATED (no live test yet): "));
        assert_eq!(t["name"], TOOL);
        assert_eq!(t["inputSchema"]["required"].as_array().unwrap().len(), 3);
    }
}
