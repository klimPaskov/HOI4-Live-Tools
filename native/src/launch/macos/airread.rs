//! `hoi4_air`: read-only own air wings and air bases from macOS memory
//! (089EA519). Unlike `hoi4_air_wings` it opens no panel and sends no input.
//!
//! Mapped live on 26 October 2026 (Germany, April 1938). Validated against
//! `history/units/GER_1936_air_bba.txt`: the wing names at each air base match
//! (state 64: Jagdgeschwader 132 and Kampfgeschwader 153; state 763:
//! Jagdgeschwader 232; ...) and base capacity is 200 per air base level for
//! the states whose level could be read from history (50: 2, 51: 3). Mission
//! mask and region are read from other countries' wings (fighters 1 = air
//! superiority, training 2048 = frame 12 - 1 of the mission toolbar); no
//! German wing had a mission to compare; validated against own orders on 26 October 2026.
use super::air::MISSIONS;
use super::fleetmem::{self, expect, pointers, AIR_BY_COUNTRY, GS_AIR_MANAGER};
use crate::{
    error::{Error, Result},
    memory::Reader,
    platform::Process,
    xlayout::{self, fld},
};
use serde_json::{json, Map, Value};
use std::{collections::BTreeMap, path::Path};

const STRATEGIC_AIR_VTABLE: u64 = 0x3519d70;
const SA_BASES: u64 = 0x10;
const BASE_VTABLE: u64 = 0x3519d08;
const BASE_ID: u64 = 0xc;
const BASE_STATE: u64 = 0x68;
const BASE_PROVINCE: u64 = 0x70;
const BASE_CAPACITY: u64 = 0x78;
const BASE_CONTAINERS: u64 = 0x48;
const CONTAINER_VTABLE: u64 = 0x3519c88;
const CONTAINER_POOLS: u64 = 0xb8;
/// i32 country (tag) index of the container's owner: a base holds one container per country
/// whose wings stand there (an ally's wings at a shared base included). Found live 18 Nov 2026
/// (bp2 1939, Germany 1 beside Italy 16 at the same bases).
const CONTAINER_OWNER: u64 = 0xb0;
const POOL_VTABLE: u64 = 0x34ac6c0;
const POOL_WINGS: u64 = 0x28;
pub(super) const WING_VTABLE: u64 = 0x34ac5f8;
pub(super) const WING_NAME: u64 = 0x938;
const WING_UNIT: u64 = 0x320;
const WING_PLANES: u64 = 0x74;
const WING_MANPOWER: u64 = 0x78;
const WING_MISSIONS: u64 = 0x98;
const WING_VARIANTS: u64 = 0x1e8;
/// Destination air base id while the wing flies a transfer, 0 otherwise (JG 132 rebased from state
/// 64 to 66 read base id 10, JG 134 to state 56 read 4, JG 136 to 64 read 9; 0 for resting wings).
const WING_TRANSFER_BASE: u64 = 0x44;
/// `CStrategicRegion` file id (the N of map/strategicregions/N-Name.txt) +0x40; used for the region
/// of an air base (province +0xc8 -> region).
const REGION_FILE: u64 = 0x40;
/// A wing's assigned strategic region: pointer to its `CStrategicRegion` at +0xb8, null while the
/// wing stands by. Set by a mission order and cleared by Hold (read live 26 October 2026: JG 1 held
/// -> null, air superiority over North-West Germany -> pointer, Hold -> null again); the mission mask
/// at +0x98 and the province list at +0xc0 stay stale after a Hold, so only the pointer counts.
const WING_REGION_PTR: u64 = 0xb8;
/// The army a wing is attached to: pointer to the army's unit-group object at +0x950, written by
/// the right click on an army card (read live 23 November 2026, 1.19.4.1: SKG 1 0 -> Armee West
/// Nord's object, then -> Panzergruppe Ost's; the army's own object gained a one-entry array at
/// +0x70/+0x78 each time). A wing loaded attached from a save can read 0 until it is attached again.
pub(super) const WING_ATTACHED_ARMY: u64 = 0x950;
/// The wing's reinforcement rule, a byte 0..3 (1.20.1 binary: CSetWingReinforcementPreferenceCommand's execute
/// 0x100a27b00 stores its byte at the wing object +0x964 for every wing it names; its check refuses 4 and above). The
/// air wing view offers four rules (localisation AIR_REINFORCE_OBSOLETE_ONLY, _ANY, _ONLY_NEW, _ONLY_SAME); the
/// byte-to-rule order is the localisation's order and is not yet compared with the view (validated:false).
const WING_REINFORCE_RULE: u64 = 0x964;
pub(super) const REINFORCE_RULES: [&str; 4] = ["obsolete_only", "any", "only_new", "only_same"];
/// Owners of the fields above (macOS 1.19.4.1 RTTI names and vtables).
const STRATEGIC_AIR: xlayout::Class = xlayout::Class::new("CStrategicAir", STRATEGIC_AIR_VTABLE);
const BASE: xlayout::Class = xlayout::Class::new("CAirBase", BASE_VTABLE);
const CONTAINER: xlayout::Class = xlayout::Class::new("CCountryAirContainer", CONTAINER_VTABLE);
const POOL: xlayout::Class = xlayout::Class::new("CAirWingPool", POOL_VTABLE);
pub(super) const WING: xlayout::Class = xlayout::Class::new("CAirWing", WING_VTABLE);
/// Aircraft capacity of one air base level.
pub(super) const CAPACITY_PER_LEVEL: i32 = 200;

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Wing {
    pub name: String,
    pub unit: String,
    pub equipment: String,
    pub variant: String,
    pub planes: i32,
    pub manpower: i32,
    pub mission_mask: i32,
    /// File id of the assigned strategic region (0: standing by).
    pub region_id: i32,
    pub region_name: Option<String>,
    pub base_id: i32,
    pub base_state: Option<i32>,
    pub transfer_base_id: i32,
    /// The wing object's address (probes map its fields from it).
    pub address: u64,
    /// The army the wing is attached to (hoi4_air_attach), by name; None when not attached or the
    /// link reads 0 (a wing loaded attached from a save reads unlinked until attached again).
    pub attached_army: Option<String>,
    /// The variant's air_range (km) as the variant carries it; None when unread.
    pub range_km: Option<f64>,
    /// The reinforcement rule byte (WING_REINFORCE_RULE); None when unread.
    pub reinforce_rule: Option<u8>,
}
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Base {
    pub id: i32,
    pub state: Option<i32>,
    pub province: i32,
    pub capacity: i32,
    /// File id of the strategic region the base lies in.
    pub region_id: Option<i32>,
    /// The base object's address and its region object's (0: none); the in-process backend names them and the
    /// module re-checks each by its exact class.
    pub address: u64,
    pub region_address: u64,
}

