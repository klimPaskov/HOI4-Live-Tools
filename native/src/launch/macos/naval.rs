//! `hoi4_fleets` and `hoi4_convoys`: read-only views of the own navy from
//! macOS memory (089EA519). No input, no cursor, never pauses.
//!
//! Offsets mapped live on 26 October 2026 (Germany, April 1938) and checked
//! against `history/units/GER_1936_naval_mtg.txt`: fleet and task-force names,
//! ship names, hulls, locations (provinces 241, 6332, 6389 and their states
//! 56, 763, 58) and naval base levels (241 = 8, 6332 = 5) all matched.
//! Fields marked `validated:false` in the output have no independent check.
use super::fleetmem::{self, expect, fixed_at, is_object, pointers, round3, Place};
use crate::{
    economy,
    error::{Error, Result},
    memory::Reader,
    platform::Process,
    production_lines,
    xlayout::{self, fld},
};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

const COUNTRY_FLEETS: u64 = 0x238;
const FLEET_VTABLE: u64 = 0x34fc2e8;
const FLEET_HOME_PORT: u64 = 0xd0;
const FLEET_NAME: u64 = 0xd8;
const FLEET_TASK_FORCES: u64 = 0xb0;
/// Fleet area of operation: Clausewitz array of `CStrategicRegion` at fleet +0x40. Matched the
/// fleet panel's "Active in Regions" and "Moving to assigned region <name>" on 26 October 2026
/// (one region added by a right click, a second added and removed again).
const FLEET_REGIONS: u64 = 0x40;
/// Fleet commander: a character handle {id i32, kind i32} at fleet +0xa8 (zero without admiral);
/// it equals +0x8/+0xc of the `CNavyLeader` (array at `CCountryCharacters` +0x88 of country
/// +0xd98; 7 admirals, matching the 7 rows of the game's list), whose name is at +0x38. The
/// handle appeared at +0xa8 when Alfred Saalwaechter was assigned and cleared on Unassign
/// (26 October 2026).
const FLEET_LEADER: u64 = 0xa8;
const COUNTRY_CHARACTERS: u64 = 0xd98;
const CHARACTERS_NAVY_LEADERS: u64 = 0x88;
const LEADER_HANDLE: u64 = 0x8;
const LEADER_NAME: u64 = 0x38;
const REGION_LIMIT: usize = 64;
/// Own naval headquarters (the NCNS customizable building items), as the game's own AI walks them before it posts
/// CAssignAdmiralToNavyHeadquarter (1.19.4.1 0x100c58eb0, 1.20.x 0x100c5c130: the same layout): the country's
/// +0xd58 points at the building list, whose items are an inline array of 0x50-byte objects (data +0x28, count
/// +0x34). An item's admiral slot is its +0x40 (1.19.4.1 0x100db7bd0, 1.20.x 0x100dbaea0; null: the item takes no
/// admiral, the AI skips it); the slot's +0x8 is the admiral's character handle {id, kind} (both 0: vacant;
/// 0x100dcab60 / 0x100dcde30), the handle a CNavyLeader holds at +0x8. The item's own handle is its +0x8 (the
/// command's headquarters field). Static only: not yet compared with the game's headquarters roster live.
const COUNTRY_BUILDINGS: u64 = 0xd58;
const BUILDINGS_ITEMS: u64 = 0x28;
const BUILDINGS_COUNT: u64 = 0x34;
const BUILDING_ITEM_SIZE: u64 = 0x50;
const ITEM_HANDLE: u64 = 0x8;
const ITEM_ADMIRAL_SLOT: u64 = 0x40;
const SLOT_ADMIRAL: u64 = 0x8;
const BUILDING_LIMIT: i32 = 512;
const TASK_FORCE_VTABLE: u64 = 0x351f208;
const TF_NAME: u64 = 0x258;
const TF_PROVINCE: u64 = 0x1f0;
const TF_SHIPS: u64 = 0x340;
const TF_MISSION_CODE: u64 = 0x36c;
const SHIP_VTABLE: u64 = 0x3519a20;
const SHIP_ID: u64 = 0xc;
const SHIP_TYPE: u64 = 0x90;
const SHIP_VARIANTS: u64 = 0x60;
const SHIP_HP: u64 = 0x6c0;
const SHIP_MAX_ORG: u64 = 0x6c8;
const SHIP_XP: u64 = 0x6d0;
const SHIP_MORALE: u64 = 0x6d8;
const SHIP_XP_FACTOR: u64 = 0x6e8;
const SHIP_NAME: u64 = 0x7d0;
/// Own convoys: the embedded CConvoys at country+0xf88. Mapped live and from the top bar's
/// code on 9 November 2026 (Italy, 1 January 1936): +0x10 is the convoy stock, a
/// CEquipmentVariantPool (200 convoy_1); +0x78 flags and +0x80 caches its total (i64
/// 1/100000); +0x6c are the convoys in use (32: trade); the top bar shows total - in use
/// (168, read from its text) - the function at 0x100759815 subtracts +0x6c from the cached
/// total. +0x68 is a second count (32, equal to in use while every demand is met; read as
/// the convoys needed, not compared with a screen). The older +0x88 (199) is not the top-bar
/// figure.
const COUNTRY_CONVOYS: u64 = 0xf88;
const CONVOYS_POOL: u64 = 0x10;
const CONVOYS_NEEDED: u64 = 0x68;
const CONVOYS_IN_USE: u64 = 0x6c;
const STRATEGIC_NAVY_BASES: u64 = 0x18;
const NAVAL_BASE_VTABLE: u64 = 0x351cf18;
const NAVAL_BASE_PROVINCE: u64 = 0x10;
const NAVAL_BASE_LEVEL: u64 = 0x14;
/// Owners of the fields above (macOS 1.19.4.1 RTTI names and vtables; 0 where
/// the owning class has no reviewed vtable). Vtables are passed to fleetmem's
/// checks as macOS keys.
const COUNTRY: xlayout::Class = xlayout::Class::new("CCountry", 0x357e388);
const FLEET: xlayout::Class = xlayout::Class::new("CFleet", FLEET_VTABLE);
const TASK_FORCE: xlayout::Class = xlayout::Class::new("CTaskForce", TASK_FORCE_VTABLE);
const SHIP: xlayout::Class = xlayout::Class::new("CShip", SHIP_VTABLE);
const CHARACTERS: xlayout::Class = xlayout::Class::new("CCountryCharacters", 0x3530728);
const NAVY_LEADER: xlayout::Class = xlayout::Class::new("CNavyLeader", 0);
const BUILDINGS: xlayout::Class = xlayout::Class::new("CCustomizableBuildings", 0);
const BUILDING_ITEM: xlayout::Class = xlayout::Class::new("CCustomizableBuildingItem", 0);
const ADMIRAL_SLOT: xlayout::Class = xlayout::Class::new("CCustomizableBuildingLeaderSlot", 0);
const CONVOYS: xlayout::Class = xlayout::Class::new("CConvoys", 0);
const STRATEGIC_NAVY: xlayout::Class = xlayout::Class::new("strategic.navy", 0);
const NAVAL_BASE: xlayout::Class = xlayout::Class::new("CNavalBase", NAVAL_BASE_VTABLE);
fn at(r: &Reader<'_>, class: &xlayout::Class, mac: u64) -> Result<u64> {
    fld(r.string_abi(), class, mac)
}
const FLEET_LIMIT: usize = 64;
const TF_LIMIT: usize = 64;
const SHIP_LIMIT: usize = 512;

