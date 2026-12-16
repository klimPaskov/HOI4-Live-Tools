//! live F36 (10 Dec): which own divisions can reach a state by land.
//!
//! One breadth-first search per target state, outward from the state's provinces (distance 0) through land
//! provinces the player or a country giving passage controls (`diplomacy_state::passage_tags`). A division whose
//! province the search reaches can walk to the state on friendly ground; its distance is the number of province
//! steps to the state, the last step being the one into the state (an enemy province there is the attack).
//! Adjacency: `wars::province_neighbours` (provinces.bmp land contact) plus the straits of adjacencies.csv
//! (`wars::strait_edges`) minus its `impassable` rows. Controllers: the province controller read of
//! `states::province_controllers` (one i32 per province, read lazily and cached for the whole call). A province
//! whose controller was unread is never crossed. When an army has no division that reaches the state this way,
//! the shortest land path ignoring controllers is given with the ground it crosses per controller.

use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

/// The facts of one target state the search needs.
pub(super) struct Target<'a> {
    pub state: i32,
    pub provinces: &'a [i32],
}

/// One own army: its name and each division's (id, province; None when unread).
pub(super) type Army = (String, Vec<(String, Option<i32>)>);

pub(super) struct World<'a> {
    pub neighbours: &'a HashMap<i32, Vec<i32>>,
    pub own: &'a str,
    pub passage: &'a BTreeSet<String>,
    /// provinces holding a naval base (own memory read plus the state files)
    pub ports: &'a BTreeSet<i32>,
    /// province -> state
    pub state_of: &'a HashMap<i32, i32>,
}

/// Steps to the target state and the next province toward it, outward from the state's provinces (0, always
/// entered) through provinces `passable` admits.
pub(super) type Steps = HashMap<i32, (u32, i32)>;
pub(super) fn distances(
    target: &BTreeSet<i32>,
    nb: &HashMap<i32, Vec<i32>>,
    passable: &mut dyn FnMut(i32) -> bool,
) -> Steps {
    let mut dist: Steps = target.iter().map(|p| (*p, (0, *p))).collect();
    let mut queue: VecDeque<i32> = target.iter().copied().collect();
    while let Some(p) = queue.pop_front() {
        let d = dist[&p].0;
        for &q in nb.get(&p).into_iter().flatten() {
            if dist.contains_key(&q) || !passable(q) {
                continue;
            }
            dist.insert(q, (d + 1, p));
            queue.push_back(q);
        }
    }
    dist
}

/// The province path from `start` to the state along `steps`, the states it passes (in order, once each) and the
/// ground it crosses that is neither ours nor a passage country's, per controller ("unread" when unread).
fn path_of(
    start: i32,
    steps: &Steps,
    target: &BTreeSet<i32>,
    w: &World<'_>,
    controller: &mut dyn FnMut(i32) -> Option<String>,
) -> Value {
    let mut provinces = vec![start];
    let mut p = start;
    while !target.contains(&p) {
        p = steps[&p].1;
        provinces.push(p);
    }
    let mut states: Vec<i32> = Vec::new();
    for q in &provinces {
        if let Some(s) = w.state_of.get(q) {
            if states.last() != Some(s) {
                states.push(*s);
            }
        }
    }
    let mut crosses: BTreeMap<String, Vec<i32>> = BTreeMap::new();
    for &q in &provinces[1..provinces.len().saturating_sub(1).max(1)] {
        let c = controller(q);
        if !c
            .as_deref()
            .is_some_and(|c| c == w.own || w.passage.contains(c))
        {
            crosses
                .entry(c.unwrap_or_else(|| "unread".into()))
                .or_default()
                .push(q);
        }
    }
    json!({
        "distance": provinces.len() - 1,
        "states": states,
        "provinces": provinces,
        "crosses": crosses.into_iter()
            .map(|(c, ps)| json!({"controller": c, "provinces": ps}))
            .collect::<Vec<_>>(),
    })
}

