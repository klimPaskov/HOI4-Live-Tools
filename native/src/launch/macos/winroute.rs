//! Windows outside the game's two window lists (seat G, 10 Dec): a mod's scripted window that the
//! game keeps in its own manager, and the menus a right click opens on the map. The learning
//! route reads the interface manager's views and the pop-up list (learn_tools::holders); what
//! the game keeps elsewhere is found once by a bounded, read-only search from the in-game idler,
//! its GUI and the interface manager (`probe`), and a route found for a window by its name is
//! kept per game version (`window_routes.json` in the learned store) and read from then on
//! (`roots`), so the next session sees that window without a rebuild.
//!
//! A route is a start (idler, gui, manager) and steps: `field` (the pointer at an offset),
//! `array` (each element of the game's array at an offset: pointer, capacity, count) and
//! `vector` (each element of a begin/end/capacity vector at an offset). Element steps stand for
//! every element, so a route found for one window of a manager's list reads all its windows.
use super::kit;
use crate::{
    error::{Error, Result},
    game, gui_tree,
    memory::Reader,
    xlayout::{self, fld},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Step {
    Field(u64),
    Array(u64),
    Vector(u64),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(super) struct Route {
    /// "idler", "gui" or "manager".
    pub from: String,
    pub steps: Vec<Step>,
    /// The window name the route was found for.
    pub window: String,
}

const MAX_ELEMENTS: usize = 256;
const NODE_BYTES: usize = 0x800;
const START_BYTES: usize = 0x1800;
const MAX_LEVELS: usize = 4;
const NODE_BUDGET: usize = 5000;

fn plausible(p: u64) -> bool {
    (0x10000..=0x7fff_ffff_0000).contains(&p) && p % 8 == 0
}

const IDLER: xlayout::Class = xlayout::Class::new("CInGameIdler", 0x35089d8);
const GUI_FROM_IDLER: u64 = 0x4c0;

/// The starts a route may begin at, as (name, address).
pub(super) fn starts(r: &Reader<'_>, image: u64) -> Result<Vec<(&'static str, u64)>> {
    let idler = r.u64(image + game::layout(r).idler_global)?;
    let mut out = vec![("idler", idler)];
    if let Ok(gui) = r.u64(idler + fld(r.string_abi(), &IDLER, GUI_FROM_IDLER)?) {
        if plausible(gui) {
            out.push(("gui", gui));
        }
    }
    if let Ok(m) = kit::manager(r, image) {
        if plausible(m) {
            out.push(("manager", m));
        }
    }
    Ok(out)
}

/// The element pointers of the array or vector at `at`, or None when there is none there.
fn elements(r: &Reader<'_>, at: u64, step: Step) -> Option<Vec<u64>> {
    let (data, count) = match step {
        Step::Array(_) => {
            let (_, data, count) = r.array_header(at).ok()?;
            (data, count)
        }
        Step::Vector(_) => {
            let w = r.read(at, 24).ok()?;
            let q = |i: usize| u64::from_le_bytes(w[i * 8..i * 8 + 8].try_into().unwrap());
            let (begin, end, cap) = (q(0), q(1), q(2));
            if !plausible(begin) || end < begin || cap < end || (end - begin) % 8 != 0 {
                return None;
            }
            (begin, ((end - begin) / 8) as usize)
        }
        Step::Field(_) => return None,
    };
    if count == 0 || count > MAX_ELEMENTS {
        return None;
    }
    let bytes = r.read(data, count * 8).ok()?;
    Some(
        bytes
            .chunks_exact(8)
            .map(|c| u64::from_le_bytes(c.try_into().unwrap()))
            .filter(|p| plausible(*p))
            .collect(),
    )
}

/// The window roots a route leads to now (every element of its element steps).
pub(super) fn follow(r: &Reader<'_>, image: u64, start: u64, steps: &[Step]) -> Vec<u64> {
    let mut at = vec![start];
    for step in steps {
        let mut next = Vec::new();
        for p in at {
            match *step {
                Step::Field(off) => {
                    if let Ok(q) = r.u64(p + off) {
                        if plausible(q) {
                            next.push(q);
                        }
                    }
                }
                Step::Array(off) | Step::Vector(off) => {
                    next.extend(elements(r, p + off, *step).unwrap_or_default());
                }
            }
            if next.len() > MAX_ELEMENTS {
                break;
            }
        }
        at = next;
    }
    let mut seen = HashSet::new();
    at.into_iter()
        .filter_map(|p| gui_tree::container(r, p, image).ok().flatten())
        .filter(|c| seen.insert(*c))
        .collect()
}

/// One window the probe found outside the known windows.
#[derive(Clone, Debug)]
pub(super) struct Found {
    pub root: u64,
    pub name: String,
    pub visible: bool,
    pub children: Vec<String>,
    pub route: Route,
}

/// A bounded breadth-first read from the starts: every pointer of each object read (the first
/// 2 KiB; 6 KiB of a start), every element of an array or vector there, up to four levels and
/// 5000 objects. A widget container that is not one of `known` is reported with the route that
/// led to it; only visible ones, or ones named in `wanted`. Read-only.
pub(super) fn probe(
    r: &Reader<'_>,
    image: u64,
    known: &HashSet<u64>,
    wanted: &HashSet<String>,
) -> Result<Vec<Found>> {
    let mut queue: VecDeque<(u64, &'static str, Vec<Step>)> = VecDeque::new();
    for (name, at) in starts(r, image)? {
        queue.push_back((at, name, Vec::new()));
    }
    let mut visited: HashSet<u64> = queue.iter().map(|q| q.0).collect();
    let mut found: HashMap<u64, Found> = HashMap::new();
    let mut budget = NODE_BUDGET;
    while let Some((node, from, steps)) = queue.pop_front() {
        if budget == 0 {
            break;
        }
        budget -= 1;
        let size = if steps.is_empty() {
            START_BYTES
        } else {
            NODE_BYTES
        };
        let Ok(bytes) = r.read(node, size) else {
            continue;
        };
        let mut seen_here = |p: u64, route: Vec<Step>, queue: &mut VecDeque<_>| {
            if let Ok(Some(root)) = gui_tree::container(r, p, image) {
                if known.contains(&root) || found.contains_key(&root) {
                    return;
                }
                let name = super::panelkit::container_name(r, image, root)
                    .ok()
                    .flatten()
                    .unwrap_or_default();
                let visible = gui_tree::visible(r, root).unwrap_or(false);
                if visible || wanted.contains(&name) {
                    let children = gui_tree::children(r, root)
                        .unwrap_or_default()
                        .into_iter()
                        .take(8)
                        .filter_map(|c| gui_tree::name(r, c, image).ok().flatten())
                        .collect();
                    found.insert(
                        root,
                        Found {
                            root,
                            name: name.clone(),
                            visible,
                            children,
                            route: Route {
                                from: from.into(),
                                steps: route,
                                window: name,
                            },
                        },
                    );
                }
                return;
            }
            if route.len() < MAX_LEVELS && visited.insert(p) {
                queue.push_back((p, from, route));
            }
        };
        for (k, c) in bytes.chunks_exact(8).enumerate() {
            let off = (k * 8) as u64;
            let p = u64::from_le_bytes(c.try_into().unwrap());
            if !plausible(p) {
                continue;
            }
            let mut route = steps.clone();
            route.push(Step::Field(off));
            seen_here(p, route, &mut queue);
            for step in [Step::Array(off), Step::Vector(off)] {
                if let Some(items) = elements(r, node + off, step) {
                    for e in items {
                        let mut route = steps.clone();
                        route.push(step);
                        seen_here(e, route, &mut queue);
                    }
                }
            }
        }
    }
    let mut out: Vec<Found> = found.into_values().collect();
    out.sort_by(|a, b| {
        (
            !wanted.contains(&a.name),
            !a.visible,
            a.route.steps.len(),
            a.name.clone(),
        )
            .cmp(&(
                !wanted.contains(&b.name),
                !b.visible,
                b.route.steps.len(),
                b.name.clone(),
            ))
    });
    Ok(out)
}

// ---- kept routes --------------------------------------------------------------------------------

static ROUTES: Mutex<Option<(std::path::PathBuf, Vec<Route>)>> = Mutex::new(None);

fn file(store: &Path) -> std::path::PathBuf {
    store.join("window_routes.json")
}

fn version() -> String {
    crate::builds::current()
        .map(|b| b.game_version.to_string())
        .unwrap_or_default()
}

/// The routes kept for this game version, read once per store folder.
pub(super) fn kept(store: &Path) -> Vec<Route> {
    if let Ok(mut g) = ROUTES.lock() {
        if let Some((dir, routes)) = g.as_ref() {
            if dir == store {
                return routes.clone();
            }
        }
        let all: HashMap<String, Vec<Route>> = std::fs::read_to_string(file(store))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let routes = all.get(&version()).cloned().unwrap_or_default();
        *g = Some((store.to_path_buf(), routes.clone()));
        return routes;
    }
    Vec::new()
}

/// The routes known to this process (the store folder last read), for the window scan.
pub(super) fn current() -> Vec<Route> {
    ROUTES
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|(_, r)| r.clone()))
        .unwrap_or_default()
}

/// Keep routes for this game version (a window found by its name).
pub(super) fn keep(store: &Path, new: &[Route]) -> Result<Vec<Route>> {
    let mut all: HashMap<String, Vec<Route>> = std::fs::read_to_string(file(store))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let list = all.entry(version()).or_default();
    for r in new {
        if !list.contains(r) {
            list.push(r.clone());
        }
    }
    let routes = list.clone();
    std::fs::create_dir_all(store)
        .and_then(|_| {
            std::fs::write(
                file(store),
                serde_json::to_string_pretty(&all).unwrap_or_default(),
            )
        })
        .map_err(|e| Error::new("store_unwritable", e.to_string()))?;
    if let Ok(mut g) = ROUTES.lock() {
        *g = Some((store.to_path_buf(), routes.clone()));
    }
    Ok(routes)
}

/// Window roots of the kept routes, read now.
pub(super) fn roots(r: &Reader<'_>, image: u64, routes: &[Route]) -> Vec<u64> {
    let Ok(starts) = starts(r, image) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for route in routes {
        if let Some((_, at)) = starts.iter().find(|(n, _)| *n == route.from) {
            out.extend(follow(r, image, *at, &route.steps));
        }
    }
    out
}

/// The probe's answer.
pub(super) fn report(found: &[Found], max: usize) -> Value {
    json!({
        "found": found.iter().take(max).map(|f| json!({
            "window": f.name,
            "visible": f.visible,
            "children": f.children,
            "route": f.route,
            "root": format!("{:#x}", f.root),
        })).collect::<Vec<_>>(),
        "count": found.len(),
    })
}