/// Mission names of the task force mission code (task force +0x36c). 0, 1, 2, 3, 4, 7 and 9 were
/// set by the game's own mission buttons on 26 October 2026 and read back (hold, patrol, strike
/// force, convoy raiding, convoy escort, training, naval invasion support); 8 is the code of the
/// reserve fleet's task force; 5 and 6 (mine laying and sweeping) follow the button numbering
/// but were disabled by the build state and never set.
pub(super) fn mission_name(code: i32) -> Option<&'static str> {
    match code {
        0 => Some("hold"),
        1 => Some("patrol"),
        2 => Some("strike_force"),
        3 => Some("convoy_raiding"),
        4 => Some("convoy_escort"),
        5 => Some("mine_laying"),
        6 => Some("mine_sweeping"),
        7 => Some("training"),
        8 => Some("reserve"),
        9 => Some("invasion_support"),
        _ => None,
    }
}
fn mission_validated(code: i32) -> bool {
    matches!(code, 0 | 1 | 2 | 3 | 4 | 7 | 8 | 9)
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Ship {
    pub id: i32,
    pub name: String,
    pub unit_type: String,
    pub hull: String,
    pub variant: String,
    pub strength: f64,
    pub max_strength: f64,
    pub max_organisation: f64,
    pub experience_points: f64,
    pub experience_factor: f64,
    pub morale: f64,
    /// JV1h diagnostic, only on a build whose struct fields moved (1.20.2): the design's dwords at +0x2c0..+0x320
    /// (key offsets), so the value job finds where the design's max strength sits by comparing with 1.20.1
    pub design_words: Option<Vec<i32>>,
}
#[derive(Clone, Debug, PartialEq)]
pub(super) struct TaskForce {
    pub name: String,
    pub place: Option<Place>,
    pub mission_code: i32,
    pub ships: Vec<Ship>,
}
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Fleet {
    pub name: String,
    pub home_port: Option<Place>,
    /// Assigned sea regions (key, display name).
    pub regions: Vec<(String, String)>,
    /// Assigned admiral (None: no commander).
    pub admiral: Option<String>,
    pub task_forces: Vec<TaskForce>,
}

fn ship(r: &Reader<'_>, image: u64, address: u64) -> Result<Ship> {
    expect(r, address, SHIP_VTABLE, image, "Ship")?;
    let variants = pointers(r, address + at(r, &SHIP, SHIP_VARIANTS)?, 8)?;
    let (variant, hull, max_strength) = match variants.first() {
        Some(v) if *v != 0 => {
            let v = fleetmem::variant(r, image, *v)?;
            (v.name, v.type_key, v.max_strength)
        }
        _ => (String::new(), String::new(), 0.0),
    };
    let design_words = match variants.first() {
        Some(v) if *v != 0 && xlayout::macos_fields_moved(crate::builds::READER_BUILD) => Some(
            r.read(*v + 0x2c0, 0x60)?
                .chunks(4)
                .map(|c| i32::from_le_bytes(c.try_into().unwrap()))
                .collect(),
        ),
        _ => None,
    };
    Ok(Ship {
        id: r.i32(address + at(r, &SHIP, SHIP_ID)?)?,
        name: r.string_bounded(address + at(r, &SHIP, SHIP_NAME)?, 128)?,
        unit_type: r.string_bounded(address + at(r, &SHIP, SHIP_TYPE)?, 64)?,
        hull,
        variant,
        strength: fixed_at(r, address + at(r, &SHIP, SHIP_HP)?)?,
        max_strength,
        max_organisation: fixed_at(r, address + at(r, &SHIP, SHIP_MAX_ORG)?)?,
        experience_points: fixed_at(r, address + at(r, &SHIP, SHIP_XP)?)?,
        experience_factor: fixed_at(r, address + at(r, &SHIP, SHIP_XP_FACTOR)?)?,
        morale: fixed_at(r, address + at(r, &SHIP, SHIP_MORALE)?)?,
        design_words,
    })
}
fn task_force(r: &Reader<'_>, image: u64, address: u64) -> Result<TaskForce> {
    expect(r, address, TASK_FORCE_VTABLE, image, "Task force")?;
    let mut ships = Vec::new();
    for s in pointers(r, address + at(r, &TASK_FORCE, TF_SHIPS)?, SHIP_LIMIT)? {
        if s != 0 {
            ships.push(ship(r, image, s)?);
        }
    }
    Ok(TaskForce {
        name: r.string_bounded(address + at(r, &TASK_FORCE, TF_NAME)?, 128)?,
        place: fleetmem::place(r, r.u64(address + at(r, &TASK_FORCE, TF_PROVINCE)?)?)?,
        mission_code: r.i32(address + at(r, &TASK_FORCE, TF_MISSION_CODE)?)?,
        ships,
    })
}
/// Name of the navy leader whose handle equals `handle` (`unknown` when none matches).
fn admiral_name(r: &Reader<'_>, country: u64, handle: &[u8]) -> Result<String> {
    let characters = r.u64(country + at(r, &COUNTRY, COUNTRY_CHARACTERS)?)?;
    if characters == 0 {
        return Ok("unknown".to_string());
    }
    let leaders = characters + at(r, &CHARACTERS, CHARACTERS_NAVY_LEADERS)?;
    for leader in pointers(r, leaders, 64)? {
        if leader != 0 && r.read(leader + at(r, &NAVY_LEADER, LEADER_HANDLE)?, 8)? == handle {
            return r.string_bounded(leader + at(r, &NAVY_LEADER, LEADER_NAME)?, 128);
        }
    }
    Ok("unknown".to_string())
}
/// Own fleets of `country` with their task forces and ships.
pub(super) fn fleets(r: &Reader<'_>, image: u64, country: u64) -> Result<Vec<Fleet>> {
    let mut out = Vec::new();
    for f in pointers(r, country + at(r, &COUNTRY, COUNTRY_FLEETS)?, FLEET_LIMIT)? {
        expect(r, f, FLEET_VTABLE, image, "Fleet")?;
        let mut task_forces = Vec::new();
        for tf in pointers(r, f + at(r, &FLEET, FLEET_TASK_FORCES)?, TF_LIMIT)? {
            task_forces.push(task_force(r, image, tf)?);
        }
        let mut regions = Vec::new();
        for region in pointers(r, f + at(r, &FLEET, FLEET_REGIONS)?, REGION_LIMIT)? {
            if region == 0 {
                continue;
            }
            let template = r.u64(region + at(r, &fleetmem::REGION, fleetmem::REGION_TEMPLATE)?)?;
            if template == 0 {
                continue;
            }
            let field = |off| at(r, &fleetmem::REGION_TEMPLATE_CLASS, off);
            regions.push((
                r.string_bounded(template + field(fleetmem::TEMPLATE_KEY)?, 64)?,
                r.string_bounded(template + field(fleetmem::TEMPLATE_NAME)?, 128)?,
            ));
        }
        let handle = r.read(f + at(r, &FLEET, FLEET_LEADER)?, 8)?;
        let admiral = if handle.iter().all(|b| *b == 0) {
            None
        } else {
            Some(admiral_name(r, country, &handle)?)
        };
        out.push(Fleet {
            name: r.string_bounded(f + at(r, &FLEET, FLEET_NAME)?, 128)?,
            admiral,
            home_port: fleetmem::place(r, r.u64(f + at(r, &FLEET, FLEET_HOME_PORT)?)?)?,
            regions,
            task_forces,
        });
    }
    Ok(out)
}

/// One own naval headquarters: its item object, the item's handle (hex, the command's headquarters field) and the
/// admiral it holds (None: vacant).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Headquarters {
    pub item: u64,
    pub handle: String,
    pub admiral: Option<String>,
}

