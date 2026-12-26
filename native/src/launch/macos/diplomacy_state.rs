//! `hoi4_diplomacy_state` and the Stage B war data of `hoi4_wars`: the
//! player's wars, faction, guarantees, subjects, pacts, military access and
//! the world tension, from validated read-only memory. Pure read: no input, no
//! lease, no cursor, no pause. Only what the player's own diplomacy and war
//! screens would show; nothing about other countries beyond who is related to
//! whom (public relations) is read.
//!
//! Provenance (macOS 1.19.3.0, LC_UUID 089EA519, discovered 25 Oct 2026 with
//! read-only memory scans on a live Germany 1936 campaign; every offset was
//! found by scanning for vtables, none was copied from another platform):
//! - `CCountry + 0xd30` -> `CDiplomacyStatus` (vtable `+0x3544268`). Self
//!   checking: the pointee's first word must be the vtable.
//! - `CDiplomacyStatus + 0x20`: array `{ptr, cap i32, size i32}` of pointers
//!   to relation objects, every relation is listed by BOTH parties (same
//!   pointer in both lists). Seen live with vtables CWarRelation `0x354a170`,
//!   CGuaranteeRelation `0x354a720`, CSubjectRelation `0x354aa60`,
//!   CNonAggressionPactRelation `0x354a7f0`, CMilitaryAccessRelation
//!   `0x354a310`. The other relation classes are recognised by vtable only
//!   (never seen populated) and reported as `other`.
//! - Relation object: `+0x0xc` i32 first party tag index, `+0x10` i32 second
//!   party, `+0x20` i32 start date (game hours), `+0x38` i32 end date
//!   (`43808760` means none). Guarantee: first guarantees second; subject:
//!   first is overlord; military access: first may enter second (history
//!   `give_military_access` in the second's file); non-aggression pact is
//!   symmetric. War relation: the two tag fields are NOT reliable (civil war
//!   countries), so the other party is found by pointer identity only.
//! - Subject relation `+0x50` -> `CAutonomousState` (vtable `+0x3544048`),
//!   libc++ string key at `+0x8` (for example `autonomy_integrated_puppet`).
//! - `GS + 0x3b8` -> `CFactionSystem` (vtable `+0x3540478`), array of
//!   `CFaction*` at `+0x20` (vtable `+0x353e188`, string name at `+0x18`,
//!   array of `CCountry*` members at `+0x48`, first element the founder; the
//!   faction leader is NOT located, so `leader` is the first member and is
//!   marked unvalidated).
//! - `GS + 0x650` -> `CWorldThreat` (vtable `+0x354b628`), `+0x8` i32
//!   fixed-point world tension (`/100000`).
//! - `CWarGoal` (vtable `+0x3525bf8`): `+0x38`/`+0x3c` i32 attacker/target tag
//!   index, `+0x40` -> `CWarGoalType` (vtable `+0x3587fd0`) with libc++ key at
//!   `+0x10`. Which array of the diplomacy status holds which role of goal is
//!   not established, so goals are reported unclassified with their raw array
//!   offset, and justification progress/expiry are `offset_not_validated`.
//! - date: game hours; `60759371` is 1936-01-01 12:00 (the start date of the
//!   campaign at 12:00, and the start of every historical relation); no leap
//!   years (screen 24:00 12 Feb 1937 vs raw 60769153 and 17:00 26 Aug 1937 vs
//!   raw 60773825, within the 1-6 h latency of a screen capture).
//!
//! Live validation notes are in the `validation` object of the result.
use super::ui::read;
use crate::{
    error::{Error, Result},
    game,
    memory::{Reader, StringAbi},
    platform::Process,
    xlayout::{self, fld, img},
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    time::Instant,
};

const DIPLOMACY: u64 = 0xd30;
const DIPLOMACY_VTABLE: u64 = 0x3544268;
const DS_RELATIONS: u64 = 0x20;
/// Arrays of the diplomacy status that hold `CWarGoal*` (seen live).
const DS_GOAL_ARRAYS: [u64; 4] = [0x50, 0x68, 0x80, 0x98];
const REL_A: u64 = 0xc;
const REL_B: u64 = 0x10;
const REL_START: u64 = 0x20;
const REL_END: u64 = 0x38;
const REL_AUTONOMY: u64 = 0x50;
const NO_DATE: i32 = 43_808_760;
const AUTONOMY_VTABLE: u64 = 0x3544048;
const GS_FACTIONS: u64 = 0x3b8;
const FACTION_SYSTEM_VTABLE: u64 = 0x3540478;
const FS_LIST: u64 = 0x20;
const FACTION_VTABLE: u64 = 0x353e188;
const FACTION_NAME: u64 = 0x18;
const FACTION_MEMBERS: u64 = 0x48;
const GS_THREAT: u64 = 0x650;
const THREAT_VTABLE: u64 = 0x354b628;
const THREAT_VALUE: u64 = 0x8;
const WARGOAL_VTABLE: u64 = 0x3525bf8;
const WG_ATTACKER: u64 = 0x38;
const WG_TARGET: u64 = 0x3c;
const WG_TYPE: u64 = 0x40;
const WG_TYPE_VTABLE: u64 = 0x3587fd0;
const WG_TYPE_KEY: u64 = 0x10;
/// Owners of the fields above (macOS 1.19.4.1 RTTI names and vtables; the
/// relation fields belong to the common base of the relation classes, whose
/// vtable is not reviewed).
const COUNTRY: xlayout::Class = xlayout::Class::new("CCountry", 0x357e388);
pub(super) const DIPLOMACY_STATUS: xlayout::Class =
    xlayout::Class::new("CDiplomacyStatus", DIPLOMACY_VTABLE);
const RELATION: xlayout::Class = xlayout::Class::new("diplomacy.relation", 0);
const SUBJECT: xlayout::Class = xlayout::Class::new("CSubjectRelation", 0x354aa60);
const AUTONOMY: xlayout::Class = xlayout::Class::new("CAutonomousState", AUTONOMY_VTABLE);
const GAME_STATE: xlayout::Class = xlayout::Class::new("CCurrentGameState", 0x35044e8);
const FACTION_SYSTEM: xlayout::Class =
    xlayout::Class::new("NFactions::CFactionSystem", FACTION_SYSTEM_VTABLE);
const FACTION_CLASS: xlayout::Class = xlayout::Class::new("NFactions::CFaction", FACTION_VTABLE);
const THREAT: xlayout::Class = xlayout::Class::new("CWorldThreat", THREAT_VTABLE);
const WARGOAL: xlayout::Class = xlayout::Class::new("CWarGoal", WARGOAL_VTABLE);
const WG_TYPE_CLASS: xlayout::Class = xlayout::Class::new("CWarGoalType", WG_TYPE_VTABLE);
const TAG_BUDGET: usize = 1024;
const RELATION_BUDGET: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    War,
    Guarantee,
    Subject,
    NonAggression,
    MilitaryAccess,
    /// A relation class we recognise by vtable but have never seen populated.
    Other(&'static str),
}

fn classify(vtable: u64) -> Option<Kind> {
    Some(match vtable {
        0x354a170 => Kind::War,
        0x354a720 => Kind::Guarantee,
        0x354aa60 => Kind::Subject,
        0x354a7f0 => Kind::NonAggression,
        0x354a310 => Kind::MilitaryAccess,
        0x35438d8 => Kind::Other("air_base_access"),
        0x35439a8 => Kind::Other("offer_air_base_access"),
        0x3543b30 => Kind::Other("docking_rights"),
        0x3543c00 => Kind::Other("offer_docking_rights"),
        0x3543d00 => Kind::Other("naval_blockade"),
        0x354a240 => Kind::Other("licence_production_access"),
        0x354a3e0 => Kind::Other("offer_military_access"),
        0x354a4b0 => Kind::Other("improve_relations"),
        0x354a580 => Kind::Other("attache"),
        0x354a650 => Kind::Other("boost_party_popularity"),
        0x354a8c0 => Kind::Other("lend_lease"),
        0x354abc0 => Kind::Other("embargo"),
        _ => return None,
    })
}
/// The relation vtables [`classify`] knows (macOS keys).
const RELATION_VTABLES: [u64; 17] = [
    0x354a170, 0x354a720, 0x354aa60, 0x354a7f0, 0x354a310, 0x35438d8, 0x35439a8, 0x3543b30,
    0x3543c00, 0x3543d00, 0x354a240, 0x354a3e0, 0x354a4b0, 0x354a580, 0x354a650, 0x354a8c0,
    0x354abc0,
];
const WAR_VTABLE: u64 = 0x354a170;
/// [`classify`] for an image-relative vtable of the running build.
fn classify_in(abi: StringAbi, vtable: u64) -> Result<Option<Kind>> {
    for mac in RELATION_VTABLES {
        if img(abi, mac)? == vtable {
            return Ok(classify(mac));
        }
    }
    Ok(None)
}

// ---------------------------------------------------------------------------
// Pure helpers.

