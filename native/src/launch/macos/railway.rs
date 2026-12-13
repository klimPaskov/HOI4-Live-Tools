//! `hoi4_railway_build`: queue one railway with the construction panel's railway mode.
//!
//! The game's own route (railway mode tooltip, 1.19.4.1, read live 6 Nov 2026): Shift+Click on a
//! node (a supply hub, a naval base or the capital) and click the target province: the game builds
//! the shortest path, re-using existing railways. Start and target come from the game's (or a
//! mod's) map files: `map/supply_nodes.txt`, the state history's naval bases and
//! `map/unitstacks.txt` positions, projected through the live camera. Verified by the own
//! construction queue holding more lines than before (railway lines carry a path, not a state
//! building, so the line count is the evidence).
//!
//! engineer 159: with the module's `railway` family the order goes by command instead
//! (CBuildRailwayCommand, the construction view's own railway command): the path is drawn here
//! over own-controlled land and the receipt names the railway line the game queued. The mouse
//! stays the route without the family (off under HOI4_BACKEND=auto until S43-RAILWAY passes).
use super::mapdata;
use super::ui::{clear_notices, find_state, read};
use crate::{
    error::{Error, Result},
    platform::{game_input::GameInput, Process},
};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::time::{Duration, Instant};

const GAME: (u32, u32) = (1920, 1080);
/// Left edge of the open map while the construction panel is shown (game points).
const MAP_LEFT: f64 = 740.0;

pub(super) fn tool() -> Value {
    json!({"name":"hoi4_railway_build","description":"Queue ONE railway with the game's railway construction mode: Shift+Click on a start node (a supply hub, naval base or the capital; the game builds the shortest path re-using existing railways) and a click on the target province. Give the start as `from_province` or `from_state` (its supply hub or naval base from the map files) and the target as `to_province` or `to_state` (its supply hub, else its largest victory point). Both ends are checked live before any input: the start must be an own railway node now (a supply hub or naval base read from the game, or the capital) and both ends own-controlled. `from_nearest_node:true` replaces a missing start, or one that is no own node, with the own railway node the network already feeds (capital, port, hub with a railway) nearest to the target over own-controlled land (the game re-uses existing railways, so the line is the same); the result says start_replaced. `to_nearest_node:true` makes the target the own railway node nearest to the given province (a railway feeds a hub, the hub feeds the provinces around it; a railway to a plain province only helps as part of the way to a hub); the result says target_node_for_province. `leg:true` (with a start) lets the target lie beyond own control: the way from the start to the target over land is computed from the map files (railways of map/railways.txt preferred, as the game re-uses them) and the railway goes to the last province of its own-controlled run from the start, so a plan names the two ends and the railway follows the front one leg at a time; the result says leg_of; refusals leg_built (every province of the own part of the way already has a railway: the next leg waits for more land), railway_complete (the whole way has one) and no_way. The receipt is journaled under request_id (Verified when the own construction queue holds one more line or one more railway level; a retry of the same id settles, it never clicks again). Typed refusals before input: not_a_railway_node and end_not_controlled (both name the nearest own node), route_not_controlled (own-controlled land does not join the start and the target: names the states on the way the player does not control; with from_nearest_node:true the start is replaced by an own node the target reaches instead), no_node_reachable (no own node reaches the target over own land: use a port, trucks or a hub), no_node_in_state, province_not_in_state, unknown_state. railway_not_queued after the clicks means the game refused the path (often: it already stands or is queued at its highest level). With the module's railway family (HOI4_BACKEND=inprocess with railway opted in, until its live session passes) the railway goes by command instead of the mouse: the path is drawn over own-controlled land (existing railways preferred), cut to the provinces that still need work, and posted as the construction view's own railway command; `level` (that route only) builds to that level, else to the level of the railway at the start (at least 1), never above the game's NSupply.MAX_RAILWAY_LEVEL. Verified then names the line the game queued (detail.queued: 'queued: level N (from M) from province A to B, k provinces'); refused_by_game_check is the game's own refusal of the path; railway_queued (a queued line already covers the way), railway_complete and no_way are refusals before input. The railway's cost per level is the rail_way building's in common/buildings; railways carry supply from the capital to far fronts.","inputSchema":{"type":"object","properties":{"level":{"type":"integer","minimum":1,"maximum":100},"from_province":{"type":"integer","minimum":1,"maximum":99999},"from_state":{"type":"integer","minimum":1,"maximum":4095},"to_province":{"type":"integer","minimum":1,"maximum":99999},"to_state":{"type":"integer","minimum":1,"maximum":4095},"from_nearest_node":{"type":"boolean"},"to_nearest_node":{"type":"boolean"},"leg":{"type":"boolean"},"request_id":{"type":"string"},"lease_token":{"type":"string"}},"required":["request_id","lease_token"],"additionalProperties":false}})
}

/// Supply hub provinces listed in `map/supply_nodes.txt` (`level province` per line).
pub(super) fn parse_supply_nodes(text: &str) -> Vec<i32> {
    text.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let _level = it.next()?;
            it.next()?.parse::<i32>().ok()
        })
        .collect()
}
/// Provinces holding a naval base in a state history file (`PROVINCE = { naval_base = N }`).
pub(super) fn parse_naval_base_provinces(text: &str) -> Vec<i32> {
    let mut out = Vec::new();
    let mut last_number: Option<i32> = None;
    for token in text
        .split(|c: char| c.is_whitespace() || c == '=' || c == '{' || c == '}')
        .filter(|t| !t.is_empty())
    {
        if token == "naval_base" {
            if let Some(p) = last_number.take() {
                if p > 0 && !out.contains(&p) {
                    out.push(p);
                }
            }
        } else if let Ok(n) = token.parse::<i32>() {
            last_number = Some(n);
        } else {
            last_number = None;
        }
    }
    out
}
/// Victory point provinces of a state history file, largest value first.
pub(super) fn parse_victory_points(text: &str) -> Vec<(i32, f64)> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("victory_points") {
        rest = &rest[at + "victory_points".len()..];
        let Some(open) = rest.find('{') else { break };
        let Some(close) = rest[open..].find('}') else {
            break;
        };
        let inner = &rest[open + 1..open + close];
        // Comments (`#Massaua`) run to the end of their line.
        let nums: Vec<&str> = inner
            .lines()
            .map(|l| l.split('#').next().unwrap_or(""))
            .flat_map(str::split_whitespace)
            .collect();
        if nums.len() >= 2 {
            if let (Ok(p), Ok(v)) = (nums[0].parse::<i32>(), nums[1].parse::<f64>()) {
                out.push((p, v));
            }
        }
        rest = &rest[open + close..];
    }
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    out
}

/// Kept per (folder, state) (hoi4_reach read the folder once per neighbouring state per call).
pub(super) fn state_text(dir: &Path, state: i32) -> Result<String> {
    type Kept = std::collections::HashMap<(std::path::PathBuf, i32), String>;
    static KEPT: std::sync::OnceLock<std::sync::Mutex<Kept>> = std::sync::OnceLock::new();
    let kept = KEPT.get_or_init(Default::default);
    let key = (dir.to_path_buf(), state);
    if let Some(t) = kept.lock().unwrap_or_else(|p| p.into_inner()).get(&key) {
        return Ok(t.clone());
    }
    let t = state_text_uncached(dir, state)?;
    kept.lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(key, t.clone());
    Ok(t)
}

fn state_text_uncached(dir: &Path, state: i32) -> Result<String> {
    let entries = std::fs::read_dir(dir.join("history/states"))
        .map_err(|_| Error::new("map_data_unavailable", "State history unreadable"))?;
    for entry in entries.flatten() {
        if super::mapdata::state_file_id(&entry.file_name().to_string_lossy()) == Some(state) {
            return std::fs::read_to_string(entry.path())
                .map_err(|_| Error::new("map_data_unavailable", "State history unreadable"));
        }
    }
    Err(Error::new(
        "unknown_state",
        format!("No state {state} in the map files"),
    ))
}

