//! `hoi4_wars`, stage A: the player's land borders, occupied own states and
//! threatened own states, from data that is already validated on macOS plus
//! install map files. Pure read: no input, no lease, no cursor, no pause.
//!
//! Sources and their evidence:
//! - owner and controller of every state, and the tag table: the same reads
//!   as `hoi4_states` (`construction::MACOS`, `game::MACOS`), live validated.
//! - the state each own division stands in: `armies::division_states`, live
//!   validated.
//! - state adjacency: derived here from `map/provinces.bmp` (two land
//!   provinces touch where neighbouring pixels differ), `map/definition.csv`
//!   (colour to province id and land/sea/lake) and `history/states` (province
//!   lists). Vanilla install files only (mods are ignored). Strait crossings
//!   (`map/adjacencies.csv`, type `sea` between two land provinces, no canal
//!   rule) join the borders, the threatened states and the enemy-held adjacent
//!   states: land units move and attack over them and the game draws fronts
//!   across them (seat 300, c11n 6 Dec 2026: Denmark kept Zealand across the
//!   Great Belt and read "no land front"). The capital's land
//!   (`capital_land`) stays on land contact alone.
//!   Not yet compared with the live map (checks in the module notes below).
//!
//! What this tool does NOT know (reported, never guessed):
//! - war sides, leaders, war score and goal timers (`offset_not_validated`).
//!   Hostility is the war enemies, a country that controls an own-owned state
//!   (proxy), and tags the caller passes in `enemies`.
//! - whether any army holds a front-line order (order contents are unmapped).
//!   `covered` only says own divisions stand in the border states.
//!
//! Stage B (war relations) lives in `diplomacy_state.rs`: the offsets were
//! discovered by vtable scans on 25 Oct 2026 (CDiplomacyStatus at
//! `CCountry+0xd30`, relation list at `+0x20`, countries paired by relation
//! pointer identity). `wars` is the own-war list; hostility adds the war
//! enemies. Sides, leaders, war score and justification timers stay
//! `offset_not_validated`.
use super::ui::read;
use crate::{
    error::{Error, Result},
    game,
    memory::Reader,
    platform::Process,
};
use serde_json::{json, Map, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::Instant,
};

const DEFAULT_MAX_STATES: usize = 200;
const STATE_BUDGET: u64 = 4096;
/// The most states one `states` argument may name.
const MAX_ASKED_STATES: usize = 64;

type Adjacency = BTreeMap<i32, BTreeSet<i32>>;

// ---------------------------------------------------------------------------
// Map data: state adjacency from the install files.

/// `definition.csv` lines `id;r;g;b;type;...`: packed rgb to (id, is land).
fn parse_definition(text: &str) -> HashMap<u32, (i32, bool)> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split(';').collect();
        if f.len() < 5 {
            continue;
        }
        let (Ok(id), Ok(r), Ok(g), Ok(b)) = (
            f[0].trim().parse::<i32>(),
            f[1].trim().parse::<u32>(),
            f[2].trim().parse::<u32>(),
            f[3].trim().parse::<u32>(),
        ) else {
            continue;
        };
        if id <= 0 || r > 255 || g > 255 || b > 255 {
            continue;
        }
        out.insert((r << 16) | (g << 8) | b, (id, f[4].trim() == "land"));
    }
    out
}

/// Pairs of touching land provinces (4-neighbourhood) in a 24 bpp BMP.
pub(super) fn land_edges(
    bmp: &[u8],
    defs: &HashMap<u32, (i32, bool)>,
) -> Result<BTreeSet<(i32, i32)>> {
    let bad = |m: &'static str| Error::new("map_data_unavailable", m);
    if bmp.len() < 54 || &bmp[..2] != b"BM" {
        return Err(bad("provinces.bmp is not a BMP"));
    }
    let le32 = |o: usize| u32::from_le_bytes(bmp[o..o + 4].try_into().unwrap());
    let offset = le32(10) as usize;
    let width = le32(18) as i32;
    let height = le32(22) as i32;
    let bpp = u16::from_le_bytes([bmp[28], bmp[29]]);
    if width <= 0 || height == 0 || bpp != 24 || le32(30) != 0 {
        return Err(bad("provinces.bmp must be uncompressed 24 bpp"));
    }
    let (w, h) = (width as usize, height.unsigned_abs() as usize);
    let stride = (w * 3).div_ceil(4) * 4;
    if offset.saturating_add(stride * h) > bmp.len() {
        return Err(bad("provinces.bmp is truncated"));
    }
    let pixel = |x: usize, row: &[u8]| {
        let o = x * 3;
        (u32::from(row[o + 2]) << 16) | (u32::from(row[o + 1]) << 8) | u32::from(row[o])
    };
    // Row order does not change adjacency, so bottom-up and top-down agree.
    let rows: Vec<&[u8]> = (0..h)
        .map(|y| &bmp[offset + y * stride..offset + y * stride + w * 3])
        .collect();
    let mut colour_pairs: BTreeSet<(u32, u32)> = BTreeSet::new();
    let mut last = (0u32, 0u32);
    let mut note = |a: u32, b: u32, set: &mut BTreeSet<(u32, u32)>| {
        let pair = if a < b { (a, b) } else { (b, a) };
        if pair != last {
            last = pair;
            set.insert(pair);
        }
    };
    for y in 0..h {
        let mut prev = pixel(0, rows[y]);
        for x in 0..w {
            let cur = pixel(x, rows[y]);
            if x > 0 && cur != prev {
                note(prev, cur, &mut colour_pairs);
            }
            if y > 0 {
                let above = pixel(x, rows[y - 1]);
                if above != cur {
                    note(above, cur, &mut colour_pairs);
                }
            }
            prev = cur;
        }
    }
    let mut out = BTreeSet::new();
    for (a, b) in colour_pairs {
        if let (Some(&(ia, true)), Some(&(ib, true))) = (defs.get(&a), defs.get(&b)) {
            out.insert(if ia < ib { (ia, ib) } else { (ib, ia) });
        }
    }
    Ok(out)
}

/// Province edges folded to state adjacency (provinces without a state or in
/// the same state are dropped).
fn fold_states(edges: &BTreeSet<(i32, i32)>, state_of: &HashMap<i32, i32>) -> Adjacency {
    let mut out: Adjacency = BTreeMap::new();
    for (a, b) in edges {
        if let (Some(&sa), Some(&sb)) = (state_of.get(a), state_of.get(b)) {
            if sa != sb {
                out.entry(sa).or_default().insert(sb);
                out.entry(sb).or_default().insert(sa);
            }
        }
    }
    out
}

pub(super) fn province_states(dir: &Path) -> Result<HashMap<i32, i32>> {
    let entries = std::fs::read_dir(dir.join("history/states"))
        .map_err(|_| Error::new("map_data_unavailable", "State history unreadable"))?;
    let mut out = HashMap::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(id) = super::mapdata::state_file_id(&name) else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        for province in super::mapdata::parse_state_provinces(&text) {
            out.entry(province).or_insert(id);
        }
    }
    Ok(out)
}

fn build_adjacency(dir: &Path) -> Result<Adjacency> {
    let definition = std::fs::read_to_string(dir.join("map/definition.csv"))
        .map_err(|_| Error::new("map_data_unavailable", "definition.csv unreadable"))?;
    let bmp = std::fs::read(dir.join("map/provinces.bmp"))
        .map_err(|_| Error::new("map_data_unavailable", "provinces.bmp unreadable"))?;
    let edges = land_edges(&bmp, &parse_definition(&definition))?;
    Ok(fold_states(&edges, &province_states(dir)?))
}

/// Land province -> its land neighbours (provinces.bmp + definition.csv), once per install.
pub(super) type Neighbours = Arc<HashMap<i32, Vec<i32>>>;
pub(super) fn province_neighbours(dir: &Path) -> Result<Neighbours> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Neighbours>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(found) = cache.lock().unwrap().get(dir) {
        return Ok(found.clone());
    }
    let definition = std::fs::read_to_string(dir.join("map/definition.csv"))
        .map_err(|_| Error::new("map_data_unavailable", "definition.csv unreadable"))?;
    let bmp = std::fs::read(dir.join("map/provinces.bmp"))
        .map_err(|_| Error::new("map_data_unavailable", "provinces.bmp unreadable"))?;
    let mut map: HashMap<i32, Vec<i32>> = HashMap::new();
    for (a, b) in land_edges(&bmp, &parse_definition(&definition))? {
        map.entry(a).or_default().push(b);
        map.entry(b).or_default().push(a);
    }
    let map = Arc::new(map);
    cache.lock().unwrap().insert(dir.to_path_buf(), map.clone());
    Ok(map)
}

/// STRAITS (seat 300): the province pairs of `adjacencies.csv` rows of type `sea` between two
/// land provinces (`land`) with no adjacency rule (a canal's rule decides who may pass): land
/// units cross them, attack over them and the game draws a front across them (Little Belt
/// 3277-3325, Great Belt 3260-3325, Messina, Bosphorus). Pure.
pub(super) fn strait_edges(text: &str, land: &BTreeSet<i32>) -> BTreeSet<(i32, i32)> {
    super::terrain::parse_adjacencies(text)
        .into_iter()
        .filter(|((a, b), specs)| {
            land.contains(a)
                && land.contains(b)
                && specs.iter().any(|s| s.kind == "sea" && s.rule.is_none())
        })
        .map(|(pair, _)| pair)
        .collect()
}

/// The state adjacency the fronts use: land contact plus the straits (`strait_edges`).
fn build_front_adjacency(dir: &Path, land: &Adjacency) -> Adjacency {
    let mut out = land.clone();
    let (Ok(definition), Ok(adjacencies)) = (
        std::fs::read_to_string(dir.join("map/definition.csv")),
        std::fs::read_to_string(dir.join("map/adjacencies.csv")),
    ) else {
        return out;
    };
    let land_ids: BTreeSet<i32> = parse_definition(&definition)
        .into_values()
        .filter(|(_, l)| *l)
        .map(|(id, _)| id)
        .collect();
    let Ok(state_of) = province_states(dir) else {
        return out;
    };
    for (s, set) in fold_states(&strait_edges(&adjacencies, &land_ids), &state_of) {
        out.entry(s).or_default().extend(set);
    }
    out
}

/// The front adjacency of the install (land contact and straits), built once per directory.
fn front_adjacency(dir: &Path) -> Result<Arc<Adjacency>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Arc<Adjacency>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(found) = cache.lock().unwrap().get(dir) {
        return Ok(found.clone());
    }
    let built = Arc::new(build_front_adjacency(dir, adjacency(dir)?.as_ref()));
    cache
        .lock()
        .unwrap()
        .insert(dir.to_path_buf(), built.clone());
    Ok(built)
}

/// State adjacency of the install, built once per install directory.
fn adjacency(dir: &Path) -> Result<Arc<Adjacency>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Arc<Adjacency>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(found) = cache.lock().unwrap().get(dir) {
        return Ok(found.clone());
    }
    let built = Arc::new(build_adjacency(dir)?);
    cache
        .lock()
        .unwrap()
        .insert(dir.to_path_buf(), built.clone());
    Ok(built)
}