/// Game hours (no leap years) as `YYYY-MM-DD HH:00`. `None` for the "no date" sentinel or a
/// date outside the active calendar window (calendar.rs: the loaded game's own calendar in a
/// testing session, so a mod starting centuries before 1936 shows its dates).
fn iso(raw: i32) -> Option<String> {
    if raw == NO_DATE {
        return None;
    }
    let d = crate::calendar::decode(raw).ok()?;
    // the display hour 1..24 is hour 0..23 of the next hour: 24 is 00:00 of the next day
    if d.display_hour < 24 {
        return Some(format!(
            "{:04}-{:02}-{:02} {:02}:00",
            d.year, d.month, d.day, d.display_hour
        ));
    }
    let next = crate::calendar::decode(raw.checked_add(1)?).ok()?;
    Some(format!(
        "{:04}-{:02}-{:02} 00:00",
        next.year, next.month, next.day
    ))
}

pub(super) fn date_json(raw: i32) -> Value {
    if raw == NO_DATE {
        return json!({"raw":raw,"iso":null,"none":true});
    }
    json!({"raw":raw,"iso":iso(raw)})
}

/// Relation parties found by pointer identity: relation pointer -> holders.
type Holders = BTreeMap<u64, Vec<i32>>;

#[derive(Debug, PartialEq, Eq)]
struct WarPicture {
    /// (relation pointer, enemy tag index)
    enemies: Vec<(u64, i32)>,
    /// countries fighting an enemy of the player, not enemies themselves
    allies: BTreeSet<i32>,
}

/// Pure pairing step. `player_wars` are the player's war relation pointers,
/// `war_holders` every war relation pointer and the countries holding it.
/// A war relation must be held by exactly two countries, one of them the
/// player for the player's own relations.
fn war_picture(player: i32, player_wars: &[u64], war_holders: &Holders) -> Result<WarPicture> {
    let mut enemies = Vec::new();
    for ptr in player_wars {
        let holders = war_holders.get(ptr).map(Vec::as_slice).unwrap_or(&[]);
        let others: Vec<i32> = holders.iter().copied().filter(|t| *t != player).collect();
        if holders.len() != 2 || others.len() != 1 {
            return Err(Error::new(
                "war_relation_inconsistent",
                "A war relation must be held by exactly two countries",
            ));
        }
        enemies.push((*ptr, others[0]));
    }
    let enemy_set: BTreeSet<i32> = enemies.iter().map(|(_, t)| *t).collect();
    let mut allies = BTreeSet::new();
    for holders in war_holders.values() {
        if holders.len() != 2 || holders.contains(&player) {
            continue;
        }
        for (mine, theirs) in [(holders[0], holders[1]), (holders[1], holders[0])] {
            if enemy_set.contains(&theirs) && !enemy_set.contains(&mine) && mine != player {
                allies.insert(mine);
            }
        }
    }
    Ok(WarPicture { enemies, allies })
}

// ---------------------------------------------------------------------------
// Memory reads.

#[derive(Clone, Debug)]
struct Rel {
    ptr: u64,
    kind: Kind,
    a: i32,
    b: i32,
    start: i32,
    end: i32,
    autonomy: Option<String>,
}

#[derive(Clone, Debug)]
struct Goal {
    array: u64,
    /// every array of the diplomacy status that holds this same goal object (`array` first)
    arrays: Vec<u64>,
    ptr: u64,
    attacker: i32,
    target: i32,
    kind: Option<String>,
}

pub(super) struct World {
    pub(super) gs: u64,
    pub(super) player_tag: i32,
    pub(super) player_country: u64,
    /// tag index -> country pointer
    pub(super) country_of: BTreeMap<i32, u64>,
    /// country pointer -> tag index
    pub(super) tag_of: HashMap<u64, i32>,
}

pub(super) fn world(r: &Reader<'_>, image: u64) -> Result<World> {
    let g = game::layout(r);
    let gs = r.u64(image + g.gs_global)?;
    let player_tag = r.i32(gs + g.player_tag)?;
    let countries = r.pointer_array(gs + g.countries)?;
    let (header, data, size) = r.array_header(gs + g.tag_country_index)?;
    let _ = header;
    if size == 0 || size > TAG_BUDGET {
        return Err(Error::new("invalid_array", "Tag index table size"));
    }
    let raw = r.read(data, size * 4)?;
    let mut country_of = BTreeMap::new();
    let mut tag_of = HashMap::new();
    for tag in 1..size {
        let index = i32::from_le_bytes(raw[tag * 4..tag * 4 + 4].try_into().unwrap());
        if index < 0 {
            continue;
        }
        let Some(&country) = countries.get(index as usize) else {
            continue;
        };
        if country != 0 {
            country_of.insert(tag as i32, country);
            tag_of.insert(country, tag as i32);
        }
    }
    let player_country = *country_of
        .get(&player_tag)
        .ok_or_else(|| Error::new("campaign_unavailable", "Player country not found"))?;
    Ok(World {
        gs,
        player_tag,
        player_country,
        country_of,
        tag_of,
    })
}

pub(super) fn diplomacy_status(r: &Reader<'_>, image: u64, country: u64) -> Result<u64> {
    let abi = r.string_abi();
    let ds = r.u64(country + fld(abi, &COUNTRY, DIPLOMACY)?)?;
    if ds == 0 || r.u64(ds)? != image + img(abi, DIPLOMACY_VTABLE)? {
        return Err(Error::new(
            "invalid_type",
            "Country has no CDiplomacyStatus at the expected offset",
        ));
    }
    Ok(ds)
}

fn tag_index(value: i32) -> Result<i32> {
    if (0..1024).contains(&value) {
        Ok(value)
    } else {
        Err(Error::new(
            "invalid_relation",
            "Relation party out of range",
        ))
    }
}

fn read_relation(r: &Reader<'_>, image: u64, ptr: u64) -> Result<Option<Rel>> {
    let abi = r.string_abi();
    let vtable = r.u64(ptr)?;
    let Some(kind) = (match vtable.checked_sub(image) {
        Some(v) => classify_in(abi, v)?,
        None => None,
    }) else {
        return Ok(None);
    };
    let a = tag_index(r.i32(ptr + fld(abi, &RELATION, REL_A)?)?)?;
    let b = tag_index(r.i32(ptr + fld(abi, &RELATION, REL_B)?)?)?;
    let start = r.i32(ptr + fld(abi, &RELATION, REL_START)?)?;
    let end = r.i32(ptr + fld(abi, &RELATION, REL_END)?)?;
    let autonomy = if kind == Kind::Subject {
        let state = r.u64(ptr + fld(abi, &SUBJECT, REL_AUTONOMY)?)?;
        if state != 0 && r.u64(state)? == image + img(abi, AUTONOMY_VTABLE)? {
            r.string_bounded(state + fld(abi, &AUTONOMY, 8)?, 96).ok()
        } else {
            None
        }
    } else {
        None
    };
    Ok(Some(Rel {
        ptr,
        kind,
        a,
        b,
        start,
        end,
        autonomy,
    }))
}

/// Relations of one country plus how many entries had an unknown class.
fn relations_of(r: &Reader<'_>, image: u64, country: u64) -> Result<(Vec<Rel>, usize)> {
    let ds = diplomacy_status(r, image, country)?;
    let list = r.pointer_array(ds + fld(r.string_abi(), &DIPLOMACY_STATUS, DS_RELATIONS)?)?;
    if list.len() > RELATION_BUDGET {
        return Err(Error::new("invalid_array", "Relation list too long"));
    }
    let mut out = Vec::new();
    let mut unknown = 0;
    for ptr in list {
        if ptr == 0 {
            continue;
        }
        match read_relation(r, image, ptr)? {
            Some(rel) => out.push(rel),
            None => unknown += 1,
        }
    }
    Ok((out, unknown))
}

/// Whether the goal object at `ptr` is already in `out` (its array is then added to that goal's arrays). Pure.
fn listed_again(out: &mut [Goal], array: u64, ptr: u64) -> bool {
    match out.iter_mut().find(|g| g.ptr == ptr) {
        Some(seen) => {
            if !seen.arrays.contains(&array) {
                seen.arrays.push(array);
            }
            true
        }
        None => false,
    }
}