/// Own naval headquarters of `country` in the game's list order (see COUNTRY_BUILDINGS).
pub(super) fn headquarters(r: &Reader<'_>, country: u64) -> Result<Vec<Headquarters>> {
    let list = r.u64(country + at(r, &COUNTRY, COUNTRY_BUILDINGS)?)?;
    if list == 0 {
        return Ok(Vec::new());
    }
    let count = r.i32(list + at(r, &BUILDINGS, BUILDINGS_COUNT)?)?;
    if !(0..=BUILDING_LIMIT).contains(&count) {
        return Err(Error::new(
            "invalid_array",
            "Customizable building list out of bounds (the layout moved?)",
        ));
    }
    let data = r.u64(list + at(r, &BUILDINGS, BUILDINGS_ITEMS)?)?;
    if count > 0 && data == 0 {
        return Err(Error::new(
            "invalid_array",
            "Customizable building list without data",
        ));
    }
    let mut out = Vec::new();
    for i in 0..count as u64 {
        let item = data + i * BUILDING_ITEM_SIZE;
        let slot = r.u64(item + at(r, &BUILDING_ITEM, ITEM_ADMIRAL_SLOT)?)?;
        if slot == 0 {
            continue;
        }
        let own = r.read(item + at(r, &BUILDING_ITEM, ITEM_HANDLE)?, 8)?;
        let held = r.read(slot + at(r, &ADMIRAL_SLOT, SLOT_ADMIRAL)?, 8)?;
        out.push(Headquarters {
            item,
            handle: handle_hex(&own),
            admiral: if held.iter().all(|b| *b == 0) {
                None
            } else {
                Some(admiral_name(r, country, &held)?)
            },
        });
    }
    Ok(out)
}