/// Start node of a state: a supply hub listed for one of its provinces, else a naval base.
fn node_of_state(dir: &Path, state: i32) -> Result<i32> {
    let provinces = mapdata::state_provinces(dir, state)?;
    let hubs = std::fs::read_to_string(dir.join("map/supply_nodes.txt"))
        .map(|t| parse_supply_nodes(&t))
        .unwrap_or_default();
    if let Some(p) = provinces.iter().find(|p| hubs.contains(p)) {
        return Ok(*p);
    }
    if let Some(p) = parse_naval_base_provinces(&state_text(dir, state)?).first() {
        return Ok(*p);
    }
    Err(Error::new(
        "no_node_in_state",
        format!(
            "State {state} has no supply hub or naval base in the map files to start a railway from. \
             Start from a state that has one (a port or an older hub further back, e.g. the colony's \
             port): the game builds the shortest path and re-uses existing railways, so a railway from \
             the port to the front state goes through this one. Or pass from_province (a hub built \
             during the game) or build a supply hub here first (hoi4_construction_add supply_node)"
        ),
    ))
}
/// Target province of a state: its supply hub, else its largest victory point, else the first.
fn target_of_state(dir: &Path, state: i32) -> Result<i32> {
    let provinces = mapdata::state_provinces(dir, state)?;
    let hubs = std::fs::read_to_string(dir.join("map/supply_nodes.txt"))
        .map(|t| parse_supply_nodes(&t))
        .unwrap_or_default();
    if let Some(p) = provinces.iter().find(|p| hubs.contains(p)) {
        return Ok(*p);
    }
    let text = state_text(dir, state)?;
    if let Some((p, _)) = parse_victory_points(&text)
        .into_iter()
        .find(|(p, _)| provinces.contains(p))
    {
        return Ok(p);
    }
    provinces
        .first()
        .copied()
        .ok_or_else(|| Error::new("unknown_state", format!("State {state} lists no provinces")))
}
fn state_of(dir: &Path, province: i32) -> Result<i32> {
    super::wars::province_states(dir)?
        .get(&province)
        .copied()
        .ok_or_else(|| {
            Error::new(
                "province_not_in_state",
                format!("Province {province} belongs to no state in the map files"),
            )
        })
}
/// (province, its state) for one end from the arguments.
fn end(dir: &Path, province: Option<i32>, state: Option<i32>, start: bool) -> Result<(i32, i32)> {
    match (province, state) {
        (Some(p), Some(s)) => {
            if !mapdata::state_provinces(dir, s)?.contains(&p) {
                return Err(Error::new(
                    "province_not_in_state",
                    format!("Province {p} is not in state {s}"),
                ));
            }
            Ok((p, s))
        }
        (Some(p), None) => Ok((p, state_of(dir, p)?)),
        (None, Some(s)) => Ok((
            if start {
                node_of_state(dir, s)?
            } else {
                target_of_state(dir, s)?
            },
            s,
        )),
        (None, None) => Err(Error::new(
            "invalid_arguments",
            if start {
                "Give the start as from_province or from_state"
            } else {
                "Give the target as to_province or to_state"
            },
        )),
    }
}

/// Pan the camera with the arrow keys until `province` projects on screen (at most 24 taps).
fn pan_to(
    process: &dyn Process,
    keys: &dyn GameInput,
    dir: &Path,
    province: i32,
) -> Result<(f64, f64)> {
    let _phase = crate::phase::enter("camera");
    use crate::platform::game_input::vk;
    let positions = mapdata::positions(dir)?;
    let &(x, z) = positions.get(&province).ok_or_else(|| {
        Error::new(
            "map_data_unavailable",
            format!("No map position for province {province}"),
        )
    })?;
    // A far target (Eritrea to Wello, live 6 Nov 2026) is out of reach of a few taps: the
    // wheel zooms out first (up to three steps; zooming keeps the railway in progress), and a
    // point behind the camera means the target lies below the screen.
    let mut zooms = 0;
    for _ in 0..48 {
        let p = read(process, |r, i| super::screenmap::to_screen(r, i, x, z))?;
        let Some((sx, sy)) = p else {
            keys.press_code(vk::DOWN)?;
            crate::phase::sleep(Duration::from_millis(220));
            continue;
        };
        if (MAP_LEFT..1700.0).contains(&sx) && (120.0..900.0).contains(&sy) {
            return Ok((sx, sy));
        }
        let far = (sx - 960.0).abs() > 1400.0 || (sy - 540.0).abs() > 900.0;
        if far && zooms < 3 {
            keys.scroll(GAME, (1100.0, 540.0), -120)?;
            zooms += 1;
            crate::phase::sleep(Duration::from_millis(400));
            continue;
        }
        if sx < MAP_LEFT {
            keys.press_code(vk::LEFT)?;
        } else if sx >= 1700.0 {
            keys.press_code(vk::RIGHT)?;
        }
        if sy < 120.0 {
            keys.press_code(vk::UP)?;
        } else if sy >= 900.0 {
            keys.press_code(vk::DOWN)?;
        }
        crate::phase::sleep(Duration::from_millis(220));
    }
    Err(Error::new(
        "gui_target_unavailable",
        format!("Province {province} could not be brought on screen with the arrow keys"),
    ))
}
/// A screen point (game pixels).
type Point = (f64, f64);
/// Screen points of both railway ends once both lie in the open map, bringing them there with
/// at most one Find (of the start state) and one zoom-out burst; None when they still do not
/// fit (the caller pans with the arrow keys).
fn aim_both(
    process: &dyn Process,
    keys: &dyn GameInput,
    dir: &Path,
    from_state: i32,
    from: i32,
    to: i32,
) -> Result<Option<(Point, Point)>> {
    let positions = mapdata::positions(dir)?;
    let (Some(&a), Some(&b)) = (positions.get(&from), positions.get(&to)) else {
        return Ok(None);
    };
    let area = (MAP_LEFT, 120.0, 1700.0, 900.0);
    let inside = |p: (f64, f64)| (area.0..area.2).contains(&p.0) && (area.1..area.3).contains(&p.1);
    let project = || -> Result<(Option<Point>, Option<Point>)> {
        read(process, |r, i| {
            Ok((
                super::screenmap::to_screen(r, i, a.0, a.1)?,
                super::screenmap::to_screen(r, i, b.0, b.1)?,
            ))
        })
    };
    let both = |pa: Option<(f64, f64)>, pb: Option<(f64, f64)>| match (pa, pb) {
        (Some(x), Some(y)) if inside(x) && inside(y) => Some((x, y)),
        _ => None,
    };
    let (pa, pb) = project()?;
    if super::screenmap::aim_height_ok(process) {
        if let Some(found) = both(pa, pb) {
            return Ok(Some(found));
        }
    }
    find_state(process, keys, from_state)?;
    let mut left = 24;
    for _ in 0..2 {
        let (pa, pb) = project()?;
        if let Some(found) = both(pa, pb) {
            return Ok(Some(found));
        }
        let need = |p: Option<(f64, f64)>| match p {
            Some(p) => super::glide::zoom_out_events(p, area, left),
            None => left.min(6),
        };
        let events = need(pa).max(need(pb));
        if events == 0 || left == 0 {
            break;
        }
        keys.scroll_burst(GAME, (960.0, 540.0), -240, events)?;
        crate::phase::sleep(Duration::from_millis(80));
        super::screenmap::wait_camera_still(process, 700);
        left = left.saturating_sub(events);
    }
    let (pa, pb) = project()?;
    Ok(both(pa, pb))
}
/// Queue lines plus the levels queued on railway lines: a railway along a path already in the
/// queue raises that line's level count instead of adding a line (live 6 Nov 2026: four
/// Asmara-Tigray orders made one line of 4 levels, and the line count never moved).
fn queue_lines(process: &dyn Process) -> Result<i64> {
    // The queue is rewritten on game days; a torn snapshot is read again.
    let mut attempt = 0;
    loop {
        match queue_work(process) {
            Err(e) if e.code == "torn_read" && attempt < 8 && !crate::image::on_image() => {
                attempt += 1;
                crate::phase::sleep(Duration::from_millis(15 * attempt));
            }
            result => return result,
        }
    }
}
fn queue_work(process: &dyn Process) -> Result<i64> {
    let lines = crate::economy::snapshot(process)?["construction_projects_queued"]
        .as_i64()
        .ok_or_else(|| Error::new("construction_target_unavailable", "Queue lines unreadable"))?;
    let page = crate::construction::page(process, 0, 128)?;
    Ok(lines + railway_levels(&page))
}
pub(super) fn railway_levels(page: &Value) -> i64 {
    page["lines"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter(|r| r["line_kind"] == "railway")
                .filter_map(|r| r["amount_raw_signed"].as_i64())
                .sum()
        })
        .unwrap_or(0)
}

/// One railway order with both ends resolved and checked against the live game (no input).
pub(super) struct Route {
    dir: std::path::PathBuf,
    pub from_province: i32,
    pub from_state: i32,
    pub to_province: i32,
    pub to_state: i32,
    /// The start the caller asked for when the nearest own railway node replaced it.
    pub replaced: Option<Value>,
    /// The province the caller asked for when its nearest own node became the target.
    pub target_asked: Option<i32>,
    /// With `leg`: the whole way's target and how much of the way this leg covers.
    pub leg_of: Option<Value>,
}
impl Route {
    pub(super) fn json(&self) -> Value {
        let mut out = json!({"from_province":self.from_province,"from_state":self.from_state,
            "to_province":self.to_province,"to_state":self.to_state});
        if let Some(asked) = &self.replaced {
            out["start_replaced"] = asked.clone();
        }
        if let Some(p) = self.target_asked {
            out["target_node_for_province"] = json!(p);
        }
        if let Some(leg) = &self.leg_of {
            out["leg_of"] = leg.clone();
        }
        out
    }
}