fn wing(r: &Reader<'_>, image: u64, address: u64, base: &Base) -> Result<Wing> {
    expect(r, address, WING_VTABLE, image, "Air wing")?;
    let abi = r.string_abi();
    let w = |offset: u64| fld(abi, &WING, offset);
    let variants = pointers(r, address + w(WING_VARIANTS)?, 64)?;
    let (variant, equipment, range_km) = match variants.first() {
        Some(v) if *v != 0 => {
            let range = fleetmem::stats(r, *v)
                .ok()
                .and_then(|s| s.get("air_range").and_then(Value::as_f64));
            let v = fleetmem::variant(r, image, *v)?;
            (v.name, v.type_key, range)
        }
        _ => (String::new(), String::new(), None),
    };
    let (region_id, region_name) = match r.u64(address + w(WING_REGION_PTR)?)? {
        0 => (0, None),
        region => {
            let template =
                r.u64(region + fld(abi, &fleetmem::REGION, fleetmem::REGION_TEMPLATE)?)?;
            let name = if template == 0 {
                None
            } else {
                Some(r.string_bounded(
                    template
                        + fld(
                            abi,
                            &fleetmem::REGION_TEMPLATE_CLASS,
                            fleetmem::TEMPLATE_NAME,
                        )?,
                    128,
                )?)
            };
            (
                r.i32(region + fld(abi, &fleetmem::REGION, REGION_FILE)?)?,
                name,
            )
        }
    };
    Ok(Wing {
        region_id,
        region_name,
        name: r.string_bounded(address + w(WING_NAME)?, 128)?,
        unit: r.string_bounded(address + w(WING_UNIT)?, 64)?,
        equipment,
        variant,
        planes: r.i32(address + w(WING_PLANES)?)?,
        manpower: r.i32(address + w(WING_MANPOWER)?)?,
        mission_mask: r.i32(address + w(WING_MISSIONS)?)?,
        base_id: base.id,
        base_state: base.state,
        transfer_base_id: r.i32(address + w(WING_TRANSFER_BASE)?)?,
        address,
        attached_army: w(WING_ATTACHED_ARMY)
            .ok()
            .and_then(|at| r.u64(address + at).ok())
            .filter(|a| *a != 0)
            .and_then(|a| super::armies::army_name(r, a).ok())
            .filter(|n| !n.is_empty()),
        range_km,
        reinforce_rule: w(WING_REINFORCE_RULE)
            .ok()
            .and_then(|at| r.byte(address + at).ok())
            .filter(|b| *b < 4),
    })
}
/// A wing's reinforcement state (pure): the rule it reinforces by and its variants. The game's reinforcement limit (the
/// wing view's "Set Limit") is not located; `aircraft` is the strength now.
pub(super) fn reinforcement_json(w: &Wing) -> Value {
    json!({"rule": w.reinforce_rule.map(|b| REINFORCE_RULES[b as usize]), "rule_byte": w.reinforce_rule,
        "aircraft": w.planes, "variant": (!w.variant.is_empty()).then_some(&w.variant),
        "limit": null, "limit_reason": "the wing's reinforcement limit is not located",
        "validated": false})
}