fn goals_of(r: &Reader<'_>, image: u64, country: u64) -> Result<Vec<Goal>> {
    let abi = r.string_abi();
    let ds = diplomacy_status(r, image, country)?;
    let wargoal = image + img(abi, WARGOAL_VTABLE)?;
    let goal_type = image + img(abi, WG_TYPE_VTABLE)?;
    let mut out = Vec::new();
    for array in DS_GOAL_ARRAYS {
        for ptr in r.pointer_array(ds + fld(abi, &DIPLOMACY_STATUS, array)?)? {
            // One of these arrays holds plain tag indexes once a war is on
            // (value 6 seen live 1936 with Luxembourg as the
            // target): anything that is not a heap pointer is skipped.
            if ptr < 0x10000 || ptr % 8 != 0 {
                continue;
            }
            // Non-pointer values that pass the shape check fail to read (read_failed with a
            // war on, live, Albania): any unreadable entry is not a war goal.
            let Ok(vtable) = r.u64(ptr) else {
                continue;
            };
            if vtable != wargoal {
                continue;
            }
            let ty = r.u64(ptr + fld(abi, &WARGOAL, WG_TYPE)?)?;
            let kind = if ty != 0 && r.u64(ty)? == goal_type {
                r.string_bounded(ty + fld(abi, &WG_TYPE_CLASS, WG_TYPE_KEY)?, 96)
                    .ok()
            } else {
                None
            };
            // one goal object listed in two arrays is one goal (the 1939 start lists Germany's one goal on Poland
            // from its history file in arrays 0x68 and 0x80)
            if listed_again(&mut out, array, ptr) {
                continue;
            }
            out.push(Goal {
                array,
                arrays: vec![array],
                ptr,
                attacker: r.i32(ptr + fld(abi, &WARGOAL, WG_ATTACKER)?)?,
                target: r.i32(ptr + fld(abi, &WARGOAL, WG_TARGET)?)?,
                kind,
            });
        }
    }
    Ok(out)
}

#[derive(Clone, Debug)]
struct Faction {
    name: String,
    members: Vec<i32>,
    unresolved_members: usize,
}

/// Probe-only: readable strings at every 8-byte offset of each faction object (to find the
/// name field), with member counts.
pub(super) fn debug_factions(process: &dyn Process) -> Result<Value> {
    super::ui::read(process, |r, image| {
        let abi = r.string_abi();
        let w = world(r, image)?;
        let system = r.u64(w.gs + fld(abi, &GAME_STATE, GS_FACTIONS)?)?;
        let faction = image + img(abi, FACTION_VTABLE)?;
        let mut out = Vec::new();
        for ptr in r.pointer_array(system + fld(abi, &FACTION_SYSTEM, FS_LIST)?)? {
            if ptr == 0 || r.u64(ptr)? != faction {
                continue;
            }
            let mut strings = Vec::new();
            for off in (0..0x400u64).step_by(8) {
                if let Ok(text) = r.string_bounded(ptr + off, 96) {
                    if text.len() >= 3 && text.chars().all(|c| !c.is_control()) {
                        strings.push(json!({"off": format!("{off:#x}"), "text": text}));
                    }
                }
            }
            out.push(json!({"faction": format!("{ptr:#x}"), "strings": strings}));
        }
        Ok(json!(out))
    })
}
fn factions(r: &Reader<'_>, image: u64, w: &World) -> Result<Vec<Faction>> {
    let abi = r.string_abi();
    let system = r.u64(w.gs + fld(abi, &GAME_STATE, GS_FACTIONS)?)?;
    if system == 0 || r.u64(system)? != image + img(abi, FACTION_SYSTEM_VTABLE)? {
        return Err(Error::new("invalid_type", "No CFactionSystem at GS+0x3b8"));
    }
    let faction = image + img(abi, FACTION_VTABLE)?;
    let mut out = Vec::new();
    for ptr in r.pointer_array(system + fld(abi, &FACTION_SYSTEM, FS_LIST)?)? {
        if ptr == 0 || r.u64(ptr)? != faction {
            continue;
        }
        // +0x18 holds a custom name (a faction founded in the game); the historical factions
        // keep it empty and show their name from +0x30 (Axis, Allies, Comintern; live).
        // A faction founded during the game can hold fields that do not read like the
        // historical ones (two new factions failed the whole read); such a
        // faction is listed with what could be read instead of failing every caller.
        let name_at = fld(abi, &FACTION_CLASS, FACTION_NAME)?;
        let custom = r.string_bounded(ptr + name_at, 96).unwrap_or_default();
        let name = if custom.trim().is_empty() {
            r.string_bounded(ptr + name_at + 0x18, 96)
                .unwrap_or_default()
        } else {
            custom
        };
        let mut members = Vec::new();
        let mut unresolved = 0;
        let list = r
            .pointer_array(ptr + fld(abi, &FACTION_CLASS, FACTION_MEMBERS)?)
            .unwrap_or_default();
        for member in list {
            if member == 0 {
                continue;
            }
            match w.tag_of.get(&member) {
                Some(tag) => members.push(*tag),
                None => unresolved += 1,
            }
        }
        out.push(Faction {
            name,
            members,
            unresolved_members: unresolved,
        });
    }
    Ok(out)
}

fn world_tension(r: &Reader<'_>, image: u64, w: &World) -> Result<f64> {
    let abi = r.string_abi();
    let t = r.u64(w.gs + fld(abi, &GAME_STATE, GS_THREAT)?)?;
    if t == 0 || r.u64(t)? != image + img(abi, THREAT_VTABLE)? {
        return Err(Error::new("invalid_type", "No CWorldThreat at GS+0x650"));
    }
    Ok(f64::from(r.i32(t + fld(abi, &THREAT, THREAT_VALUE)?)?) / 100_000.0)
}

/// Every war relation of every country, grouped by pointer identity.
fn all_war_holders(r: &Reader<'_>, image: u64, w: &World) -> Result<Holders> {
    let abi = r.string_abi();
    let relations = fld(abi, &DIPLOMACY_STATUS, DS_RELATIONS)?;
    let war = image + img(abi, WAR_VTABLE)?;
    let mut out: Holders = BTreeMap::new();
    for (tag, country) in &w.country_of {
        let ds = diplomacy_status(r, image, *country)?;
        for ptr in r.pointer_array(ds + relations)? {
            if ptr != 0 && r.u64(ptr)? == war {
                let holders = out.entry(ptr).or_default();
                if !holders.contains(tag) {
                    holders.push(*tag);
                }
            }
        }
    }
    Ok(out)
}

/// One war relation of the world: its pointer, the countries holding it
/// (pointer identity), the raw first/second party tag fields and the start.
pub(super) struct WarRelation {
    pub(super) ptr: u64,
    pub(super) holders: Vec<i32>,
    pub(super) a: i32,
    pub(super) b: i32,
    pub(super) start: i32,
}

/// Every war relation held by any country.
pub(super) fn war_relations(r: &Reader<'_>, image: u64, w: &World) -> Result<Vec<WarRelation>> {
    let abi = r.string_abi();
    let mut out = Vec::new();
    for (ptr, holders) in all_war_holders(r, image, w)? {
        out.push(WarRelation {
            ptr,
            holders,
            a: tag_index(r.i32(ptr + fld(abi, &RELATION, REL_A)?)?)?,
            b: tag_index(r.i32(ptr + fld(abi, &RELATION, REL_B)?)?)?,
            start: r.i32(ptr + fld(abi, &RELATION, REL_START)?)?,
        });
    }
    Ok(out)
}

/// The player's diplomatic standing as an adjacency rule sees it (map/adjacency_rules.txt header): the player, the
/// countries counted as friends (the player, faction members, overlord and subjects, and every country giving the
/// player military access) and every pair of countries at war (by pointer identity of the war relations).
pub(super) struct Standing {
    pub(super) me: i32,
    pub(super) friends: BTreeSet<i32>,
    pub(super) war_pairs: Vec<(i32, i32)>,
}

pub(super) fn standing(r: &Reader<'_>, image: u64) -> Result<Standing> {
    let w = world(r, image)?;
    let me = w.player_tag;
    let (rels, _) = relations_of(r, image, w.player_country)?;
    let mut friends = BTreeSet::from([me]);
    for x in &rels {
        match x.kind {
            Kind::Subject => {
                friends.insert(if x.a == me { x.b } else { x.a });
            }
            // first may enter second: the second gives the first access
            Kind::MilitaryAccess if x.a == me => {
                friends.insert(x.b);
            }
            _ => {}
        }
    }
    for f in factions(r, image, &w)? {
        if f.members.contains(&me) {
            friends.extend(f.members.iter().copied());
        }
    }
    let war_pairs = all_war_holders(r, image, &w)?
        .into_values()
        .filter(|h| h.len() == 2)
        .map(|h| (h[0], h[1]))
        .collect();
    Ok(Standing {
        me,
        friends,
        war_pairs,
    })
}

pub(super) struct Names<'a> {
    r: &'a Reader<'a>,
    image: u64,
    w: &'a World,
    cache: HashMap<i32, (String, Option<String>)>,
}

impl<'a> Names<'a> {
    pub(super) fn new(r: &'a Reader<'a>, image: u64, w: &'a World) -> Self {
        Self {
            r,
            image,
            w,
            cache: HashMap::new(),
        }
    }
    fn entry(&mut self, tag: i32) -> (String, Option<String>) {
        if let Some(found) = self.cache.get(&tag) {
            return found.clone();
        }
        let code =
            super::states::tag_name(self.r, self.image, tag).unwrap_or_else(|_| format!("#{tag}"));
        let name = self.w.country_of.get(&tag).and_then(|c| {
            let name = fld(self.r.string_abi(), &COUNTRY, 0x10).ok()?;
            self.r.string_bounded(c + name, 96).ok()
        });
        self.cache.insert(tag, (code.clone(), name.clone()));
        (code, name)
    }
    pub(super) fn who(&mut self, tag: i32) -> Value {
        let (code, name) = self.entry(tag);
        json!({"tag":code,"name":name})
    }
    pub(super) fn code(&mut self, tag: i32) -> String {
        self.entry(tag).0
    }
}