/// A {id, kind} handle as the module's hex (little-endian u64).
fn handle_hex(bytes: &[u8]) -> String {
    let mut v = [0u8; 8];
    v[..bytes.len().min(8)].copy_from_slice(&bytes[..bytes.len().min(8)]);
    format!("0x{:x}", u64::from_le_bytes(v))
}

/// The `naval_headquarters` block of hoi4_fleets. Pure.
pub(super) fn headquarters_json(hqs: &[Headquarters]) -> Value {
    let vacant = hqs.iter().filter(|h| h.admiral.is_none()).count();
    json!({
        "count": hqs.len(),
        "vacant": vacant,
        "headquarters": hqs.iter().enumerate().map(|(i, h)| json!({
            "index": i, "handle": h.handle, "admiral": h.admiral,
        })).collect::<Vec<_>>(),
        "validated": false,
        "validation": "static: the layout the game's own AI walks before it assigns an admiral to a headquarters \
            (both macOS builds); not yet compared with the headquarters roster live",
    })
}

/// Object addresses for the in-process navy family (engineer 85): each own fleet with its task forces, in the same
/// order as `fleets` reads them (memory = fleet card order), and the country's admirals (CNavyLeader objects) by name.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct NavyObjects {
    pub fleets: Vec<(u64, Vec<u64>)>,
    pub admirals: Vec<(u64, String)>,
}
pub(super) fn fleets_objects(r: &Reader<'_>, image: u64, country: u64) -> Result<NavyObjects> {
    let mut out = NavyObjects::default();
    for f in pointers(r, country + at(r, &COUNTRY, COUNTRY_FLEETS)?, FLEET_LIMIT)? {
        expect(r, f, FLEET_VTABLE, image, "Fleet")?;
        let mut tfs = Vec::new();
        for tf in pointers(r, f + at(r, &FLEET, FLEET_TASK_FORCES)?, TF_LIMIT)? {
            expect(r, tf, TASK_FORCE_VTABLE, image, "Task force")?;
            tfs.push(tf);
        }
        out.fleets.push((f, tfs));
    }
    let characters = r.u64(country + at(r, &COUNTRY, COUNTRY_CHARACTERS)?)?;
    if characters != 0 {
        let leaders = characters + at(r, &CHARACTERS, CHARACTERS_NAVY_LEADERS)?;
        for leader in pointers(r, leaders, 64)? {
            if leader != 0 {
                let name = r.string_bounded(leader + at(r, &NAVY_LEADER, LEADER_NAME)?, 128)?;
                out.admirals.push((leader, name));
            }
        }
    }
    Ok(out)
}

fn percent(part: f64, whole: f64) -> Option<f64> {
    (whole > 0.0).then(|| round3(100.0 * part / whole))
}
fn ship_json(s: &Ship) -> Value {
    let mut v = json!({"id":s.id,"name":s.name,"type":s.unit_type,"hull":s.hull,"variant":s.variant,
        "strength":s.strength,"max_strength":s.max_strength,
        "strength_percent":percent(s.strength,s.max_strength),
        "max_organisation":s.max_organisation,"experience_factor":s.experience_factor,
        "experience_points":s.experience_points,"morale":s.morale});
    if let Some(w) = &s.design_words {
        v["design_words_0x2c0"] = json!(w);
    }
    v
}
fn task_force_json(t: &TaskForce, with_ships: bool) -> Value {
    let mut by_type: BTreeMap<&str, u32> = BTreeMap::new();
    let (mut hp, mut max_hp) = (0.0, 0.0);
    for s in &t.ships {
        *by_type.entry(s.unit_type.as_str()).or_default() += 1;
        hp += s.strength;
        max_hp += s.max_strength;
    }
    let mut v = json!({"task_force":t.name,"location":fleetmem::place_json(&t.place),
        "ship_count":t.ships.len(),"ships_by_type":by_type,
        "strength":round3(hp),"max_strength":round3(max_hp),"strength_percent":percent(hp,max_hp),
        "mission":{"code":t.mission_code,"name":mission_name(t.mission_code),"validated":mission_validated(t.mission_code)},
        "admiral":null,"admiral_note":"the admiral leads the fleet: see the fleet's admiral field"});
    if with_ships {
        v["ships"] = Value::Array(t.ships.iter().map(ship_json).collect());
    }
    v
}
fn fleets_json(fleets: &[Fleet], with_ships: bool, filter: Option<&str>) -> Value {
    let wanted = filter.map(str::to_lowercase);
    let mut ships = 0;
    let mut by_type: BTreeMap<String, u32> = BTreeMap::new();
    let mut rows = Vec::new();
    for f in fleets {
        if let Some(w) = &wanted {
            let hit = f.name.to_lowercase().contains(w)
                || f.task_forces
                    .iter()
                    .any(|t| t.name.to_lowercase().contains(w));
            if !hit {
                continue;
            }
        }
        for t in &f.task_forces {
            ships += t.ships.len();
            for s in &t.ships {
                *by_type.entry(s.unit_type.clone()).or_default() += 1;
            }
        }
        rows.push(json!({"fleet":f.name,"home_port":fleetmem::place_json(&f.home_port),
            "admiral":f.admiral,"assigned_regions":f.regions.iter().map(|(k, n)| json!({"key":k,"name":n})).collect::<Vec<_>>(),
            "task_forces":f.task_forces.iter().map(|t| task_force_json(t, with_ships)).collect::<Vec<_>>()}));
    }
    json!({"fleets":rows,"totals":{"ships":ships,"ships_by_type":by_type},
        "validated":{"fleet_task_force_ship_names":true,"hulls_and_variants":true,"port_locations":true,
            "strength":"matches hull max_strength at full health; damaged values unverified",
            "mission":"codes 0 hold, 1 patrol, 2 strike_force, 3 convoy_raiding, 4 convoy_escort, 7 training, 8 reserve, 9 invasion_support were set with the game's buttons and read back; 5/6 (mines) inferred","assigned_regions":"matches the fleet panel's Active in Regions and the region names","morale":false,"experience_points":false},
        "unavailable":{"admiral_detail":"skills and traits come from hoi4_fleet_admiral list:true","fuel":"not mapped","supply":"not mapped",
            "organisation_current":"not mapped (max_organisation matches the unit definition)"}})
}