/// Own air bases and the wings stationed at each, from `strategic`.
// ---- air superiority per region, the player's side ------------------------------------------------
// research-1210/AIR-SUPERIORITY.md, checked against the binary (1.20.1 B8BF4554) by seat H2 on 10 Dec: the record
// getter 0x100a01400 is `region ? *(sa + 0xe0) + *(i32*)(region + 0x58) * 0xb0 : static zero record`; the region
// window's bar 0x102436970 takes the PLAYER's CStrategicAir (0x1012589d0: gs +0x630, count +0x3c, table +0x30 by
// country index), reads rec[0] (our power) and rec[1] (enemy power), shows the bar only when their sum >= 1 and fills
// it with our / (our + enemy) capped at 1. The tooltip shows rec[2] as WE_COVERAGE. Only the player's own record:
// exactly what the region window shows, never another country's. Not yet compared live (research section 7).
const SA_REGION_RECORDS: u64 = 0xe0;
const SA_REGION_MISSIONS: u64 = 0x98;
const REGION_RECORD_STRIDE: u64 = 0xb0;
const MISSION_LIST_STRIDE: u64 = 0x18;
const MISSION_LIST_COUNT: u64 = 0xc;
const REGION_INDEX: u64 = 0x58;
const GS_STRATEGIC_REGIONS: u64 = 0x2a8;
/// CFixedPoint: 1.0 = 100000.
const FP_ONE: f64 = 100_000.0;

/// One region's air superiority row as the region window shows it (pure): `shown` only when our + enemy power >= 1
/// (raw), then the bar's percentage our / (our + enemy) capped at 100; else the disabled text, `no_wings` when the
/// player has no mission in the region.
pub(super) fn superiority_row(
    region_id: i32,
    our: i64,
    enemy: i64,
    coverage: i64,
    own_missions: i32,
) -> Value {
    let sum = our.saturating_add(enemy);
    let shown = sum >= 1;
    let pct = shown.then(|| {
        let v = (i128::from(our.max(0)) * 100_000 / i128::from(sum)).min(100_000);
        (v as f64 / 100.0).round() / 10.0
    });
    json!({"region_id": region_id, "shown": shown, "superiority_pct": pct,
        "our_air_power": shown.then(|| (our as f64 / FP_ONE * 10.0).round() / 10.0),
        "enemy_air_power": shown.then(|| (enemy as f64 / FP_ONE * 10.0).round() / 10.0),
        "our_coverage_pct": shown.then(|| (coverage.clamp(0, 100_000) as f64 / 100.0).round() / 10.0),
        "no_wings": !shown && own_missions == 0})
}

/// Every strategic region of the game state: (object address, region file id, name), slot 0 skipped as the game's
/// own loops do. Used by the naval dominance read (navaldom.rs), which hands the addresses to the in-process module.
pub(super) fn strategic_regions(
    r: &Reader<'_>,
    image: u64,
) -> Result<Vec<(u64, i32, Option<String>)>> {
    let abi = r.string_abi();
    let g = crate::game::layout(r);
    let gs = r.u64(image + g.gs_global)?;
    let (_, regions, count) =
        r.array_header(gs + fld(abi, &fleetmem::GAME_STATE, GS_STRATEGIC_REGIONS)?)?;
    if count > 4096 {
        return Err(Error::new(
            "invalid_array",
            "strategic regions exceed bound",
        ));
    }
    let mut out = Vec::new();
    for i in 1..count as u64 {
        let region = r.u64(regions + 8 * i)?;
        if region == 0 {
            continue;
        }
        let id = r.i32(region + fld(abi, &fleetmem::REGION, REGION_FILE)?)?;
        let template = r.u64(region + fld(abi, &fleetmem::REGION, fleetmem::REGION_TEMPLATE)?)?;
        let name = if template == 0 {
            None
        } else {
            r.string_bounded(
                template
                    + fld(
                        abi,
                        &fleetmem::REGION_TEMPLATE_CLASS,
                        fleetmem::TEMPLATE_NAME,
                    )?,
                128,
            )
            .ok()
        };
        out.push((region, id, name));
    }
    Ok(out)
}