// ---------------------------------------------------------------------------
// Public data for hoi4_wars.

/// What `hoi4_wars` adds in Stage B.
pub(super) struct PlayerWars {
    pub enemies: BTreeSet<String>,
    pub json: Value,
}

// Surrender progress (wars[].enemy_surrender_progress, own_surrender_progress): surrender.rs, the game's own formula.

/// Naval intel is per target country (0..1), the figure on the navy tab of the intel ledger. hoi4_wars fills it from
/// the in-process module's ledger read (inproc_intel.rs, F73); this reason stays only when that read is not made.
const NAVAL_INTEL_NOT_MAPPED: &str =
    "not_read: the player's naval intel comes from the in-process module's ledger read (hoi4_wars)";

/// The goal's own fields (attacker +0x38, target +0x3c, type key through +0x40) checked against the game's data: the
/// clean 1939 start reads Germany -> Poland take_state_focus, the one `create_wargoal` of Germany's history file, and
/// the clean 1936 start reads none. The role of each array and the timers are not established.
const GOAL_FIELDS_VALIDATION: &str = "attacker, target and type match the game's history files on the clean 1936 and 1939 starts (1.20.2.0)";

fn goal_json(names: &mut Names<'_>, g: &Goal, expiry: &HashMap<String, i64>) -> Value {
    json!({"type":g.kind,"attacker":names.who(g.attacker),"target":names.who(g.target),
        "diplomacy_array_offset":format!("0x{:x}",g.array),
        "diplomacy_arrays":g.arrays.iter().map(|a| format!("0x{a:x}")).collect::<Vec<_>>(),
        "goal_id":format!("0x{:x}",g.ptr),
        "role":"unclassified","justification_progress":null,
        "expires":null,"timers_reason":"offset_not_validated","validated":false,
        "fields_validated":true,
        "fields_validation":GOAL_FIELDS_VALIDATION,
        "expire_days":g.kind.as_ref().and_then(|k| expiry.get(k)),
        "expire_source":"the war goal type's `expire` in common/wargoals (days from its creation; null: none found)"})
}

/// `expire` (days) of every war goal type in common/wargoals (the install or the mods' merged
/// view). Danzig or War's `take_state` lasts 60 days while `take_state_focus` lasts 730: a goal
/// created months before the war day lapses before it (g17j, g17k).
fn wargoal_expiry(process: &dyn Process) -> HashMap<String, i64> {
    let Some(identity) = process.identity() else {
        return HashMap::new();
    };
    let Ok(dir) = super::mapdata::game_dir(&identity.exe) else {
        return HashMap::new();
    };
    let mut out = HashMap::new();
    let Ok(rd) = std::fs::read_dir(dir.join("common").join("wargoals")) else {
        return out;
    };
    let mut files: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    files.sort();
    for f in files {
        if let Ok(text) = std::fs::read_to_string(&f) {
            out.extend(parse_wargoal_expiry(&text));
        }
    }
    out
}

/// The display name of every war goal type (the game's localisation, as the justify dialog shows
/// it: take_state -> Conquer) and every country's capital state (history/countries), read once per
/// install: a lane that justifies a goal sends the view's form (`war_goal` and state names) and
/// falls back to the target's capital when its states are not read.
fn wargoal_names_and_capitals(
    process: &dyn Process,
    keys: &[String],
) -> (
    HashMap<String, String>,
    std::collections::BTreeMap<String, i32>,
) {
    static CACHE: std::sync::OnceLock<(
        HashMap<String, String>,
        std::collections::BTreeMap<String, i32>,
    )> = std::sync::OnceLock::new();
    let Some(dir) = process
        .identity()
        .and_then(|i| super::mapdata::game_dir(&i.exe).ok())
    else {
        return Default::default();
    };
    CACHE
        .get_or_init(|| {
            let ks: Vec<&str> = keys.iter().map(String::as_str).collect();
            (
                super::loc::lookup(&dir, &ks),
                super::front_plan::read_capitals(&dir),
            )
        })
        .clone()
}

/// Every war goal type key in common/wargoals (the same files `wargoal_expiry` reads); None when the folder is
/// not found (the key is then left to the game's own check).
pub(super) fn wargoal_keys(process: &dyn Process) -> Option<std::collections::BTreeSet<String>> {
    let identity = process.identity()?;
    let dir = super::mapdata::game_dir(&identity.exe).ok()?;
    let rd = std::fs::read_dir(dir.join("common").join("wargoals")).ok()?;
    let mut out = std::collections::BTreeSet::new();
    for f in rd.flatten().map(|e| e.path()) {
        if let Ok(text) = std::fs::read_to_string(&f) {
            out.extend(parse_wargoal_keys(&text));
        }
    }
    (!out.is_empty()).then_some(out)
}

/// The game's own wargoals files wrap every type in one `wargoal_types = { ... }` block; a file without the wrapper
/// (older or modded) holds the types at the top level.
const WARGOAL_WRAPPER: &str = "wargoal_types";

/// A `name = {` line's name (identifier characters only).
fn block_name(line: &str) -> Option<&str> {
    let (name, rest) = line.trim().split_once('=')?;
    let name = name.trim();
    (rest.trim_start().starts_with('{')
        && !name.is_empty()
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
    .then_some(name)
}

/// Walks a wargoals file: `on_type(name)` at every type block, `on_field(type, key, value)` at every field directly
/// inside one. Pure.
fn walk_wargoals(
    text: &str,
    mut on_type: impl FnMut(&str),
    mut on_field: impl FnMut(&str, &str, &str),
) {
    let mut depth = 0i32;
    let mut base = 0i32; // the depth of the type blocks: 1 inside the wrapper
    let mut current: Option<String> = None;
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("");
        if depth == 0 {
            base = 0;
            if block_name(line) == Some(WARGOAL_WRAPPER) {
                base = 1;
            } else if let Some(name) = block_name(line) {
                current = Some(name.to_string());
                on_type(name);
            }
        } else if depth == base {
            current = block_name(line).map(str::to_string);
            if let Some(c) = &current {
                on_type(c);
            }
        } else if depth == base + 1 {
            if let (Some(c), Some((k, v))) = (&current, line.trim().split_once('=')) {
                on_field(c, k.trim(), v.trim());
            }
        }
        depth += line.matches('{').count() as i32 - line.matches('}').count() as i32;
        depth = depth.max(0);
    }
}

/// The war goal type keys of a wargoals file (inside the game's `wargoal_types` wrapper, or at the top level). Pure.
fn parse_wargoal_keys(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    walk_wargoals(text, |t| out.push(t.to_string()), |_, _, _| {});
    out
}

/// `type = { ... expire = N ... }` of every war goal type of a wargoals file. Pure.
fn parse_wargoal_expiry(text: &str) -> HashMap<String, i64> {
    let mut out = HashMap::new();
    walk_wargoals(
        text,
        |_| {},
        |t, k, v| {
            if k == "expire" {
                if let Ok(n) = v.parse::<i64>() {
                    out.insert(t.to_string(), n);
                }
            }
        },
    );
    out
}

