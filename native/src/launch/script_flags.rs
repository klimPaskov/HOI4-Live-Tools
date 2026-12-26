//! `hoi4_flags`: the script flags and variables of one country, one state or the whole game. Reading only.
//!
//! The places come from the constructors of `CCountry`, `CState`, `CGameState`, `CFlagManager` and
//! `CVariables` in the Linux and the Windows executable of 1.20.3.0, and from the functions that write both
//! into a save. macOS has no reviewed places yet, so the tool is offered on Linux and Windows only.
use super::{allowed, diplomacy_state, states, units};
use crate::{
    calendar,
    error::{Error, Result},
    game,
    memory::{Reader, StringAbi},
    platform::Process,
};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

pub(super) const NAME: &str = "hoi4_flags";
const LIMIT: usize = 500;
/// Most flags or variable slots one owner may have before the read is refused as nonsense.
const BUDGET: usize = 65_536;
const NAME_LIMIT: usize = 512;

/// Where one build keeps them. `country`, `state` and `game` hold (flag manager, variables) pointers.
struct Places {
    flag: FlagRecord,
    token_names: u64,
    token_last: u64,
    country: (u64, u64),
    state: (u64, u64),
    game: (u64, u64),
    slots: u64,
    mask: u64,
    probes: u64,
}
const LINUX: Places = Places {
    flag: FlagRecord {
        size: 0x30,
        date: 0x18,
        value: 0x28,
        days: 0x2a,
    },
    token_names: 0x4a517c0,
    token_last: 0x4a517f8,
    country: (0x230, 0x218),
    state: (0x520, 0x7a8),
    game: (0x258, 0x960),
    slots: 0x10,
    mask: 0x1c,
    probes: 0x20,
};
const WINDOWS: Places = Places {
    flag: FlagRecord {
        size: 0x18,
        date: 0x10,
        value: 0x14,
        days: 0x16,
    },
    token_names: 0x37c0f90,
    token_last: 0x36f4e5c,
    country: (0x230, 0x218),
    state: (0x540, 0x7f8),
    game: (0x218, 0x910),
    slots: 0x18,
    mask: 0x24,
    probes: 0x28,
};
/// Windows bb4c writes a compact record. The token remains at the same position.
struct FlagRecord {
    size: usize,
    date: usize,
    value: usize,
    days: usize,
}
const FLAG_ARRAY: u64 = 0x8;
const FLAG_TOKEN: usize = 0x8;
/// One slot of the variable table: hash, distance (0: empty), name, value.
const SLOT_SIZE: usize = 0x30;
const SLOT_DISTANCE: usize = 0x4;
const SLOT_NAME: usize = 0x8;
const SLOT_VALUE: usize = 0x28;
const NAME_SIZE: u64 = 32;
/// Script numbers are 64-bit fixed point with five decimals.
const SCALE: f64 = 100_000.0;