/// The player's side's air superiority in every strategic region where the region window would show a bar (our +
/// enemy power >= 1), from the player's own CStrategicAir per-region records.
pub(super) fn superiority(r: &Reader<'_>, image: u64, strategic: u64) -> Result<Vec<Value>> {
    expect(r, strategic, STRATEGIC_AIR_VTABLE, image, "Strategic air")?;
    let abi = r.string_abi();
    let g = crate::game::layout(r);
    let gs = r.u64(image + g.gs_global)?;
    let (_, regions, count) =
        r.array_header(gs + fld(abi, &fleetmem::GAME_STATE, GS_STRATEGIC_REGIONS)?)?;
    if count > 4096 {
        return Err(Error::new(
            "invalid_array",
            "strategic regions exceed bound",
        ));
    }
    let records = r.u64(strategic + fld(abi, &STRATEGIC_AIR, SA_REGION_RECORDS)?)?;
    let (_, missions, mcount) =
        r.array_header(strategic + fld(abi, &STRATEGIC_AIR, SA_REGION_MISSIONS)?)?;
    if records == 0 {
        return Err(Error::new(
            "not_mapped",
            "the player's air records are not allocated",
        ));
    }
    let mut out = Vec::new();
    // slot 0 is unused (the game's own loops start at 1)
    for i in 1..count as u64 {
        let region = r.u64(regions + 8 * i)?;
        if region == 0 {
            continue;
        }
        let index = r.i32(region + fld(abi, &fleetmem::REGION, REGION_INDEX)?)?;
        if index < 0 || index as usize >= count {
            return Err(Error::new(
                "torn_read",
                format!("region index {index} outside 0..{count}"),
            ));
        }
        let rec = records + index as u64 * REGION_RECORD_STRIDE;
        let (our, enemy, cov) = (
            r.u64(rec)? as i64,
            r.u64(rec + 8)? as i64,
            r.u64(rec + 0x10)? as i64,
        );
        let own_missions = if (index as usize) < mcount {
            r.i32(missions + index as u64 * MISSION_LIST_STRIDE + MISSION_LIST_COUNT)?
        } else {
            0
        };
        let id = r.i32(region + fld(abi, &fleetmem::REGION, REGION_FILE)?)?;
        let row = superiority_row(id, our, enemy, cov, own_missions);
        if row["shown"] == true {
            out.push(row);
        }
    }
    Ok(out)
}

pub(super) fn bases_and_wings(
    r: &Reader<'_>,
    image: u64,
    strategic: u64,
) -> Result<(Vec<Base>, Vec<Wing>)> {
    // Only the player's own wings: an unreadable tag (no game state) reads every container.
    let owner = fleetmem::own_tag(r, image).ok();
    bases_and_wings_owned(r, image, strategic, owner)
}
pub(super) fn bases_and_wings_owned(
    r: &Reader<'_>,
    image: u64,
    strategic: u64,
    owner: Option<i32>,
) -> Result<(Vec<Base>, Vec<Wing>)> {
    expect(r, strategic, STRATEGIC_AIR_VTABLE, image, "Strategic air")?;
    let abi = r.string_abi();
    let f = |class: &xlayout::Class, offset: u64| fld(abi, class, offset);
    let mut bases = Vec::new();
    let mut wings = Vec::new();
    // Sanity bounds only: a 1939 Germany (aig1 study, st1) overflowed the first ones (128 bases,
    // 32 pools, 64 wings a pool, 8 variants a wing) and every air read and order failed.
    for b in pointers(r, strategic + f(&STRATEGIC_AIR, SA_BASES)?, 2048)? {
        expect(r, b, BASE_VTABLE, image, "Air base")?;
        let state = r.u64(b + f(&BASE, BASE_STATE)?)?;
        let province = r.u64(b + f(&BASE, BASE_PROVINCE)?)?;
        let region_address = if province == 0 {
            0
        } else {
            r.u64(province + f(&fleetmem::PROVINCE, fleetmem::PROVINCE_REGION)?)?
        };
        let region_id = match region_address {
            0 => None,
            region => Some(r.i32(region + f(&fleetmem::REGION, REGION_FILE)?)?),
        };
        let base = Base {
            region_id,
            address: b,
            region_address,
            id: r.i32(b + f(&BASE, BASE_ID)?)?,
            state: if state == 0 {
                None
            } else {
                Some(r.i32(state + f(&fleetmem::STATE, fleetmem::STATE_ID)?)?)
            },
            province: if province == 0 {
                0
            } else {
                r.i32(province + f(&fleetmem::PROVINCE, fleetmem::PROVINCE_ID)?)?
            },
            capacity: r.i32(b + f(&BASE, BASE_CAPACITY)?)?,
        };
        for container in pointers(r, b + f(&BASE, BASE_CONTAINERS)?, 16)? {
            expect(r, container, CONTAINER_VTABLE, image, "Air container")?;
            if let Some(tag) = owner {
                if r.i32(container + f(&CONTAINER, CONTAINER_OWNER)?)? != tag {
                    continue;
                }
            }
            for pool in pointers(r, container + f(&CONTAINER, CONTAINER_POOLS)?, 256)? {
                expect(r, pool, POOL_VTABLE, image, "Air wing pool")?;
                for w in pointers(r, pool + f(&POOL, POOL_WINGS)?, 512)? {
                    wings.push(wing(r, image, w, &base)?);
                }
            }
        }
        bases.push(base);
    }
    Ok((bases, wings))
}