/// The nearest province to `from` in land steps that `node` accepts, walking only through
/// provinces `own` accepts, at most `limit` provinces looked at. `from` is never chosen.
/// (province, steps).
pub(super) fn nearest_node(
    neighbours: &HashMap<i32, Vec<i32>>,
    from: i32,
    mut own: impl FnMut(i32) -> Result<bool>,
    mut node: impl FnMut(i32) -> Result<bool>,
    limit: usize,
) -> Result<Option<(i32, usize)>> {
    let mut seen: HashSet<i32> = HashSet::from([from]);
    let mut queue: VecDeque<(i32, usize)> = VecDeque::from([(from, 0)]);
    while let Some((p, d)) = queue.pop_front() {
        if p != from && node(p)? {
            return Ok(Some((p, d)));
        }
        if seen.len() >= limit {
            continue;
        }
        for &q in neighbours.get(&p).map(Vec::as_slice).unwrap_or(&[]) {
            if seen.insert(q) && own(q)? {
                queue.push_back((q, d + 1));
            }
        }
    }
    Ok(None)
}

/// The shortest way in land steps from `from` to `to` over any land (both ends included), at most
/// `limit` provinces looked at; None when `to` is not reached.
pub(super) fn land_path(
    neighbours: &HashMap<i32, Vec<i32>>,
    from: i32,
    to: i32,
    limit: usize,
) -> Option<Vec<i32>> {
    let mut back: HashMap<i32, i32> = HashMap::from([(from, from)]);
    let mut queue: VecDeque<i32> = VecDeque::from([from]);
    while let Some(p) = queue.pop_front() {
        if p == to {
            let mut way = vec![p];
            let mut at = p;
            while at != from {
                at = back[&at];
                way.push(at);
            }
            way.reverse();
            return Some(way);
        }
        if back.len() >= limit {
            continue;
        }
        for &q in neighbours.get(&p).map(Vec::as_slice).unwrap_or(&[]) {
            if let std::collections::hash_map::Entry::Vacant(e) = back.entry(q) {
                e.insert(p);
                queue.push_back(q);
            }
        }
    }
    None
}

/// Provinces looked at when searching the nearest own railway node.
const NODE_SEARCH_LIMIT: usize = 4000;
/// Provinces looked at when searching the way of a railway with `leg` (a whole theatre).
const LEG_SEARCH_LIMIT: usize = 20000;
/// The cost of one step along a railway that stands in the map files, against 10 for a plain step:
/// the game re-uses existing railways, so a way along them is the way it builds.
const RAIL_STEP: u32 = 4;

/// The railways of the install's `map/railways.txt` (`level count province...` per line) by
/// province pair (the lower id first), with the highest level of a line on that pair.
pub(super) fn parse_railways(text: &str) -> HashMap<(i32, i32), u32> {
    let mut out: HashMap<(i32, i32), u32> = HashMap::new();
    for line in text.lines() {
        let nums: Vec<i64> = line
            .split_whitespace()
            .map_while(|t| t.parse::<i64>().ok())
            .collect();
        let [level, count, provinces @ ..] = nums.as_slice() else {
            continue;
        };
        let count = usize::try_from(*count).unwrap_or(0).min(provinces.len());
        for pair in provinces[..count].windows(2) {
            let (Ok(a), Ok(b)) = (i32::try_from(pair[0]), i32::try_from(pair[1])) else {
                continue;
            };
            let key = (a.min(b), a.max(b));
            let level = u32::try_from(*level).unwrap_or(0);
            let slot = out.entry(key).or_insert(0);
            *slot = (*slot).max(level);
        }
    }
    out
}

/// The install's railways (map/railways.txt), read once per install.
pub(super) fn railways(dir: &Path) -> std::sync::Arc<HashMap<(i32, i32), u32>> {
    use std::sync::{Arc, Mutex, OnceLock};
    type Cache = Mutex<HashMap<std::path::PathBuf, Arc<HashMap<(i32, i32), u32>>>>;
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(found) = cache.lock().ok().and_then(|c| c.get(dir).cloned()) {
        return found;
    }
    let rails = Arc::new(
        std::fs::read_to_string(dir.join("map/railways.txt"))
            .map(|t| parse_railways(&t))
            .unwrap_or_default(),
    );
    if let Ok(mut c) = cache.lock() {
        c.insert(dir.to_path_buf(), rails.clone());
    }
    rails
}

/// The way a railway takes from `from` to `to` over land (both ends included): the cheapest way
/// where a step along a railway of the map files costs RAIL_STEP and any other step 10, at most
/// `limit` provinces looked at; None when `to` is not reached.
pub(super) fn rail_way(
    neighbours: &HashMap<i32, Vec<i32>>,
    rails: &HashMap<(i32, i32), u32>,
    from: i32,
    to: i32,
    limit: usize,
) -> Option<Vec<i32>> {
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;
    let mut cost: HashMap<i32, u32> = HashMap::from([(from, 0)]);
    let mut back: HashMap<i32, i32> = HashMap::new();
    let mut heap = BinaryHeap::from([Reverse((0u32, from))]);
    let mut seen = 0usize;
    while let Some(Reverse((c, p))) = heap.pop() {
        if c > cost.get(&p).copied().unwrap_or(u32::MAX) {
            continue;
        }
        if p == to {
            let mut way = vec![p];
            let mut at = p;
            while at != from {
                at = back[&at];
                way.push(at);
            }
            way.reverse();
            return Some(way);
        }
        seen += 1;
        if seen > limit {
            return None;
        }
        for &q in neighbours.get(&p).map(Vec::as_slice).unwrap_or(&[]) {
            let step = if rails.contains_key(&(p.min(q), p.max(q))) {
                RAIL_STEP
            } else {
                10
            };
            let next = c + step;
            if next < cost.get(&q).copied().unwrap_or(u32::MAX) {
                cost.insert(q, next);
                back.insert(q, p);
                heap.push(Reverse((next, q)));
            }
        }
    }
    None
}

/// The leg of `way` the player can lay now: the index of the last province of the run of
/// own-controlled provinces from the start (0: not even the first step is own).
pub(super) fn leg_end(way: &[i32], mut own: impl FnMut(i32) -> Result<bool>) -> Result<usize> {
    let mut last = 0;
    for (i, p) in way.iter().enumerate().skip(1) {
        if !own(*p)? {
            break;
        }
        last = i;
    }
    Ok(last)
}