/// Every strait and canal rule for the player: the level that applies and what it lets through (straits.rs).
fn straits_rows(
    r: &Reader<'_>,
    image: u64,
    rules: &[super::straits::Rule],
    csv: &str,
) -> Result<Vec<Value>> {
    let s = super::diplomacy_state::standing(r, image)?;
    let mut out = Vec::new();
    for rule in rules {
        let mut names = Vec::new();
        let mut unread = Vec::new();
        for &p in &rule.required {
            match super::states::province_controller_id(r, image, p)? {
                Some(tag) if tag > 0 => names.push((tag, super::states::tag_name(r, image, tag)?)),
                _ => unread.push(p),
            }
        }
        out.push(super::straits::row(
            rule,
            &names,
            &unread,
            s.me,
            &s.friends,
            &s.war_pairs,
            &super::straits::passages(csv, &rule.name),
        ));
    }
    Ok(out)
}

/// `hoi4_fleets`: own fleets, task forces and (optionally) every ship.
pub(super) fn fleets_tool(process: &dyn Process, args: &Map<String, Value>) -> Result<Value> {
    let with_ships = args.get("ships").and_then(Value::as_bool).unwrap_or(false);
    let filter = args.get("fleet").and_then(Value::as_str);
    if filter.is_some_and(|f| f.len() > 64 || f.chars().any(char::is_control)) {
        return Err(Error::new("invalid_arguments", "Invalid fleet filter"));
    }
    let dir = super::mgmt::game_dir(process).ok();
    let rules = dir
        .as_ref()
        .and_then(|d| std::fs::read_to_string(d.join("map/adjacency_rules.txt")).ok())
        .map(|t| super::straits::parse_rules(&t));
    let csv = dir
        .as_ref()
        .and_then(|d| std::fs::read_to_string(d.join("map/adjacencies.csv")).ok())
        .unwrap_or_default();
    let (found, hqs, regions, straits) = super::ui::read(process, |r, image| {
        let (country, _) = economy::own_production(r, image)?;
        Ok((
            fleets(r, image, country)?,
            headquarters(r, country),
            super::airread::strategic_regions(r, image),
            rules.as_ref().map(|rs| straits_rows(r, image, rs, &csv)),
        ))
    })?;
    let mut out = fleets_json(&found, with_ships, filter);
    match straits {
        Some(Ok(rows)) => out["straits"] = json!(rows),
        Some(Err(e)) => {
            out["straits"] = Value::Null;
            out["straits_reason"] = json!(format!("{}: {}", e.code, e.message));
        }
        None => {
            out["straits"] = Value::Null;
            out["straits_reason"] =
                json!("not_read: map/adjacency_rules.txt not found in the install");
        }
    }
    let defines = super::mgmt::game_dir(process)
        .ok()
        .and_then(|dir| std::fs::read_to_string(dir.join("common/defines/00_defines.lua")).ok());
    let threshold = defines
        .as_deref()
        .and_then(super::navaldom::controlled_threshold);
    match regions.and_then(|rs| super::navaldom::sea_regions(&rs, threshold)) {
        Ok(rows) => {
            out["sea_regions"] = json!(rows);
            out["sea_regions_source"] = json!(super::navaldom::SOURCE);
            out["dominance_controlled_threshold"] = json!(threshold);
        }
        Err(e) => {
            out["sea_regions"] = Value::Null;
            out["sea_regions_reason"] = json!(format!("{}: {}", e.code, e.message));
        }
    }
    out["naval_headquarters"] = match hqs {
        Ok(h) => headquarters_json(&h),
        Err(e) => json!({"count": null, "reason": format!("not_read: {}: {}", e.code, e.message)}),
    };
    if let Some(max) = defines.as_deref().and_then(training_max_experience) {
        // Exercises raise a crew to this experience and no further: the game ends a naval
        // exercise when every ship of the task force holds it (pr3b/pp5, 17 Nov 2026).
        out["training_max_experience"] = json!(max);
    }
    Ok(out)
}