/// builder 234: own wings at other countries' air bases (air volunteers: the game keeps a wing
/// sent abroad in the host's air base, in a container owned by us). Every other strategic slot
/// is walked; a slot whose read fails is skipped (another country's table is not ours to judge).
pub(super) fn wings_abroad(r: &Reader<'_>, image: u64, own: u64, owner: i32) -> Vec<Wing> {
    let Ok(slots) = fleetmem::strategic_slots(r, image, GS_AIR_MANAGER, AIR_BY_COUNTRY) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for slot in slots.into_iter().filter(|s| *s != own) {
        if let Ok((_, wings)) = bases_and_wings_owned(r, image, slot, Some(owner)) {
            out.extend(wings);
        }
    }
    out
}
/// builder 234: the air bases of the country `tag` (a three-letter tag or `?<index>`) and our own
/// wings stationed there.
pub(super) fn host_bases(r: &Reader<'_>, image: u64, tag: &str) -> Result<(Vec<Base>, Vec<Wing>)> {
    let index = super::diplomacy_state::tag_index_of(r, image, tag)?;
    let owner = fleetmem::own_tag(r, image)?;
    if index == owner {
        return Err(Error::new(
            "invalid_arguments",
            "host names our own country",
        ));
    }
    let slot = fleetmem::strategic_of_tag(r, image, GS_AIR_MANAGER, AIR_BY_COUNTRY, index)
        .map_err(|_| Error::new("air_base_unknown", format!("{tag} has no air bases")))?;
    bases_and_wings_owned(r, image, slot, Some(owner))
}
/// Mission names set in `mask` (bit n = toolbar frame n + 1).
/// Training runs with no region (region 0, the bit set): the game shows "Pilot Exercises".
/// The training mission's bit in a wing's mission mask (from the mission list; 0 when it has none).
pub(super) fn training_mask() -> i32 {
    MISSIONS
        .iter()
        .find(|(n, _)| *n == "training")
        .map_or(0, |(_, f)| 1 << (f - 1))
}

pub(super) fn training(mask: i32) -> bool {
    MISSIONS
        .iter()
        .find(|(n, _)| *n == "training")
        .is_some_and(|(_, f)| mask & (1 << (f - 1)) != 0)
}

pub(super) fn missions_in(mask: i32) -> Vec<&'static str> {
    MISSIONS
        .iter()
        .filter(|(_, frame)| (1..=31).contains(frame) && mask & (1 << (frame - 1)) != 0)
        .map(|(n, _)| *n)
        .collect()
}
/// `N-Name.txt` of map/strategicregions -> (N, Name).
pub(super) fn parse_region_file(name: &str) -> Option<(i32, String)> {
    let stem = name.strip_suffix(".txt")?;
    let (id, label) = stem.split_once('-')?;
    Some((id.parse().ok()?, label.trim().to_string()))
}
pub(super) fn region_names(dir: &Path) -> BTreeMap<i32, String> {
    let mut out = BTreeMap::new();
    if let Ok(entries) = std::fs::read_dir(dir.join("map/strategicregions")) {
        for e in entries.flatten() {
            if let Some((id, name)) = e.file_name().to_str().and_then(parse_region_file) {
                out.insert(id, name);
            }
        }
    }
    out
}

/// One localisation line ` STRATEGICREGION_17: "Ethiopian Highlands"` -> (17, name).
pub(super) fn parse_region_display(line: &str) -> Option<(i32, String)> {
    let rest = line.trim_start().strip_prefix("STRATEGICREGION_")?;
    let (id, text) = rest.split_once(':')?;
    let name = text.split('"').nth(1)?.trim();
    (!name.is_empty()).then_some((id.parse().ok()?, name.to_string()))
}