/// Live facts the railway order depends on: the player's tag, the controller of a province and
/// whether it is a railway node now (a supply hub or naval base on the map, or the capital).
struct Live<'a> {
    r: &'a crate::memory::Reader<'a>,
    image: u64,
    sys: super::supplymem::Systems,
    me: String,
    capital: Option<i32>,
}
impl Live<'_> {
    fn own(&self, p: i32) -> Result<bool> {
        Ok(
            super::states::province_controllers(self.r, self.image, &[p])?
                .first()
                .is_some_and(|(_, c)| *c == self.me),
        )
    }
    /// A railway may start here: a supply hub, a naval base, or the capital.
    fn node(&self, p: i32) -> Result<bool> {
        if self.capital == Some(p) {
            return Ok(true);
        }
        Ok(
            super::supplymem::province_rail(self.r, self.image, &self.sys, p)?
                .is_some_and(|x| x.supply_hub || x.naval_base_level > 0),
        )
    }
    /// A node that already gets supply from the network: the capital, a port (by sea) or a hub
    /// with a railway (a hub without one, e.g. a captured one, waits for its railway).
    fn fed(&self, p: i32) -> Result<bool> {
        if self.capital == Some(p) {
            return Ok(true);
        }
        Ok(
            super::supplymem::province_rail(self.r, self.image, &self.sys, p)?
                .is_some_and(|x| x.naval_base_level > 0 || (x.supply_hub && x.rail_level > 0)),
        )
    }
}
fn live<T>(process: &dyn Process, dir: &Path, f: impl Fn(&Live<'_>) -> Result<T>) -> Result<T> {
    let capitals = super::front_plan::read_capitals(dir);
    read(process, |r, image| {
        let g = crate::game::layout(r);
        let gs = r.u64(image + g.gs_global)?;
        let me = super::states::tag_name(r, image, r.i32(gs + g.player_tag)?)?;
        let capital = capitals
            .get(&me)
            .and_then(|s| target_of_state(dir, *s).ok());
        let sys = super::supplymem::systems(r, image, super::supplymem::game_state(r, image)?)?;
        f(&Live {
            r,
            image,
            sys,
            me,
            capital,
        })
    })
}

/// Resolve and check both ends before any input. The game starts a railway only on a railway
/// node (a supply hub, a naval base or the capital) and lays it through own-controlled land, so
/// a start that is no node, an end the player does not control, or a target no own node reaches
/// is refused here with a typed code instead of after a click the game ignores. With
/// `from_nearest` a start that is missing or no node is replaced by the own node nearest to the
/// target over own-controlled land (the game re-uses existing railways on the way, so a farther
/// start still joins the same line); the replacement is a node the network already feeds (the
/// capital, a port, a hub with a railway). With `to_node` the target becomes the own railway
/// node nearest to the given province (the province itself when it is one): a railway feeds a
/// hub, and the hub feeds the provinces around it.
pub(super) fn resolve(
    process: &dyn Process,
    from: (Option<i32>, Option<i32>),
    to: (Option<i32>, Option<i32>),
    from_nearest: bool,
    to_node: bool,
    leg: bool,
) -> Result<Route> {
    let dir = process
        .identity()
        .and_then(|i| mapdata::game_dir(&i.exe).ok())
        .ok_or_else(|| Error::new("map_data_unavailable", "Game install not found"))?;
    let (mut asked_p, mut asked_s) = end(&dir, to.0, to.1, false)?;
    let asked = match (from, from_nearest) {
        ((None, None), true) => None,
        (f, _) => match end(&dir, f.0, f.1, true) {
            Ok(x) => Some(x),
            Err(e) if from_nearest && e.code == "no_node_in_state" => None,
            Err(e) => return Err(e),
        },
    };
    let neighbours = super::wars::province_neighbours(&dir)?;
    let mut leg_of = None;
    if leg {
        let (p, s) = asked.ok_or_else(|| {
            Error::new(
                "invalid_arguments",
                "leg needs the start of the whole way: from_province or from_state",
            )
        })?;
        let rails = railways(&dir);
        let way = rail_way(&neighbours, &rails, p, asked_p, LEG_SEARCH_LIMIT).ok_or_else(|| {
            Error::new(
                "no_way",
                format!(
                    "No land way joins start province {p} (state {s}) and target province \
                     {asked_p} (state {asked_s}) in the map files. Nothing was clicked"
                ),
            )
        })?;
        // laid: every LINK of the own part holds a railway in the game's network (a province's
        // own railway level says nothing about the link to the next province of the way)
        let (i, laid) = live(process, &dir, |l| {
            let i = leg_end(&way, |q| l.own(q))?;
            let links = way_links(&way[..=i], |q| {
                super::supplymem::province_links(l.r, l.image, &l.sys, q)
            })?;
            Ok((i, links.iter().all(|level| *level > 0)))
        })?;
        if i == 0 {
            return Err(Error::new(
                "route_not_controlled",
                format!(
                    "The way from province {p} toward {asked_p} leaves own-controlled land at \
                     its first step (province {}): no leg can be laid yet. Nothing was clicked",
                    way.get(1).copied().unwrap_or(asked_p)
                ),
            ));
        }
        if laid {
            let whole = i + 1 == way.len();
            return Err(Error::new(
                if whole {
                    "railway_complete"
                } else {
                    "leg_built"
                },
                format!(
                    "Every link of the own part of the way from {p} toward {asked_p} \
                     ({} of {} provinces, to province {}) already has a railway{}. Nothing was \
                     clicked",
                    i + 1,
                    way.len(),
                    way[i],
                    if whole {
                        ": the railway to the target stands"
                    } else {
                        "; the next leg waits for more land"
                    }
                ),
            ));
        }
        leg_of = Some(json!({"target_province": asked_p, "target_state": asked_s,
            "way_provinces": way.len(), "leg_provinces": i + 1}));
        asked_p = way[i];
        asked_s = state_of(&dir, asked_p)?;
    }
    let (to_p, to_own, from_ok, found, cut) = live(process, &dir, |l| {
        if !l.own(asked_p)? {
            return Ok((asked_p, false, None, None, None));
        }
        let to_p = if to_node && !l.node(asked_p)? {
            nearest_node(
                &neighbours,
                asked_p,
                |p| l.own(p),
                |p| l.node(p),
                NODE_SEARCH_LIMIT,
            )?
            .map_or(asked_p, |(p, _)| p)
        } else {
            asked_p
        };
        let from_ok = match asked {
            Some((p, _)) => Some((l.own(p)?, l.node(p)?)),
            None => None,
        };
        let found = nearest_node(
            &neighbours,
            to_p,
            |p| l.own(p),
            |p| l.fed(p),
            NODE_SEARCH_LIMIT,
        )?;
        // An own start node the target does not reach over own-controlled land: the game lays
        // track only through own land, so it queues nothing (n1, 16 Nov: 13250 -> 1984 three
        // times). The uncontrolled provinces on the shortest way over any land say what to take.
        let cut = match (asked, from_ok) {
            (Some((p, _)), Some((true, true)))
                if nearest_node(
                    &neighbours,
                    to_p,
                    |q| l.own(q),
                    |q| Ok(q == p),
                    NODE_SEARCH_LIMIT,
                )?
                .is_none() =>
            {
                let way = land_path(&neighbours, to_p, p, NODE_SEARCH_LIMIT).unwrap_or_default();
                let mut foreign = Vec::new();
                for q in way {
                    if !l.own(q)? {
                        foreign.push(q);
                    }
                }
                Some(foreign)
            }
            _ => None,
        };
        Ok((to_p, true, from_ok, found, cut))
    })?;
    let to_s = if to_p == asked_p {
        asked_s
    } else {
        state_of(&dir, to_p)?
    };
    if !to_own {
        return Err(Error::new(
            "end_not_controlled",
            format!(
                "Target province {to_p} (state {to_s}) is not controlled by the player: a railway \
                 runs only through own-controlled land. Nothing was clicked"
            ),
        ));
    }
    let hint = found.map_or_else(
        || "no own railway node the network feeds reaches it over own-controlled land".to_string(),
        |(p, d)| {
            format!(
                "the nearest own railway node the network feeds (capital, port, hub with a \
                 railway) over own-controlled land is province {p} ({d} province step(s) from \
                 the target)"
            )
        },
    );
    let mut replaced = None;
    let (from_p, from_s) = match (asked, from_ok) {
        (Some((p, s)), Some((true, true))) if cut.is_none() => (p, s),
        (Some((p, s)), Some((true, true))) if !from_nearest || found.is_none() => {
            let mut states: Vec<i32> = cut
                .clone()
                .unwrap_or_default()
                .iter()
                .filter_map(|q| state_of(&dir, *q).ok())
                .collect();
            states.sort_unstable();
            states.dedup();
            return Err(Error::new(
                "route_not_controlled",
                format!(
                    "Own-controlled land does not join start province {p} (state {s}) and target \
                     province {to_p} (state {to_s}): the game lays a railway only through own land. \
                     The way runs through states the player does not control: {states:?}; the \
                     railway can be queued once they are held, or start from a node on this side \
                     ({hint}). Nothing was clicked"
                ),
            ));
        }
        (Some((p, s)), Some((own, _))) if !from_nearest => {
            let (code, why) = if own {
                (
                    "not_a_railway_node",
                    format!(
                        "province {p} (state {s}) is no railway node now (no supply hub, no \
                         naval base, not the capital)"
                    ),
                )
            } else {
                (
                    "end_not_controlled",
                    format!("start province {p} (state {s}) is not controlled by the player"),
                )
            };
            return Err(Error::new(
                code,
                format!(
                    "The game starts a railway only on an own railway node: {why}; {hint}. Start \
                     there (from_province), or pass from_nearest_node:true. Nothing was clicked"
                ),
            ));
        }
        (asked, _) => {
            let Some((p, _)) = found else {
                return Err(Error::new(
                    "no_node_reachable",
                    format!(
                        "No own railway node (supply hub, naval base or capital) reaches province \
                         {to_p} (state {to_s}) over own-controlled land: no railway can be laid \
                         there now. Supply it by a port, trucks (motorization) or a supply hub, \
                         or take the land between. Nothing was clicked"
                    ),
                ));
            };
            replaced = Some(asked.map_or(
                Value::Null,
                |(p, s)| json!({"from_province":p,"from_state":s}),
            ));
            (p, state_of(&dir, p)?)
        }
    };
    Ok(Route {
        dir,
        from_province: from_p,
        from_state: from_s,
        to_province: to_p,
        to_state: to_s,
        replaced,
        target_asked: (to_p != asked_p).then_some(asked_p),
        leg_of,
    })
}

// ---------------------------------------------------------------------------
// engineer 159: the railway by command (the module's `railway` family, CBuildRailwayCommand).
//
// The construction view's railway tool posts the province path its route finder drew; the game's
// own check takes it when one end is a railway node of the player (a supply node, a province with
// a railway or one on a queued railway line), the other end and every province one the player may
// build in, and each step goes to a province the previous one touches. So the MCP draws the path
// itself, over own-controlled land, and the game's answer is the check.

/// The province path a railway command carries from `from` to `to` (both ends included): the
/// cheapest way through provinces `buildable` accepts, where a step along an existing railway link
/// (`laid(p, q)`: the game's network holds a link between the two) costs RAIL_STEP and any other
/// step 10 (the network is re-used, as the game's own route finder does), at most `limit`
/// provinces looked at. None when `to` is not reached. Each province and each step is asked once.
pub(super) fn command_way(
    neighbours: &HashMap<i32, Vec<i32>>,
    from: i32,
    to: i32,
    mut buildable: impl FnMut(i32) -> Result<bool>,
    mut laid: impl FnMut(i32, i32) -> Result<bool>,
    limit: usize,
) -> Result<Option<Vec<i32>>> {
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;
    let mut ok: HashMap<i32, bool> = HashMap::new();
    let mut rail: HashMap<(i32, i32), bool> = HashMap::new();
    let mut cost: HashMap<i32, u32> = HashMap::from([(from, 0)]);
    let mut back: HashMap<i32, i32> = HashMap::new();
    let mut heap = BinaryHeap::from([Reverse((0u32, from))]);
    let mut seen = 0usize;
    while let Some(Reverse((c, p))) = heap.pop() {
        if c > cost.get(&p).copied().unwrap_or(u32::MAX) {
            continue;
        }
        if p == to {
            let mut way = vec![p];
            let mut at = p;
            while at != from {
                at = back[&at];
                way.push(at);
            }
            way.reverse();
            return Ok(Some(way));
        }
        seen += 1;
        if seen > limit {
            return Ok(None);
        }
        for &q in neighbours.get(&p).map(Vec::as_slice).unwrap_or(&[]) {
            let usable = match ok.get(&q) {
                Some(v) => *v,
                None => {
                    let v = buildable(q)?;
                    ok.insert(q, v);
                    v
                }
            };
            if !usable {
                continue;
            }
            let on_rail = match rail.get(&(p, q)) {
                Some(v) => *v,
                None => {
                    let v = laid(p, q)?;
                    rail.insert((p, q), v);
                    v
                }
            };
            let next = c + if on_rail { RAIL_STEP } else { 10 };
            if next < cost.get(&q).copied().unwrap_or(u32::MAX) {
                cost.insert(q, next);
                back.insert(q, p);
                heap.push(Reverse((next, q)));
            }
        }
    }
    Ok(None)
}

/// The part of a way a railway to `target` still has to lay, from the railway level of each of
/// its links (`links[i]`: the link between province i and province i + 1, as the game's network
/// holds it), as an inclusive PROVINCE index range: the leading and the trailing links that stand
/// at the target already are cut. The game's command measures exactly this: the lowest link level
/// on the posted path against the target, and nothing is queued when it is not below (CBuildRailway
/// Command's execution). The start kept is the province where the first link below the target
/// begins: the way's start node, or a province on a railway link at the target (a railway node for
/// the game's check). None when every link stands at the target.
pub(super) fn work_span(links: &[u32], target: u32) -> Option<(usize, usize)> {
    let first = links.iter().position(|l| *l < target)?;
    let last = links.iter().rposition(|l| *l < target)?;
    Some((first, last + 1))
}

/// The railway level of each link of `way` (way.len() - 1 values) read the way the game's command
/// reads it: at the step's province, the level stored for the previous province (0: no link).
pub(super) fn way_links(
    way: &[i32],
    mut links_of: impl FnMut(i32) -> Result<Vec<(i32, u32)>>,
) -> Result<Vec<u32>> {
    let mut out = Vec::with_capacity(way.len().saturating_sub(1));
    for w in way.windows(2) {
        out.push(super::supplymem::link_level(&links_of(w[1])?, w[0]));
    }
    Ok(out)
}

/// The level a railway command builds to: the level asked, or else the level of the network at
/// the start (at least 1: a new line continues the line it joins). A level above the game's
/// maximum (NSupply.MAX_RAILWAY_LEVEL, read from the defines) is refused, and one above the
/// start's level is refused while the maximum is unknown (the tool caps at it; nothing here
/// guesses it). Err: the reason.
pub(super) fn target_level(
    asked: Option<u32>,
    start_level: u32,
    max: Option<u32>,
) -> std::result::Result<u32, String> {
    match (asked, max) {
        (Some(0), _) => Err("level must be 1 or more".to_string()),
        (Some(n), Some(m)) if n > m => Err(format!(
            "level {n} is above the game's maximum railway level {m} (NSupply.MAX_RAILWAY_LEVEL)"
        )),
        (Some(n), None) if n > start_level.max(1) => Err(format!(
            "level {n} is above the railway at the start ({start_level}) and the game's maximum \
             railway level (NSupply.MAX_RAILWAY_LEVEL) is not in the defines"
        )),
        (Some(n), _) => Ok(n),
        (None, Some(m)) => Ok(start_level.max(1).min(m.max(1))),
        (None, None) => Ok(start_level.max(1)),
    }
}

/// A queued railway line that already covers `path`: one with the same two ends (either way), or
/// one whose path holds every province of `path` in a row (either way). The construction view
/// raises such a line's level instead of adding a line; a second line would only queue the same
/// work twice.
pub(super) fn queued_on<'a>(
    lines: &'a [crate::construction::RailwayLine],
    path: &[i32],
) -> Option<&'a crate::construction::RailwayLine> {
    let (Some(a), Some(b)) = (path.first(), path.last()) else {
        return None;
    };
    let rev: Vec<i32> = path.iter().rev().copied().collect();
    lines.iter().find(|l| {
        let ends = (l.path.first(), l.path.last());
        ends == (Some(a), Some(b))
            || ends == (Some(b), Some(a))
            || (path.len() <= l.path.len()
                && l.path
                    .windows(path.len())
                    .any(|w| w == path || w == rev.as_slice()))
    })
}