/// The reach answer of one target state (pure: `controller` is the cached memory read). Per army: `division_ids`
/// that walk there over own and passage ground (nearest first), `distance` of the nearest (provinces, the last step
/// being the one into the state), `path` {states, provinces, crosses} from that division; with no such division
/// `land_route` false, `division_ids` empty, `distance` null and `path` the shortest land path from the army's
/// nearest division with the ground it crosses.
pub(super) fn reach_one(
    t: &Target<'_>,
    armies: &[Army],
    w: &World<'_>,
    controller: &mut dyn FnMut(i32) -> Option<String>,
) -> Value {
    let target: BTreeSet<i32> = t.provinces.iter().copied().collect();
    let mut passable = |p: i32| controller(p).is_some_and(|c| c == w.own || w.passage.contains(&c));
    let friendly = distances(&target, w.neighbours, &mut passable);
    // own provinces bordering the state, and ports we control inside it or bordering it
    let mut border: BTreeSet<i32> = BTreeSet::new();
    let mut near: BTreeSet<i32> = target.clone();
    for p in &target {
        for &q in w.neighbours.get(p).into_iter().flatten() {
            if !target.contains(&q) {
                near.insert(q);
                if controller(q).as_deref() == Some(w.own) {
                    border.insert(q);
                }
            }
        }
    }
    let ports: Vec<Value> = near
        .iter()
        .filter(|p| w.ports.contains(p) && controller(**p).as_deref() == Some(w.own))
        .map(|p| json!({"province": p, "state_id": w.state_of.get(p)}))
        .collect();
    let mut any: Option<Steps> = None;
    let rows: Vec<Value> = armies
        .iter()
        .map(|(name, divisions)| {
            let mut reach: Vec<(u32, &str, i32)> = divisions
                .iter()
                .filter_map(|(id, p)| {
                    let p = (*p)?;
                    Some((friendly.get(&p)?.0, id.as_str(), p))
                })
                .collect();
            reach.sort();
            let unplaced = divisions.iter().filter(|(_, p)| p.is_none()).count();
            let mut row = json!({
                "army": name,
                "divisions": divisions.len(),
                "division_ids": reach.iter().map(|r| r.1).collect::<Vec<_>>(),
                "reachable_count": reach.len(),
                "distance": reach.first().map(|r| r.0),
                "nearest_division": reach.first().map(|r| r.1),
                "land_route": !reach.is_empty(),
                "unplaced": unplaced,
                "path": Value::Null,
            });
            if let Some(&(_, _, start)) = reach.first() {
                row["path"] = path_of(start, &friendly, &target, w, controller);
            } else if divisions.len() > unplaced {
                let all =
                    any.get_or_insert_with(|| distances(&target, w.neighbours, &mut |_| true));
                let nearest = divisions
                    .iter()
                    .filter_map(|(id, p)| {
                        let p = (*p)?;
                        Some((all.get(&p)?.0, id.as_str(), p))
                    })
                    .min();
                if let Some((_, id, start)) = nearest {
                    row["nearest_division"] = json!(id);
                    row["path"] = path_of(start, all, &target, w, controller);
                } else {
                    row["path_missing"] =
                        json!("no land path from any division (another landmass: by sea)");
                }
            }
            row
        })
        .collect();
    json!({
        "state_id": t.state,
        "provinces": t.provinces.len(),
        "own_border_provinces": border,
        "ports": ports,
        "armies": rows,
    })
}

