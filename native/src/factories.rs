//! Factories of every country in one pass over the state list (Linux and Windows; on macOS
//! `hoi4_states` answers this per country).
//!
//! Two different numbers, never mixed: `owned` sums the building levels in the states a country
//! owns, as a save shows them, and `game_count` is the country's own count, as the script triggers
//! `num_of_civilian_factories` and its siblings return it (trade, subjects and occupation included).
//! Reads are batched: one per state, one per building list, one per building.
use crate::{
    construction, economy,
    error::{Error, Result},
    game,
    memory::{Reader, StringAbi},
    platform::Process,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

const STATE_LIMIT: usize = 4096;
const BUILDING_LIMIT: usize = 256;
/// CBuildingStatus: the array of the state's CBuilding objects. CBuilding: the level (low u16).
/// Both classes start with members of the same size in every build inspected.
const STATUS_BUILDINGS: u64 = 0x38;
const BUILDING_LEVEL: u64 = 0x40;
const KINDS: [(&str, usize); 3] = [
    ("industrial_complex", 0),
    ("arms_factory", 1),
    ("dockyard", 2),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Owned {
    states: u32,
    levels: [u32; 3],
}
fn at<const N: usize>(bytes: &[u8], offset: u64) -> [u8; N] {
    let o = offset as usize;
    bytes[o..o + N].try_into().unwrap()
}
fn word(bytes: &[u8], offset: u64) -> u64 {
    u64::from_le_bytes(at(bytes, offset))
}
fn number(bytes: &[u8], offset: u64) -> i32 {
    i32::from_le_bytes(at(bytes, offset))
}
fn torn() -> Error {
    Error::new("torn_read", "The state list changed during the read")
}
fn is_object(p: u64) -> bool {
    (0x10000..=0x7fff_ffff_0000).contains(&p) && p % 8 == 0
}

/// Owner tag index -> states and factory levels.
fn owned(
    process: &dyn Process,
    r: &Reader<'_>,
    base: u64,
    gs: u64,
) -> Result<BTreeMap<i32, Owned>> {
    let c = construction::layout(r);
    let states: Vec<u64> = r
        .pointer_array(gs + c.gs_states)?
        .into_iter()
        .filter(|p| *p != 0)
        .collect();
    if states.is_empty() || states.len() > STATE_LIMIT || !states.iter().all(|p| is_object(*p)) {
        return Err(Error::new("invalid_array", "Bounded state list required"));
    }
    let list = c.state_status + STATUS_BUILDINGS;
    let size = [
        c.state_owner + 4,
        c.state_controller + 4,
        c.state_id + 4,
        list + 16,
    ]
    .into_iter()
    .max()
    .unwrap() as usize;
    let heads = process.read_many(&states.iter().map(|p| (*p, size)).collect::<Vec<_>>())?;
    let mut out: BTreeMap<i32, Owned> = BTreeMap::new();
    let (mut lists, mut owners) = (Vec::new(), Vec::new());
    for head in &heads {
        if word(head, 0) != base + c.state_vtable {
            return Err(torn());
        }
        let owner = number(head, c.state_owner);
        let (data, capacity, count) = (
            word(head, list),
            number(head, list + 8),
            number(head, list + 12),
        );
        if count < 0 || count > capacity || count as usize > BUILDING_LIMIT {
            return Err(torn());
        }
        if owner <= 0 {
            continue;
        }
        out.entry(owner).or_default().states += 1;
        if count > 0 {
            lists.push((data, count as usize * 8));
            owners.push(owner);
        }
    }
    let mut buildings = Vec::new();
    for (owner, bytes) in owners.iter().zip(process.read_many(&lists)?) {
        for p in bytes.chunks_exact(8).map(|b| word(b, 0)) {
            if p != 0 {
                buildings.push((*owner, p));
            }
        }
    }
    let size = (c.building_template + 8).max(BUILDING_LEVEL + 2) as usize;
    let bodies = process.read_many(&buildings.iter().map(|b| (b.1, size)).collect::<Vec<_>>())?;
    let mut kinds: HashMap<u64, Option<usize>> = HashMap::new();
    for ((owner, _), body) in buildings.iter().zip(&bodies) {
        if word(body, 0) != base + c.building_vtable {
            return Err(torn());
        }
        let template = word(body, c.building_template);
        if template == 0 {
            continue;
        }
        let kind = match kinds.get(&template) {
            Some(kind) => *kind,
            None => {
                let key = r.string_bounded(template + c.template_key, 128)?;
                let kind = KINDS.iter().find(|(k, _)| *k == key).map(|(_, i)| *i);
                kinds.insert(template, kind);
                kind
            }
        };
        if let Some(kind) = kind {
            let level = i16::from_le_bytes(at(body, BUILDING_LEVEL));
            out.entry(*owner).or_default().levels[kind] += u32::try_from(level)
                .map_err(|_| Error::new("invalid_construction", "Negative building level"))?;
        }
    }
    // A wrong key offset would find no factory anywhere: that is a fault, not a world without industry.
    if !kinds.values().any(|k| k.is_some()) {
        return Err(Error::new(
            "invalid_construction",
            "No state building names a factory type",
        ));
    }
    Ok(out)
}

/// A tag's name; a country the game created during play has an index past the tag table (`?<index>`).
fn tag_name(r: &Reader<'_>, base: u64, tag: i32) -> Result<String> {
    let g = game::layout(r);
    let db = r.u64(base + g.tag_db_global)?;
    let (_, data, count) = r.array_header(db)?;
    if tag as usize >= count {
        return Ok(format!("?{tag}"));
    }
    let name = r.string_bounded(data + tag as u64 * g.tag_stride, 16)?;
    if name.len() != 3 || !name.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(Error::new("invalid_tag", "Unexpected tag name"));
    }
    Ok(name)
}

pub fn snapshot(process: &dyn Process) -> Result<Value> {
    let start = Instant::now();
    if process.string_abi() == StringAbi::LibCxx {
        return Err(Error::new(
            "unsupported_platform",
            "On macOS hoi4_states lists a country's states with their factories",
        ));
    }
    process.begin_snapshot()?;
    let r = Reader::new(process);
    let base = process.image_base();
    let context = game::context_from_reader(&r, base)?;
    let g = game::layout(&r);
    let gs = r.u64(base + g.gs_global)?;
    let mut countries = Vec::new();
    for (tag, o) in owned(process, &r, base, gs)? {
        let (_, production) = economy::production_of(&r, base, tag)?;
        let n = economy::factory_counts(&r, production)?;
        countries.push(json!({"tag":tag_name(&r,base,tag)?,"states":o.states,
            "owned":{"civilian":o.levels[0],"military":o.levels[1],"naval":o.levels[2]},
            "game_count":{"civilian":n.civilian,"military":n.military,"naval":n.naval}}));
    }
    if r.u64(base + g.gs_global)? != gs || game::context_from_reader(&r, base)? != context {
        return Err(torn());
    }
    process.check()?;
    countries.sort_by(|a, b| a["tag"].as_str().cmp(&b["tag"].as_str()));
    Ok(
        json!({"source":"native factories of every country","build_id":g.build_id,"player":context.player,
        "date":crate::calendar::decode(context.date_raw)?,"date_moved_during_read":false,
        "count":countries.len(),"countries":countries,"observation_paused_game":false,"input_authorized":false,
        "freshness":{"observed_unix_ms":SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis(),
            "elapsed_ms":start.elapsed().as_secs_f64()*1000.0}}),
    )
}
#[cfg(test)]
mod tests;