/// A railway command ready to post: the path, the level it builds to, the railway level of each
/// link of the path now (the game's measure) and of each province (its `rail_way` building, for
/// the receipt only), and the game's maximum when the defines carry it.
#[derive(Debug, Clone)]
pub(super) struct CommandPlan {
    pub path: Vec<i32>,
    pub target: u32,
    /// link levels along `path` (path.len() - 1): the game queues a line only when one is below
    /// the target
    pub links: Vec<u32>,
    /// the `rail_way` building level of each province of `path` (not the game's measure)
    pub levels: Vec<u32>,
    pub max: Option<u32>,
    /// the way before it was cut to the work (its first and last province, its length)
    pub way: (i32, i32, usize),
}
impl CommandPlan {
    pub(super) fn json(&self) -> Value {
        json!({"path_provinces": self.path.len(),
            "path_from": self.path.first(), "path_to": self.path.last(),
            "path": self.path,
            "target_level": self.target,
            "link_levels": self.links,
            "lowest_link_level": self.links.iter().min(),
            "province_levels": self.levels,
            "max_level": self.max,
            "way_from": self.way.0, "way_to": self.way.1, "way_provinces": self.way.2})
    }
}

/// The level of the network a railway from `start` joins: its highest link (0 when it has none).
fn start_level(links: &[(i32, u32)]) -> u32 {
    links.iter().map(|(_, l)| *l).max().unwrap_or(0)
}