/// live F36 (pure): the own states the army can walk to over own and passage ground (from its division provinces
/// `start`) that border ground `enemy` controls, nearest the target first (`far`: map distance of a province to the
/// target), at most `limit`: where a front the army can man stands.
pub(super) fn reachable_border_states(
    start: &[i32],
    w: &World<'_>,
    enemy: &str,
    state_of: &HashMap<i32, i32>,
    far: &dyn Fn(i32) -> f64,
    limit: usize,
    controller: &mut dyn FnMut(i32) -> Option<String>,
) -> Vec<(i32, f64)> {
    let mut seen: BTreeSet<i32> = start.iter().copied().collect();
    let mut queue: VecDeque<i32> = start.iter().copied().collect();
    let mut best: BTreeMap<i32, f64> = BTreeMap::new();
    while let Some(p) = queue.pop_front() {
        let own_here = controller(p).as_deref() == Some(w.own);
        for &q in w.neighbours.get(&p).into_iter().flatten() {
            let c = controller(q);
            if own_here && c.as_deref() == Some(enemy) {
                if let Some(s) = state_of.get(&p) {
                    let d = far(p);
                    let e = best.entry(*s).or_insert(d);
                    *e = e.min(d);
                }
            }
            if seen.contains(&q) || !c.is_some_and(|c| c == w.own || w.passage.contains(&c)) {
                continue;
            }
            seen.insert(q);
            queue.push_back(q);
        }
    }
    let mut out: Vec<(i32, f64)> = best.into_iter().collect();
    out.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
    out.truncate(limit);
    out
}

/// Coordinator 9, 05:58 (1939 save: every per-army front the executor asked for was refused army_cannot_reach)
/// (pure): the hostile states bordering the own states the army's divisions stand in, as (hostile state, its
/// controller, the own state it borders, divisions in that own state), most divisions first, then state id. A
/// hostile controller is an enemy at war; with no war, any controller that is neither own nor passage ground.
pub(super) fn front_states_from(
    standing: &[i32],
    w: &World<'_>,
    state_provinces: &HashMap<i32, Vec<i32>>,
    enemies: &BTreeSet<String>,
    controller: &mut dyn FnMut(i32) -> Option<String>,
) -> Vec<(i32, String, i32, usize)> {
    let mut divisions: BTreeMap<i32, usize> = BTreeMap::new();
    for p in standing {
        if controller(*p).as_deref() != Some(w.own) {
            continue;
        }
        if let Some(s) = w.state_of.get(p) {
            *divisions.entry(*s).or_default() += 1;
        }
    }
    let hostile = |c: &str| {
        c != w.own
            && if enemies.is_empty() {
                !w.passage.contains(c)
            } else {
                enemies.contains(c)
            }
    };
    let mut best: BTreeMap<i32, (String, i32, usize)> = BTreeMap::new();
    for (own_state, n) in &divisions {
        for p in state_provinces.get(own_state).into_iter().flatten() {
            for &q in w.neighbours.get(p).into_iter().flatten() {
                let Some(c) = controller(q).filter(|c| hostile(c)) else {
                    continue;
                };
                let Some(s) = w.state_of.get(&q).copied() else {
                    continue;
                };
                let e = best.entry(s).or_insert((c, *own_state, *n));
                if *n > e.2 {
                    e.1 = *own_state;
                    e.2 = *n;
                }
            }
        }
    }
    let mut out: Vec<(i32, String, i32, usize)> = best
        .into_iter()
        .map(|(s, (c, o, n))| (s, c, o, n))
        .collect();
    out.sort_by(|a, b| b.3.cmp(&a.3).then(a.0.cmp(&b.0)));
    out
}

/// The `hoi4_reach` answer around the per-state rows of `reach_one`.
pub(super) fn answer(
    rows: Vec<Value>,
    own: &str,
    passage: &BTreeSet<String>,
    provinces_read: usize,
    elapsed_ms: f64,
) -> Value {
    json!({
        "states": rows,
        "own": own,
        "passage": passage,
        "provinces_read": provinces_read,
        "elapsed_ms": elapsed_ms.round(),
        "source": "land adjacency (provinces.bmp, straits, minus impassable) and the province controller read; \
            passage = faction members, subjects and military access given to the player; an unread controller is \
            never crossed",
    })
}