fn wars_value(
    r: &Reader<'_>,
    image: u64,
    w: &World,
    surrender: Option<&super::surrender::Defines>,
) -> Result<(Value, BTreeSet<String>)> {
    let (own, _) = relations_of(r, image, w.player_country)?;
    let own_wars: Vec<&Rel> = own.iter().filter(|x| x.kind == Kind::War).collect();
    let mut names = Names::new(r, image, w);
    if own_wars.is_empty() {
        return Ok((
            json!({"at_war":false,"count":0,"enemies":[],"wars":[],
            "allies_at_war":[],"validated":true,
            "validation":"empty list matches the screen at peace (no war overview shield, no war icon)"}),
            BTreeSet::new(),
        ));
    }
    let ptrs: Vec<u64> = own_wars.iter().map(|x| x.ptr).collect();
    let holders = all_war_holders(r, image, w)
        .map_err(|e| Error::new(e.code, format!("war holders: {}", e.message)))?;
    let picture = war_picture(w.player_tag, &ptrs, &holders)
        .map_err(|e| Error::new(e.code, format!("war picture: {}", e.message)))?;
    let goals = goals_of(r, image, w.player_country)
        .map_err(|e| Error::new(e.code, format!("war goals: {}", e.message)))?;
    let mut enemy_codes = BTreeSet::new();
    let mut wars = Vec::new();
    for (rel, enemy) in own_wars.iter().zip(picture.enemies.iter().map(|(_, t)| *t)) {
        let code = names.code(enemy);
        enemy_codes.insert(code.clone());
        let related: Vec<Value> = goals
            .iter()
            .filter(|g| g.target == enemy || g.attacker == enemy)
            .map(|g| goal_json(&mut names, g, &HashMap::new()))
            .collect();
        let mut row = json!({"enemy":names.who(enemy),"enemy_tag_id":enemy,"started":date_json(rel.start),
            "relation_id":format!("0x{:x}",rel.ptr),
            "war_goals_involving_enemy":related,
            "attacker":null,"defender":null,"sides_reason":"offset_not_validated",
            "war_score":null,"war_score_reason":"offset_not_validated",
            "own_naval_intel":null,"own_naval_intel_reason":NAVAL_INTEL_NOT_MAPPED});
        merge(
            &mut row,
            super::surrender::value(
                r,
                w.gs,
                w.country_of.get(&enemy).copied(),
                surrender,
                "enemy_surrender_progress",
            ),
        );
        merge(
            &mut row,
            super::surrender::capitulated_value(
                r,
                w.country_of.get(&enemy).copied(),
                "enemy_capitulated",
            ),
        );
        wars.push(row);
    }
    let allies: Vec<Value> = picture.allies.iter().map(|t| names.who(*t)).collect();
    let mut out = json!({"at_war":true,"count":wars.len(),
        "enemies":enemy_codes.iter().collect::<Vec<_>>(),"wars":wars,
        "allies_at_war":allies,"leaders":null,"leaders_reason":"offset_not_validated",
        "validated":"enemies and start date by pointer identity (structure live-validated on a civil war); not yet compared with a player war on screen",
        "validation_note":"the player's own war has not been observed live"});
    merge(
        &mut out,
        super::surrender::value(
            r,
            w.gs,
            Some(w.player_country),
            surrender,
            "own_surrender_progress",
        ),
    );
    Ok((out, enemy_codes))
}

/// Add every key of `extra` (an object) to `into` (an object).
fn merge(into: &mut Value, extra: Value) {
    if let (Some(a), Value::Object(b)) = (into.as_object_mut(), extra) {
        a.extend(b);
    }
}

pub(super) fn player_wars(process: &dyn Process) -> Result<PlayerWars> {
    let surrender = super::surrender::defines(process);
    let (json, enemies) = read(process, |r, image| {
        let w = world(r, image)?;
        wars_value(r, image, &w, surrender.as_ref())
    })?;
    Ok(PlayerWars { enemies, json })
}

/// The player's own wars as one number: a hash of the war relations the player's diplomacy status lists (one
/// country's relation list, not every country's war holders): a war declared, joined or ended moves it.
pub(super) fn own_war_key(process: &dyn Process) -> Result<u64> {
    use std::hash::{Hash, Hasher};
    read(process, |r, image| {
        let w = world(r, image)?;
        let (own, _) = relations_of(r, image, w.player_country)?;
        let mut h = std::collections::hash_map::DefaultHasher::new();
        w.player_tag.hash(&mut h);
        for rel in own.iter().filter(|x| x.kind == Kind::War) {
            (rel.ptr, rel.a, rel.b, rel.start).hash(&mut h);
        }
        Ok(h.finish())
    })
}

// ---------------------------------------------------------------------------
// hoi4_diplomacy_state.

pub(super) fn tool() -> Value {
    json!({"name":"hoi4_diplomacy_state","description":"Own diplomatic situation from memory, no input, no lease, no pause: wars with enemies and allies at war, own faction (name and members; leader is the first member and unvalidated; goals and rules null), guarantees given and received, non-aggression pacts, military access, overlord and subjects with autonomy level, world tension; world: every faction with its members, every guarantee and every overlord-subject pair of all countries (public). Foreign opinion, faction goals and rules, justification timers, war score, volunteers and the list of available diplomatic actions are null with reason offset_not_validated (use hoi4_diplomacy for the action rows of the open panel).","inputSchema":{"type":"object","properties":{},"additionalProperties":false}})
}

fn rel_json(names: &mut Names<'_>, rel: &Rel, me: i32) -> Value {
    let other = if rel.a == me { rel.b } else { rel.a };
    json!({"with":names.who(other),"from":names.who(rel.a),"to":names.who(rel.b),
        "since":date_json(rel.start),"until":date_json(rel.end)})
}

fn faction_json(names: &mut Names<'_>, list: &[Faction], me: i32) -> Value {
    let Some(f) = list.iter().find(|f| f.members.contains(&me)) else {
        return json!({"in_faction":false,"faction":null,"validated":true,
            "factions_in_game":list.iter().map(|f| f.name.clone()).collect::<Vec<_>>()});
    };
    let members: Vec<Value> = f.members.iter().map(|t| names.who(*t)).collect();
    json!({"in_faction":true,
        "faction":{"name":f.name,"member_count":f.members.len(),"members":members,
            "leader":f.members.first().map(|t| names.who(*t)),
            "leader_validated":false,
            "leader_note":"first member (the founder); the leader field itself is not located",
            "unresolved_members":f.unresolved_members,
            "goals":null,"rules":null,"goals_rules_reason":"offset_not_validated"},
        "validated":"membership matches history for the 1936 start (Axis with Germany); not compared with the faction screen"})
}

pub(super) fn state(process: &dyn Process) -> Result<Value> {
    let started = Instant::now();
    let expiry = wargoal_expiry(process);
    let type_keys: Vec<String> = wargoal_keys(process)
        .map(|k| k.into_iter().collect())
        .unwrap_or_else(|| expiry.keys().cloned().collect());
    let (wargoal_names, capitals) = wargoal_names_and_capitals(process, &type_keys);
    let surrender = super::surrender::defines(process);
    let mut out = read(process, |r, image| {
        let w = world(r, image)?;
        let me = w.player_tag;
        let mut names = Names::new(r, image, &w);
        let (rels, unknown) = relations_of(r, image, w.player_country)
            .map_err(|e| Error::new(e.code, format!("relations: {}", e.message)))?;
        let list = factions(r, image, &w)
            .map_err(|e| Error::new(e.code, format!("factions: {}", e.message)))?;
        let tension = world_tension(r, image, &w)
            .map_err(|e| Error::new(e.code, format!("world tension: {}", e.message)))?;
        let date = r.i32(w.gs + game::layout(r).date)?;
        let (wars, _) = wars_value(r, image, &w, surrender.as_ref())
            .map_err(|e| Error::new(e.code, format!("wars: {}", e.message)))?;

        let by = |kind: Kind| rels.iter().filter(move |x| x.kind == kind);
        let given: Vec<Value> = by(Kind::Guarantee)
            .filter(|x| x.a == me)
            .map(|x| rel_json(&mut names, x, me))
            .collect();
        let received: Vec<Value> = by(Kind::Guarantee)
            .filter(|x| x.b == me)
            .map(|x| rel_json(&mut names, x, me))
            .collect();
        let pacts: Vec<Value> = by(Kind::NonAggression)
            .map(|x| rel_json(&mut names, x, me))
            .collect();
        let access_to_them: Vec<Value> = by(Kind::MilitaryAccess)
            .filter(|x| x.a == me)
            .map(|x| rel_json(&mut names, x, me))
            .collect();
        let access_to_us: Vec<Value> = by(Kind::MilitaryAccess)
            .filter(|x| x.b == me)
            .map(|x| rel_json(&mut names, x, me))
            .collect();
        let overlord: Vec<Value> = by(Kind::Subject)
            .filter(|x| x.b == me)
            .map(|x| {
                let mut v = rel_json(&mut names, x, me);
                v["autonomy"] = json!(x.autonomy);
                v
            })
            .collect();
        let subjects: Vec<Value> = by(Kind::Subject)
            .filter(|x| x.a == me)
            .map(|x| {
                let mut v = rel_json(&mut names, x, me);
                v["autonomy"] = json!(x.autonomy);
                v
            })
            .collect();
        let others: Vec<Value> = rels
            .iter()
            .filter_map(|x| match x.kind {
                Kind::Other(name) => {
                    Some(json!({"class":name,"with":names.who(if x.a == me { x.b } else { x.a })}))
                }
                _ => None,
            })
            .collect();
        let goals: Vec<Value> = goals_of(r, image, w.player_country)?
            .iter()
            .map(|g| goal_json(&mut names, g, &expiry))
            .collect();
        Ok(json!({
            "source":"native own diplomacy state (memory)",
            "player":names.who(me),
            "date":date_json(date),
            "world_tension":{"value":tension,"percent":tension*100.0,"validated":true,
                "note":"screen 4% vs field 4.78%/4.84%, screen 8% vs field 8.541% (same instant): consistent with the screen flooring the field"},
            "wars":wars,
            "faction":faction_json(&mut names, &list, me),
            "guarantees_given":given,
            "guarantees_received":received,
            "non_aggression_pacts":pacts,
            "military_access_player_may_use":access_to_them,
            "military_access_granted_by_player":access_to_us,
            "overlord":overlord,
            "subjects":subjects,
            "world":world_relations(r, image, &w, &mut names, &list),
            "other_relations":others,
            "unrecognised_relation_entries":unknown,
            "own_war_goals":goals,
            // every war goal type's life from common/wargoals: when a declaration's route turns to
            // justifying its goal, the lane starts no earlier than this before the war day
            "wargoal_expire_days":&expiry,
            "wargoal_names":&wargoal_names,
            "capitals":&capitals,
            "volunteers":null,"volunteers_reason":"offset_not_validated",
            "opinion_of_countries":null,"opinion_reason":"offset_not_validated",
            "available_actions":null,"available_actions_reason":"offset_not_validated",
            "available_actions_hint":"hoi4_diplomacy lists the rows of the open diplomacy view for one target",
            "validation":{
                "diplomacy_status_pointer":"live validated: CCountry+0xd30 holds CDiplomacyStatus for all 440 countries",
                "relations":"live validated against history: ITA guarantees ALB, FRA guarantees CZE/YUG/ROM, CZE guarantees YUG/ROM, ENG overlord of the dominions and puppets, FRA of SYR/LEB, HOL of INS, JAP of MAN, DEN of ICE, USA of PHI, ENG and IRQ military access (IRQ gives, ENG may use)",
                "player_peace":"live: Germany has no relations and no faction relations other than Axis membership; screen shows no war",
                "war_relation_sides":"not trusted (civil war ids); pairing by pointer identity",
                "gaps":["war leaders and sides","war score","justification timers","faction goals/rules/leader","opinion","volunteers","action list"]},
            "observation_paused_game":false,
            "input_authorized":false,
        }))
    })?;
    out["freshness"] = json!({"elapsed_ms": started.elapsed().as_secs_f64() * 1000.0});
    Ok(out)
}