fn places(r: &Reader<'_>) -> Result<&'static Places> {
    match r.string_abi() {
        StringAbi::LibStdCxx => Ok(&LINUX),
        StringAbi::Msvc => Ok(&WINDOWS),
        StringAbi::LibCxx => Err(Error::new(
            "layout_unmapped",
            "The places of flags and variables are not reviewed on macOS",
        )),
    }
}

pub(super) fn tool() -> Value {
    json!({"name": NAME, "description": "Script flags and variables from the game's memory, reading only: of a country (country: its tag, the player's by default), of a state (state: its id) or of the whole game (global: true). Answers flags as [{name, value, set, days}] (set is the game date the flag was set or last changed, days is there when it ends by itself after that many days) and variables as {name: number}, both sorted by name. query keeps only the names that contain it, limit cuts each list (500 by default) and the counts always tell the full number. For checking a mod in test mode: no player sees these on a screen.", "inputSchema": {"type": "object", "properties": {"country": {"type": "string", "maxLength": 8, "description": "a country tag such as GER"}, "state": {"type": "integer", "minimum": 1, "description": "a state id"}, "global": {"type": "boolean", "description": "true: the global flags and variables"}, "query": {"type": "string", "maxLength": 128}, "limit": {"type": "integer", "minimum": 1, "maximum": 5000}}, "additionalProperties": false}})
}

fn i16_at(b: &[u8], at: usize) -> i16 {
    i16::from_le_bytes(b[at..at + 2].try_into().unwrap())
}
fn i32_at(b: &[u8], at: usize) -> i32 {
    i32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}
fn i64_at(b: &[u8], at: usize) -> i64 {
    i64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

struct Flag {
    token: i32,
    date: i32,
    value: i16,
    days: i16,
}

fn flags_of(r: &Reader<'_>, manager: u64) -> Result<Vec<Flag>> {
    let record = &places(r)?.flag;
    let (header, data, count) = r.array_header(manager + FLAG_ARRAY)?;
    if count > BUDGET {
        return Err(Error::new("invalid_array", "Too many script flags"));
    }
    if count == 0 {
        return Ok(Vec::new());
    }
    let bytes = r.read(data, count * record.size)?;
    if r.read(manager + FLAG_ARRAY, header.len())? != header {
        return Err(Error::new("torn_read", "The flags changed"));
    }
    Ok(bytes
        .chunks_exact(record.size)
        .map(|b| Flag {
            token: i32_at(b, FLAG_TOKEN),
            date: i32_at(b, record.date),
            value: i16_at(b, record.value),
            days: i16_at(b, record.days),
        })
        .collect())
}

/// The name of a script token: the game keeps them in one array of strings.
fn token_name(r: &Reader<'_>, p: &Places, image: u64, token: i32) -> Result<String> {
    let last = r.i32(image + p.token_last)?;
    if token < 0 || token > last {
        return Err(Error::new(
            "invalid_token",
            format!("Script token {token} is outside the token table (last {last})"),
        ));
    }
    let table = r.u64(image + p.token_names)?;
    r.string_bounded(table + token as u64 * NAME_SIZE, NAME_LIMIT)
}

fn variables_of(r: &Reader<'_>, p: &Places, variables: u64) -> Result<BTreeMap<String, i64>> {
    let head = || -> Result<(u64, i32, u8)> {
        Ok((
            r.u64(variables + p.slots)?,
            r.i32(variables + p.mask)?,
            r.byte(variables + p.probes)?,
        ))
    };
    let before = head()?;
    let (slots, mask, probes) = before;
    // the table has mask + 1 slots and then as many spare ones as the longest probe; a table without any
    // variable points at a shared empty one with mask 0
    let count = usize::try_from(i64::from(mask) + 1 + i64::from(probes)).unwrap_or(usize::MAX);
    if count > BUDGET || (mask as u32).wrapping_add(1) & (mask as u32) != 0 {
        return Err(Error::new(
            "invalid_array",
            format!("Invalid variable table (mask {mask}, probes {probes})"),
        ));
    }
    let mut out = BTreeMap::new();
    let bytes = r.read(slots, count * SLOT_SIZE)?;
    for (i, b) in bytes.chunks_exact(SLOT_SIZE).enumerate() {
        if b[SLOT_DISTANCE] == 0 {
            continue;
        }
        let name = r.string_bounded(slots + (i * SLOT_SIZE + SLOT_NAME) as u64, NAME_LIMIT)?;
        out.insert(name, i64_at(b, SLOT_VALUE));
    }
    if head()? != before {
        return Err(Error::new("torn_read", "The variables changed"));
    }
    Ok(out)
}

/// The object whose flags are asked for: its description and its two pointers.
fn owner(
    r: &Reader<'_>,
    p: &Places,
    image: u64,
    args: &Map<String, Value>,
) -> Result<(Value, u64, u64)> {
    let invalid = |m: &str| Error::new("invalid_arguments", m.to_string());
    let l = game::layout(r);
    let global = match args.get("global") {
        None => false,
        Some(v) => v
            .as_bool()
            .ok_or_else(|| invalid("global is true or false"))?,
    };
    if usize::from(global)
        + usize::from(args.contains_key("state"))
        + usize::from(args.contains_key("country"))
        > 1
    {
        return Err(invalid("Give one of country, state and global"));
    }
    let (what, object, at) = if global {
        let gs = r.u64(image + l.gs_global)?;
        if r.u64(gs)? != image + l.gs_vtable {
            return Err(Error::new("campaign_unavailable", "No game is running"));
        }
        (json!({"global": true}), gs, p.game)
    } else if let Some(id) = args.get("state") {
        let id = id.as_i64().ok_or_else(|| invalid("state is a state id"))?;
        let state = units::state_scan(r, image)?
            .into_iter()
            .find(|s| i64::from(s.id) == id)
            .ok_or_else(|| Error::new("unknown_state", format!("No state {id}")))?;
        let owner = states::tag_name(r, image, state.owner).unwrap_or_default();
        (json!({"state": id, "owner": owner}), state.ptr, p.state)
    } else {
        let (tag, index) = match args.get("country") {
            Some(v) => {
                let tag = v.as_str().ok_or_else(|| invalid("country is a tag"))?;
                (
                    tag.to_string(),
                    diplomacy_state::tag_index_of(r, image, tag)?,
                )
            }
            None => {
                let index = r.i32(r.u64(image + l.gs_global)? + l.player_tag)?;
                (states::tag_name(r, image, index)?, index)
            }
        };
        let (country, _) = crate::economy::production_of(r, image, index)?;
        (json!({"country": tag}), country, p.country)
    };
    Ok((what, r.u64(object + at.0)?, r.u64(object + at.1)?))
}

pub(super) fn read(process: &dyn Process, args: &Map<String, Value>) -> Result<Value> {
    allowed(args, &["country", "state", "global", "query", "limit"])?;
    crate::session_mode::guard_test_tool(NAME, &Value::Null, std::path::Path::new(""), None, None)?;
    let query = args.get("query").and_then(Value::as_str).unwrap_or("");
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .map_or(LIMIT, |n| n.clamp(1, 5000) as usize);
    process.begin_snapshot()?;
    let r = Reader::new(process);
    let image = process.image_base();
    let before = game::context_from_reader(&r, image)?;
    let p = places(&r)?;
    let (mut out, manager, variables) = owner(&r, p, image, args)?;
    let mut flags = Vec::new();
    for flag in flags_of(&r, manager)? {
        let name = token_name(&r, p, image, flag.token)?;
        let mut row = json!({"name": name, "value": flag.value,
            "set": calendar::decode(flag.date).ok().map(|d| d.text)});
        if flag.days > 0 {
            row["days"] = json!(flag.days);
        }
        flags.push(row);
    }
    flags.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    let variables = variables_of(&r, p, variables)?;
    if game::context_from_reader(&r, image)? != before {
        return Err(Error::new(
            "torn_read",
            "The game changed while reading flags and variables.",
        ));
    }
    process.check()?;
    let wanted = |name: &str| query.is_empty() || name.contains(query);
    out["flag_count"] = json!(flags.len());
    out["variable_count"] = json!(variables.len());
    flags.retain(|f| f["name"].as_str().is_some_and(wanted));
    flags.truncate(limit);
    out["flags"] = json!(flags);
    out["variables"] = variables
        .into_iter()
        .filter(|(name, _)| wanted(name))
        .take(limit)
        .map(|(name, raw)| (name, json!(raw as f64 / SCALE)))
        .collect::<Map<_, _>>()
        .into();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::ReadMemory;

    struct Memory(BTreeMap<u64, Vec<u8>>, StringAbi);
    impl ReadMemory for Memory {
        fn read(&self, a: u64, n: usize) -> Result<Vec<u8>> {
            let (start, bytes) = self
                .0
                .range(..=a)
                .next_back()
                .ok_or_else(|| Error::new("read_failed", "unmapped"))?;
            let at = (a - start) as usize;
            bytes
                .get(at..at + n)
                .map(<[u8]>::to_vec)
                .ok_or_else(|| Error::new("read_failed", "unmapped"))
        }
        fn string_abi(&self) -> StringAbi {
            self.1
        }
    }
    fn put(b: &mut [u8], at: usize, v: &[u8]) {
        b[at..at + v.len()].copy_from_slice(v);
    }
    /// A short string at address `at`, the way the ABI stores it.
    fn short(abi: StringAbi, at: u64, text: &str) -> [u8; 32] {
        let mut s = [0; 32];
        if abi == StringAbi::Msvc {
            put(&mut s, 0, text.as_bytes());
            put(&mut s, 16, &(text.len() as u64).to_le_bytes());
            put(&mut s, 24, &15u64.to_le_bytes());
        } else {
            put(&mut s, 0, &(at + 16).to_le_bytes());
            put(&mut s, 8, &(text.len() as u64).to_le_bytes());
            put(&mut s, 16, text.as_bytes());
        }
        s
    }

    #[test]
    fn flags_and_variables_read_the_same_on_both_systems() {
        for (abi, p) in [(StringAbi::LibStdCxx, &LINUX), (StringAbi::Msvc, &WINDOWS)] {
            let (manager, flags, vars, slots, names, image) = (
                0x20000u64,
                0x30000u64,
                0x40000u64,
                0x50000u64,
                0x60000u64,
                0x1000_0000u64,
            );
            let mut m = vec![0; 0x20];
            put(&mut m, 8, &flags.to_le_bytes());
            put(&mut m, 16, &[4, 0, 0, 0, 2, 0, 0, 0]);
            // Fixture bytes are independent of the runtime table. A wrong stride
            // must fail on the second record even if the first token still fits.
            let (size, date, val, duration) = match abi {
                StringAbi::Msvc => (24, 16, 20, 22),
                StringAbi::LibStdCxx => (48, 24, 40, 42),
                _ => unreachable!(),
            };
            let mut f = vec![0; 2 * size];
            for (i, (token, value, days)) in
                [(1i32, 1i16, 0i16), (2, -3, 30)].into_iter().enumerate()
            {
                let at = i * size;
                put(&mut f, at + 8, &token.to_le_bytes());
                put(&mut f, at + date, &60_759_371i32.to_le_bytes());
                put(&mut f, at + val, &value.to_le_bytes());
                put(&mut f, at + duration, &days.to_le_bytes());
            }
            let mut v = vec![0; 0x38];
            put(&mut v, p.slots as usize, &slots.to_le_bytes());
            put(&mut v, p.mask as usize, &1i32.to_le_bytes());
            put(&mut v, p.probes as usize, &[1]);
            // slot 0 is empty, slot 1 and the spare slot are used
            let mut s = vec![0; 3 * SLOT_SIZE];
            for (i, name, value) in [(1usize, "b_count", 250_000i64), (2, "a_share", -50_000)] {
                let at = i * SLOT_SIZE;
                s[at + SLOT_DISTANCE] = 1;
                put(
                    &mut s,
                    at + SLOT_NAME,
                    &short(abi, slots + (at + SLOT_NAME) as u64, name),
                );
                put(&mut s, at + SLOT_VALUE, &value.to_le_bytes());
            }
            let mut n = Vec::new();
            for (i, name) in ["", "went_to_war", "asked_twice"].into_iter().enumerate() {
                n.extend(short(abi, names + i as u64 * NAME_SIZE, name));
            }
            let memory = Memory(
                BTreeMap::from([
                    (manager, m),
                    (flags, f),
                    (vars, v),
                    (slots, s),
                    (names, n),
                    (image + p.token_names, names.to_le_bytes().to_vec()),
                    (image + p.token_last, 2i32.to_le_bytes().to_vec()),
                ]),
                abi,
            );
            let r = Reader::new(&memory);
            let read: Vec<_> = flags_of(&r, manager)
                .unwrap()
                .iter()
                .map(|f| {
                    (
                        token_name(&r, p, image, f.token).unwrap(),
                        f.date,
                        f.value,
                        f.days,
                    )
                })
                .collect();
            assert_eq!(
                read,
                [
                    ("went_to_war".to_string(), 60_759_371, 1, 0),
                    ("asked_twice".to_string(), 60_759_371, -3, 30)
                ]
            );
            assert_eq!(
                token_name(&r, p, image, 3).unwrap_err().code,
                "invalid_token"
            );
            assert_eq!(
                variables_of(&r, p, vars).unwrap(),
                BTreeMap::from([
                    ("a_share".to_string(), -50_000),
                    ("b_count".to_string(), 250_000)
                ])
            );
        }
    }
}