/// D14 READ-SHAPE: `hoi4_reach` through `reach_one` and `answer` on a fixed map: Nord walks to the state over own
/// and LIT ground (land_route true), Exklave is cut off by SOV (land_route false, path with crosses), Insel stands
/// on another landmass (path_missing), Reserve has no placed division.
pub(super) fn shape_sample() -> Value {
    let mut nb: HashMap<i32, Vec<i32>> = HashMap::new();
    for (a, b) in [
        (1, 2),
        (2, 3),
        (3, 4),
        (4, 5),
        (5, 6),
        (7, 8),
        (8, 9),
        (9, 6),
    ] {
        nb.entry(a).or_default().push(b);
        nb.entry(b).or_default().push(a);
    }
    nb.entry(50).or_default();
    let passage: BTreeSet<String> = ["LIT".to_string()].into_iter().collect();
    let ports: BTreeSet<i32> = [5].into_iter().collect();
    let state_of: HashMap<i32, i32> = [
        (1, 10),
        (2, 10),
        (3, 11),
        (4, 12),
        (5, 13),
        (6, 763),
        (7, 14),
        (8, 14),
        (9, 15),
        (50, 99),
    ]
    .into_iter()
    .collect();
    let w = World {
        neighbours: &nb,
        own: "GER",
        passage: &passage,
        ports: &ports,
        state_of: &state_of,
    };
    let armies: Vec<Army> = vec![
        (
            "Armee Nord".into(),
            vec![("33:17".into(), Some(3)), ("33:18".into(), Some(1))],
        ),
        (
            "Exklave".into(),
            vec![("33:20".into(), Some(7)), ("33:21".into(), None)],
        ),
        ("Insel".into(), vec![("33:30".into(), Some(50))]),
        ("Reserve".into(), vec![("33:40".into(), None)]),
    ];
    let mut ctl = |p: i32| -> Option<String> {
        Some(
            match p {
                1..=3 | 5 | 7 | 8 | 50 => "GER",
                4 => "LIT",
                6 => "POL",
                9 => "SOV",
                _ => return None,
            }
            .into(),
        )
    };
    let row = reach_one(
        &Target {
            state: 763,
            provinces: &[6],
        },
        &armies,
        &w,
        &mut ctl,
    );
    answer(vec![row], "GER", &passage, 10, 3.0)
}

/// A connected target line through `stops` in their order (pure): each leg is the shortest land path between two
/// consecutive stops over the provinces of `inside` (the line's states), else over any land, joined without repeating
/// the joint; a leg that comes back over a province already on the line cuts the loop there, so no province is ever
/// listed twice (the module refuses such a line: "a province is listed twice"). None when a leg has no path. This is the province line an offensive across states side by side gets in
/// process (COrderNewFrontCommand takes the target line in drawing order, as the X stroke's line).
pub(super) fn line_through(
    stops: &[i32],
    inside: &BTreeSet<i32>,
    nb: &HashMap<i32, Vec<i32>>,
) -> Option<Vec<i32>> {
    let leg = |a: i32, b: i32, keep: &dyn Fn(i32) -> bool| -> Option<Vec<i32>> {
        let mut from: HashMap<i32, i32> = HashMap::from([(a, a)]);
        let mut q = VecDeque::from([a]);
        while let Some(p) = q.pop_front() {
            if p == b {
                let mut path = vec![b];
                let mut c = b;
                while c != a {
                    c = from[&c];
                    path.push(c);
                }
                path.reverse();
                return Some(path);
            }
            for &n in nb.get(&p).map(Vec::as_slice).unwrap_or(&[]) {
                if !from.contains_key(&n) && (n == b || keep(n)) {
                    from.insert(n, p);
                    q.push_back(n);
                }
            }
        }
        None
    };
    let (first, rest) = stops.split_first()?;
    let mut line = vec![*first];
    let mut at = *first;
    for &next in rest {
        if next == at {
            continue;
        }
        let path = leg(at, next, &|p| inside.contains(&p)).or_else(|| leg(at, next, &|_| true))?;
        for p in path.into_iter().skip(1) {
            // never a province twice (the module refuses such a line): a leg coming back over the line cuts the loop
            if let Some(i) = line.iter().position(|&q| q == p) {
                line.truncate(i + 1);
            } else {
                line.push(p);
            }
        }
        at = next;
    }
    Some(line)
}