/// The railway command for a resolved route (no input, no post): the way from the start node to
/// the target over own-controlled land, preferring steps along existing railway links; the level
/// it builds to (`target_level`, from the start's highest link); the way cut to the links that
/// still need work, measured on the game's own link levels; and a queued line that already covers
/// it refused. Typed refusals: railway_complete, railway_queued, no_way, invalid_arguments.
pub(super) fn command_plan(
    process: &dyn Process,
    route: &Route,
    asked_level: Option<u32>,
) -> Result<CommandPlan> {
    let dir = &route.dir;
    let max = super::supply::define_in(dir, "MAX_RAILWAY_LEVEL")
        .filter(|v| v.is_finite() && *v >= 1.0)
        .map(|v| v as u32);
    let map = super::front_plan::static_map(dir)?;
    let (from, to) = (route.from_province, route.to_province);
    let (way, links, levels, joins) = live(process, dir, |l| {
        let cache: std::cell::RefCell<HashMap<i32, Vec<(i32, u32)>>> = Default::default();
        let links_of = |p: i32| -> Result<Vec<(i32, u32)>> {
            if let Some(v) = cache.borrow().get(&p) {
                return Ok(v.clone());
            }
            let v = super::supplymem::province_links(l.r, l.image, &l.sys, p)?;
            cache.borrow_mut().insert(p, v.clone());
            Ok(v)
        };
        let Some(way) = command_way(
            &map.prov_adj,
            from,
            to,
            |p| l.own(p),
            |p, q| Ok(super::supplymem::link_level(&links_of(q)?, p) > 0),
            LEG_SEARCH_LIMIT,
        )?
        else {
            return Ok((None, Vec::new(), Vec::new(), 0));
        };
        let links = way_links(&way, &links_of)?;
        let levels = way
            .iter()
            .map(|p| {
                Ok(super::supplymem::province_rail(l.r, l.image, &l.sys, *p)?
                    .map_or(0, |x| x.rail_level))
            })
            .collect::<Result<Vec<_>>>()?;
        let joins = start_level(&links_of(from)?);
        Ok((Some(way), links, levels, joins))
    })?;
    let Some(way) = way else {
        return Err(Error::new(
            "no_way",
            format!(
                "No way through own-controlled land joins province {from} and province {to} \
                 (land neighbours of the map files, impassable borders left out). Nothing was sent"
            ),
        ));
    };
    let target = target_level(asked_level, joins, max)
        .map_err(|why| Error::new("invalid_arguments", format!("{why}. Nothing was sent")))?;
    let Some((a, b)) = work_span(&links, target) else {
        return Err(Error::new(
            "railway_complete",
            format!(
                "Every railway link of the way from {from} to {to} ({} provinces) stands at level \
                 {target} or more already (link levels {:?}, as the game's railway network holds \
                 them). Nothing was sent",
                way.len(),
                links
            ),
        ));
    };
    let plan = CommandPlan {
        path: way[a..=b].to_vec(),
        target,
        links: links[a..b].to_vec(),
        levels: levels[a..=b].to_vec(),
        max,
        way: (from, to, way.len()),
    };
    let queued = read(process, crate::construction::railway_lines)?;
    if let Some(line) = queued_on(&queued, &plan.path) {
        return Err(Error::new(
            "railway_queued",
            format!(
                "A queued railway line already runs from province {} to province {} ({} provinces, \
                 level {} to {}) over this way (wanted level {target} from {} to {}): the \
                 construction view would raise that line, and a second line queues the same \
                 work twice. Nothing was sent",
                line.path.first().copied().unwrap_or(0),
                line.path.last().copied().unwrap_or(0),
                line.path.len(),
                line.from_level,
                line.to_level,
                plan.path[0],
                plan.path[plan.path.len() - 1],
            ),
        ));
    }
    Ok(plan)
}

/// The link levels along `path` now (the game's measure), for a receipt after a post.
pub(super) fn links_now(process: &dyn Process, dir: &Path, path: &[i32]) -> Result<Vec<u32>> {
    live(process, dir, |l| {
        way_links(path, |p| {
            super::supplymem::province_links(l.r, l.image, &l.sys, p)
        })
    })
}

/// The read-back of a posted railway command: the queued railway line that was not there before
/// and runs along the posted path, as "queued: level N (from M) from province A to B, k provinces".
pub(super) fn queued_line_note(
    before: &[crate::construction::RailwayLine],
    after: &[crate::construction::RailwayLine],
    path: &[i32],
) -> Option<(String, Value)> {
    let line = after
        .iter()
        .find(|l| l.path == path && !before.iter().any(|b| b.address == l.address))?;
    let note = format!(
        "queued: level {} (from {}) from province {} to {}, {} provinces",
        line.to_level,
        line.from_level,
        path[0],
        path[path.len() - 1],
        path.len()
    );
    let body = json!({"queued": note, "line": format!("0x{:x}", line.address),
        "from_level": line.from_level, "to_level": line.to_level,
        "from_province": path[0], "to_province": path[path.len() - 1],
        "provinces": path.len()});
    Some((note, body))
}

/// What the in-process railway post came to.
pub(super) enum InprocRailway {
    /// posted and read back: the receipt body
    Queued(Value),
    /// the game's own check refused the path; nothing was posted
    Refused(Error),
    /// posted, but no new line along the path within the settle time
    NotSeen(Value),
    /// the module did not post it (its policy, the main thread, the channel): the mouse decides
    Gui(String),
}

/// Post the planned railway through the module's `railway` family (one CBuildRailwayCommand,
/// the player's own country as its object) and read the own queue back for a new line along the
/// path (up to `inproc::IPC_SETTLE`; the game runs a command on its next frame, paused or not).
pub(super) fn post_in_process(
    process: &dyn Process,
    ch: &mut super::inproc::Channel,
    route: &Route,
    plan: &CommandPlan,
) -> Result<InprocRailway> {
    let before = read(process, crate::construction::railway_lines)?;
    let mut req =
        super::inproc_units::request("railway.build", &[0], &[], &[i64::from(plan.target)], None)?;
    req["provs"] = json!(plan
        .path
        .iter()
        .map(i32::to_string)
        .collect::<Vec<_>>()
        .join(","));
    let reply = match ch.post_raw(req) {
        Ok(r) => r,
        Err(e) => return Ok(InprocRailway::Gui(format!("{}: {}", e.code, e.message))),
    };
    let what = "this railway path now: one end a railway node of ours, every province one we may \
                build in, each step to a neighbour";
    let module = match super::inproc_units::routed(reply.clone(), what) {
        super::inproc::Routed::Done(body) => body,
        super::inproc::Routed::Refused(what) => {
            let mut e = super::inproc::refused_error(&what);
            e.message = format!(
                "{} (path {} -> {}, {} provinces, level {})",
                e.message,
                plan.path[0],
                plan.path[plan.path.len() - 1],
                plan.path.len(),
                plan.target
            );
            return Ok(InprocRailway::Refused(e));
        }
        super::inproc::Routed::Gui => {
            return Ok(InprocRailway::Gui(
                reply["reason"]
                    .as_str()
                    .or_else(|| reply["error"].as_str())
                    .unwrap_or("the module did not post it")
                    .to_string(),
            ))
        }
    };
    // A running game executes the command in a later frame than a paused one does (s163a was
    // paused and every post queued at once; w163b ran and read nothing within 1 s): the read-back
    // waits the settle time AND, while the clock runs, until the game has passed at least one hour
    // after the post, up to SETTLE_RUNNING.
    let posted_at = Instant::now();
    let hour0 = crate::game::clock_context(process)
        .ok()
        .map(|c| (c.paused, c.date_raw));
    loop {
        let after = read(process, crate::construction::railway_lines)?;
        if let Some((_, mut body)) = queued_line_note(&before, &after, &plan.path) {
            body["route"] = route.json();
            body["plan"] = plan.json();
            body["in_process"] = module;
            return Ok(InprocRailway::Queued(body));
        }
        let waited = posted_at.elapsed();
        let ticked = || match (hour0, crate::game::clock_context(process).ok()) {
            (Some((false, h)), Some(now)) => now.paused || now.date_raw > h,
            _ => true,
        };
        if waited >= SETTLE_RUNNING || (waited >= super::inproc::IPC_SETTLE && ticked()) {
            // the game's own measure after the post: the lowest link level on the posted path
            // against the target says whether its execution had anything to queue
            let now = links_now(process, &route.dir, &plan.path).ok();
            let verdict = match now.as_ref().and_then(|l| l.iter().min()) {
                Some(low) if *low >= plan.target => format!(
                    "every link of the posted path reads level {low} or more now, at or above the \
                     target {}: the game's execution had nothing to queue",
                    plan.target
                ),
                Some(low) => format!(
                    "the lowest link of the posted path reads {low}, below the target {}: the \
                     game should have queued a line; the post was not executed",
                    plan.target
                ),
                None => "link levels after the post unreadable".to_string(),
            };
            return Ok(InprocRailway::NotSeen(json!({"route": route.json(),
                "plan": plan.json(), "in_process": module,
                "link_levels_after": now, "verdict": verdict,
                "waited_ms": waited.as_millis() as u64,
                "clock_before": hour0.map(|(p, h)| json!({"paused": p, "hour": h})),
                "note": "posted; no new railway line along the path within the settle time"})));
        }
        crate::phase::sleep(Duration::from_millis(30));
    }
}

/// The longest read-back after a railway post while the game runs (it must pass one game hour).
const SETTLE_RUNNING: Duration = Duration::from_secs(5);

/// Queue work now: construction lines plus the levels queued on railway lines (the readback
/// and the receipt baseline of hoi4_railway_build).
pub(super) fn queue_work_now(process: &dyn Process) -> Result<i64> {
    queue_lines(process)
}