// ---------------------------------------------------------------------------
// Target-scoped snapshot and the country list (memory only).

fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::War => "war",
        Kind::Guarantee => "guarantee",
        Kind::Subject => "subject",
        Kind::NonAggression => "non_aggression",
        Kind::MilitaryAccess => "military_access",
        Kind::Other(name) => name,
    }
}

/// Tag index of the three-letter tag `tag`, from the game's tag table.
/// The game's display name of country `tag` (e.g. "United States" for USA), read from the
/// country object so modded and newly created countries resolve too.
pub(super) fn display_name_of_tag(r: &Reader<'_>, image: u64, tag: &str) -> Result<Option<String>> {
    let w = world(r, image)?;
    let index = tag_index_of(r, image, tag)?;
    Ok(Names::new(r, image, &w).entry(index).1)
}

pub(super) fn tag_index_of(r: &Reader<'_>, image: u64, tag: &str) -> Result<i32> {
    let g = game::layout(r);
    let db = r.u64(image + g.tag_db_global)?;
    let (_, data, count) = r.array_header(db)?;
    // a country created during the game (a civil war side, a released nation) has an
    // index past the static tag table and the readers print it as `?<index>` (states::tag_name;
    // s129e: the Spanish Republic '?440'): that spelling addresses it, when a country with a
    // production stands at that index.
    if let Some(index) = dynamic_index(tag) {
        if (index as usize) < count {
            return Err(Error::new(
                "unknown_country",
                format!("{tag} is inside the static tag table: use its tag"),
            ));
        }
        return crate::economy::production_of(r, image, index)
            .map(|_| index)
            .map_err(|_| Error::new("unknown_country", format!("No country at index {tag}")));
    }
    for index in 1..count.min(TAG_BUDGET) {
        if let Ok(name) = r.string(data + index as u64 * g.tag_stride) {
            if name == tag {
                return Ok(index as i32);
            }
        }
    }
    Err(Error::new(
        "unknown_country",
        format!("No country with the tag {tag}"),
    ))
}

/// The index of a `?<index>` spelling (a country created during the game).
pub(super) fn dynamic_index(tag: &str) -> Option<i32> {
    let digits = tag.strip_prefix('?')?;
    if digits.is_empty() || digits.len() > 5 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().filter(|i| *i > 0)
}

/// (state id, owner tag index) of every state in the catalog.
fn state_owners(r: &Reader<'_>, image: u64) -> Result<Vec<(i32, i32)>> {
    let g = game::layout(r);
    let l = crate::construction::layout(r);
    let gs = r.u64(image + g.gs_global)?;
    let mut out = Vec::new();
    for state in r.pointer_array(gs + l.gs_states)? {
        if state == 0 || r.u64(state)? != image + l.state_vtable {
            continue;
        }
        out.push((r.i32(state + l.state_id)?, r.i32(state + l.state_owner)?));
    }
    Ok(out)
}

/// State ids owned by tag `tag`, lowest id first (at most `limit`).
pub(super) fn states_owned_by(
    r: &Reader<'_>,
    image: u64,
    tag: &str,
    limit: usize,
) -> Result<Vec<i32>> {
    let owner = tag_index_of(r, image, tag)?;
    let mut ids: Vec<i32> = state_owners(r, image)?
        .into_iter()
        .filter(|(_, o)| *o == owner)
        .map(|(id, _)| id)
        .collect();
    ids.sort_unstable();
    ids.truncate(limit);
    Ok(ids)
}

/// What the player's relations with country `tag` look like now.
pub(super) fn snapshot(
    r: &Reader<'_>,
    image: u64,
    tag: &str,
) -> Result<super::diplomacy_keys::Snapshot> {
    let w = world(r, image)?;
    let me = w.player_tag;
    let target = tag_index_of(r, image, tag)?;
    let target_country = *w
        .country_of
        .get(&target)
        .ok_or_else(|| Error::new("unknown_country", "Country not in the game"))?;
    let theirs: BTreeSet<u64> = r
        .pointer_array(
            diplomacy_status(r, image, target_country)?
                + fld(r.string_abi(), &DIPLOMACY_STATUS, DS_RELATIONS)?,
        )?
        .into_iter()
        .collect();
    let (mine, _) = relations_of(r, image, w.player_country)?;
    let mut snap = super::diplomacy_keys::Snapshot::default();
    for rel in mine.iter().filter(|x| theirs.contains(&x.ptr)) {
        snap.rels
            .insert((kind_label(rel.kind).to_string(), rel.a == me));
        if rel.kind == Kind::War {
            snap.at_war = true;
        }
    }
    snap.goals = goals_of(r, image, w.player_country)?
        .iter()
        .filter(|g| g.attacker == me && g.target == target)
        .count();
    let list = factions(r, image, &w)?;
    snap.same_faction = list
        .iter()
        .any(|f| f.members.contains(&me) && f.members.contains(&target));
    Ok(snap)
}

/// c10 (CONTRACT request): the public relations of EVERY country, as the world map's diplomacy mode shows them:
/// every faction with its members, every guarantee (a guarantees b) and every overlord-subject pair. Each relation is
/// listed by both parties, so it is taken once by its pointer. A country whose list cannot be read is named in
/// `unreadable` instead of failing the whole read.
fn world_relations(
    r: &Reader<'_>,
    image: u64,
    w: &World,
    names: &mut Names<'_>,
    factions: &[Faction],
) -> Value {
    let mut seen: BTreeSet<u64> = BTreeSet::new();
    let mut guarantees: Vec<(i32, i32)> = Vec::new();
    let mut subjects: Vec<(i32, i32)> = Vec::new();
    let mut unreadable: Vec<i32> = Vec::new();
    for (tag, country) in &w.country_of {
        match relations_of(r, image, *country) {
            Ok((rels, _)) => {
                for x in rels {
                    if !seen.insert(x.ptr) {
                        continue;
                    }
                    match x.kind {
                        Kind::Guarantee => guarantees.push((x.a, x.b)),
                        Kind::Subject => subjects.push((x.a, x.b)),
                        _ => {}
                    }
                }
            }
            Err(_) => unreadable.push(*tag),
        }
    }
    guarantees.sort_unstable();
    subjects.sort_unstable();
    json!({
        "factions": factions.iter().map(|f| json!({"name": f.name,
            "members": f.members.iter().map(|t| names.code(*t)).collect::<Vec<_>>()})).collect::<Vec<_>>(),
        "guarantees": guarantees.iter().map(|(a, b)| json!({"guarantor": names.code(*a), "guaranteed": names.code(*b)})).collect::<Vec<_>>(),
        "subjects": subjects.iter().map(|(a, b)| json!({"overlord": names.code(*a), "subject": names.code(*b)})).collect::<Vec<_>>(),
        "unreadable": unreadable.iter().map(|t| names.code(*t)).collect::<Vec<_>>(),
        "note": "public relations of every country (the map's diplomacy mode): factions (the first member is the founder; the leader is not located), guarantees, overlords",
    })
}