#[cfg(test)]
mod line_tests {
    use super::*;
    #[test]
    fn a_line_through_states_keeps_their_order_and_their_ground() {
        // a ladder: 1-2-3 is the line's ground, 1-9-3 a shorter way outside it
        let nb: HashMap<i32, Vec<i32>> = HashMap::from([
            (1, vec![2, 9]),
            (2, vec![1, 3]),
            (3, vec![2, 9, 4]),
            (9, vec![1, 3]),
            (4, vec![3]),
        ]);
        let inside: BTreeSet<i32> = [1, 2, 3, 4].into();
        assert_eq!(
            line_through(&[1, 3, 4], &inside, &nb),
            Some(vec![1, 2, 3, 4])
        );
        // no path inside: over any land
        let inside: BTreeSet<i32> = [1, 3].into();
        assert_eq!(
            line_through(&[1, 3], &inside, &nb).map(|l| l.len()),
            Some(3)
        );
        // no path at all
        assert_eq!(line_through(&[1, 7], &inside, &nb), None);
        assert_eq!(line_through(&[], &inside, &nb), None);
        assert_eq!(line_through(&[4], &inside, &nb), Some(vec![4]));
    }

    #[test]
    fn a_joined_line_never_lists_a_province_twice() {
        // a star: stops on three arms around the hub 0, so each leg goes back through the hub; and a stop met again
        let nb: HashMap<i32, Vec<i32>> = HashMap::from([
            (0, vec![1, 3, 5]),
            (1, vec![0, 2]),
            (2, vec![1]),
            (3, vec![0, 4]),
            (4, vec![3]),
            (5, vec![0, 6]),
            (6, vec![5]),
        ]);
        let inside: BTreeSet<i32> = (0..=6).collect();
        for stops in [
            vec![2, 4, 6],
            vec![2, 4, 2],
            vec![1, 2, 1, 4],
            vec![6, 0, 4, 0, 2],
        ] {
            let line = line_through(&stops, &inside, &nb).expect("connected");
            let unique: BTreeSet<i32> = line.iter().copied().collect();
            assert_eq!(unique.len(), line.len(), "{stops:?} -> {line:?}");
            assert_eq!(line.last(), stops.last(), "{stops:?} -> {line:?}");
            assert!(
                line.windows(2).all(|w| nb[&w[0]].contains(&w[1])),
                "connected {stops:?} -> {line:?}"
            );
        }
        assert_eq!(
            line_through(&[2, 4, 6], &inside, &nb),
            Some(vec![2, 1, 0, 5, 6])
        );
    }

    /// The war bed's case (Army 1 across five Polish border states in their asked order, refused live with "a province is
    /// listed twice") on the real map; skipped without HOI4_TEST_GAME (the game folder).
    #[test]
    fn the_war_beds_five_state_line_has_no_repeat_on_the_real_map() {
        let Some(dir) = std::env::var("HOI4_TEST_GAME")
            .ok()
            .map(std::path::PathBuf::from)
        else {
            return;
        };
        let nb = neighbours(&dir).expect("map");
        let vps = super::super::mapdata::state_victory_points(&dir).ok();
        let pos = super::super::mapdata::positions(&dir).ok();
        let mut inside = BTreeSet::new();
        let mut stops = Vec::new();
        for s in [72, 85, 97, 98, 807] {
            let provs = super::super::mapdata::state_provinces(&dir, s).expect("state");
            inside.extend(provs.iter().copied());
            stops.push(
                super::super::default_objective(
                    false,
                    vps.as_ref().and_then(|v| v.get(&s)).map(Vec::as_slice),
                    &provs,
                    &[],
                    |p| pos.as_ref().and_then(|m| m.get(&p).copied()),
                )
                .or_else(|| provs.first().copied()) // no victory point and no front here: the state's first province
                .expect("objective"),
            );
        }
        let line = line_through(&stops, &inside, &nb).expect("a line");
        let unique: BTreeSet<i32> = line.iter().copied().collect();
        assert_eq!(unique.len(), line.len(), "{line:?}");
    }
}