/// The regions' display names (the names the air map and the game's texts show), from the
/// English localisation. The map file names differ from them for some regions (file
/// `17-Africa.txt` is the region shown as Ethiopian Highlands), and a plan written from what
/// the game shows names the display name.
pub(super) fn region_display_names(dir: &Path) -> BTreeMap<i32, String> {
    let mut out = BTreeMap::new();
    if let Ok(entries) = std::fs::read_dir(dir.join("localisation/english")) {
        for e in entries.flatten() {
            let file = e.file_name();
            if !file
                .to_str()
                .is_some_and(|n| n.contains("strategic_region"))
            {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(e.path()) {
                out.extend(text.lines().filter_map(parse_region_display));
            }
        }
    }
    out
}

fn view(
    bases: &[Base],
    wings: &[Wing],
    names: &BTreeMap<i32, String>,
    filter: Option<&str>,
    geo: Option<&super::aircover::RegionGeometry>,
) -> Value {
    let province_of = |id: i32| bases.iter().find(|b| b.id == id).map(|b| b.province);
    let wanted = filter.map(str::to_lowercase);
    let wing_rows: Vec<Value> = wings
        .iter()
        .filter(|w| {
            wanted
                .as_ref()
                .is_none_or(|f| w.name.to_lowercase().contains(f))
        })
        .map(|w| {
            json!({"wing":w.name,"unit_type":w.unit,"aircraft_type":w.equipment,"variant":(!w.variant.is_empty()).then_some(&w.variant),
                "aircraft":w.planes,"manpower":w.manpower,
                "air_base":{"base_id":w.base_id,"state_id":w.base_state},
                "transfer_to_base_id":(w.transfer_base_id > 0).then_some(w.transfer_base_id),
                "missions":if w.region_id > 0 { missions_in(w.mission_mask) } else if training(w.mission_mask) { vec!["training"] } else { Vec::new() },
                "standing_by":w.region_id <= 0 && !training(w.mission_mask),"last_mission_selection":missions_in(w.mission_mask),
                "attached_army":w.attached_army,"air_range_km":w.range_km,
                "reinforcement":reinforcement_json(w),
                "coverage":geo.zip(province_of(w.base_id)).map_or(Value::Null, |(g, p)| super::aircover::wing_row(g, w.region_id, p, w.range_km)),
                "region":(w.region_id > 0).then(|| json!({"id":w.region_id,"name":w.region_name.as_ref().or_else(|| names.get(&w.region_id))}))})
        })
        .collect();
    // REACH (seat 300): per base, the least range that covers each region an own wing flies over
    // in full, so a wing short of its region finds the base that reaches it (c13w2, 6 Dec 2026:
    // 14 fighter wings flew over Benelux from Emsland at 0.436 coverage while bases in Western
    // Germany covered it whole)
    let mut flown: Vec<i32> = wings
        .iter()
        .map(|w| w.region_id)
        .filter(|r| *r > 0)
        .collect();
    flown.sort_unstable();
    flown.dedup();
    let base_rows: Vec<Value> = bases
        .iter()
        .map(|b| {
            let reach: Vec<Value> = geo
                .map(|g| {
                    flown
                        .iter()
                        .filter_map(|r| {
                            g.range_for(*r, b.province, 1.0)
                                .map(|km| json!({"region_id": r, "range_for_full_km": km}))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let here: Vec<&Wing> = wings.iter().filter(|w| w.base_id == b.id).collect();
            let used: i32 = here.iter().map(|w| w.planes).sum();
            json!({"base_id":b.id,"state_id":b.state,"province":b.province,
                "region":b.region_id.map(|id| json!({"id":id,"name":names.get(&id)})),
                "level":b.capacity / CAPACITY_PER_LEVEL,"capacity":b.capacity,
                "aircraft_stationed":used,"free":b.capacity - used,
                "over_capacity":super::aircover::over_capacity(b.capacity, used),
                "reach_full_km":reach,
                "wings":here.iter().map(|w| w.name.as_str()).collect::<Vec<_>>()})
        })
        .collect();
    json!({"wings":wing_rows,"air_bases":base_rows,
        "validated":{"wing_names_and_bases":true,"base_capacity":true,"aircraft_count":"matches the 40/80 aircraft of the 1936 history once reinforced; current values unverified",
            "missions":"mask bits 1 (air superiority) and 2 (CAS) read after own orders, 26 October 2026","region":"pointer at wing +0xb8 (file id +0x40, template name); null while standing by; matched the overview's Area text for Western and Eastern Germany, North-West Germany and Western Poland","level":"capacity / 200, matches states 50 and 51"},
        "coverage_method":super::aircover::METHOD,"km_per_pixel":geo.map(|g| g.km_per_pixel),
        "unavailable":{"organisation":"wings have none","fuel":"not mapped",
            "aces":"not mapped","air_superiority_by_region":"not mapped"}})
}

/// `hoi4_air`.
pub(super) fn tool(process: &dyn Process, args: &Map<String, Value>) -> Result<Value> {
    let filter = args.get("wing").and_then(Value::as_str);
    if filter.is_some_and(|f| f.len() > 64 || f.chars().any(char::is_control)) {
        return Err(Error::new("invalid_arguments", "Invalid wing filter"));
    }
    let host = args.get("host").and_then(Value::as_str);
    if host.is_some_and(|t| !super::volunteers::valid_tag(t)) {
        return Err(Error::new(
            "invalid_arguments",
            "host must be a country tag or ?<index>",
        ));
    }
    let abroad = host.is_some() || args.get("abroad").and_then(Value::as_bool) == Some(true);
    let (bases, mut wings, hosted) = super::ui::read(process, |r, image| {
        let own = fleetmem::own_strategic(r, image, GS_AIR_MANAGER, AIR_BY_COUNTRY)?;
        let (bases, mut wings) = bases_and_wings(r, image, own)?;
        if abroad {
            let owner = fleetmem::own_tag(r, image)?;
            wings.extend(wings_abroad(r, image, own, owner));
        }
        let hosted = match host {
            Some(t) => Some(host_bases(r, image, t)?.0),
            None => None,
        };
        Ok((bases, wings, hosted))
    })?;
    let dir = process
        .identity()
        .and_then(|i| super::mapdata::game_dir(&i.exe).ok());
    let names = dir.as_ref().map(|d| region_names(d)).unwrap_or_default();
    let geo = dir.as_ref().and_then(|d| super::aircover::geometry(d));
    let home: std::collections::HashSet<i32> = bases.iter().map(|b| b.id).collect();
    let mut out = view(&bases, &wings, &names, filter, geo.as_deref());
    if abroad {
        // a wing at a base that is not ours is abroad (a volunteer)
        if let Some(rows) = out["wings"].as_array_mut() {
            for row in rows {
                let at = row["air_base"]["base_id"].as_i64().unwrap_or(-1) as i32;
                row["abroad"] = json!(!home.contains(&at));
            }
        }
        wings.retain(|w| !home.contains(&w.base_id));
    }
    if let (Some(tag), Some(hb)) = (host, hosted) {
        let rows: Vec<Value> = hb
            .iter()
            .map(|b| {
                let used: i32 = wings
                    .iter()
                    .filter(|w| w.base_id == b.id || w.transfer_base_id == b.id)
                    .map(|w| w.planes)
                    .sum();
                json!({"base_id":b.id,"state_id":b.state,"province":b.province,
                    "region":b.region_id.map(|id| json!({"id":id,"name":names.get(&id)})),
                    "capacity":b.capacity,"own_planes":used})
            })
            .collect();
        out["host"] = json!({"tag": tag, "air_bases": rows,
            "note": "the host's air bases (capacity is the base's whole capacity; own_planes our planes there or flying there)"});
    }
    Ok(out)
}
pub(super) fn schema() -> Value {
    json!({"name":"hoi4_air","description":"Own air wings and air bases read from game memory (no panel, no input, never pauses). Per wing: name, unit type (light/medium/heavy plane), aircraft type and variant, aircraft count, manpower, air base (id and state), missions set (bitmask decoded with the toolbar order) and assigned strategic region. Per air base: state, level (capacity/200), capacity, aircraft stationed, free capacity and the wings there. Mission mask bits (air superiority 1, CAS 2, interception 4, strategic bombing 8) and the region (pointer at wing +0xb8, null while the wing stands by after Hold) were validated against the Air Forces Overview after own orders on 26 October 2026; the mask keeps the last mission after Hold, so judge by `region`; `transfer_to_base_id` is the destination base id while a wing flies a transfer (arrival moves the base). Orders: hoi4_air_mission, hoi4_air_rebase, hoi4_air_wing_create/disband/split/merge, hoi4_air_hold; hoi4_air_regions groups the same data by region.","inputSchema":{"type":"object","properties":{"wing":{"type":"string","maxLength":64,"description":"Only wings whose name contains this text"},"abroad":{"type":"boolean","description":"Also own wings stationed at other countries' air bases (air volunteers), each marked abroad"},"host":{"type":"string","maxLength":8,"description":"A country tag (or ?<index>): its air bases under host.air_bases (state, region, capacity, our planes there); implies abroad"}},"additionalProperties":false}})
}

#[cfg(test)]
mod tests {
    #[test]
    fn air_superiority_is_shown_as_the_region_window_shows_it() {
        // research-1210: bar = our / (our + enemy), shown only when the sum >= 1, capped at 100
        let r = superiority_row(37, 300_000, 100_000, 45_000, 2);
        assert_eq!(r["shown"], true);
        assert_eq!(r["superiority_pct"], 75.0);
        assert_eq!(r["our_air_power"], 3.0);
        assert_eq!(r["enemy_air_power"], 1.0);
        assert_eq!(r["our_coverage_pct"], 45.0);
        let none = superiority_row(38, 0, 0, 0, 0);
        assert_eq!(none["shown"], false);
        assert_eq!(none["superiority_pct"], Value::Null);
        assert_eq!(none["no_wings"], true);
        assert_eq!(superiority_row(39, 0, 0, 0, 1)["no_wings"], false);
        assert_eq!(superiority_row(40, 5, 0, 0, 1)["superiority_pct"], 100.0);
    }

    use super::super::testmem::{Mem, IMAGE};
    use super::*;

    #[test]
    fn region_display_names_come_from_the_localisation_lines() {
        assert_eq!(
            parse_region_display(" STRATEGICREGION_17: \"Ethiopian Highlands\""),
            Some((17, "Ethiopian Highlands".to_string()))
        );
        // a version number after the colon, as the game's files write some lines
        assert_eq!(
            parse_region_display(" STRATEGICREGION_273:0 \"Danakil\""),
            Some((273, "Danakil".to_string()))
        );
        assert_eq!(parse_region_display(" STRATEGICREGION_NAME: \"x\""), None);
        assert_eq!(parse_region_display("l_english:"), None);
    }

    #[test]
    fn decodes_mission_bits_and_region_files() {
        assert_eq!(missions_in(1), vec!["air_superiority"]);
        assert_eq!(missions_in(2048), vec!["training"]);
        // training runs with no region (st2): the bit alone says it
        assert!(training(2048) && training(2048 | 1) && !training(1) && !training(0));
        assert_eq!(missions_in(0b1010), vec!["cas", "strategic_bombing"]);
        assert!(missions_in(0).is_empty());
        assert_eq!(
            parse_region_file("127-Sahara Desert.txt"),
            Some((127, "Sahara Desert".to_string()))
        );
        assert_eq!(parse_region_file("readme.md"), None);
    }
    #[test]
    fn reads_bases_pools_and_wings() {
        let mem = Mem::new();
        let strategic = mem.alloc(0x200);
        mem.u64(strategic, IMAGE + STRATEGIC_AIR_VTABLE);
        let variant = mem.alloc(0x500);
        mem.u64(variant, IMAGE + fleetmem::VARIANT_VTABLE);
        mem.string(variant + fleetmem::VARIANT_NAME, "Ju 86");
        let kind = mem.alloc(0x300);
        mem.string(kind + fleetmem::TYPE_KEY, "tac_bomber_equipment_0");
        mem.u64(variant + fleetmem::VARIANT_TYPE, kind);
        let w = mem.alloc(0xa00);
        mem.u64(w, IMAGE + WING_VTABLE);
        mem.string(w + WING_NAME, "Kampfgeschwader 153");
        mem.string(w + WING_UNIT, "medium_plane");
        mem.i32(w + WING_PLANES, 70);
        mem.i32(w + WING_MANPOWER, 3080);
        mem.i32(w + WING_MISSIONS, 2);
        let region = mem.alloc(0x100);
        mem.i32(region + REGION_FILE, 127);
        let template = mem.alloc(0x100);
        mem.string(template + fleetmem::TEMPLATE_NAME, "Sahara Desert");
        mem.u64(region + fleetmem::REGION_TEMPLATE, template);
        mem.u64(w + WING_REGION_PTR, region);
        mem.pointer_array(w + WING_VARIANTS, &[variant]);
        let pool = mem.alloc(0x100);
        mem.u64(pool, IMAGE + POOL_VTABLE);
        mem.pointer_array(pool + POOL_WINGS, &[w]);
        let container = mem.alloc(0x200);
        mem.u64(container, IMAGE + CONTAINER_VTABLE);
        mem.pointer_array(container + CONTAINER_POOLS, &[pool]);
        let state = mem.alloc(0x100);
        mem.i32(state + fleetmem::STATE_ID, 64);
        let b = mem.alloc(0x200);
        mem.u64(b, IMAGE + BASE_VTABLE);
        mem.i32(b + BASE_ID, 9);
        mem.u64(b + BASE_STATE, state);
        mem.i32(b + BASE_CAPACITY, 1200);
        mem.pointer_array(b + BASE_CONTAINERS, &[container]);
        mem.pointer_array(strategic + SA_BASES, &[b]);
        let r = Reader::new(&mem);
        let (bases, wings) = bases_and_wings(&r, IMAGE, strategic).unwrap();
        assert_eq!(bases[0].state, Some(64));
        assert_eq!(wings[0].name, "Kampfgeschwader 153");
        assert_eq!(wings[0].equipment, "tac_bomber_equipment_0");
        // the container belongs to country 7: the player of country 1 owns no wing there
        mem.i32(container + CONTAINER_OWNER, 7);
        let own = bases_and_wings_owned(&r, IMAGE, strategic, Some(1)).unwrap();
        assert_eq!(own.0.len(), 1);
        assert!(own.1.is_empty());
        assert_eq!(
            bases_and_wings_owned(&r, IMAGE, strategic, Some(7))
                .unwrap()
                .1
                .len(),
            1
        );
        let mut names = BTreeMap::new();
        names.insert(127, "Sahara Desert".to_string());
        let v = view(&bases, &wings, &names, None, None);
        assert_eq!(v["wings"][0]["missions"][0], "cas");
        assert_eq!(v["wings"][0]["region"]["name"], "Sahara Desert");
        assert_eq!(v["wings"][0]["region"]["id"], 127);
        assert_eq!(v["air_bases"][0]["level"], 6);
        assert_eq!(v["air_bases"][0]["free"], 1130);
        assert!(view(&bases, &wings, &names, Some("zz"), None)["wings"]
            .as_array()
            .unwrap()
            .is_empty());
    }
    #[test]
    fn rejects_foreign_objects() {
        let mem = Mem::new();
        let strategic = mem.alloc(0x200);
        let r = Reader::new(&mem);
        assert_eq!(
            bases_and_wings(&r, IMAGE, strategic).unwrap_err().code,
            "invalid_object"
        );
    }
}