/// Own war goals as plain data: (attacker tag, target tag, type key).
pub(super) fn own_goals(
    r: &Reader<'_>,
    image: u64,
) -> Result<Vec<(String, String, Option<String>)>> {
    let w = world(r, image)?;
    let mut names = Names::new(r, image, &w);
    Ok(goals_of(r, image, w.player_country)?
        .into_iter()
        .map(|g| (names.code(g.attacker), names.code(g.target), g.kind))
        .collect())
}

/// (faction name, member tags) of the player's faction, if any.
/// live F36: the player's tag and the countries whose ground the player's divisions may cross: faction
/// members, the player's subjects, and every country giving the player military access (relation a = player, the
/// `military_access_player_may_use` list). An overlord outside the faction is not counted.
pub(super) fn passage_tags(r: &Reader<'_>, image: u64) -> Result<(String, BTreeSet<String>)> {
    let w = world(r, image)?;
    let me = w.player_tag;
    let mut names = Names::new(r, image, &w);
    let (rels, _) = relations_of(r, image, w.player_country)?;
    let mut out = BTreeSet::new();
    for x in &rels {
        if x.a == me && matches!(x.kind, Kind::MilitaryAccess | Kind::Subject) {
            out.insert(names.code(x.b));
        }
    }
    for f in factions(r, image, &w)? {
        if f.members.contains(&me) {
            for t in f.members.iter().filter(|t| **t != me) {
                out.insert(names.code(*t));
            }
        }
    }
    Ok((names.code(me), out))
}

pub(super) fn player_faction(process: &dyn Process) -> Result<Option<(String, Vec<String>)>> {
    read(process, |r, image| {
        let w = world(r, image)?;
        let mut names = Names::new(r, image, &w);
        let list = factions(r, image, &w)?;
        Ok(list
            .iter()
            .find(|f| f.members.contains(&w.player_tag))
            .map(|f| {
                (
                    f.name.clone(),
                    f.members.iter().map(|t| names.code(*t)).collect(),
                )
            }))
    })
}

/// Countries that would fight the player if the player declared war on `target`: the
/// target's faction members, every country guaranteeing the target, and its overlord and
/// subjects. A guarantee is "a guarantees b" (see the module notes). Sorted tags, without
/// the target and the player.
pub(super) fn war_joiners(process: &dyn Process, target: &str) -> Result<Vec<String>> {
    read(process, |r, image| {
        let w = world(r, image)?;
        let target_index = tag_index_of(r, image, target)?;
        let mut joiners: BTreeSet<i32> = BTreeSet::new();
        for faction in factions(r, image, &w)? {
            if faction.members.contains(&target_index) {
                joiners.extend(faction.members.iter().copied());
            }
        }
        for country in w.country_of.values() {
            let (rels, _) = relations_of(r, image, *country)?;
            for rel in rels {
                match rel.kind {
                    Kind::Guarantee if rel.b == target_index => {
                        joiners.insert(rel.a);
                    }
                    Kind::Subject if rel.a == target_index || rel.b == target_index => {
                        joiners.insert(rel.a);
                        joiners.insert(rel.b);
                    }
                    _ => {}
                }
            }
        }
        joiners.remove(&target_index);
        joiners.remove(&w.player_tag);
        let mut names = Names::new(r, image, &w);
        let mut out: Vec<String> = joiners.into_iter().map(|t| names.code(t)).collect();
        out.sort();
        out.dedup();
        Ok(out)
    })
}

pub(super) fn countries_tool() -> Value {
    json!({"name":"hoi4_diplomacy_countries","description":"Read-only (memory, no input, no pause): the countries of the world with what the player's own diplomacy shows about them: tag, name, number of states owned, faction name and members' faction, overlord, and the relations between the player and the country (war, guarantee given/received, non-aggression pact, military access each way, subject, lend-lease, docking rights, embargo...), the ruling ideology (ideology: its group key from common/ideologies), capitulated (the game's own flag, public through the capitulation news; null with capitulated_reason where unreadable) and the countries it is at war with (at_war_with: a civil war's sides, a country created in the game written ?<index>). Filters: query (tag or name part), relation (kind such as guarantee, non_aggression, military_access, subject, war), faction (name part), only_with_states (default true), limit (default 50, max 200) and offset. The actions available toward one country are listed by hoi4_diplomacy {country}; enemy opinion, AI intentions and anything hidden are not read.","inputSchema":{"type":"object","properties":{"query":{"type":"string","maxLength":64},"relation":{"type":"string","maxLength":48},"faction":{"type":"string","maxLength":64},"only_with_states":{"type":"boolean"},"limit":{"type":"integer","minimum":1,"maximum":200},"offset":{"type":"integer","minimum":0}},"additionalProperties":false}})
}