/// Country capitals from `history/countries` (`capital = <state>`), read once per install.
fn capitals(dir: &Path) -> Arc<BTreeMap<String, i32>> {
    type Capitals = Arc<BTreeMap<String, i32>>;
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Capitals>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(found) = cache.lock().unwrap().get(dir) {
        return found.clone();
    }
    let read = Arc::new(super::front_plan::read_capitals(dir));
    cache
        .lock()
        .unwrap()
        .insert(dir.to_path_buf(), read.clone());
    read
}

/// Own-controlled states the capital reaches over own-controlled land (state adjacency of the
/// map files; sea crossings are not land). The capital is the history file's; when the player
/// does not control it (or it is unknown) the largest connected own-controlled area stands in.
/// Disbanding a division outside these states loses 75% of its equipment.
fn capital_land(
    player: &str,
    states: &[StateRow],
    adjacency: &Adjacency,
    capital: Option<i32>,
) -> Value {
    let own: BTreeSet<i32> = states
        .iter()
        .filter(|s| s.controller == player)
        .map(|s| s.id)
        .collect();
    let area = |start: i32| -> BTreeSet<i32> {
        let mut seen = BTreeSet::from([start]);
        let mut queue = vec![start];
        while let Some(u) = queue.pop() {
            for v in adjacency.get(&u).into_iter().flatten() {
                if own.contains(v) && seen.insert(*v) {
                    queue.push(*v);
                }
            }
        }
        seen
    };
    let (basis, states) = match capital.filter(|c| own.contains(c)) {
        Some(c) => ("capital", area(c)),
        None => {
            let mut left = own.clone();
            let mut best: BTreeSet<i32> = BTreeSet::new();
            while let Some(&start) = left.iter().next() {
                let found = area(start);
                for s in &found {
                    left.remove(s);
                }
                if found.len() > best.len() {
                    best = found;
                }
            }
            ("largest_own_area", best)
        }
    };
    json!({"capital_state": capital, "basis": basis,
        "states": states.into_iter().collect::<Vec<_>>(),
        "note": "own-controlled states reached from the capital over own-controlled land (map-file state adjacency); a division elsewhere is overseas"})
}

// ---------------------------------------------------------------------------
// Memory snapshot (same validated reads as hoi4_states / hoi4_armies).

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct StateRow {
    pub(super) id: i32,
    pub(super) owner: String,
    pub(super) controller: String,
}

pub(super) struct Snapshot {
    pub(super) player: String,
    pub(super) states: Vec<StateRow>,
    /// own divisions standing in each state
    pub(super) divisions: BTreeMap<i32, usize>,
    /// own divisions with no known state (moving or unreadable)
    pub(super) in_transit: usize,
}

pub(super) fn snapshot(r: &Reader<'_>, image: u64) -> Result<Snapshot> {
    let g = game::layout(r);
    let l = crate::construction::layout(r);
    let gs = r.u64(image + g.gs_global)?;
    let player = super::states::tag_name(r, image, r.i32(gs + g.player_tag)?)?;
    let (_, data, count) = r.array_header(gs + l.gs_states)?;
    let mut tags: HashMap<i32, String> = HashMap::new();
    let mut tag = |index: i32| -> Result<String> {
        if index <= 0 {
            return Ok(String::new());
        }
        if let Some(found) = tags.get(&index) {
            return Ok(found.clone());
        }
        let name = super::states::tag_name(r, image, index)?;
        tags.insert(index, name.clone());
        Ok(name)
    };
    let mut states = Vec::new();
    for index in 1..(count as u64).min(STATE_BUDGET) {
        let state = r.u64(data + index * 8)?;
        if state == 0 || r.u64(state)? != image + l.state_vtable {
            continue;
        }
        states.push(StateRow {
            id: r.i32(state + l.state_id)?,
            owner: tag(r.i32(state + l.state_owner)?)?,
            controller: tag(r.i32(state + l.state_controller)?)?,
        });
    }
    let mut divisions = BTreeMap::new();
    let mut in_transit = 0;
    for place in super::armies::division_states(r, image)?.into_values() {
        match place {
            Some(state) => *divisions.entry(state).or_insert(0) += 1,
            None => in_transit += 1,
        }
    }
    Ok(Snapshot {
        player,
        states,
        divisions,
        in_transit,
    })
}

/// Divisions of each named country per state where they stand (moving ones left out). Read from
/// each country's own division list (the CCountry array the own division read walks).
fn foreign_divisions(
    r: &Reader<'_>,
    image: u64,
    tags: &BTreeSet<String>,
) -> Result<BTreeMap<String, BTreeMap<i32, usize>>> {
    let mut out = BTreeMap::new();
    if tags.is_empty() {
        return Ok(out);
    }
    let w = super::diplomacy_state::world(r, image)?;
    for tag in tags {
        let Ok(index) = super::diplomacy_state::tag_index_of(r, image, tag) else {
            continue;
        };
        let Some(&country) = w.country_of.get(&index) else {
            continue;
        };
        let mut per: BTreeMap<i32, usize> = BTreeMap::new();
        for state in super::armies::division_states_of(r, image, country)?
            .into_values()
            .flatten()
        {
            *per.entry(state).or_insert(0) += 1;
        }
        out.insert(tag.clone(), per);
    }
    Ok(out)
}

/// D14 (pure): the fields `wars` adds after `analyse`: capital_land (or its reason), the seen enemy divisions per
/// province of each state, and the read flags.
fn finish(
    out: &mut Value,
    capital: std::result::Result<Value, String>,
    seen_at: Option<&BTreeMap<i32, BTreeMap<i32, usize>>>,
    elapsed_ms: f64,
) {
    match capital {
        Ok(v) => out["capital_land"] = v,
        Err(e) => {
            out["capital_land"] = Value::Null;
            out["capital_land_reason"] = json!(e);
        }
    }
    // per state: the provinces the seen enemy divisions stand in (what the bed compares with the map)
    if let Some(at) = seen_at {
        out["enemy_divisions_by_province"] = json!(at
            .iter()
            .map(|(s, m)| {
                let per: Map<String, Value> =
                    m.iter().map(|(p, n)| (p.to_string(), json!(n))).collect();
                (s.to_string(), Value::Object(per))
            })
            .collect::<Map<String, Value>>());
    }
    out["observation_paused_game"] = json!(false);
    out["input_authorized"] = json!(false);
    out["freshness"] = json!({"elapsed_ms": elapsed_ms});
}

/// D14 READ-SHAPE: `hoi4_wars` through `analyse` and `finish` from a fixed input. `seen`: the enemy divisions read
/// (false: unread, every enemy_divisions null with its reason).
pub(super) fn shape_sample(seen: bool) -> Value {
    let states = [
        StateRow {
            id: 1,
            owner: "GER".into(),
            controller: "GER".into(),
        },
        StateRow {
            id: 2,
            owner: "GER".into(),
            controller: "POL".into(),
        },
        StateRow {
            id: 3,
            owner: "POL".into(),
            controller: "POL".into(),
        },
    ];
    let mut adj: Adjacency = BTreeMap::new();
    for (x, y) in [(1, 2), (2, 3), (1, 3)] {
        adj.entry(x).or_default().insert(y);
        adj.entry(y).or_default().insert(x);
    }
    let divisions: BTreeMap<i32, usize> = [(1, 4)].into_iter().collect();
    let names: HashMap<i32, String> = [
        (1, "Pommern".to_string()),
        (2, "Danzig".to_string()),
        (3, "Pomorze".to_string()),
    ]
    .into_iter()
    .collect();
    let enemies: BTreeSet<String> = BTreeSet::new();
    let war_enemies: BTreeSet<String> = ["POL".to_string()].into_iter().collect();
    let wars = json!([{"enemies": ["POL"]}]);
    let foreign: BTreeMap<String, BTreeMap<i32, usize>> =
        [("POL".to_string(), [(3, 5), (2, 2)].into_iter().collect())]
            .into_iter()
            .collect();
    let per_state: BTreeMap<i32, usize> = [(2, 2), (3, 1)].into_iter().collect();
    let at: BTreeMap<i32, BTreeMap<i32, usize>> = [
        (2, [(20, 2)].into_iter().collect()),
        (3, [(30, 1)].into_iter().collect()),
    ]
    .into_iter()
    .collect();
    let mut out = analyse(&Input {
        player: "GER",
        states: &states,
        divisions: &divisions,
        in_transit: 1,
        adjacency: Ok(&adj),
        names: &names,
        caller_enemies: &enemies,
        war_enemies: Some(&war_enemies),
        wars: Ok(&wars),
        max_states: 50,
        foreign: Ok(&foreign),
        foreign_seen: Ok(&foreign),
        seen: if seen {
            Ok(&per_state)
        } else {
            Err("capability_unavailable: sample".into())
        },
        seen_at: json!("1939.09.02.12"),
    });
    let capital = if seen {
        Ok(capital_land("GER", &states, &adj, Some(1)))
    } else {
        Err("map_data_unavailable: sample".to_string())
    };
    finish(&mut out, capital, seen.then_some(&at), 12.5);
    out
}

// ---------------------------------------------------------------------------
// Pure analysis.

struct Input<'a> {
    player: &'a str,
    states: &'a [StateRow],
    divisions: &'a BTreeMap<i32, usize>,
    in_transit: usize,
    /// `Err(reason)` when the map graph could not be built
    adjacency: std::result::Result<&'a Adjacency, String>,
    names: &'a HashMap<i32, String>,
    caller_enemies: &'a BTreeSet<String>,
    /// enemies from war relations (Stage B), `None` when unreadable
    war_enemies: Option<&'a BTreeSet<String>>,
    /// the Stage B `wars` value, or the reason it is missing
    wars: std::result::Result<&'a Value, String>,
    max_states: usize,
    /// enemy divisions per state (per enemy tag), `Err(reason)` when unread: the TRUE counts (every division in
    /// the state, seen or not); a border row prints them only under `hidden_true`, which the player view drops
    foreign: std::result::Result<&'a BTreeMap<String, BTreeMap<i32, usize>>, String>,
    /// c10 (seat C's border check): per neighbour tag, its divisions per state that the player's map shows
    /// (visibility::enemy_division_seen); the border rows' counts. `Err(reason)` when unread (rows say null)
    foreign_seen: std::result::Result<&'a BTreeMap<String, BTreeMap<i32, usize>>, String>,
    /// live F26: enemy divisions per state that the player's map shows (visibility::enemy_division_seen), every
    /// enemy at war together; `Err(reason)` when unread (rows then say null, never 0)
    seen: std::result::Result<&'a BTreeMap<i32, usize>, String>,
    /// the game date of that read
    seen_at: Value,
}

/// live F26 (pure): seen enemy divisions per state from their (division, state, province) places: a division counts
/// once (live 10 Dec, l1bed: 763 read 10 where 6 were created) and for the state of the province it stands in.
fn seen_per_state(
    places: &[(u64, i32, i32)],
    controls: &dyn Fn(i32) -> bool,
    neighbours: &HashMap<i32, Vec<i32>>,
) -> BTreeMap<i32, usize> {
    seen_where(places, controls, neighbours)
        .into_iter()
        .map(|(s, m)| (s, m.values().sum()))
        .collect()
}