/// live F36: the land adjacency the search uses (contact plus straits, minus impassable pairs).
type Graph = std::sync::Arc<HashMap<i32, Vec<i32>>>;
pub(super) fn neighbours(dir: &std::path::Path) -> crate::error::Result<Graph> {
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<std::path::PathBuf, Graph>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(found) = cache.lock().unwrap().get(dir) {
        return Ok(found.clone());
    }
    let mut map: HashMap<i32, Vec<i32>> = (*super::wars::province_neighbours(dir)?).clone();
    if let Ok(text) = std::fs::read_to_string(dir.join("map/adjacencies.csv")) {
        let land: BTreeSet<i32> = map.keys().copied().collect();
        for (a, b) in super::wars::strait_edges(&text, &land) {
            map.entry(a).or_default().push(b);
            map.entry(b).or_default().push(a);
        }
        let blocked = super::front_plan::parse_impassable(&text);
        for (p, list) in map.iter_mut() {
            list.retain(|q| !blocked.contains(&(*p, *q)) && !blocked.contains(&(*q, *p)));
            list.sort_unstable();
            list.dedup();
        }
    }
    let map = std::sync::Arc::new(map);
    cache.lock().unwrap().insert(dir.to_path_buf(), map.clone());
    Ok(map)
}

#[cfg(test)]
mod front_states_tests {
    use super::*;
    #[test]
    fn an_armys_front_states_are_the_hostile_states_bordering_where_its_divisions_stand() {
        // own state 64 (provinces 1, 2) borders enemy state 10 (province 3) and neutral state 20 (province 4);
        // own state 65 (province 5) borders enemy state 11 (province 6); divisions: two in 64, one in 65
        let nb: HashMap<i32, Vec<i32>> = [
            (1, vec![2, 3]),
            (2, vec![1, 4]),
            (3, vec![1]),
            (4, vec![2]),
            (5, vec![6]),
            (6, vec![5]),
        ]
        .into();
        let state_of: HashMap<i32, i32> =
            [(1, 64), (2, 64), (3, 10), (4, 20), (5, 65), (6, 11)].into();
        let sp: HashMap<i32, Vec<i32>> = [
            (64, vec![1, 2]),
            (65, vec![5]),
            (10, vec![3]),
            (20, vec![4]),
            (11, vec![6]),
        ]
        .into();
        let passage = BTreeSet::new();
        let ports = BTreeSet::new();
        let w = World {
            neighbours: &nb,
            own: "GER",
            passage: &passage,
            ports: &ports,
            state_of: &state_of,
        };
        let mut ctl = |p: i32| -> Option<String> {
            Some(
                match p {
                    3 | 6 => "POL",
                    4 => "LIT",
                    _ => "GER",
                }
                .to_string(),
            )
        };
        let enemies: BTreeSet<String> = ["POL".to_string()].into();
        let out = front_states_from(&[1, 2, 5], &w, &sp, &enemies, &mut ctl);
        assert_eq!(
            out,
            vec![
                (10, "POL".to_string(), 64, 2),
                (11, "POL".to_string(), 65, 1)
            ]
        );
        // no war: any foreign non-passage neighbour is a front state
        let out = front_states_from(&[1, 2, 5], &w, &sp, &BTreeSet::new(), &mut ctl);
        assert_eq!(
            out.iter().map(|x| x.0).collect::<Vec<_>>(),
            vec![10, 20, 11]
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A line of provinces 1-2-3-4-5-6; the target state is {6}; 5 is POL, 4 is LIT (passage), 1-3 GER.
    // A second branch 7-8 (GER) touches 6 only through 9 (SOV, no passage).
    fn map() -> HashMap<i32, Vec<i32>> {
        let edges = [
            (1, 2),
            (2, 3),
            (3, 4),
            (4, 5),
            (5, 6),
            (7, 8),
            (8, 9),
            (9, 6),
        ];
        let mut m: HashMap<i32, Vec<i32>> = HashMap::new();
        for (a, b) in edges {
            m.entry(a).or_default().push(b);
            m.entry(b).or_default().push(a);
        }
        m
    }
    fn ctl(p: i32) -> Option<String> {
        Some(
            match p {
                1..=3 | 7 | 8 => "GER",
                4 => "LIT",
                5 | 6 => "POL",
                9 => "SOV",
                _ => return None,
            }
            .into(),
        )
    }

    #[test]
    fn a_division_reaches_a_state_over_own_and_passage_ground_only() {
        let nb = map();
        let passage: BTreeSet<String> = ["LIT".to_string()].into_iter().collect();
        let ports: BTreeSet<i32> = [3].into_iter().collect();
        let so = HashMap::new();
        let w = World {
            neighbours: &nb,
            own: "GER",
            passage: &passage,
            ports: &ports,
            state_of: &so,
        };
        let armies = vec![
            (
                "Nord".to_string(),
                vec![("d1".to_string(), Some(1)), ("d3".to_string(), Some(3))],
            ),
            (
                "Exklave".to_string(),
                vec![("d7".to_string(), Some(7)), ("dx".to_string(), None)],
            ),
        ];
        let t = Target {
            state: 763,
            provinces: &[6],
        };
        let v = reach_one(&t, &armies, &w, &mut ctl);
        // 5 is POL: not passable, so nothing reaches 6 over friendly ground ... except stepping from 5? no: 5 is
        // the enemy; the line breaks there
        assert_eq!(v["armies"][0]["reachable_count"], json!(0));
        assert_eq!(v["armies"][0]["land_route"], json!(false));
        assert_eq!(v["armies"][0]["distance"], Value::Null);
        assert_eq!(
            v["armies"][0]["path"]["crosses"][0],
            json!({"controller":"POL","provinces":[5]})
        );
        assert_eq!(v["armies"][0]["nearest_division"], json!("d3"));
        assert_eq!(v["armies"][0]["path"]["provinces"], json!([3, 4, 5, 6]));
        assert_eq!(
            v["armies"][1]["path"]["crosses"][0]["controller"],
            json!("SOV")
        );
        assert_eq!(v["armies"][1]["unplaced"], json!(1));
        assert_eq!(v["own_border_provinces"], json!([]));

        // with POL's 5 ours, Nord reaches 6: d3 at three steps (3-4-5-6), the last into the state
        let mut ctl2 = |p: i32| if p == 5 { Some("GER".into()) } else { ctl(p) };
        let v = reach_one(&t, &armies, &w, &mut ctl2);
        assert_eq!(v["armies"][0]["division_ids"], json!(["d3", "d1"]));
        assert_eq!(v["armies"][0]["distance"], json!(3));
        assert_eq!(v["armies"][0]["path"]["crosses"], json!([]));
        assert_eq!(v["armies"][0]["nearest_division"], json!("d3"));
        assert_eq!(v["armies"][0]["land_route"], json!(true));
        assert_eq!(v["own_border_provinces"], json!([5]));
        // 3 is a port but not in or next to the state
        assert_eq!(v["ports"], json!([]));
    }

    /// Cost of 20 target states on the real map, every province passable (the worst case: the search spans the
    /// whole continent). `HOI4_GAME_DIR=... cargo test --release reach_cost -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn reach_cost_of_twenty_states_on_the_real_map() {
        let dir = std::path::PathBuf::from(std::env::var("HOI4_GAME_DIR").expect("HOI4_GAME_DIR"));
        let t0 = std::time::Instant::now();
        let nb = neighbours(&dir).unwrap();
        let index = super::super::mapdata::state_province_index(&dir).unwrap();
        let load = t0.elapsed();
        let passage = BTreeSet::new();
        let ports = BTreeSet::new();
        let so0 = HashMap::new();
        let w = World {
            neighbours: &nb,
            own: "GER",
            passage: &passage,
            ports: &ports,
            state_of: &so0,
        };
        let armies: Vec<Army> = (0..10)
            .map(|a| {
                (
                    format!("A{a}"),
                    (0..24)
                        .map(|d| (format!("{a}:{d}"), Some(6521 + d)))
                        .collect(),
                )
            })
            .collect();
        let mut reads = 0usize;
        let mut distinct: BTreeSet<i32> = BTreeSet::new();
        let t1 = std::time::Instant::now();
        let mut ctl = |p: i32| {
            reads += 1;
            distinct.insert(p);
            Some("GER".to_string())
        };
        for s in [
            5, 763, 64, 85, 97, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24,
        ] {
            let ps = index.get(&s).cloned().unwrap_or_default();
            let _ = reach_one(
                &Target {
                    state: s,
                    provinces: &ps,
                },
                &armies,
                &w,
                &mut ctl,
            );
        }
        let took = t1.elapsed();
        // coordinator 9 (02:22): state 5 borders 763 (6332 touches 6402 and 11245)
        let ps = index.get(&763).cloned().unwrap_or_default();
        let one = (
            "Nord".to_string(),
            vec![
                ("a".to_string(), Some(6402)),
                ("b".to_string(), Some(11245)),
            ],
        );
        let so = HashMap::new();
        let w = World {
            neighbours: &nb,
            own: "GER",
            passage: &passage,
            ports: &ports,
            state_of: &so,
        };
        let v = reach_one(
            &Target {
                state: 763,
                provinces: &ps,
            },
            &[one],
            &w,
            &mut |_| Some("GER".into()),
        );
        eprintln!("763 from 6402/11245: {}", v["armies"][0]["distance"]);
        assert_eq!(v["armies"][0]["distance"], json!(1));
        eprintln!(
            "load {load:?}, 20 states {took:?}, controller lookups {reads}, distinct provinces {}",
            distinct.len()
        );
    }

    #[test]
    fn the_army_is_told_the_own_border_states_it_can_reach_nearest_the_target_first() {
        let nb = map();
        let passage: BTreeSet<String> = ["LIT".to_string()].into_iter().collect();
        let ports = BTreeSet::new();
        let so = HashMap::new();
        let w = World {
            neighbours: &nb,
            own: "GER",
            passage: &passage,
            ports: &ports,
            state_of: &so,
        };
        // 3 (state 30) borders LIT only; 8 (state 80) borders SOV; extend: 2 borders POL province 10 (state 20)
        let mut nb2 = nb.clone();
        nb2.entry(2).or_default().push(10);
        nb2.entry(10).or_default().push(2);
        let w2 = World {
            neighbours: &nb2,
            ..w
        };
        let state_of: HashMap<i32, i32> = [(1, 10), (2, 20), (3, 30), (7, 70), (8, 80)]
            .into_iter()
            .collect();
        let mut c = |p: i32| if p == 10 { Some("POL".into()) } else { ctl(p) };
        // from 1, over GER and LIT ground: 2 borders POL's 10 and 4 (LIT) borders POL's 5, but only own provinces
        // hold a front: state 20
        let got = reachable_border_states(
            &[1],
            &w2,
            "POL",
            &state_of,
            &|p| f64::from(10 - p),
            5,
            &mut c,
        );
        assert_eq!(got.iter().map(|x| x.0).collect::<Vec<_>>(), vec![20]);
        // from 7 (cut off by SOV's 9) nothing borders POL
        let got = reachable_border_states(&[7], &w2, "POL", &state_of, &|_| 0.0, 5, &mut c);
        assert!(got.is_empty());
    }

    #[test]
    fn an_unread_controller_is_never_crossed() {
        let nb = map();
        let passage = BTreeSet::new();
        let ports = BTreeSet::new();
        let so = HashMap::new();
        let w = World {
            neighbours: &nb,
            own: "GER",
            passage: &passage,
            ports: &ports,
            state_of: &so,
        };
        let armies = vec![("A".to_string(), vec![("d8".to_string(), Some(8))])];
        let mut ctl3 = |p: i32| if p == 9 { None } else { ctl(p) };
        let v = reach_one(
            &Target {
                state: 1,
                provinces: &[6],
            },
            &armies,
            &w,
            &mut ctl3,
        );
        assert_eq!(v["armies"][0]["reachable_count"], json!(0));
        assert_eq!(
            v["armies"][0]["path"]["crosses"][0]["controller"],
            json!("unread")
        );
    }
}