/// Click the railway in: Shift+Click on the start node, a click on the target, then wait up to
/// 5 s for the own queue to hold more work than `before`. Ok with the readback; Err
/// `railway_not_queued` when nothing more was queued (the game refused the path).
pub(super) fn dispatch(
    process: &dyn Process,
    keys: &dyn GameInput,
    route: &Route,
    before: i64,
    clicked: &std::cell::Cell<bool>,
) -> Result<Value> {
    let dir = &route.dir;
    let (from_p, from_s, to_p) = (route.from_province, route.from_state, route.to_province);
    clear_notices(process, keys)?;
    super::construction::select_building(process, keys, "rail_way")?;
    let result = (|| -> Result<Value> {
        // Both ends on screen at once: no Find when they already are, otherwise Find the start
        // and zoom out in one burst until the end shows too (the arrow-key crawl took 10-14 s
        // per railway in the Ethiopia runs). Zooming keeps a railway in progress.
        let ends = aim_both(process, keys, dir, from_s, from_p, to_p)?;
        let (x, y) = match ends {
            Some((a, _)) => a,
            // The construction panel covers the left of the screen: both ends are clicked in
            // the open map to its right (a Shift+Click on Asmara landed on the panel, 6 Nov 2026).
            None => pan_to(process, keys, dir, from_p)?,
        };
        // The game runs while the camera moves: an event that opened meanwhile would take the
        // click (live 10 Nov 2026: a news window over Mogadishu during the aim).
        no_event_open(process)?;
        clicked.set(true);
        keys.shift_click(GAME, x, y)?;
        crate::phase::sleep(Duration::from_millis(120));
        // The Find view would end the railway in progress (live 6 Nov 2026: 'Railway must start
        // on a supply node'), so a target still off screen is reached with the arrow keys.
        let (x, y) = match ends {
            Some((_, b)) => b,
            None => pan_to(process, keys, dir, to_p)?,
        };
        keys.click(GAME, x, y)?;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let now = queue_lines(process)?;
            if now > before {
                let mut out = route.json();
                out["queue_work_before"] = json!(before);
                out["queue_work_after"] = json!(now);
                out["note"] = json!("queue work = construction lines + railway levels queued");
                return Ok(out);
            }
            if Instant::now() >= deadline {
                let levels = rail_levels(process, dir, from_p, to_p).map_or_else(
                    |_| String::new(),
                    |(a, b)| format!(" Railway level now: {a} at the start, {b} at the target."),
                );
                return Err(Error::new(
                    "railway_not_queued",
                    format!(
                        "Shift+Click on own railway node {from_p} and a click on own province \
                         {to_p} queued no railway within 5 s (no new line, no new railway \
                         level).{levels} Both ends were checked live before the clicks, so the \
                         game refused the path: the railway on it may already stand or be \
                         queued at its highest level (5), or no path joins them through \
                         own-controlled land; nothing was retried"
                    ),
                ));
            }
            crate::phase::sleep(Duration::from_millis(60));
        }
    })();
    super::construction::leave(process, keys);
    result
}