/// The seen divisions per state and province (what a bed compares with the map).
fn seen_where(
    places: &[(u64, i32, i32)],
    controls: &dyn Fn(i32) -> bool,
    neighbours: &HashMap<i32, Vec<i32>>,
) -> BTreeMap<i32, BTreeMap<i32, usize>> {
    let mut out: BTreeMap<i32, BTreeMap<i32, usize>> = BTreeMap::new();
    let mut counted = BTreeSet::new();
    for &(division, state, province) in places {
        if counted.insert(division)
            && crate::visibility::enemy_division_seen(province, controls, neighbours)
        {
            *out.entry(state).or_default().entry(province).or_insert(0) += 1;
        }
    }
    out
}

/// The provinces of each asked state (pure, from the install's state files).
fn provinces_of_states(state_of: &HashMap<i32, i32>, asked: &[i32]) -> BTreeMap<i32, Vec<i32>> {
    let mut out: BTreeMap<i32, Vec<i32>> = BTreeMap::new();
    for (&province, &state) in state_of {
        if asked.contains(&state) {
            out.entry(state).or_default().push(province);
        }
    }
    for v in out.values_mut() {
        v.sort_unstable();
    }
    out
}

/// What the player's map shows in each asked state (pure): a province is in view when the player controls it or
/// one bordering it (visibility::enemy_division_seen, the map's fog line); only divisions standing in a province in
/// view are counted, per tag and per province. A state with every province in view is `seen` (the count is what
/// the map shows), with some `partial` (the count is a floor), with none `unknown` (no count: what stands there is
/// not returned). Recon by air, radar, intelligence or ships is not read, so a count can be low, never high.
fn seen_in_states(
    asked: &[i32],
    provinces_of: &BTreeMap<i32, Vec<i32>>,
    places: &BTreeMap<String, Vec<(u64, i32, i32)>>,
    controls: &dyn Fn(i32) -> bool,
    neighbours: &HashMap<i32, Vec<i32>>,
) -> Value {
    let mut rows = Map::new();
    for &state in asked {
        let Some(provinces) = provinces_of.get(&state).filter(|p| !p.is_empty()) else {
            rows.insert(
                state.to_string(),
                json!({"visibility":"unknown","enemy_divisions_seen":null,
                    "reason":"state not in the install's map files"}),
            );
            continue;
        };
        let in_view: BTreeSet<i32> = provinces
            .iter()
            .copied()
            .filter(|&p| crate::visibility::enemy_division_seen(p, controls, neighbours))
            .collect();
        let mut by_tag: BTreeMap<&str, usize> = BTreeMap::new();
        let mut by_province: BTreeMap<i32, usize> = BTreeMap::new();
        let mut counted = BTreeSet::new();
        for (tag, list) in places {
            for &(division, _, province) in list {
                if in_view.contains(&province) && counted.insert(division) {
                    *by_tag.entry(tag).or_insert(0) += 1;
                    *by_province.entry(province).or_insert(0) += 1;
                }
            }
        }
        let visibility = if in_view.is_empty() {
            "unknown"
        } else if in_view.len() == provinces.len() {
            "seen"
        } else {
            "partial"
        };
        let total: usize = by_tag.values().sum();
        rows.insert(
            state.to_string(),
            json!({
                "visibility": visibility,
                "enemy_divisions_seen": (visibility != "unknown").then_some(total),
                "by_tag": by_tag,
                "by_province": by_province.iter().map(|(p, n)| (p.to_string(), json!(n))).collect::<Map<String, Value>>(),
                "provinces": provinces.len(),
                "provinces_in_view": in_view.len(),
            }),
        );
    }
    json!({
        "states": rows,
        "basis": "the map's fog line: a division counts only in a province the player controls or one bordering it; \
    recon by air, radar, intelligence and ships is not read (the game's own per-province visibility is not mapped), so \
    partial is a floor and unknown returns no count; hidden divisions are never returned",
    })
}

fn name_of(names: &HashMap<i32, String>, id: i32) -> Value {
    names.get(&id).map_or(Value::Null, |n| json!(n))
}

fn capped(mut rows: Vec<Value>, max: usize) -> (Vec<Value>, bool) {
    let truncated = rows.len() > max;
    rows.truncate(max);
    (rows, truncated)
}

fn alert(code: &str, severity: &str, message: String, tool: &str, args_hint: Value) -> Value {
    json!({"code":code,"severity":severity,"message":message,
        "fix":{"tool":tool,"args_hint":args_hint}})
}