pub(super) fn countries(
    process: &dyn Process,
    args: &serde_json::Map<String, Value>,
) -> Result<Value> {
    let text = |key: &str| -> Result<Option<String>> {
        match args.get(key) {
            None => Ok(None),
            Some(v) => v
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 64 && !s.chars().any(char::is_control))
                .map(|s| Some(s.to_lowercase()))
                .ok_or_else(|| Error::new("invalid_arguments", format!("Invalid {key}"))),
        }
    };
    let query = text("query")?;
    let relation = text("relation")?;
    let faction_filter = text("faction")?;
    let only_states = match args.get("only_with_states") {
        None => true,
        Some(v) => v
            .as_bool()
            .ok_or_else(|| Error::new("invalid_arguments", "only_with_states must be boolean"))?,
    };
    let limit = match args.get("limit") {
        None => 50,
        Some(v) => v
            .as_u64()
            .filter(|v| (1..=200).contains(v))
            .ok_or_else(|| Error::new("invalid_arguments", "limit must be 1..200"))?
            as usize,
    };
    let offset = match args.get("offset") {
        None => 0,
        Some(v) => v
            .as_u64()
            .ok_or_else(|| Error::new("invalid_arguments", "offset must be a number"))?
            as usize,
    };
    let started = Instant::now();
    let (rows, total) = read(process, |r, image| {
        let w = world(r, image)?;
        let me = w.player_tag;
        let mut names = Names::new(r, image, &w);
        let mut owned: HashMap<i32, usize> = HashMap::new();
        for (_, owner) in state_owners(r, image)? {
            *owned.entry(owner).or_default() += 1;
        }
        let list = factions(r, image, &w)?;
        let (mine, _) = relations_of(r, image, w.player_country)?;
        let mine_by_ptr: HashMap<u64, &Rel> = mine.iter().map(|x| (x.ptr, x)).collect();
        let mut rows = Vec::new();
        for (tag, country) in &w.country_of {
            let states = owned.get(tag).copied().unwrap_or(0);
            if only_states && states == 0 && *tag != me {
                continue;
            }
            let code = names.code(*tag);
            let name = names.entry(*tag).1;
            if let Some(q) = &query {
                if !code.to_lowercase().contains(q)
                    && !name.as_deref().unwrap_or("").to_lowercase().contains(q)
                {
                    continue;
                }
            }
            let faction = list
                .iter()
                .find(|f| f.members.contains(tag))
                .map(|f| f.name.clone());
            if let Some(q) = &faction_filter {
                if !faction.as_deref().unwrap_or("").to_lowercase().contains(q) {
                    continue;
                }
            }
            let ptrs = r.pointer_array(
                diplomacy_status(r, image, *country)?
                    + fld(r.string_abi(), &DIPLOMACY_STATUS, DS_RELATIONS)?,
            )?;
            let mut overlord = None;
            let mut with_me: Vec<Value> = Vec::new();
            // the wars the world map shows (a civil war's sides find each other here)
            let mut at_war_with: Vec<String> = Vec::new();
            for ptr in ptrs {
                if ptr == 0 {
                    continue;
                }
                if let Some(rel) = read_relation(r, image, ptr)? {
                    if rel.kind == Kind::Subject && rel.b == *tag {
                        overlord = Some(names.code(rel.a));
                    }
                    if rel.kind == Kind::War {
                        let other = if rel.a == *tag { rel.b } else { rel.a };
                        let code = names.code(other);
                        if other != *tag && !at_war_with.contains(&code) {
                            at_war_with.push(code);
                        }
                    }
                }
                if *tag != me {
                    if let Some(rel) = mine_by_ptr.get(&ptr) {
                        let label = kind_label(rel.kind);
                        let dir = if rel.kind == Kind::War || rel.kind == Kind::NonAggression {
                            "mutual"
                        } else if rel.a == me {
                            "from_player"
                        } else {
                            "to_player"
                        };
                        with_me.push(json!({"kind":label,"direction":dir}));
                    }
                }
            }
            if let Some(q) = &relation {
                if !with_me.iter().any(|v| {
                    v["kind"]
                        .as_str()
                        .is_some_and(|k| k.to_lowercase().contains(q))
                }) {
                    continue;
                }
            }
            // the ruling party's ideology group, as the diplomacy view shows it for any country
            let ideology = super::intel_live::ruling_ideology(r, *country).ok();
            let mut row = json!({"tag":code,"name":name,"states":states,"is_player":*tag == me,
                "faction":faction,"overlord":overlord,"ideology":ideology,"at_war_with":at_war_with,
                "relations_with_player":with_me});
            // live F72 (-zq): the game's own capitulated flag (public: the capitulation news), as hoi4_wars reads it
            if let (Some(o), Value::Object(c)) = (
                row.as_object_mut(),
                super::surrender::capitulated_value(r, Some(*country), "capitulated"),
            ) {
                o.extend(c);
            }
            rows.push(row);
        }
        let total = rows.len();
        Ok((
            rows.into_iter()
                .skip(offset)
                .take(limit)
                .collect::<Vec<_>>(),
            total,
        ))
    })?;
    Ok(
        json!({"source":"native own diplomacy state (memory)","count":rows.len(),"total_matching":total,
        "offset":offset,"countries":rows,
        "validation":{"relations":"same pointer in both countries' relation lists (validated live 25 Oct 2026); direction from the first party tag",
            "names":"country name string at CCountry+0x10",
            "ideology":"the ruling party's ideology group key (common/ideologies), null where the build's politics layout is not mapped",
            "gaps":["opinion","army strength (hidden information, never read)"]},
        "observation_paused_game":false,"input_authorized":false,
        "freshness":{"elapsed_ms":started.elapsed().as_secs_f64()*1000.0}}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wargoal_keys_are_the_top_level_blocks() {
        let text = "take_state = {\n\texpire = 60\n\tallowed = { always = yes }\n}\n# c = {\nannex_everything = { # x\n}\n";
        assert_eq!(
            parse_wargoal_keys(text),
            vec!["take_state", "annex_everything"]
        );
    }

    #[test]
    fn one_goal_object_in_two_arrays_is_one_goal() {
        let mut out = vec![Goal {
            array: 0x68,
            arrays: vec![0x68],
            ptr: 0x6000_1000,
            attacker: 1,
            target: 2,
            kind: None,
        }];
        assert!(listed_again(&mut out, 0x80, 0x6000_1000));
        assert!(
            !listed_again(&mut out, 0x80, 0x6000_2000),
            "another object is another goal"
        );
        assert_eq!(out[0].arrays, vec![0x68, 0x80]);
        assert!(listed_again(&mut out, 0x80, 0x6000_1000));
        assert_eq!(out[0].arrays, vec![0x68, 0x80]);
    }

    #[test]
    fn the_games_wargoal_types_wrapper_is_read_through() {
        // the shape of the game's own common/wargoals/00_invasion.txt (1.20.2): every type inside one wrapper
        let text = "wargoal_types = {\n\n\ttake_state = {\n\t\tallowed = {\n\n\t\t}\n\t\texpire = 60\n\t}\n\n\ttake_state_focus = {\n\t\ttake_states = {\n\n\t\t}\n\t\texpire = 730 # two years\n\t\tthreat = 2\n\t}\n\ttopple_government = {\n\t\tthreat = 1\n\t}\n}\n";
        assert_eq!(
            parse_wargoal_keys(text),
            vec!["take_state", "take_state_focus", "topple_government"]
        );
        let m = parse_wargoal_expiry(text);
        assert_eq!(m.get("take_state"), Some(&60));
        assert_eq!(m.get("take_state_focus"), Some(&730));
        assert_eq!(m.get("topple_government"), None);
        assert_eq!(m.len(), 2);
    }

    #[test]
    fn war_goal_expiry_is_read_per_type() {
        let text = "take_state = {\n\tthreat = 0.5 # x\n\texpire = 60\n\tallowed = { always = yes }\n}\ntake_state_focus = {\n\texpire = 730\n}\ntopple_government = {\n\tthreat = 1\n}\n";
        let m = parse_wargoal_expiry(text);
        assert_eq!(m.get("take_state"), Some(&60));
        assert_eq!(m.get("take_state_focus"), Some(&730));
        assert_eq!(m.get("topple_government"), None);
    }

    #[test]
    fn dates_follow_the_no_leap_calendar() {
        assert_eq!(iso(60_759_371).as_deref(), Some("1936-01-01 12:00"));
        assert_eq!(iso(60_759_371 + 12).as_deref(), Some("1936-01-02 00:00"));
        assert_eq!(
            iso(60_759_371 + 24 * 59).as_deref(),
            Some("1936-03-01 12:00")
        );
        assert_eq!(
            iso(60_759_371 + 24 * 365).as_deref(),
            Some("1937-01-01 12:00")
        );
        // screen: 24:00 on 12 Feb 1937 for raw 60769153, and 17:00 on 26 Aug
        // 1937 for raw 60773824..60773827 (the capture lags the read by 1-6 h)
        assert_eq!(iso(60_769_153).as_deref(), Some("1937-02-13 02:00"));
        assert_eq!(iso(60_773_825).as_deref(), Some("1937-08-26 18:00"));
        assert_eq!(iso(NO_DATE), None);
        assert_eq!(iso(0), None);
        assert_eq!(date_json(NO_DATE)["none"], json!(true));
        // a testing session on a game starting before 1800 shows its dates (was null:
        // every date before 1936 counted as before the anchor)
        let mod_1748 = crate::calendar::Window {
            first_year: 1748,
            last_year: 1900,
            from_game: true,
        };
        let raw = crate::calendar::encode_in(1748, 1, 1, mod_1748).unwrap() + 11;
        assert_eq!(iso(raw), None);
        crate::calendar::set_testing(true);
        crate::calendar::set_game_window(Some(mod_1748));
        assert_eq!(iso(raw).as_deref(), Some("1748-01-01 12:00"));
        assert_eq!(iso(60_759_371), None);
        crate::calendar::set_testing(false);
        crate::calendar::set_game_window(None);
    }

    #[test]
    fn classifies_the_live_seen_relation_vtables() {
        assert_eq!(classify(0x354a170), Some(Kind::War));
        assert_eq!(classify(0x354a720), Some(Kind::Guarantee));
        assert_eq!(classify(0x354aa60), Some(Kind::Subject));
        assert_eq!(classify(0x354a7f0), Some(Kind::NonAggression));
        assert_eq!(classify(0x354a310), Some(Kind::MilitaryAccess));
        assert_eq!(classify(0x354abc0), Some(Kind::Other("embargo")));
        assert_eq!(classify(0x1234), None);
    }

    #[test]
    fn pairs_wars_by_pointer_identity() {
        let mut holders: Holders = BTreeMap::new();
        holders.insert(10, vec![1, 5]); // player 1 vs 5
        holders.insert(11, vec![1, 6]); // player 1 vs 6
        holders.insert(12, vec![7, 5]); // 7 fights enemy 5 -> ally
        holders.insert(13, vec![7, 9]); // unrelated war of the ally
        holders.insert(14, vec![5, 6]); // enemies fighting each other
        holders.insert(15, vec![8, 9]); // unrelated
        let pic = war_picture(1, &[10, 11], &holders).unwrap();
        assert_eq!(pic.enemies, vec![(10, 5), (11, 6)]);
        assert_eq!(pic.allies, BTreeSet::from([7]));
    }

    #[test]
    fn rejects_inconsistent_war_relations() {
        let mut holders: Holders = BTreeMap::new();
        holders.insert(10, vec![1]);
        assert!(war_picture(1, &[10], &holders).is_err());
        holders.insert(10, vec![1, 2, 3]);
        assert!(war_picture(1, &[10], &holders).is_err());
        holders.insert(10, vec![2, 3]);
        assert!(war_picture(1, &[10], &holders).is_err());
        assert!(war_picture(1, &[99], &BTreeMap::new()).is_err());
        let empty = war_picture(1, &[], &BTreeMap::new()).unwrap();
        assert!(empty.enemies.is_empty() && empty.allies.is_empty());
    }

    #[test]
    fn faction_lookup_by_membership() {
        let list = [
            Faction {
                name: "Axis".into(),
                members: vec![1],
                unresolved_members: 0,
            },
            Faction {
                name: "Comintern".into(),
                members: vec![3, 69],
                unresolved_members: 0,
            },
        ];
        assert_eq!(
            list.iter().find(|f| f.members.contains(&69)).unwrap().name,
            "Comintern"
        );
        assert!(list.iter().all(|f| !f.members.contains(&2)));
    }

    /// Manual read-only check against an owned running game (no input):
    /// `HOI4_SESSION=<run>/session.json cargo test --release live_state -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_state_prints_for_manual_comparison() {
        let path = std::env::var("HOI4_SESSION").expect("HOI4_SESSION");
        let process = crate::platform::open(std::path::Path::new(&path)).unwrap();
        let started = Instant::now();
        let value = state(process.as_ref()).unwrap();
        eprintln!("{} ms", started.elapsed().as_millis());
        eprintln!("{}", serde_json::to_string_pretty(&value).unwrap());
        let wars = player_wars(process.as_ref()).unwrap();
        eprintln!("wars: {}", wars.json);
    }
}