/// The experience share exercises train to: the lower bound of the level after
/// NMilitary.TRAINING_MAX_LEVEL in UNIT_EXP_LEVELS (1.19.4.1: level 2 = Regular, 0.3).
pub(super) fn training_max_experience(defines: &str) -> Option<f64> {
    let level = defines
        .lines()
        .map(str::trim_start)
        .find(|l| l.starts_with("TRAINING_MAX_LEVEL") && l[18..].trim_start().starts_with('='))
        .and_then(|l| l.split('=').nth(1))
        .and_then(|v| {
            v.trim()
                .split(|c: char| !c.is_ascii_digit())
                .next()
                .and_then(|n| n.parse::<usize>().ok())
        })?;
    let levels = defines
        .lines()
        .map(str::trim_start)
        .find(|l| l.starts_with("UNIT_EXP_LEVELS"))?;
    let inner = levels.split('{').nth(1)?.split('}').next()?;
    let values: Vec<f64> = inner
        .split(',')
        .filter_map(|v| v.trim().parse().ok())
        .collect();
    values.get(level.checked_sub(1)?).copied()
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct NavalBase {
    pub province: Option<Place>,
    pub level: i32,
}
/// Own naval bases from the strategic navy of the own country index.
/// Provinces of the own naval bases (the convoy read's list).
pub(super) fn naval_base_provinces(r: &Reader<'_>, image: u64) -> Result<Vec<i32>> {
    Ok(naval_bases(r, image)?
        .iter()
        .filter_map(|b| b.province.as_ref().map(|p| p.province))
        .collect())
}
fn naval_bases(r: &Reader<'_>, image: u64) -> Result<Vec<NavalBase>> {
    let navy = fleetmem::own_strategic(
        r,
        image,
        fleetmem::GS_NAVY_MANAGER,
        fleetmem::NAVY_BY_COUNTRY,
    )?;
    let mut out = Vec::new();
    for base in pointers(r, navy + at(r, &STRATEGIC_NAVY, STRATEGIC_NAVY_BASES)?, 64)? {
        if !is_object(r, base, NAVAL_BASE_VTABLE, image)? {
            continue;
        }
        let province = r.i32(base + at(r, &NAVAL_BASE, NAVAL_BASE_PROVINCE)?)?;
        out.push((
            province,
            r.i32(base + at(r, &NAVAL_BASE, NAVAL_BASE_LEVEL)?)?,
        ));
    }
    Ok(out
        .into_iter()
        .map(|(province, level)| NavalBase {
            province: Some(Place {
                province,
                state: None,
                region: None,
            }),
            level,
        })
        .collect())
}
/// Whether an equipment key is a convoy (the game's convoy equipment and its variants): the one
/// classification `hoi4_convoys` (its convoy lines) and `hoi4_naval_production_options` (a design's
/// `convoy` flag) share, so a caller never needs the key itself.
pub(super) fn is_convoy_key(key: &str) -> bool {
    key.starts_with("convoy")
}
/// `hoi4_convoys`: convoy count, naval bases, convoy production lines.
pub(super) fn convoys_tool(process: &dyn Process, args: &Map<String, Value>) -> Result<Value> {
    if !args.is_empty() {
        return Err(Error::new("invalid_arguments", "Unexpected argument"));
    }
    let (counts, bases, lines) = super::ui::read(process, |r, image| {
        let counts = convoy_counts(r, image)?;
        let bases = naval_bases(r, image)?;
        let lines = production_lines::own_lines(r, image)?;
        Ok((counts, bases, lines))
    })?;
    let convoy_lines: Vec<Value> = lines
        .iter()
        .filter(|l| l.key.as_deref().is_some_and(is_convoy_key))
        .map(
            |l| json!({"line_handle":l.handle,"equipment":l.key,"requested_factories":l.requested}),
        )
        .collect();
    let mut v = convoys_json(&counts, &bases, convoy_lines);
    v["naval_lines_other"] = json!(lines
        .iter()
        .filter(|l| l.naval && !l.key.as_deref().is_some_and(is_convoy_key))
        .count());
    Ok(v)
}
/// Own convoys: total in stock, in use, free (what the top bar shows) and needed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ConvoyCounts {
    pub total: i64,
    pub in_use: i64,
    pub needed: i64,
}
impl ConvoyCounts {
    pub(super) fn free(&self) -> i64 {
        self.total - self.in_use
    }
    pub(super) fn json(&self) -> Value {
        json!({"total":self.total,"in_use":self.in_use,"free":self.free(),"needed":self.needed,
            "source":"memory:country CConvoys (stock pool, in use +0x6c, needed +0x68)",
            "validated":{"free":"equal to the top-bar convoy figure (168 of 200, 32 in use for trade) on 1 January 1936",
                "total":"the convoy stock (200 = history convoys)","needed":"not compared with a screen"}})
    }
}
/// The own convoy counts (see the constants).
pub(super) fn convoy_counts(r: &Reader<'_>, image: u64) -> Result<ConvoyCounts> {
    let (country, _) = economy::own_production(r, image)?;
    let convoys = country + at(r, &COUNTRY, COUNTRY_CONVOYS)?;
    let (archetypes, _) =
        super::stockpile::pool_at(r, image, convoys + at(r, &CONVOYS, CONVOYS_POOL)?)?;
    let total: f64 = archetypes.iter().map(|a| a.stock).sum();
    Ok(ConvoyCounts {
        total: total.round() as i64,
        in_use: r.i32(convoys + at(r, &CONVOYS, CONVOYS_IN_USE)?)? as i64,
        needed: r.i32(convoys + at(r, &CONVOYS, CONVOYS_NEEDED)?)? as i64,
    })
}
fn convoys_json(counts: &ConvoyCounts, bases: &[NavalBase], lines: Vec<Value>) -> Value {
    json!({"convoys":counts.json(),
        "naval_bases":bases.iter().map(|b| json!({"province":b.province.as_ref().map(|p| p.province),"level":b.level})).collect::<Vec<_>>(),
        "naval_bases_validated":"province and level matched history/states (241=8, 6332=5)",
        "convoy_production":lines,
        "unavailable":{"escorts":"not mapped",
            "lost":"no stored counter found","routes":"SRegionalConvoyData is per region, layout not decoded"}})
}