fn ids(list: &[i32]) -> String {
    list.iter()
        .take(12)
        .map(i32::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Each war's result in plain words, from the land each enemy still owns and controls: an enemy
/// that owns and controls no state was annexed or fights on only as a government in exile, so
/// the war is won even while the game keeps its war relation (live 15 Nov 2026: Ethiopia
/// capitulated in September, was annexed, and a player read "still at war" in December as a
/// war not won). Adds `result` and `enemy_land` to every war, and `wars_won` (tags) and
/// `fighting` (tags with land) to the wars block.
fn war_results(result: &mut Value, states: &[StateRow]) {
    let Some(wars) = result
        .get_mut("wars")
        .and_then(|w| w.get_mut("wars"))
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    let mut won: Vec<String> = Vec::new();
    let mut fighting: Vec<String> = Vec::new();
    let mut capitulated: Vec<String> = Vec::new();
    for war in wars.iter_mut() {
        let Some(tag) = war["enemy"]["tag"].as_str().map(str::to_string) else {
            continue;
        };
        let owned = states.iter().filter(|s| s.owner == tag).count();
        let controlled = states.iter().filter(|s| s.controller == tag).count();
        war["enemy_land"] = json!({"states_owned": owned, "states_controlled": controlled});
        // the game's own flag first (w150a, 29 Nov 2026: Holland and Belgium capitulated on days
        // 5 and 11 with colonies or a corner left, and every reading said "never capitulated")
        let flag = war["enemy_capitulated"].as_bool();
        war["result"] = json!(if flag == Some(true) {
            won.push(tag.clone());
            capitulated.push(tag.clone());
            format!("CAPITULATED: {tag} has capitulated (the game's own flag); it owns {owned} and controls {controlled} state(s); a peace conference opens only when its whole war ends: while others on its side fight on, its land stays occupied with its owner unchanged")
        } else if owned == 0 && controlled == 0 {
            won.push(tag.clone());
            format!("WON: {tag} owns and controls no state any more (annexed, or a government in exile with no land); nothing is left to fight. The game keeps the war relation, which does not change the result")
        } else if controlled == 0 {
            won.push(tag.clone());
            format!("WON: {tag} controls none of its {owned} state(s) (it has capitulated); a peace conference opens only when its whole war ends: while others on its side fight on, its land stays occupied with its owner unchanged")
        } else {
            fighting.push(tag.clone());
            format!("ongoing: {tag} owns {owned} and controls {controlled} state(s)")
        });
    }
    result["wars"]["wars_won"] = json!(won);
    result["wars"]["fighting"] = json!(fighting);
    result["wars"]["capitulated"] = json!(capitulated);
}

/// An enemy still at war that holds land but none touching ours (`land_front` false): an overseas
/// enemy, or what a capitulated country keeps across the sea while its government in exile keeps
/// the war relation (o96a, 28 Nov 2026: the Netherlands capitulated on 31 May with Suriname and
/// Curacao left and read "ongoing" for the rest of the war). Its result says there is no land
/// front against it; `wars.no_land_front` lists the tags. Needs the border rows (no change when
/// the adjacency is unread).
fn land_fronts(result: &mut Value) {
    let touching: BTreeSet<String> = result["borders"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| {
            b["neighbour_states"]
                .as_array()
                .is_some_and(|n| !n.is_empty())
        })
        .filter_map(|b| b["neighbour_tag"].as_str().map(str::to_string))
        .collect();
    let Some(wars) = result
        .get_mut("wars")
        .and_then(|w| w.get_mut("wars"))
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    let mut overseas: Vec<String> = Vec::new();
    for war in wars.iter_mut() {
        let Some(tag) = war["enemy"]["tag"].as_str().map(str::to_string) else {
            continue;
        };
        if !war["result"]
            .as_str()
            .is_some_and(|r| r.starts_with("ongoing"))
        {
            continue;
        }
        let land = touching.contains(&tag);
        war["land_front"] = json!(land);
        if !land {
            let owned = war["enemy_land"]["states_owned"].as_u64().unwrap_or(0);
            let controlled = war["enemy_land"]["states_controlled"].as_u64().unwrap_or(0);
            war["result"] = json!(format!("ongoing, no land front: {tag} owns {owned} and controls {controlled} state(s), none touching our land or across a strait from it (an overseas enemy, or the remnant a capitulated country keeps across the sea while its government in exile keeps the war relation; a capitulation shows as the game's capitulation news, hoi4_events)"));
            overseas.push(tag);
        }
    }
    result["wars"]["no_land_front"] = json!(overseas);
}

/// Every war entry carries its own contact and sides, so a reader of one war needs nothing else:
/// `enemy_held_adjacent_states` (the states that enemy controls touching ours, with the own states
/// each touches; from the uncapped list) and `participants` (ours: the player and its allies at
/// war; theirs: every country at war with the player). Per-war sides are not read
/// (`sides_reason`), so `participants` is the coalition at war, and says so.
fn per_enemy_contact(result: &mut Value, held: &[Value]) {
    let player = result["player"].clone();
    let ours: Vec<Value> = std::iter::once(player)
        .chain(
            result["wars"]["allies_at_war"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|a| a["tag"].clone()),
        )
        .filter(|t| t.is_string())
        .collect();
    let theirs = result["wars"]["enemies"].clone();
    let Some(wars) = result
        .get_mut("wars")
        .and_then(|w| w.get_mut("wars"))
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for war in wars.iter_mut() {
        let Some(tag) = war["enemy"]["tag"].as_str().map(str::to_string) else {
            continue;
        };
        let rows: Vec<Value> = held
            .iter()
            .filter(|h| h["controller"].as_str() == Some(tag.as_str()))
            .map(|h| json!({"state_id": h["state_id"], "adjacent_own_states": h["adjacent_own_states"]}))
            .collect();
        war["enemy_held_adjacent_states"] = json!(rows);
        war["participants"] = json!({"ours": ours, "theirs": theirs,
            "basis": "the coalition at war: the player with its allies at war against every country at war with it (per-war sides not read)"});
    }
}

fn analyse(input: &Input<'_>) -> Value {
    let player = input.player;
    let rows: BTreeMap<i32, &StateRow> = input.states.iter().map(|s| (s.id, s)).collect();
    let divisions_in = |id: i32| input.divisions.get(&id).copied().unwrap_or(0);

    // Occupied own states, grouped by occupier.
    let mut occupiers: BTreeMap<&str, Vec<i32>> = BTreeMap::new();
    for s in input.states {
        if s.owner == player && !s.controller.is_empty() && s.controller != player {
            occupiers.entry(&s.controller).or_default().push(s.id);
        }
    }
    let mut hostile: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for tag in occupiers.keys() {
        hostile
            .entry((*tag).to_string())
            .or_default()
            .push("controls_own_owned_state");
    }
    for tag in input.war_enemies.into_iter().flatten() {
        if tag != player {
            hostile.entry(tag.clone()).or_default().push("war_relation");
        }
    }
    for tag in input.caller_enemies {
        if tag != player {
            hostile
                .entry(tag.clone())
                .or_default()
                .push("caller_supplied");
        }
    }
    let enemies_source = match (
        input.war_enemies.is_some(),
        occupiers.is_empty(),
        input.caller_enemies.is_empty(),
    ) {
        (true, true, true) => "war_relations",
        (true, _, _) => "war_relations_plus_proxy",
        (false, true, true) => "none",
        (false, _, true) => "occupation_proxy",
        (false, true, false) => "caller",
        (false, false, false) => "caller_and_occupation_proxy",
    };
    let is_hostile = |tag: &str| hostile.contains_key(tag);
    // live F26: 0 = none seen, null = not read
    let enemy_seen = |id: i32| -> Value {
        match &input.seen {
            Ok(m) => json!(m.get(&id).copied().unwrap_or(0)),
            Err(_) => Value::Null,
        }
    };

    let occupied_all: Vec<Value> = occupiers
        .iter()
        .flat_map(|(controller, list)| {
            list.iter()
                .map(move |id| (*controller, *id))
                .collect::<Vec<_>>()
        })
        .map(|(controller, id)| {
            json!({"state_id":id,"name":name_of(input.names,id),"controller":controller,
                "own_divisions":divisions_in(id),"enemy_divisions":enemy_seen(id),
                "enemy_seen_at":input.seen_at.clone()})
        })
        .collect();
    let (occupied_own_states, occupied_truncated) = capped(occupied_all, input.max_states);

    let mut alerts = Vec::new();
    for (controller, list) in &occupiers {
        alerts.push(alert(
            "own_state_occupied",
            "high",
            format!(
                "{controller} controls {} own state(s): {}",
                list.len(),
                ids(list)
            ),
            "hoi4_army_move",
            json!({"army":"<army>","state_id":list[0]}),
        ));
    }

    let mut result = json!({
        "source": "native own wars stage A (borders and occupation)",
        "player": player,
        "wars": match &input.wars { Ok(v) => (*v).clone(), Err(_) => Value::Null },
        "wars_reason": match &input.wars { Ok(_) => Value::Null, Err(e) => json!(e) },
        "wars_note": "Stage B: wars come from CWarRelation pointers in CDiplomacyStatus (see diplomacy_state.rs); sides, leaders, war score and justification timers are offset_not_validated",
        "enemies_source": enemies_source,
        "hostile_tags": hostile.iter().map(|(t, why)| json!({"tag":t,"basis":why})).collect::<Vec<_>>(),
        "occupied_own_states": occupied_own_states,
        "occupied_own_states_truncated": occupied_truncated,
        "own_divisions_in_transit": input.in_transit,
        "validation": {
            "war_relations": "live validated structurally (pointer identity on a civil war, relation lists match history); the player's own war not yet observed",
            "owner_controller": "live validated (same read as hoi4_states)",
            "division_states": "live validated (same read as hoi4_armies)",
            "adjacency": "derived from install map files, not yet compared with the live map",
            "covered": "heuristic: own divisions stand in the border states; not a front-line-order read",
            "front_line_orders": "unknown (order contents unmapped)"
        },
    });
    war_results(&mut result, input.states);

    let adjacency = match &input.adjacency {
        Ok(a) => *a,
        Err(reason) => {
            result["borders"] = Value::Null;
            result["borders_reason"] = json!(reason);
            result["threatened_own_states"] = Value::Null;
            result["enemy_held_adjacent_states"] = Value::Null;
            result["alerts"] = json!(alerts);
            return result;
        }
    };

    // Borders: own-controlled states next to a state someone else controls.
    #[derive(Default)]
    struct Border {
        own: BTreeSet<i32>,
        theirs: BTreeSet<i32>,
    }
    let mut borders: BTreeMap<&str, Border> = BTreeMap::new();
    for s in input.states.iter().filter(|s| s.controller == player) {
        for n in adjacency.get(&s.id).into_iter().flatten() {
            let Some(other) = rows.get(n) else { continue };
            if other.controller.is_empty() || other.controller == player {
                continue;
            }
            let b = borders.entry(&other.controller).or_default();
            b.own.insert(s.id);
            b.theirs.insert(*n);
        }
    }
    let mut border_rows: Vec<(bool, Value)> = Vec::new();
    for (tag, b) in &borders {
        let own: Vec<i32> = b.own.iter().copied().collect();
        let held: usize = own.iter().map(|id| divisions_in(*id)).sum();
        let uncovered: Vec<i32> = own
            .iter()
            .copied()
            .filter(|id| divisions_in(*id) == 0)
            .collect();
        let bad = is_hostile(tag);
        if bad && held == 0 {
            alerts.push(alert(
                "border_uncovered",
                "high",
                format!(
                    "No own division stands in any of the {} border state(s) facing {tag}: {}",
                    own.len(),
                    ids(&own)
                ),
                "hoi4_army_move",
                json!({"army":"<army>","state_id":own[0]}),
            ));
        }
        // c10: what the player's map shows of the neighbour's divisions in its border states (the
        // provinces at or next to our own: the fog line), and of every foreign army standing there
        let count_in = |m: &BTreeMap<String, BTreeMap<i32, usize>>, only: Option<&str>| -> usize {
            m.iter()
                .filter(|(t, _)| only.is_none_or(|o| o == t.as_str()))
                .map(|(_, per)| {
                    b.theirs
                        .iter()
                        .map(|id| per.get(id).copied().unwrap_or(0))
                        .sum::<usize>()
                })
                .sum()
        };
        let (seen_theirs, seen_hostile): (Value, Value) = match &input.foreign_seen {
            Ok(f) if f.contains_key(*tag) => {
                (json!(count_in(f, Some(tag))), json!(count_in(f, None)))
            }
            _ => (Value::Null, Value::Null),
        };
        // the true counts (every division there, seen or not): testing and the post-mortem only
        let theirs_held: Value = match &input.foreign {
            Ok(f) => f.get(*tag).map_or(Value::Null, |per| {
                json!(b
                    .theirs
                    .iter()
                    .map(|id| per.get(id).copied().unwrap_or(0))
                    .sum::<usize>())
            }),
            Err(_) => Value::Null,
        };
        // every enemy's divisions there (an ally's army standing in the neighbour's land: the
        // French in Luxembourg or Belgium)
        let hostile_held: Value = match &input.foreign {
            Ok(f) => json!(f
                .values()
                .map(|per| b
                    .theirs
                    .iter()
                    .map(|id| per.get(id).copied().unwrap_or(0))
                    .sum::<usize>())
                .sum::<usize>()),
            Err(_) => Value::Null,
        };
        border_rows.push((
            bad,
            json!({"neighbour_tag":tag,"hostile":bad,
                "neighbour_divisions_in_border_states":seen_theirs,
                "hostile_divisions_in_border_states":seen_hostile,
                "border_divisions_basis":"seen on the player's map: in or next to a province the player controls",
                "hidden_true":{"neighbour_divisions_in_border_states":theirs_held,
                    "hostile_divisions_in_border_states":hostile_held},
                "hostile_basis":hostile.get(*tag).cloned().unwrap_or_default(),
                "own_border_states":own,
                "neighbour_states":b.theirs.iter().collect::<Vec<_>>(),
                "own_divisions_in_border_states":held,
                "uncovered_own_border_states":uncovered,
                "covered":held>0,
                "heuristic":true}),
        ));
    }
    border_rows
        .sort_by_key(|(bad, row)| (!*bad, row["neighbour_tag"].as_str().map(str::to_string)));
    result["borders"] = json!(border_rows.into_iter().map(|(_, r)| r).collect::<Vec<_>>());
    land_fronts(&mut result);

    // Own-controlled states with a hostile-controlled neighbour.
    let mut threatened = Vec::new();
    let mut undefended = Vec::new();
    for s in input.states.iter().filter(|s| s.controller == player) {
        let near: Vec<&&StateRow> = adjacency
            .get(&s.id)
            .into_iter()
            .flatten()
            .filter_map(|n| rows.get(n))
            .filter(|o| is_hostile(&o.controller))
            .collect();
        if near.is_empty() {
            continue;
        }
        let tags: BTreeSet<&str> = near.iter().map(|o| o.controller.as_str()).collect();
        let held = divisions_in(s.id);
        if held == 0 {
            undefended.push(s.id);
        }
        threatened.push(json!({"state_id":s.id,"name":name_of(input.names,s.id),
            "owner":s.owner,
            "adjacent_hostile_states":near.iter().map(|o| o.id).collect::<Vec<_>>(),
            "hostile_tags":tags,"own_divisions":held,"defended":held>0,
            "enemy_divisions":enemy_seen(s.id),"enemy_seen_at":input.seen_at.clone()}));
    }
    let (threatened, threatened_truncated) = capped(threatened, input.max_states);
    result["threatened_own_states"] = json!(threatened);
    result["threatened_own_states_truncated"] = json!(threatened_truncated);
    if !undefended.is_empty() {
        alerts.push(alert(
            "threatened_state_undefended",
            "medium",
            format!(
                "{} own state(s) next to hostile-held states have no own division: {}",
                undefended.len(),
                ids(&undefended)
            ),
            "hoi4_army_move",
            json!({"army":"<army>","state_id":undefended[0]}),
        ));
    }

    // Hostile-controlled states touching own-controlled states.
    let mut held_adjacent = Vec::new();
    for s in input.states.iter().filter(|s| is_hostile(&s.controller)) {
        let touching: Vec<i32> = adjacency
            .get(&s.id)
            .into_iter()
            .flatten()
            .copied()
            .filter(|n| rows.get(n).is_some_and(|o| o.controller == player))
            .collect();
        if touching.is_empty() {
            continue;
        }
        let near: usize = touching.iter().map(|id| divisions_in(*id)).sum();
        held_adjacent.push(json!({"state_id":s.id,"name":name_of(input.names,s.id),
            "owner":s.owner,"controller":s.controller,
            "adjacent_own_states":touching,"own_divisions_in_adjacent_states":near,
            "enemy_divisions":enemy_seen(s.id),"enemy_seen_at":input.seen_at.clone()}));
    }
    per_enemy_contact(&mut result, &held_adjacent);
    let (held_adjacent, held_truncated) = capped(held_adjacent, input.max_states);
    result["enemy_held_adjacent_states"] = json!(held_adjacent);
    result["enemy_held_adjacent_states_truncated"] = json!(held_truncated);
    result["alerts"] = json!(alerts);
    result
}

// ---------------------------------------------------------------------------
// Tool entry point.

/// The arguments: the caller's enemy tags, the row cap and the states asked about (any state, also across the sea).
fn parse_args(args: &Map<String, Value>) -> Result<(BTreeSet<String>, usize, Vec<i32>)> {
    let mut enemies = BTreeSet::new();
    if let Some(list) = args.get("enemies") {
        let list = list
            .as_array()
            .filter(|l| l.len() <= 32)
            .ok_or_else(|| Error::new("invalid_arguments", "enemies must list at most 32 tags"))?;
        for tag in list {
            let tag = tag
                .as_str()
                .filter(|t| {
                    t.len() == 3
                        && t.bytes()
                            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
                })
                .ok_or_else(|| Error::new("invalid_tag", "Tags are three upper-case letters"))?;
            enemies.insert(tag.to_string());
        }
    }
    let max = match args.get("max_states") {
        None => DEFAULT_MAX_STATES,
        Some(v) => v
            .as_u64()
            .filter(|n| (1..=1100).contains(n))
            .ok_or_else(|| Error::new("invalid_arguments", "max_states must be 1..1100"))?
            as usize,
    };
    let mut states = Vec::new();
    if let Some(list) = args.get("states") {
        let list = list
            .as_array()
            .filter(|l| l.len() <= MAX_ASKED_STATES)
            .ok_or_else(|| {
                Error::new("invalid_arguments", "states must list at most 64 state ids")
            })?;
        for id in list {
            let id = id
                .as_i64()
                .filter(|n| (1..=i64::from(i32::MAX)).contains(n))
                .ok_or_else(|| Error::new("invalid_arguments", "states are positive state ids"))?;
            if !states.contains(&(id as i32)) {
                states.push(id as i32);
            }
        }
    }
    Ok((enemies, max, states))
}

pub(super) fn wars(process: &dyn Process, dir: &Path, args: &Map<String, Value>) -> Result<Value> {
    let (enemies, max_states, asked) = parse_args(args)?;
    let started = Instant::now();
    let snap = read(process, snapshot)?;
    let graph = adjacency(dir);
    let fronts = front_adjacency(dir);
    let names: HashMap<i32, String> = super::states::names(dir)
        .map(|n| n.into_iter().collect())
        .unwrap_or_default();
    let graph_ref = match &fronts {
        Ok(g) => Ok(g.as_ref()),
        Err(e) => Err(format!("{}: {}", e.code, e.message)),
    };
    let mut parts = Map::new();
    let mut lap = Instant::now();
    let mut part = |name: &str, parts: &mut Map<String, Value>| {
        parts.insert(
            name.into(),
            json!((lap.elapsed().as_secs_f64() * 10000.0).round() / 10.0),
        );
        lap = Instant::now();
    };
    part("snapshot", &mut parts);
    let (stage_b, war_list_held) = war_list(process, &snap);
    parts.insert("war_list_held".into(), json!(war_list_held));
    part("war_list", &mut parts);
    let (war_enemies, wars_value) = match &stage_b {
        Ok(w) => (Some(&w.enemies), Ok(&w.json)),
        Err(e) => (None, Err(format!("{}: {}", e.code, e.message))),
    };
    // the enemies' divisions on our borders (each enemy's own division list, as the own read)
    let enemy_tags: BTreeSet<String> = war_enemies.cloned().unwrap_or_default();
    // c10: every border neighbour too, at war or not (seat C's border check reads its divisions there)
    let mut foreign_tags = enemy_tags.clone();
    if let Ok(g) = &fronts {
        let ctl: HashMap<i32, &str> = snap
            .states
            .iter()
            .map(|s| (s.id, s.controller.as_str()))
            .collect();
        for s in snap.states.iter().filter(|s| s.controller == snap.player) {
            for n in g.get(&s.id).into_iter().flatten() {
                if let Some(c) = ctl.get(n).filter(|c| !c.is_empty() && **c != snap.player) {
                    foreign_tags.insert((*c).to_string());
                }
            }
        }
    }
    // the controllers of the states the caller asks about (a landing target across the sea): their divisions
    // are read for the seen count there only
    let target_tags: BTreeSet<String> = snap
        .states
        .iter()
        .filter(|s| {
            asked.contains(&s.id) && !s.controller.is_empty() && s.controller != snap.player
        })
        .map(|s| s.controller.clone())
        .collect();
    let seen_tags: BTreeSet<String> = foreign_tags.union(&target_tags).cloned().collect();
    let foreign = read(process, |r, image| {
        foreign_divisions(r, image, &foreign_tags)
    })
    .map_err(|e| format!("{}: {}", e.code, e.message));
    part("foreign", &mut parts);
    // live F26: the divisions the player's map shows, per tag (division, state, province)
    let seen = read(process, |r, image| {
        let w = super::diplomacy_state::world(r, image)?;
        let mut places: BTreeMap<String, Vec<(u64, i32, i32)>> = BTreeMap::new();
        for tag in &seen_tags {
            let Ok(index) = super::diplomacy_state::tag_index_of(r, image, tag) else {
                continue;
            };
            if let Some(&country) = w.country_of.get(&index) {
                places.insert(
                    tag.clone(),
                    super::armies::division_places_of(r, image, country)?,
                );
            }
        }
        Ok(places)
    })
    .and_then(|places| {
        let neighbours = province_neighbours(dir)?;
        let provinces_of = if asked.is_empty() {
            BTreeMap::new()
        } else {
            provinces_of_states(&province_states(dir)?, &asked)
        };
        let mut ask: BTreeSet<i32> = BTreeSet::new();
        for &p in places
            .values()
            .flatten()
            .map(|(_, _, p)| p)
            .chain(provinces_of.values().flatten())
        {
            ask.insert(p);
            ask.extend(neighbours.get(&p).into_iter().flatten().copied());
        }
        let ask: Vec<i32> = ask.into_iter().collect();
        let ours: BTreeSet<i32> = read(process, |r, i| {
            super::states::province_controllers(r, i, &ask)
        })?
        .into_iter()
        .filter(|(_, c)| *c == snap.player)
        .map(|(p, _)| p)
        .collect();
        let controls = |p: i32| ours.contains(&p);
        let enemy_places: Vec<(u64, i32, i32)> = places
            .iter()
            .filter(|(t, _)| enemy_tags.contains(*t))
            .flat_map(|(_, v)| v.iter().copied())
            .collect();
        let per_tag: BTreeMap<String, BTreeMap<i32, usize>> = places
            .iter()
            .map(|(t, v)| (t.clone(), seen_per_state(v, &controls, &neighbours)))
            .collect();
        let counted: BTreeMap<String, Vec<(u64, i32, i32)>> = places
            .iter()
            .filter(|(t, _)| enemy_tags.contains(*t) || target_tags.contains(*t))
            .map(|(t, v)| (t.clone(), v.clone()))
            .collect();
        let states_seen = (!asked.is_empty())
            .then(|| seen_in_states(&asked, &provinces_of, &counted, &controls, &neighbours));
        Ok((
            seen_per_state(&enemy_places, &controls, &neighbours),
            seen_where(&enemy_places, &controls, &neighbours),
            per_tag,
            states_seen,
        ))
    })
    .map_err(|e| format!("{}: {}", e.code, e.message));
    part("seen", &mut parts);
    let seen_at = crate::game::snapshot(process)
        .ok()
        .map(|v| v["date"]["text"].clone())
        .unwrap_or(Value::Null);
    let mut out = analyse(&Input {
        player: &snap.player,
        states: &snap.states,
        divisions: &snap.divisions,
        in_transit: snap.in_transit,
        adjacency: graph_ref,
        names: &names,
        caller_enemies: &enemies,
        war_enemies,
        wars: wars_value,
        max_states,
        foreign: foreign.as_ref().map_err(Clone::clone),
        foreign_seen: seen.as_ref().map(|(_, _, t, _)| t).map_err(Clone::clone),
        seen: seen.as_ref().map(|(m, _, _, _)| m).map_err(Clone::clone),
        seen_at,
    });
    let capital = match &graph {
        Ok(g) => {
            let capital = capitals(dir).get(&snap.player).copied();
            Ok(capital_land(&snap.player, &snap.states, g, capital))
        }
        Err(e) => Err(format!("{}: {}", e.code, e.message)),
    };
    // c10: the ledger's estimate of each border neighbour's army (the part the map does not show)
    let ids: HashMap<String, i32> = read(process, |r, image| {
        Ok(foreign_tags
            .iter()
            .filter_map(|t| {
                super::diplomacy_state::tag_index_of(r, image, t)
                    .ok()
                    .map(|i| (t.clone(), i))
            })
            .collect())
    })
    .unwrap_or_default();
    super::inproc_intel::attach_borders(&mut out, &ids);
    part("rest", &mut parts);
    finish(
        &mut out,
        capital,
        seen.as_ref().ok().map(|(_, at, _, _)| at),
        started.elapsed().as_secs_f64() * 1000.0,
    );
    if !asked.is_empty() {
        match &seen {
            Ok((_, _, _, Some(v))) => out["states_seen"] = v.clone(),
            Ok(_) => out["states_seen"] = Value::Null,
            Err(e) => {
                out["states_seen"] = Value::Null;
                out["states_seen_reason"] = json!(e);
            }
        }
    }
    // where the read's time went (snapshot, war list, foreign divisions, seen divisions, the rest), per call
    out["freshness"]["parts_ms"] = Value::Object(parts);
    Ok(out)
}

/// The war list kept between reads: its key and game day, and what `player_wars` answered with the ledger's estimates.
struct HeldWars {
    key: u64,
    day: Option<i32>,
    json: Value,
    enemies: BTreeSet<String>,
}
static HELD_WARS: Mutex<Option<HeldWars>> = Mutex::new(None);

/// The key the war list is kept on (pure): the player's own war relations, every state's controller (surrender
/// progress moves with the land held) and the write count.
fn war_list_key(own_wars: u64, states: &[StateRow], writes: u64) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    own_wars.hash(&mut h);
    writes.hash(&mut h);
    for s in states {
        (s.id, &s.controller).hash(&mut h);
    }
    h.finish()
}

/// Pure: whether a held war list answers for `key` on game day `day`.
fn war_list_keeps(held: Option<(u64, Option<i32>)>, key: u64, day: Option<i32>) -> bool {
    day.is_some() && held == Some((key, day))
}

/// The player's wars with the ledger's estimates (the wars of every country walked for the war picture and the
/// goals: the part of the read that changes only when a war is declared, joined or ended, or land changes hands).
/// Kept while its key holds within one game day; read again at the day's turn, and when the key held across it the
/// new read is compared with the kept one (a `[consistency]` row: each difference is a fact the key does not cover).
fn war_list(
    process: &dyn Process,
    snap: &Snapshot,
) -> (Result<super::diplomacy_state::PlayerWars>, bool) {
    let key = super::diplomacy_state::own_war_key(process)
        .ok()
        .map(|own| war_list_key(own, &snap.states, crate::image::write_epoch()));
    let hour = crate::game::date_raw(process).ok();
    let day = hour.map(|h| h.div_euclid(24));
    let mut held = HELD_WARS.lock().unwrap_or_else(|p| p.into_inner());
    if let (Some(k), Some(h)) = (key, held.as_ref()) {
        if war_list_keeps(Some((h.key, h.day)), k, day) {
            let mut w = super::diplomacy_state::PlayerWars {
                enemies: h.enemies.clone(),
                json: h.json.clone(),
            };
            drop(held);
            // the ledger's estimates and intel levels move every hour: read fresh onto the kept list
            super::inproc_intel::attach_wars(&mut w.json);
            return (Ok(w), true);
        }
    }
    let mut fresh = super::diplomacy_state::player_wars(process);
    match (&fresh, key) {
        (Ok(w), Some(k)) => {
            if let Some(h) = held.as_ref().filter(|h| h.key == k) {
                let (n, paths) = crate::image_route::json_differences(&h.json, &w.json);
                eprintln!(
                    "[consistency] {}",
                    json!({"hour": hour, "section": "wars.war_list", "kept_days": day.zip(h.day).map(|(d, e)| d - e),
                        "differences": n, "fault": n > 0, "paths": paths})
                );
            }
            *held = Some(HeldWars {
                key: k,
                day,
                json: w.json.clone(),
                enemies: w.enemies.clone(),
            });
        }
        _ => *held = None,
    }
    drop(held);
    // F73: the intelligence ledger's own estimate and intel levels per enemy (the player's view, in-process read),
    // attached after the list is held: the held list is only what its key covers
    if let Ok(w) = fresh.as_mut() {
        super::inproc_intel::attach_wars(&mut w.json);
    }
    (fresh, false)
}

/// c10 step 4 (hoi4_province_controllers): the controller of each asked province and, with `neighbours`, of each
/// land neighbour (the map's own colours: what the player sees). Province ids 1..65535, at most 2048.
pub(super) fn province_controllers_read(
    process: &dyn Process,
    dir: &Path,
    provinces: &[i32],
    with_neighbours: bool,
) -> Result<Value> {
    let started = Instant::now();
    let neighbours = if with_neighbours {
        Some(province_neighbours(dir)?)
    } else {
        None
    };
    let mut ask: BTreeSet<i32> = provinces.iter().copied().collect();
    if let Some(n) = &neighbours {
        for p in provinces {
            ask.extend(n.get(p).into_iter().flatten().copied());
        }
    }
    let ask: Vec<i32> = ask.into_iter().collect();
    let read_back = read(process, |r, i| {
        super::states::province_controllers_or_none(r, i, &ask)
    })?;
    let uncontrolled: Vec<i32> = read_back
        .iter()
        .filter(|(_, t)| t.is_none())
        .map(|(p, _)| *p)
        .collect();
    let ctl: BTreeMap<i32, String> = read_back
        .into_iter()
        .filter_map(|(p, t)| t.map(|t| (p, t)))
        .collect();
    let mut out = province_controllers_json(provinces, &ctl, neighbours.as_deref(), started);
    with_uncontrolled(&mut out, &uncontrolled);
    Ok(out)
}

/// (pure) provinces read with no controller (seas, lakes, wasteland) are listed apart and never
/// counted unread.
fn with_uncontrolled(out: &mut Value, uncontrolled: &[i32]) {
    if let Some(unread) = out["unread"].as_array_mut() {
        unread.retain(|p| {
            p.as_i64()
                .is_none_or(|p| !uncontrolled.contains(&(p as i32)))
        });
    }
    out["no_controller"] = json!(uncontrolled);
}

/// (pure) the answer: {controllers: {province: tag}, neighbours: {province: [neighbour ids]}, unread: [ids]}.
fn province_controllers_json(
    provinces: &[i32],
    ctl: &BTreeMap<i32, String>,
    neighbours: Option<&HashMap<i32, Vec<i32>>>,
    started: Instant,
) -> Value {
    let controllers: Map<String, Value> =
        ctl.iter().map(|(p, t)| (p.to_string(), json!(t))).collect();
    let mut unread: Vec<i32> = provinces
        .iter()
        .copied()
        .filter(|p| !ctl.contains_key(p))
        .collect();
    let mut out = json!({"controllers": controllers});
    if let Some(n) = neighbours {
        let rows: Map<String, Value> = provinces
            .iter()
            .map(|p| (p.to_string(), json!(n.get(p).cloned().unwrap_or_default())))
            .collect();
        for p in provinces {
            unread.extend(
                n.get(p)
                    .into_iter()
                    .flatten()
                    .filter(|q| !ctl.contains_key(q)),
            );
        }
        out["neighbours"] = Value::Object(rows);
    }
    unread.sort_unstable();
    unread.dedup();
    out["unread"] = json!(unread);
    out["elapsed_ms"] = json!((started.elapsed().as_secs_f64() * 1000.0 * 10.0).round() / 10.0);
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_war_list_is_kept_within_a_game_day_on_its_wars_land_and_writes() {
        use super::{war_list_keeps, war_list_key, StateRow};
        let row = |id: i32, c: &str| StateRow {
            id,
            owner: "A".into(),
            controller: c.into(),
        };
        let states = vec![row(1, "A"), row(2, "B")];
        let k = war_list_key(7, &states, 3);
        assert!(war_list_keeps(Some((k, Some(40))), k, Some(40)));
        assert!(
            !war_list_keeps(Some((k, Some(40))), k, Some(41)),
            "read again at the day's turn"
        );
        assert!(
            !war_list_keeps(Some((k, None)), k, None),
            "no game day: the list is read"
        );
        assert_ne!(war_list_key(8, &states, 3), k, "a war declared or ended");
        assert_ne!(war_list_key(7, &states, 4), k, "an order of ours");
        assert_ne!(
            war_list_key(7, &[row(1, "A"), row(2, "A")], 3),
            k,
            "a state changed hands"
        );
    }

    /// Pinned from a recorded war day on 1.20.2.0 (raw answer, fixtures/wars_war_day.json): the
    /// read is not empty at war. `wars` is an object whose `wars` list holds one entry per enemy
    /// with its surrender progress; a reader that walks the top-level `wars` as a list finds
    /// nothing (the battery's daily sidecar did, and logged "wars": [] every day). The contact
    /// the unit lane calls `touch` is held: Alsace-Lorraine (28) touches own 978, Poznan (86)
    /// touches own 68.
    #[test]
    fn a_recorded_war_day_answer_holds_wars_surrender_and_contact() {
        use crate::exec_units::core_draft::Picture;
        use crate::exec_units::world::{TemplateBook, World};
        let f: Value = serde_json::from_str(include_str!("fixtures/wars_war_day.json")).unwrap();
        let mut b = f["answer"].clone();
        assert!(b["wars"].is_object(), "wars is an object, not a list");
        let list = b["wars"]["wars"].as_array().unwrap();
        assert_eq!(list.len(), 16);
        let pol = list.iter().find(|w| w["enemy"]["tag"] == "POL").unwrap();
        assert_eq!(pol["enemy_surrender_progress"].as_f64(), Some(0.0));
        assert_eq!(pol["enemy_surrender_progress_limit"].as_f64(), Some(0.8));
        assert_eq!(pol["land_front"], json!(true));
        // the unit lane's world from this answer
        let pic = Picture::from_bodies(
            1,
            &[("clock", json!({"player": "GER"})), ("wars", b.clone())],
            &[],
        );
        let w = World::from_picture(&pic, &TemplateBook::default(), &json!({}));
        assert!(w.touch.get(&28).is_some_and(|t| t.contains(&978)));
        assert!(w.touch.get(&86).is_some_and(|t| t.contains(&68)));
        assert!(w.enemies.contains("POL") && w.enemies.contains("FRA"));
        // per-enemy contact and sides on every war entry
        let held: Vec<Value> = b["enemy_held_adjacent_states"].as_array().unwrap().clone();
        per_enemy_contact(&mut b, &held);
        let list = b["wars"]["wars"].as_array().unwrap();
        let pol = list.iter().find(|w| w["enemy"]["tag"] == "POL").unwrap();
        let rows = pol["enemy_held_adjacent_states"].as_array().unwrap();
        assert!(rows.iter().any(|r| r["state_id"] == 86
            && r["adjacent_own_states"]
                .as_array()
                .unwrap()
                .contains(&json!(68))));
        assert!(rows.iter().all(|r| r["state_id"] != 28));
        let fra = list.iter().find(|w| w["enemy"]["tag"] == "FRA").unwrap();
        assert_eq!(fra["enemy_held_adjacent_states"][0]["state_id"], 28);
        let eng = list.iter().find(|w| w["enemy"]["tag"] == "ENG").unwrap();
        assert_eq!(eng["enemy_held_adjacent_states"], json!([]));
        let allies: Vec<Value> = b["wars"]["allies_at_war"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["tag"].clone())
            .collect();
        assert_eq!(
            pol["participants"]["ours"],
            json!([json!("GER")].into_iter().chain(allies).collect::<Vec<_>>())
        );
        assert!(pol["participants"]["theirs"]
            .as_array()
            .unwrap()
            .contains(&json!("POL")));
    }

    #[test]
    fn province_controllers_answer_names_neighbours_and_unread() {
        let ctl: BTreeMap<i32, String> = [(1, "GER".to_string()), (2, "POL".to_string())]
            .into_iter()
            .collect();
        let n: HashMap<i32, Vec<i32>> = [(1, vec![2, 3])].into_iter().collect();
        let v = province_controllers_json(&[1], &ctl, Some(&n), Instant::now());
        assert_eq!(v["controllers"]["2"], "POL");
        assert_eq!(v["neighbours"]["1"], json!([2, 3]));
        assert_eq!(v["unread"], json!([3]));
    }

    #[test]
    fn a_neighbour_no_country_controls_is_listed_apart_not_unread() {
        // a coastal province's sea zone reads controller index 0: answered, never a refusal
        let ctl: BTreeMap<i32, String> = [(1, "GER".to_string())].into_iter().collect();
        let n: HashMap<i32, Vec<i32>> = [(1, vec![2, 3])].into_iter().collect();
        let mut v = province_controllers_json(&[1], &ctl, Some(&n), Instant::now());
        with_uncontrolled(&mut v, &[2]);
        assert_eq!(v["unread"], json!([3]));
        assert_eq!(v["no_controller"], json!([2]));
    }

    #[test]
    fn seen_enemy_divisions_count_only_what_the_map_shows_per_state() {
        // live F26 (10 Dec): six Polish divisions in 763 next to our provinces read 6; an empty lost state 0
        let n: HashMap<i32, Vec<i32>> = [(281, vec![100]), (348, vec![281]), (900, vec![901])]
            .into_iter()
            .collect();
        let mut places: Vec<(u64, i32, i32)> = (0..6).map(|d| (d, 763, 281)).collect();
        places.push((9, 85, 900));
        // the same division listed twice counts once
        places.push((0, 763, 281));
        let m = seen_per_state(&places, &|p| p == 100, &n);
        assert_eq!(m.get(&763), Some(&6));
        assert_eq!(seen_where(&places, &|p| p == 100, &n)[&763][&281], 6);
        assert_eq!(m.get(&85), None); // behind the fog line: not counted
    }

    use super::*;

    fn bmp(width: usize, rows_top_down: &[&[u32]]) -> Vec<u8> {
        let h = rows_top_down.len();
        let stride = (width * 3).div_ceil(4) * 4;
        let mut out = vec![0u8; 54 + stride * h];
        out[..2].copy_from_slice(b"BM");
        out[10..14].copy_from_slice(&54u32.to_le_bytes());
        out[14..18].copy_from_slice(&40u32.to_le_bytes());
        out[18..22].copy_from_slice(&(width as u32).to_le_bytes());
        out[22..26].copy_from_slice(&(h as u32).to_le_bytes());
        out[26..28].copy_from_slice(&1u16.to_le_bytes());
        out[28..30].copy_from_slice(&24u16.to_le_bytes());
        // BMP stores the bottom row first.
        for (y, row) in rows_top_down.iter().rev().enumerate() {
            for (x, c) in row.iter().enumerate() {
                let o = 54 + y * stride + x * 3;
                out[o] = (c & 0xff) as u8;
                out[o + 1] = ((c >> 8) & 0xff) as u8;
                out[o + 2] = ((c >> 16) & 0xff) as u8;
            }
        }
        out
    }

    const A: u32 = 0x010000;
    const B: u32 = 0x020000;
    const C: u32 = 0x030000;
    const SEA: u32 = 0x000100;
    const LAKE: u32 = 0x000200;

    fn defs() -> HashMap<u32, (i32, bool)> {
        parse_definition(
            "0;0;0;0;land;false;unknown;0\n1;1;0;0;land;false;plains;1\n2;2;0;0;land;false;forest;1\n3;3;0;0;land;false;hills;1\n4;0;1;0;sea;true;ocean;0\n5;0;2;0;lake;false;lakes;0\nbad\n",
        )
    }

    #[test]
    fn definition_maps_colours_and_land_flag() {
        let d = defs();
        assert_eq!(d[&A], (1, true));
        assert_eq!(d[&SEA], (4, false));
        assert_eq!(d[&LAKE], (5, false));
    }

    #[test]
    fn land_edges_use_horizontal_and_vertical_contact_only() {
        // A|B on top, C below B only, sea below A, lake right of C.
        let image = bmp(3, &[&[A, A, B], &[SEA, C, B], &[SEA, SEA, LAKE]]);
        let edges = land_edges(&image, &defs()).unwrap();
        // A-B (row 0), A-C (vertical at x=1), B-C (row 1). Sea and lake never count.
        assert_eq!(
            edges.into_iter().collect::<Vec<_>>(),
            vec![(1, 2), (1, 3), (2, 3)]
        );
    }

    #[test]
    fn diagonal_contact_is_not_adjacency() {
        let image = bmp(2, &[&[A, SEA], &[SEA, B]]);
        assert!(land_edges(&image, &defs()).unwrap().is_empty());
    }

    #[test]
    fn rows_are_padded_to_four_bytes() {
        // width 3 -> stride 12 (9 data + 3 pad); a wrong stride would misread.
        let image = bmp(3, &[&[A, B, B], &[A, A, B]]);
        let edges = land_edges(&image, &defs()).unwrap();
        assert_eq!(edges.into_iter().collect::<Vec<_>>(), vec![(1, 2)]);
    }

    #[test]
    fn rejects_bad_bitmaps() {
        assert_eq!(
            land_edges(b"nope", &defs()).unwrap_err().code,
            "map_data_unavailable"
        );
        let mut image = bmp(2, &[&[A, B]]);
        image[28] = 8; // 8 bpp
        assert!(land_edges(&image, &defs()).is_err());
        let mut image = bmp(2, &[&[A, B]]);
        image.truncate(58);
        assert!(land_edges(&image, &defs()).is_err());
    }

    #[test]
    fn fold_drops_same_state_and_stateless_provinces() {
        let edges: BTreeSet<(i32, i32)> = [(1, 2), (1, 3), (2, 9)].into_iter().collect();
        let state_of: HashMap<i32, i32> = [(1, 10), (2, 10), (3, 11)].into_iter().collect();
        let adj = fold_states(&edges, &state_of);
        assert_eq!(adj[&10], BTreeSet::from([11]));
        assert_eq!(adj[&11], BTreeSet::from([10]));
        assert_eq!(adj.len(), 2);
    }

    // --- analysis fixtures ------------------------------------------------

    fn row(id: i32, owner: &str, controller: &str) -> StateRow {
        StateRow {
            id,
            owner: owner.into(),
            controller: controller.into(),
        }
    }

    #[test]
    fn capital_land_follows_own_controlled_land_from_the_capital() {
        // GER 1,2 | POL 3 | FRA 4 | GER 5: 5 is cut off from the capital 1
        let states = [
            row(1, "GER", "GER"),
            row(2, "GER", "GER"),
            row(3, "POL", "POL"),
            row(4, "FRA", "FRA"),
            row(5, "GER", "GER"),
        ];
        let v = capital_land("GER", &states, &adjacency_fixture(), Some(1));
        assert_eq!(v["states"], json!([1, 2]));
        assert_eq!(v["basis"], "capital");
        // occupied POL 3 joins the land route; 5 is still apart (FRA 4)
        let taken = [
            row(1, "GER", "GER"),
            row(2, "GER", "GER"),
            row(3, "POL", "GER"),
            row(4, "FRA", "FRA"),
            row(5, "GER", "GER"),
        ];
        assert_eq!(
            capital_land("GER", &taken, &adjacency_fixture(), Some(1))["states"],
            json!([1, 2, 3])
        );
        // capital unknown: the largest own area
        let v = capital_land("GER", &taken, &adjacency_fixture(), None);
        assert_eq!(v["states"], json!([1, 2, 3]));
        assert_eq!(v["basis"], "largest_own_area");
    }

    /// 1-2-3-4 chain: GER 1,2 | POL 3 | FRA 4 ; plus GER 5 touching FRA 4 only.
    fn adjacency_fixture() -> Adjacency {
        let mut a: Adjacency = BTreeMap::new();
        for (x, y) in [(1, 2), (2, 3), (3, 4), (4, 5)] {
            a.entry(x).or_default().insert(y);
            a.entry(y).or_default().insert(x);
        }
        a
    }

    fn run(
        states: &[StateRow],
        divisions: &[(i32, usize)],
        enemies: &[&str],
        adj: std::result::Result<&Adjacency, String>,
        max: usize,
    ) -> Value {
        let divisions: BTreeMap<i32, usize> = divisions.iter().copied().collect();
        let names: HashMap<i32, String> = [(2, "Border".to_string())].into_iter().collect();
        let enemies: BTreeSet<String> = enemies.iter().map(|s| s.to_string()).collect();
        analyse(&Input {
            player: "GER",
            states,
            divisions: &divisions,
            in_transit: 2,
            adjacency: adj,
            names: &names,
            caller_enemies: &enemies,
            war_enemies: None,
            wars: Err("test".to_string()),
            max_states: max,
            foreign: Err("test".to_string()),
            foreign_seen: Err("test".to_string()),
            seen: Err("test".to_string()),
            seen_at: Value::Null,
        })
    }

    fn codes(v: &Value) -> Vec<String> {
        v["alerts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["code"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn peaceful_borders_are_listed_but_raise_no_alert() {
        let adj = adjacency_fixture();
        let states = [
            row(1, "GER", "GER"),
            row(2, "GER", "GER"),
            row(3, "POL", "POL"),
            row(4, "FRA", "FRA"),
            row(5, "GER", "GER"),
        ];
        let v = run(&states, &[], &[], Ok(&adj), 50);
        assert_eq!(v["wars"], Value::Null);
        assert_eq!(v["wars_reason"], "test");
        assert_eq!(v["enemies_source"], "none");
        assert_eq!(v["own_divisions_in_transit"], 2);
        let b = v["borders"].as_array().unwrap();
        assert_eq!(b.len(), 2);
        let pol = b.iter().find(|x| x["neighbour_tag"] == "POL").unwrap();
        assert_eq!(pol["own_border_states"], json!([2]));
        assert_eq!(pol["neighbour_states"], json!([3]));
        assert_eq!(pol["covered"], false);
        assert_eq!(pol["heuristic"], true);
        assert_eq!(pol["hostile"], false);
        assert!(codes(&v).is_empty());
        assert_eq!(v["threatened_own_states"], json!([]));
    }

    #[test]
    fn caller_supplied_enemy_makes_uncovered_border_an_alert() {
        let adj = adjacency_fixture();
        let states = [
            row(1, "GER", "GER"),
            row(2, "GER", "GER"),
            row(3, "POL", "POL"),
            row(4, "FRA", "FRA"),
            row(5, "GER", "GER"),
        ];
        let v = run(&states, &[(1, 5)], &["POL"], Ok(&adj), 50);
        assert_eq!(v["enemies_source"], "caller");
        // Divisions stand in state 1, not in the border state 2.
        let pol = &v["borders"][0];
        assert_eq!(pol["neighbour_tag"], "POL");
        assert_eq!(pol["hostile"], true);
        assert_eq!(pol["covered"], false);
        assert_eq!(pol["own_divisions_in_border_states"], 0);
        assert_eq!(pol["uncovered_own_border_states"], json!([2]));
        let c = codes(&v);
        assert!(c.contains(&"border_uncovered".to_string()));
        assert!(c.contains(&"threatened_state_undefended".to_string()));
        let alert = v["alerts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["code"] == "border_uncovered")
            .unwrap();
        assert_eq!(alert["fix"]["tool"], "hoi4_army_move");
        assert_eq!(alert["fix"]["args_hint"]["state_id"], 2);
        assert_eq!(v["threatened_own_states"][0]["state_id"], 2);
        assert_eq!(v["threatened_own_states"][0]["name"], "Border");
        assert_eq!(v["enemy_held_adjacent_states"][0]["state_id"], 3);
        assert_eq!(
            v["enemy_held_adjacent_states"][0]["adjacent_own_states"],
            json!([2])
        );
    }

    #[test]
    fn a_division_in_a_border_state_covers_it() {
        let adj = adjacency_fixture();
        let states = [
            row(1, "GER", "GER"),
            row(2, "GER", "GER"),
            row(3, "POL", "POL"),
        ];
        let v = run(&states, &[(2, 3)], &["POL"], Ok(&adj), 50);
        assert_eq!(v["borders"][0]["covered"], true);
        assert_eq!(v["borders"][0]["own_divisions_in_border_states"], 3);
        assert!(codes(&v).is_empty());
        assert_eq!(v["threatened_own_states"][0]["defended"], true);
    }

    #[test]
    fn occupation_marks_the_occupier_hostile_and_alerts() {
        let adj = adjacency_fixture();
        // GER owns state 2 but FRA controls it; ally-looking POL holds state 3.
        let states = [
            row(1, "GER", "GER"),
            row(2, "GER", "FRA"),
            row(3, "POL", "POL"),
            row(4, "FRA", "FRA"),
        ];
        let v = run(&states, &[], &[], Ok(&adj), 50);
        assert_eq!(v["enemies_source"], "occupation_proxy");
        assert_eq!(v["hostile_tags"][0]["tag"], "FRA");
        assert_eq!(v["occupied_own_states"][0]["state_id"], 2);
        assert_eq!(v["occupied_own_states"][0]["controller"], "FRA");
        // live F26: not read -> null, never 0
        assert_eq!(v["occupied_own_states"][0]["enemy_divisions"], Value::Null);
        let c = codes(&v);
        assert!(c.contains(&"own_state_occupied".to_string()));
        // State 1 touches FRA-held state 2 with no division.
        assert!(c.contains(&"border_uncovered".to_string()));
        assert_eq!(v["borders"][0]["neighbour_tag"], "FRA");
        assert_eq!(v["borders"][0]["own_border_states"], json!([1]));
    }

    #[test]
    fn adjacency_failure_keeps_occupation_and_says_why() {
        let states = [row(1, "GER", "GER"), row(2, "GER", "FRA")];
        let v = run(&states, &[], &[], Err("map_data_unavailable: x".into()), 50);
        assert_eq!(v["borders"], Value::Null);
        assert_eq!(v["borders_reason"], "map_data_unavailable: x");
        assert_eq!(v["occupied_own_states"].as_array().unwrap().len(), 1);
        assert_eq!(codes(&v), vec!["own_state_occupied"]);
    }

    #[test]
    fn lists_are_capped_and_flagged() {
        let adj = adjacency_fixture();
        let states = [
            row(1, "GER", "FRA"),
            row(2, "GER", "FRA"),
            row(3, "GER", "FRA"),
        ];
        let v = run(&states, &[], &[], Ok(&adj), 2);
        assert_eq!(v["occupied_own_states"].as_array().unwrap().len(), 2);
        assert_eq!(v["occupied_own_states_truncated"], true);
    }

    #[test]
    fn war_relation_enemies_are_hostile_and_reported() {
        let states = [row(1, "GER", "GER"), row(2, "POL", "POL")];
        let adj: Adjacency = [(1, BTreeSet::from([2])), (2, BTreeSet::from([1]))]
            .into_iter()
            .collect();
        let divisions: BTreeMap<i32, usize> = BTreeMap::new();
        let names: HashMap<i32, String> = HashMap::new();
        let none = BTreeSet::new();
        let war = BTreeSet::from(["POL".to_string()]);
        let wars = json!({"at_war":true,"count":1});
        // two Polish divisions in the border state 2, one deep inside Poland (state 9)
        let foreign: BTreeMap<String, BTreeMap<i32, usize>> = BTreeMap::from([
            ("POL".to_string(), BTreeMap::from([(2, 2), (9, 1)])),
            // an ally's three divisions standing in the Polish border state
            ("FRA".to_string(), BTreeMap::from([(2, 3)])),
        ]);
        // what the map shows: one of the two Polish border divisions, the three French
        let seen_map: BTreeMap<String, BTreeMap<i32, usize>> = BTreeMap::from([
            ("POL".to_string(), BTreeMap::from([(2, 1)])),
            ("FRA".to_string(), BTreeMap::from([(2, 3)])),
        ]);
        let v = analyse(&Input {
            player: "GER",
            states: &states,
            divisions: &divisions,
            in_transit: 0,
            adjacency: Ok(&adj),
            names: &names,
            caller_enemies: &none,
            war_enemies: Some(&war),
            wars: Ok(&wars),
            max_states: 10,
            foreign: Ok(&foreign),
            foreign_seen: Ok(&seen_map),
            seen: Err("test".to_string()),
            seen_at: Value::Null,
        });
        assert_eq!(v["enemies_source"], "war_relations");
        assert_eq!(v["borders"][0]["neighbour_divisions_in_border_states"], 1);
        assert_eq!(v["borders"][0]["hostile_divisions_in_border_states"], 4);
        assert_eq!(
            v["borders"][0]["hidden_true"]["neighbour_divisions_in_border_states"],
            2
        );
        assert_eq!(
            v["borders"][0]["hidden_true"]["hostile_divisions_in_border_states"],
            5
        );
        assert_eq!(v["wars"]["count"], 1);
        assert_eq!(v["borders"][0]["hostile"], true);
        assert_eq!(v["borders"][0]["hostile_basis"][0], "war_relation");
    }

    #[test]
    fn a_war_against_an_enemy_without_land_reads_won_and_one_with_land_ongoing() {
        let states = [
            row(1, "GER", "GER"),
            row(2, "GER", "GER"),
            row(3, "CZE", "CZE"),
        ];
        let mut v = json!({"wars": {"at_war": true, "wars": [
            {"enemy": {"tag": "POL", "name": "Poland"}},
            {"enemy": {"tag": "CZE", "name": "Czechoslovakia"}}]}});
        war_results(&mut v, &states);
        assert!(v["wars"]["wars"][0]["result"]
            .as_str()
            .unwrap()
            .starts_with("WON: POL owns and controls no state"));
        assert!(v["wars"]["wars"][1]["result"]
            .as_str()
            .unwrap()
            .starts_with("ongoing"));
        assert_eq!(v["wars"]["wars_won"], json!(["POL"]));
        assert_eq!(v["wars"]["fighting"], json!(["CZE"]));
        // an enemy whose land does not touch ours (the Dutch exile's colonies): no land front
        let mut v = json!({"wars": {"wars": [
            {"enemy": {"tag": "HOL"}}, {"enemy": {"tag": "CZE"}}]},
            "borders": [{"neighbour_tag": "CZE", "neighbour_states": [3]}]});
        let states = [
            row(1, "GER", "GER"),
            row(3, "CZE", "CZE"),
            row(309, "HOL", "HOL"),
        ];
        war_results(&mut v, &states);
        land_fronts(&mut v);
        assert!(v["wars"]["wars"][0]["result"]
            .as_str()
            .unwrap()
            .starts_with("ongoing, no land front: HOL owns 1 and controls 1"));
        assert_eq!(v["wars"]["wars"][0]["land_front"], false);
        assert_eq!(v["wars"]["wars"][1]["land_front"], true);
        assert_eq!(v["wars"]["no_land_front"], json!(["HOL"]));
        // the game's capitulated flag decides first: a remnant across the sea is capitulated
        let mut v = json!({"wars": {"wars": [
            {"enemy": {"tag": "HOL"}, "enemy_capitulated": true},
            {"enemy": {"tag": "BEL"}, "enemy_capitulated": false}]},
            "borders": []});
        let states = [
            row(1, "GER", "GER"),
            row(309, "HOL", "HOL"),
            row(6, "BEL", "BEL"),
        ];
        war_results(&mut v, &states);
        land_fronts(&mut v);
        assert!(v["wars"]["wars"][0]["result"]
            .as_str()
            .unwrap()
            .starts_with("CAPITULATED: HOL"));
        assert_eq!(v["wars"]["capitulated"], json!(["HOL"]));
        assert_eq!(v["wars"]["wars_won"], json!(["HOL"]));
        assert_eq!(v["wars"]["fighting"], json!(["BEL"]));
        // occupied but still owning land: capitulated
        let states = [row(1, "GER", "GER"), row(3, "CZE", "GER")];
        let mut v = json!({"wars": {"wars": [{"enemy": {"tag": "CZE"}}]}});
        war_results(&mut v, &states);
        assert!(v["wars"]["wars"][0]["result"]
            .as_str()
            .unwrap()
            .contains("controls none of its 1 state(s)"));
    }

    #[test]
    fn asked_states_return_only_what_the_map_shows() {
        // state 1: provinces 10, 11 (10 borders our 5); state 2: province 20 across the sea; state 3: unknown file
        let mut state_of = HashMap::new();
        state_of.extend([(10, 1), (11, 1), (20, 2), (5, 9)]);
        let provinces_of = provinces_of_states(&state_of, &[1, 2, 3]);
        let neighbours: HashMap<i32, Vec<i32>> = [
            (10, vec![5, 11]),
            (11, vec![10]),
            (20, vec![]),
            (5, vec![10]),
        ]
        .into_iter()
        .collect();
        let controls = |p: i32| p == 5;
        let mut places = BTreeMap::new();
        // ENG: one in 10 (seen), one in 11 (hidden), two in 20 (hidden, across the sea); one division listed twice
        places.insert(
            "ENG".to_string(),
            vec![(1, 1, 10), (1, 1, 10), (2, 1, 11), (3, 2, 20), (4, 2, 20)],
        );
        let v = seen_in_states(&[1, 2, 3], &provinces_of, &places, &controls, &neighbours);
        let s1 = &v["states"]["1"];
        assert_eq!(s1["visibility"], "partial");
        assert_eq!(s1["enemy_divisions_seen"], 1);
        assert_eq!(s1["by_province"], json!({"10": 1}));
        assert_eq!(
            (s1["provinces"].as_u64(), s1["provinces_in_view"].as_u64()),
            (Some(2), Some(1))
        );
        let s2 = &v["states"]["2"];
        assert_eq!(s2["visibility"], "unknown");
        assert!(
            s2["enemy_divisions_seen"].is_null(),
            "no count for a state out of view"
        );
        assert_eq!(s2["by_tag"], json!({}));
        assert_eq!(v["states"]["3"]["visibility"], "unknown");
        // every province in view: the count is what the map shows
        let all = |p: i32| p == 5 || p == 11;
        let v = seen_in_states(&[1], &provinces_of, &places, &all, &neighbours);
        assert_eq!(v["states"]["1"]["visibility"], "seen");
        assert_eq!(v["states"]["1"]["enemy_divisions_seen"], 2);
    }

    #[test]
    fn arguments_are_validated() {
        let ok = json!({"enemies":["POL","FRA"],"max_states":10});
        let (e, m, s) = parse_args(ok.as_object().unwrap()).unwrap();
        assert_eq!((e.len(), m, s.len()), (2, 10, 0));
        let ok = json!({"states":[42, 7, 42]});
        assert_eq!(parse_args(ok.as_object().unwrap()).unwrap().2, vec![42, 7]);
        for bad in [
            json!({"enemies":["pol"]}),
            json!({"enemies":"POL"}),
            json!({"max_states":0}),
            json!({"max_states":5000}),
            json!({"states":[0]}),
            json!({"states":"42"}),
            json!({"states":(1..=65).collect::<Vec<i32>>()}),
        ] {
            assert!(parse_args(bad.as_object().unwrap()).is_err(), "{bad}");
        }
    }

    /// Manual check against the real install:
    /// `HOI4_GAME_DIR=... cargo test --release real_install -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_install_adjacency_prints_for_manual_comparison() {
        let dir = std::env::var("HOI4_GAME_DIR").expect("HOI4_GAME_DIR");
        let started = Instant::now();
        let adj = build_adjacency(Path::new(&dir)).unwrap();
        eprintln!(
            "states with neighbours: {} in {:?}",
            adj.len(),
            started.elapsed()
        );
        for id in [64, 10, 11, 16, 89, 87] {
            eprintln!("state {id}: {:?}", adj.get(&id));
        }
        assert!(adj.len() > 500);
        for (a, set) in &adj {
            for b in set {
                assert!(adj[b].contains(a), "asymmetric {a}-{b}");
            }
        }
    }

    #[test]
    fn c11n_straits_join_the_front_adjacency_canals_and_sea_provinces_do_not() {
        // 1.20.1 adjacencies.csv rows: the Great Belt (Zealand 3260 - Fyn 3325 through 2408),
        // the Kiel canal (a rule), a row whose end is no land province
        let text =
            "From;To;Type;Through;start_x;start_y;stop_x;stop_y;adjacency_rule_name;Comment\n\
            3260;3325;sea;2408;-1;-1;-1;-1;;Sjaelland-Fyn\n\
            2729;2408;sea;6257;2949;1598;2962;1612;KIEL_CANAL;Kiel\n\
            3325;9999;sea;2408;-1;-1;-1;-1;;not land\n\
            -1;-1;;-1;-1;-1;-1;-1;;\n";
        let land: BTreeSet<i32> = [3260, 3325, 2729, 2408].into_iter().collect();
        let edges = strait_edges(text, &land);
        assert_eq!(edges, BTreeSet::from([(3260, 3325)]));
        // folded to states: Zealand (37) borders Fyn (911)
        let state_of: HashMap<i32, i32> = [(3260, 37), (3325, 911)].into_iter().collect();
        let adj = fold_states(&edges, &state_of);
        assert!(adj[&911].contains(&37) && adj[&37].contains(&911));
    }
}