/// `events_open` (nothing clicked on the map yet) while an event window is open.
fn no_event_open(process: &dyn Process) -> Result<()> {
    let open = read(process, super::events::open_ids)?;
    if open.is_empty() {
        return Ok(());
    }
    Err(Error::events_open(
        &open,
        format!(
            "An event opened while the camera moved ({}); no railway click was sent",
            open.join(", ")
        ),
    ))
}
/// Railway level of two provinces now.
fn rail_levels(process: &dyn Process, dir: &Path, a: i32, b: i32) -> Result<(u32, u32)> {
    live(process, dir, |l| {
        let level = |p: i32| -> Result<u32> {
            Ok(super::supplymem::province_rail(l.r, l.image, &l.sys, p)?
                .map_or(0, |x| x.rail_level))
        };
        Ok((level(a)?, level(b)?))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn railway_levels_sum_only_railway_lines() {
        let page = json!({"lines":[{"line_kind":"building","amount_raw_signed":1},
            {"line_kind":"railway","amount_raw_signed":4},{"line_kind":"railway","amount_raw_signed":2}]});
        assert_eq!(railway_levels(&page), 6);
        assert_eq!(railway_levels(&json!({})), 0);
    }
    #[test]
    fn railways_parse_by_pair_and_a_way_prefers_them_and_a_leg_stops_at_foreign_land() {
        let rails = parse_railways("2 3 1 2 3 \n1 2 3 2\n5 2 7 8 junk\n");
        assert_eq!(rails.get(&(1, 2)), Some(&2));
        assert_eq!(
            rails.get(&(2, 3)),
            Some(&2),
            "the higher level of two lines"
        );
        assert_eq!(rails.get(&(7, 8)), Some(&5));
        // 1 - 2 - 3 - 4 along a railway 1-2-3, and 1 - 9 - 4 with no railway: the railway way
        // costs 4+4+10 = 18 against 20
        let n: HashMap<i32, Vec<i32>> = HashMap::from([
            (1, vec![2, 9]),
            (2, vec![1, 3]),
            (3, vec![2, 4]),
            (4, vec![3, 9]),
            (9, vec![1, 4]),
        ]);
        assert_eq!(rail_way(&n, &rails, 1, 4, 100), Some(vec![1, 2, 3, 4]));
        assert_eq!(
            rail_way(&n, &HashMap::new(), 1, 4, 100),
            Some(vec![1, 9, 4])
        );
        assert_eq!(rail_way(&n, &rails, 1, 77, 100), None);
        let way = [1, 2, 3, 4];
        assert_eq!(leg_end(&way, |p| Ok(p != 3)).unwrap(), 1);
        assert_eq!(leg_end(&way, |p| Ok(p != 2)).unwrap(), 0);
        assert_eq!(leg_end(&way, |_| Ok(true)).unwrap(), 3);
    }

    fn line(address: u64, path: &[i32], from: i32, to: i32) -> crate::construction::RailwayLine {
        crate::construction::RailwayLine {
            address,
            path: path.to_vec(),
            from_level: from,
            to_level: to,
        }
    }

    #[test]
    fn a_command_way_runs_through_own_land_only_and_reuses_railways() {
        // 1 - 2 - 3 - 4 with a railway on 2 and 3, and 1 - 9 - 4 without one
        let n: HashMap<i32, Vec<i32>> = HashMap::from([
            (1, vec![2, 9]),
            (2, vec![1, 3]),
            (3, vec![2, 4]),
            (4, vec![3, 9]),
            (9, vec![1, 4]),
        ]);
        // railway links 1-2, 2-3 and 3-4 (either way)
        let laid = |p: i32, q: i32| Ok((p - q).abs() == 1 && p.max(q) <= 4);
        assert_eq!(
            command_way(&n, 1, 4, |_| Ok(true), laid, 100).unwrap(),
            Some(vec![1, 2, 3, 4])
        );
        // 3 is not ours: the way goes round by 9, every province of it one we may build in
        assert_eq!(
            command_way(&n, 1, 4, |p| Ok(p != 3), laid, 100).unwrap(),
            Some(vec![1, 9, 4])
        );
        // no own way at all
        assert_eq!(
            command_way(&n, 1, 4, |p| Ok(p != 3 && p != 9), laid, 100).unwrap(),
            None
        );
        // each province is asked once, however often the search meets it
        let mut asked: Vec<i32> = Vec::new();
        command_way(
            &n,
            1,
            4,
            |p| {
                asked.push(p);
                Ok(true)
            },
            |_, _| Ok(false),
            100,
        )
        .unwrap();
        let mut unique = asked.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(asked.len(), unique.len());
        // two provinces that both lie on railways but share no link: the step between them is
        // no railway step (w163b: provinces read a level while the link between them had none)
        let side: HashMap<i32, Vec<i32>> = HashMap::from([
            (1, vec![2, 5]),
            (2, vec![1, 4]),
            (5, vec![1, 4]),
            (4, vec![2, 5]),
        ]);
        // links 1-2 and 5-4 exist (north-south lines), 2-4 does not, 1-5 does not
        let links = |p: i32, q: i32| Ok(matches!((p.min(q), p.max(q)), (1, 2) | (4, 5)));
        let way = command_way(&side, 1, 4, |_| Ok(true), links, 100)
            .unwrap()
            .unwrap();
        assert_eq!(way.len(), 3);
    }

    #[test]
    fn link_levels_are_read_at_each_step_for_the_previous_province() {
        // the game's own lookup: at province b, the level stored for a
        let store: HashMap<i32, Vec<(i32, u32)>> =
            HashMap::from([(2, vec![(1, 3), (3, 1)]), (3, vec![(2, 1)]), (4, vec![])]);
        let got = way_links(&[1, 2, 3, 4], |p| {
            Ok(store.get(&p).cloned().unwrap_or_default())
        })
        .unwrap();
        assert_eq!(got, vec![3, 1, 0]);
        assert!(way_links(&[7], |_| Ok(Vec::new())).unwrap().is_empty());
    }

    #[test]
    fn the_work_span_cuts_the_links_that_stand_at_the_target() {
        // provinces 0..4, links 0-1 and 1-2 at level 2, then new land: start on province 2
        assert_eq!(work_span(&[2, 2, 0, 0], 2), Some((2, 4)));
        // a railway at the far end too: end where it begins
        assert_eq!(work_span(&[0, 0, 3, 3], 2), Some((0, 2)));
        // a start without a railway (a port or the capital) stays the start
        assert_eq!(work_span(&[0, 1], 1), Some((0, 1)));
        // every link stands at the target: nothing for the game's execution to queue
        assert_eq!(work_span(&[3, 3], 3), None);
        assert_eq!(work_span(&[3, 3], 2), None);
        // one link below the target in the middle: its two provinces are the ends
        assert_eq!(work_span(&[2, 1, 2, 2], 2), Some((1, 2)));
        assert_eq!(work_span(&[], 1), None);
    }

    #[test]
    fn the_work_is_measured_on_links_not_on_province_levels() {
        // w163b 587 -> 495 shape: every province reads a railway building of level 1 or more
        // while one link on the way has none; and the reverse: a province reading 0 between two
        // links at the target. The game's command measures links (the lowest against the target).
        let way_with_gap = [1u32, 0, 1, 1];
        assert_eq!(work_span(&way_with_gap, 1), Some((1, 2)));
        let complete_links = [2u32, 2, 2];
        assert_eq!(work_span(&complete_links, 2), None);
        // the start's level is the highest link it has
        assert_eq!(start_level(&[(4, 1), (9, 3)]), 3);
        assert_eq!(start_level(&[]), 0);
    }

    #[test]
    fn the_target_level_follows_the_start_and_never_passes_the_game_maximum() {
        assert_eq!(target_level(None, 0, Some(5)), Ok(1));
        assert_eq!(target_level(None, 3, Some(5)), Ok(3));
        assert_eq!(target_level(None, 3, None), Ok(3));
        assert_eq!(target_level(Some(4), 1, Some(5)), Ok(4));
        assert!(target_level(Some(6), 1, Some(5))
            .unwrap_err()
            .contains("maximum railway level 5"));
        assert!(target_level(Some(0), 1, Some(5)).is_err());
        // the maximum unknown: a level above the start's is refused, never guessed
        assert_eq!(target_level(Some(2), 2, None), Ok(2));
        assert!(target_level(Some(3), 2, None)
            .unwrap_err()
            .contains("not in the defines"));
    }

    #[test]
    fn a_queued_line_over_the_way_is_found_by_its_ends_or_its_run() {
        let lines = [line(0xa, &[5, 6, 7, 8], 0, 1), line(0xb, &[20, 21], 1, 2)];
        assert_eq!(queued_on(&lines, &[5, 9, 8]).map(|l| l.address), Some(0xa));
        assert_eq!(queued_on(&lines, &[8, 9, 5]).map(|l| l.address), Some(0xa));
        assert_eq!(queued_on(&lines, &[6, 7]).map(|l| l.address), Some(0xa));
        assert_eq!(queued_on(&lines, &[7, 6]).map(|l| l.address), Some(0xa));
        assert_eq!(queued_on(&lines, &[21, 20]).map(|l| l.address), Some(0xb));
        assert!(queued_on(&lines, &[6, 8]).is_none());
        assert!(queued_on(&lines, &[1, 2, 3, 4, 5, 6]).is_none());
        assert!(queued_on(&lines, &[]).is_none());
    }

    #[test]
    fn the_read_back_names_the_new_line_along_the_path() {
        let before = [line(0xa, &[1, 2, 3], 0, 1)];
        let after = [line(0xa, &[1, 2, 3], 0, 1), line(0xc, &[3, 4, 5], 0, 2)];
        let (note, body) = queued_line_note(&before, &after, &[3, 4, 5]).unwrap();
        assert_eq!(
            note,
            "queued: level 2 (from 0) from province 3 to 5, 3 provinces"
        );
        assert_eq!(body["line"], "0xc");
        assert_eq!(body["queued"], note);
        // an old line along the same path is no read-back of this post
        assert!(queued_line_note(&before, &before, &[1, 2, 3]).is_none());
        assert!(queued_line_note(&before, &after, &[3, 4]).is_none());
    }

    /// The ways of an operation's supply axis on the real map files (not in CI: they need an
    /// install): `HOI4_GAME_DIR=<install> cargo test --lib real_map_railway_ways -- --ignored`.
    #[test]
    #[ignore]
    fn real_map_railway_ways_follow_existing_railways() {
        let dir = std::path::PathBuf::from(std::env::var("HOI4_GAME_DIR").expect("HOI4_GAME_DIR"));
        let n = super::super::wars::province_neighbours(&dir).unwrap();
        let rails = railways(&dir);
        assert!(rails.len() > 1000, "{} railway pairs", rails.len());
        // Warsaw -> Minsk, Lwow -> Kiev, Minsk -> Smolensk: start node to target of each state
        for (a, b) in [(10, 206), (91, 202), (206, 242)] {
            let from = node_of_state(&dir, a).unwrap();
            let to = target_of_state(&dir, b).unwrap();
            let way = rail_way(&n, &rails, from, to, LEG_SEARCH_LIMIT).unwrap();
            assert_eq!(state_of(&dir, *way.first().unwrap()).unwrap(), a);
            assert_eq!(state_of(&dir, *way.last().unwrap()).unwrap(), b);
            let on_rail = way
                .windows(2)
                .filter(|w| rails.contains_key(&(w[0].min(w[1]), w[0].max(w[1]))))
                .count();
            let plain = land_path(&n, from, to, LEG_SEARCH_LIMIT).unwrap();
            println!(
                "{a} -> {b}: {} provinces ({on_rail} steps on a railway), plain way {}",
                way.len(),
                plain.len()
            );
            assert!(way.len() < 60, "{way:?}");
            assert!(on_rail * 2 >= way.len() - 1, "mostly on railways: {way:?}");
            for w in way.windows(2) {
                assert!(n[&w[0]].contains(&w[1]), "a land step {w:?}");
            }
        }
    }

    #[test]
    fn nearest_node_walks_own_land_only_and_never_picks_the_start() {
        // 1 - 2 - 3 (node) and 1 - 4 (enemy) - 5 (node, nearer by straight line)
        let n: HashMap<i32, Vec<i32>> = HashMap::from([
            (1, vec![2, 4]),
            (2, vec![1, 3]),
            (3, vec![2]),
            (4, vec![1, 5]),
            (5, vec![4]),
        ]);
        let own = |p: i32| Ok(p != 4);
        let node = |p: i32| Ok(p == 3 || p == 5 || p == 1);
        assert_eq!(nearest_node(&n, 1, own, node, 100).unwrap(), Some((3, 2)));
        // nothing reachable over own land
        let enemy = |p: i32| Ok(p == 1);
        assert_eq!(nearest_node(&n, 1, enemy, node, 100).unwrap(), None);
        // 5 is no own-land neighbour of 3 (4 is held by the enemy): the start does not join the
        // target over own land, and the way over any land names 4
        assert_eq!(nearest_node(&n, 3, own, |q| Ok(q == 5), 100).unwrap(), None);
        let way = land_path(&n, 3, 5, 100).unwrap();
        assert_eq!(way, vec![3, 2, 1, 4, 5]);
        let foreign: Vec<i32> = way.into_iter().filter(|q| !own(*q).unwrap()).collect();
        assert_eq!(foreign, vec![4]);
        assert_eq!(land_path(&n, 3, 9, 100), None);
    }
    #[test]
    fn supply_nodes_file_lines_give_provinces() {
        assert_eq!(
            parse_supply_nodes("1 67 \n1 101 \n\n2 13250\n"),
            vec![67, 101, 13250]
        );
    }
    #[test]
    fn naval_bases_come_from_province_blocks_only() {
        let text = "buildings = {\n infrastructure = 2\n air_base = 3\n 12766 = {\n naval_base = 3\n }\n}\n";
        assert_eq!(parse_naval_base_provinces(text), vec![12766]);
    }
    #[test]
    fn victory_points_are_sorted_largest_first() {
        let text = "victory_points = { #Massaua\n 12766 1\n }\n victory_points = { 13250 3 }\n";
        assert_eq!(parse_victory_points(text), vec![(13250, 3.0), (12766, 1.0)]);
    }
}