pub(super) fn fleets_schema() -> Value {
    json!({"name":"hoi4_fleets","description":"Own navy read from game memory (no panel, no input, never pauses): fleets, task forces (location: port province, state and strategic region; ship count by type; summed strength and percent; mission code and name: hold, patrol, strike_force, convoy_raiding, convoy_escort, training, reserve, invasion_support; admiral is per fleet) and per fleet the admiral and the assigned sea regions (fleet area of operation) and, with ships:true, every ship (id, name, type, hull, design/variant, strength, max strength, max organisation, experience, morale). Filter by fleet or task-force name with `fleet`. Morale and experience fields are validated:false; fuel, supply and current organisation are not mapped. sea_regions (with the in-process module): naval dominance per strategic sea region as the region's dominance tooltip computes it (the game's own functions, nothing posted): region_id, name, own_dominance (the tooltip's control ratio 0..1: the player's and friends' share of own + enemy side dominance; null when neither side has any), own_side_dominance, enemy_side_dominance, controlled (own_dominance >= dominance_controlled_threshold, NDefines DOMINANCE_CONTROLLED_THRESHOLD_RATIO), contested_by_enemy, own_current and own_target (the player's own record: dominance now and where it is heading); land regions are left out. Without the module sea_regions is null with sea_regions_reason. straits: every strait and canal rule of map/adjacency_rules.txt for the player: rule, controllers of its required provinces, level (contested, enemy, friend or neutral, chosen as the file's header says the game chooses: contested when two controllers are at war with each other, enemy when one is at war with the player, friend when one is the player, a faction member, overlord, subject or gives the player military access, else neutral), allowed {army, navy, submarine, trade} at that level, passages (adjacencies.csv from, to, through) and may_be_closed_by_script (the flags an is_disabled trigger tests; not evaluated), script_gated (true when a script trigger can change the outcome) and allowed_is_final (false when script_gated or a required province's controller was unread: no gate may treat allowed as final then). naval_headquarters: own naval headquarters (count, vacant, per headquarters its index, handle and admiral or null when vacant), read as the game's own AI walks them; validated:false until compared with the headquarters roster live (reason instead when not read).","inputSchema":{"type":"object","properties":{"ships":{"type":"boolean","default":false},"fleet":{"type":"string","maxLength":64}},"additionalProperties":false}})
}
pub(super) fn convoys_schema() -> Value {
    json!({"name":"hoi4_convoys","description":"Own convoys read from game memory (no input, never pauses): convoys.total (in stock), in_use (trade, supply and transfers), free (total minus in use, the figure the top bar shows) and needed; own naval bases with level; the convoy production lines. Escorts, convoy routes and lost convoys are not mapped and are listed under unavailable.","inputSchema":{"type":"object","properties":{},"additionalProperties":false}})
}

#[cfg(test)]
mod tests {
    use super::super::testmem::{Mem, IMAGE};
    use super::*;

    /// One fleet, one task force at a port, two ships of one variant.
    fn world(mem: &Mem) -> u64 {
        let country = mem.alloc(0x1100);
        let variant = mem.alloc(0x500);
        mem.u64(variant, IMAGE + fleetmem::VARIANT_VTABLE);
        mem.i32(variant + fleetmem::VARIANT_ID, 1347);
        mem.string(variant + fleetmem::VARIANT_NAME, "Deutschland");
        mem.string(variant + fleetmem::VARIANT_CLASS_SUFFIX, "Klasse");
        mem.i32(variant + fleetmem::VARIANT_MAX_STRENGTH, 22_000_000);
        let kind = mem.alloc(0x300);
        mem.string(kind + fleetmem::TYPE_KEY, "ship_hull_cruiser_panzerschiff");
        mem.u64(variant + fleetmem::VARIANT_TYPE, kind);
        let mut ships = Vec::new();
        for (id, name) in [(31, "Deutschland"), (32, "Admiral Scheer")] {
            let s = mem.alloc(0x900);
            mem.u64(s, IMAGE + SHIP_VTABLE);
            mem.i32(s + SHIP_ID, id);
            mem.string(s + SHIP_TYPE, "heavy_cruiser");
            mem.string(s + SHIP_NAME, name);
            mem.pointer_array(s + SHIP_VARIANTS, &[variant]);
            mem.i32(s + SHIP_HP, if id == 31 { 22_000_000 } else { 11_000_000 });
            mem.i32(s + SHIP_MAX_ORG, 4_000_000);
            mem.i32(s + SHIP_XP_FACTOR, 30_000);
            mem.i32(s + SHIP_MORALE, 10_000_000);
            ships.push(s);
        }
        let region = mem.alloc(0x100);
        let template = mem.alloc(0x100);
        mem.string(template + fleetmem::TEMPLATE_NAME, "North-West Germany");
        mem.string(template + fleetmem::TEMPLATE_KEY, "STRATEGICREGION_6");
        mem.u64(region + fleetmem::REGION_TEMPLATE, template);
        let state = mem.alloc(0x100);
        mem.i32(state + fleetmem::STATE_ID, 56);
        let province = mem.alloc(0x200);
        mem.i32(province + fleetmem::PROVINCE_ID, 241);
        mem.u64(province + fleetmem::PROVINCE_STATE, state);
        mem.u64(province + fleetmem::PROVINCE_REGION, region);
        let tf = mem.alloc(0x500);
        mem.u64(tf, IMAGE + TASK_FORCE_VTABLE);
        mem.string(tf + TF_NAME, "Hochseeflotte");
        mem.u64(tf + TF_PROVINCE, province);
        mem.pointer_array(tf + TF_SHIPS, &ships);
        let fleet = mem.alloc(0x300);
        mem.u64(fleet, IMAGE + FLEET_VTABLE);
        mem.string(fleet + FLEET_NAME, "Kriegsmarine");
        mem.u64(fleet + FLEET_HOME_PORT, province);
        mem.pointer_array(fleet + FLEET_TASK_FORCES, &[tf]);
        mem.pointer_array(country + COUNTRY_FLEETS, &[fleet]);
        country
    }

    #[test]
    fn reads_fleets_task_forces_and_ships() {
        let mem = Mem::new();
        let country = world(&mem);
        let r = Reader::new(&mem);
        let found = fleets(&r, IMAGE, country).unwrap();
        assert_eq!(found.len(), 1);
        let tf = &found[0].task_forces[0];
        assert_eq!(tf.name, "Hochseeflotte");
        assert_eq!(tf.place.as_ref().unwrap().state, Some(56));
        assert_eq!(tf.ships[1].name, "Admiral Scheer");
        assert_eq!(tf.ships[0].variant, "Deutschland");
        assert_eq!(tf.ships[0].hull, "ship_hull_cruiser_panzerschiff");
        assert_eq!(tf.ships[0].max_organisation, 40.0);
        let hq = headquarters_json(&[
            Headquarters {
                item: 1,
                handle: "0x200000011".into(),
                admiral: Some("Raeder".into()),
            },
            Headquarters {
                item: 2,
                handle: "0x200000012".into(),
                admiral: None,
            },
        ]);
        assert_eq!(
            (hq["count"].as_u64(), hq["vacant"].as_u64()),
            (Some(2), Some(1))
        );
        assert_eq!(hq["headquarters"][1]["admiral"], Value::Null);
        assert_eq!(hq["headquarters"][0]["handle"], "0x200000011");
        assert_eq!(handle_hex(&[0x11, 0, 0, 0, 2, 0, 0, 0]), "0x200000011");
        let v = fleets_json(&found, true, None);
        let tf = &v["fleets"][0]["task_forces"][0];
        assert_eq!(tf["ship_count"], 2);
        assert_eq!(tf["ships_by_type"]["heavy_cruiser"], 2);
        assert_eq!(tf["strength_percent"], 75.0);
        assert_eq!(tf["location"]["region"], "North-West Germany");
        assert_eq!(tf["ships"][0]["name"], "Deutschland");
        assert_eq!(v["totals"]["ships"], 2);
        let none = fleets_json(&found, false, Some("zzz"));
        assert!(none["fleets"].as_array().unwrap().is_empty());
        assert!(
            fleets_json(&found, false, Some("hochsee"))["fleets"][0]["task_forces"][0]
                .get("ships")
                .is_none()
        );
    }
    #[test]
    fn refuses_wrong_object_types() {
        let mem = Mem::new();
        let country = world(&mem);
        let fleet = mem.alloc(0x300);
        mem.pointer_array(country + COUNTRY_FLEETS, &[fleet]);
        let r = Reader::new(&mem);
        assert_eq!(
            fleets(&r, IMAGE, country).unwrap_err().code,
            "invalid_object"
        );
    }
    #[test]
    fn convoy_json_reports_count_and_gaps() {
        let v = convoys_json(
            &ConvoyCounts {
                total: 200,
                in_use: 32,
                needed: 32,
            },
            &[NavalBase {
                province: Some(Place {
                    province: 241,
                    state: None,
                    region: None,
                }),
                level: 8,
            }],
            vec![],
        );
        assert_eq!(v["convoys"]["total"], 200);
        assert_eq!(v["convoys"]["free"], 168);
        assert_eq!(v["convoys"]["in_use"], 32);
        assert_eq!(v["naval_bases"][0]["level"], 8);
        assert!(v["unavailable"]["escorts"].is_string());
    }

    #[test]
    fn the_training_maximum_comes_from_the_defines() {
        let text = "\tTRAINING_MAX_LEVEL = 2,\n\tDEPLOY_TRAINING_MAX_LEVEL = 1,\n\tUNIT_EXP_LEVELS = { 0.1, 0.3, 0.75, 0.9 },\t-- x\n";
        assert_eq!(super::training_max_experience(text), Some(0.3));
        assert_eq!(super::training_max_experience("nothing"), None);
    }
}
