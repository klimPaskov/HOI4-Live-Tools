//! Read-only own construction queue for the inspected Linux and Mac builds.
//! Layout/field names independently recovered from constructors, serializers,
//! keyword initializers and arithmetic; see PROVENANCE.md. No engine calls.
use crate::xlayout::UNMAPPED;
mod buildings;
mod catalog;
pub mod controls;
pub mod find_view;
mod location;
pub(crate) mod mac_find;
mod mac_find_focus;
// Passive center-terrain diagnostic; not an input or full-picker proof.
#[allow(dead_code)]
pub(crate) mod mac_map_point;
pub mod mac_panel;
// Pure ray/terrain arithmetic for the typed center-terrain reader.
#[allow(dead_code)]
pub(crate) mod mac_projection;
// Own scene membership only; model intersection and the map adapter are pending.
#[allow(dead_code)]
pub(crate) mod mac_scene_scope;
pub mod mac_ui;
mod selection;
pub mod target_snapshot;
mod ui;
use crate::{
    economy,
    error::{Error, Result},
    game,
    memory::{Reader, StringAbi},
    platform::Process,
    research_ui::{primary_type_encoding, Witnesses},
};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

const LINE_LIMIT: usize = 2048;
const PAGE_LIMIT: usize = 128;
const RAW_LIMIT: i64 = 100_000_000_000;
const COUNTER_LIMIT: i32 = 1_000_000;

fn invalid(message: &str) -> Error {
    Error::new("invalid_construction", message)
}
/// UI layouts are independent of the portable queue/location readers. Refuse
/// unported layouts before starting a snapshot or touching any process data.
fn require_linux_ui(abi: StringAbi) -> Result<()> {
    if abi != StringAbi::LibStdCxx {
        return Err(Error::new(
            "unsupported_platform",
            "Construction UI observation requires the verified Linux layout; native macOS UI is unported",
        ));
    }
    Ok(())
}
fn pointer(p: u64) -> Result<()> {
    if !(0x10000..=0x7fff_ffff_0000).contains(&p) || p % 8 != 0 {
        return Err(invalid("Bounded aligned construction pointer required"));
    }
    Ok(())
}
fn signed(r: &Reader<'_>, address: u64) -> Result<i64> {
    Ok(i64::from_le_bytes(r.read(address, 8)?.try_into().unwrap()))
}
fn boolean(r: &Reader<'_>, address: u64) -> Result<bool> {
    match r.byte(address)? {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(invalid("Construction boolean outside reviewed encoding")),
    }
}
fn members(r: &Reader<'_>, address: u64, bound: usize) -> Result<Vec<u64>> {
    let (header, data, count) = r.array_header(address)?;
    let capacity = i32::from_le_bytes(header[8..12].try_into().unwrap()) as usize;
    if capacity > bound || (count > 0 && data % 8 != 0) {
        return Err(invalid(
            "Construction array exceeds capacity/alignment policy",
        ));
    }
    let bytes = if count == 0 {
        Vec::new()
    } else {
        r.read(data, count * 8)?
    };
    let mut unique = BTreeSet::new();
    let mut result = Vec::with_capacity(count);
    for bytes in bytes.chunks_exact(8) {
        let p = u64::from_le_bytes(bytes.try_into().unwrap());
        pointer(p)?;
        if !unique.insert(p) {
            return Err(invalid("Unique construction collection pointers required"));
        }
        result.push(p);
    }
    Ok(result)
}

/// All own construction lines inside the CALLER's witnessed bracket.
pub(crate) struct Lines {
    pub(crate) rows: Vec<Value>,
    pub(crate) unsupported: Vec<Value>,
    pub(crate) total: usize,
    pub(crate) building_count: usize,
    pub(crate) unavailable_buildings: usize,
    pub(crate) anomalous: usize,
    pub(crate) locations: usize,
    /// Facts constructed directly from witnessed bytes, before JSON or paging.
    known: Vec<QueueLine>,
    members: Vec<u64>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct QueueLine {
    address: u64,
    handle: u64,
    building: bool,
    key: Option<String>,
    building_identity: Option<(u64, u64, usize)>,
    location: Option<location::Identity>,
    amount: i32,
}
/// Construction queue, building and location layout of one inspected build.
/// Queued-line fields (+0x28..+0x99) are shared with the Linux line layout;
/// the macOS base fields through +0x88 were matched live on equipment lines.
#[derive(Debug)]
pub(crate) struct Layout {
    building_line_vtable: u64,
    railway_line_vtable: u64,
    /// The railway line's province path (a CPdxArray<int>: data, capacity +8, count +0xc) and its
    /// levels (from, then to +4), as the line's own set-up writes them.
    // read by the macOS railway command only
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    railway_path: u64,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    railway_levels: u64,
    pub(crate) building_vtable: u64,
    pub(crate) building_status: u64,
    pub(crate) building_template: u64,
    pub(crate) database_global: u64,
    pub(crate) database_vtable: u64,
    pub(crate) template_vtable: u64,
    pub(crate) null_template_vtable: u64,
    pub(crate) template_key: u64,
    pub(crate) template_ordinal: u64,
    pub(crate) status_vtable: u64,
    pub(crate) state_vtable: u64,
    pub(crate) state_owner: u64,
    pub(crate) state_controller: u64,
    pub(crate) state_id: u64,
    pub(crate) state_status: u64,
    /// Extra shared building slots of the state (history and effects such as
    /// add_extra_state_shared_building_slots); 0 = not mapped on this build.
    // read by the macOS state table only
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) state_extra_slots: u64,
    pub(crate) province_vtable: u64,
    pub(crate) province_owner: u64,
    pub(crate) province_state: u64,
    pub(crate) province_id: u64,
    pub(crate) province_status: u64,
    pub(crate) gs_provinces: u64,
    pub(crate) gs_states: u64,
    // Per-member offsets from the building serializer. The base counters are shared with railway lines.
    pub(crate) line_building: u64,
    pub(crate) line_repairs: u64,
    pub(crate) line_conversion: u64,
    pub(crate) line_allied: u64,
}
/// Linux ELF a4971c9e (libstdc++).
const LINUX: Layout = Layout {
    building_line_vtable: 0x43a13d8,
    railway_line_vtable: 0x448b8e8,
    // not mapped on Linux yet (the in-process railway route is macOS only)
    railway_path: UNMAPPED,
    railway_levels: UNMAPPED,
    building_vtable: 0x434f3f0,
    building_status: 0x1b8,
    building_template: 0x1c0,
    database_global: 0x453d360,
    database_vtable: 0x434f468,
    template_vtable: 0x434ff58,
    null_template_vtable: 0x434f638,
    template_key: 0x248,
    template_ordinal: 0x2b8,
    status_vtable: 0x434fcf8,
    state_vtable: 0x43979e8,
    state_owner: 0xc8,
    state_controller: 0xcc,
    state_id: 0x48,
    state_status: 0x120,
    state_extra_slots: 0,
    province_vtable: 0x4397678,
    province_owner: 0x1a8,
    province_state: 0xe0,
    province_id: 0xa4,
    province_status: 0x1b0,
    gs_provinces: 0x2b0,
    gs_states: 0x2c8,
    line_building: 0x78,
    line_repairs: 0x80,
    line_conversion: 0x94,
    line_allied: 0xa1,
};
/// macOS Mach-O 089EA519 (libc++), mapped live on 18 October 2026: vtables by
/// RTTI name, the database by its sole global, keys/ordinals by catalog
/// contents, state/province IDs by catalog index and owners by own tag.
const MACOS: Layout = Layout {
    building_line_vtable: 0x358c690,
    railway_line_vtable: 0x358d1f8,
    // the line's set-up (1.19.4.1 at 0x1014785a0, 1.20.1 at 0x10147afd0, the same code) copies the path
    // to +0x80 (count +0x8c) and stores the from level at +0x74, the to level at +0x78
    railway_path: 0x80,
    railway_levels: 0x74,
    building_vtable: 0x352ee30,
    building_status: 0x1a8,
    building_template: 0x1b0,
    database_global: 0x3703ad0,
    database_vtable: 0x352eea8,
    template_vtable: 0x352fa88,
    null_template_vtable: 0x352f078,
    template_key: 0x228,
    template_ordinal: 0x290,
    status_vtable: 0x352f828,
    state_vtable: 0x357f410,
    state_owner: 0xc0,
    state_controller: 0xc4,
    state_id: 0x40,
    state_status: 0x110,
    // macOS 1.19.4.1: i32, 2 in Belgium and 1 in Beja (their history's
    // add_extra_state_shared_building_slots), 0 in the other 1079 states.
    state_extra_slots: 0x7d0,
    province_vtable: 0x357f020,
    province_owner: 0x188,
    province_state: 0xc0,
    province_id: 0x9c,
    province_status: 0x190,
    gs_provinces: 0x278,
    gs_states: 0x290,
    line_building: 0x78,
    line_repairs: 0x80,
    line_conversion: 0x94,
    line_allied: 0xa1,
};
/// Windows: no reviewed layout yet. Every offset and address is past the readable range, so
/// each read through it fails with `read_bound` instead of reading a guessed place.
const WINDOWS: Layout = Layout {
    building_line_vtable: UNMAPPED,
    railway_line_vtable: UNMAPPED,
    railway_path: UNMAPPED,
    railway_levels: UNMAPPED,
    building_vtable: UNMAPPED,
    building_status: UNMAPPED,
    building_template: UNMAPPED,
    database_global: UNMAPPED,
    database_vtable: UNMAPPED,
    template_vtable: UNMAPPED,
    null_template_vtable: UNMAPPED,
    template_key: UNMAPPED,
    template_ordinal: UNMAPPED,
    status_vtable: UNMAPPED,
    state_vtable: UNMAPPED,
    state_owner: UNMAPPED,
    state_controller: UNMAPPED,
    state_id: UNMAPPED,
    state_status: UNMAPPED,
    state_extra_slots: UNMAPPED,
    province_vtable: UNMAPPED,
    province_owner: UNMAPPED,
    province_state: UNMAPPED,
    province_id: UNMAPPED,
    province_status: UNMAPPED,
    gs_provinces: UNMAPPED,
    gs_states: UNMAPPED,
    line_building: UNMAPPED,
    line_repairs: UNMAPPED,
    line_conversion: UNMAPPED,
    line_allied: UNMAPPED,
};
pub(crate) fn layout(r: &Reader<'_>) -> &'static Layout {
    match r.string_abi() {
        crate::memory::StringAbi::LibStdCxx => &LINUX,
        crate::memory::StringAbi::LibCxx => &MACOS,
        crate::memory::StringAbi::Msvc => &WINDOWS,
    }
}
pub(crate) fn lines_in(
    r: &Reader<'_>,
    base: u64,
    production: u64,
    own_tag: i32,
    include_location: bool,
) -> Result<Lines> {
    let l = layout(r);
    let entries = members(r, production + 0x70, LINE_LIMIT)?;
    let mut rows = Vec::new();
    let mut known = Vec::new();
    let mut unsupported = Vec::new();
    let mut handles = BTreeSet::new();
    let mut catalog = None;
    let mut unavailable_buildings = 0;
    let mut building_count = 0;
    let mut anomalous = 0;
    let mut locations = 0;
    for (index, &line) in entries.iter().enumerate() {
        let primary = r.u64(line)?;
        let is_building = primary == base + l.building_line_vtable;
        if !is_building && primary != base + l.railway_line_vtable {
            let name = match primary_type_encoding(r, base, primary) {
                Ok(name) => Some(name),
                Err(error) if error.code == "invalid_gui_type" => None,
                Err(error) => return Err(error),
            };
            unsupported.push(json!({"entry_index":index,"type_encoding":name,
                "ownership_verified":false,"field_layout_available":false,"input_authorized":false}));
            continue;
        }
        // Membership alone does not prove a known line's reciprocal owner.
        if r.u64(line + 0x20)? != production {
            return Err(invalid(
                "Construction line must belong to own production status",
            ));
        }
        // Shared serializer and both allocators prove the full eight bytes.
        // Railway uses a dynamic kind; only buildings corroborate kind 0x3b.
        let handle = r.u64(line + 8)?;
        if handle == 0 || (is_building && handle as u32 != 0x3b) || !handles.insert(handle) {
            return Err(invalid("Unique nonzero full construction handle required"));
        }
        let active = r.i32(line + 0x14)?;
        let damaged = r.i32(line + 0x18)?;
        let cost = signed(r, line + 0x28)?;
        let speed = signed(r, line + 0x30)?;
        let produced = signed(r, line + 0x38)?;
        let queued = r.i32(line + 0x40)?;
        let priority = r.i32(line + 0x44)?;
        let amount = r.i32(line + 0x48)?;
        let mut numeric_policy = [cost, speed, produced]
            .iter()
            .all(|v| (0..=RAW_LIMIT).contains(v))
            && [active, damaged, queued, priority, amount]
                .iter()
                .all(|v| (0..=COUNTER_LIMIT).contains(v));
        let mut location = location::unavailable(if include_location {
            "railway_location_unavailable"
        } else {
            "not_requested"
        });
        let mut canonical = None;
        let mut building_identity = None;
        let details = if is_building {
            building_count += 1;
            let repairs = r.i32(line + l.line_repairs)?;
            let conversion = boolean(r, line + l.line_conversion)?;
            let allied = boolean(r, line + l.line_allied)?;
            numeric_policy &= (0..=COUNTER_LIMIT).contains(&repairs);
            let building = buildings::observe(r, base, line, &mut catalog)?;
            canonical = building.key.clone();
            building_identity = building.identity;
            unavailable_buildings += usize::from(building.key.is_none());
            if include_location {
                location = match building.identity {
                    Some((building, template, ordinal)) => {
                        location::observe(r, base, own_tag, building, template, ordinal)?
                    }
                    None => location::unavailable("building_identity_unavailable"),
                };
                locations += usize::from(location.identity.is_some());
            }
            json!({"building_id":building.key,"building_id_unavailable_reason":building.unavailable,
                "to_repair_raw_signed":repairs,"conversion":conversion,"allied_build":allied})
        } else {
            Value::Null
        };
        anomalous += usize::from(!numeric_policy);
        known.push(QueueLine {
            address: line,
            handle,
            building: is_building,
            key: canonical,
            building_identity,
            location: location.identity,
            amount,
        });
        let location = location.value;
        let fraction = if numeric_policy && cost > 0 {
            json!({"numerator":produced.to_string(),"denominator":cost.to_string()})
        } else {
            Value::Null
        };
        rows.push(json!({"entry_index":index,"line_kind":if is_building {"building"} else {"railway"},
            "line_handle":format!("0x{handle:016x}"),
            "handle_scope":"own_current_snapshot_collection",
            "cost_raw_signed":cost.to_string(),"speed_raw_signed":speed.to_string(),
            "produced_raw_signed":produced.to_string(),"active_factories_raw_signed":active,
            "damaged_factories_raw_signed":damaged,"queued_factories_raw_signed":queued,
            "priority_raw_signed":priority,"amount_raw_signed":amount,
            "numeric_policy_satisfied":numeric_policy,"produced_over_cost":fraction,
            "fraction_unavailable_reason":if !numeric_policy {json!("anomalous_numeric_policy")} else if cost==0 {json!("zero_cost")} else {Value::Null},
            "building":details,"location_available":location["available"],"location":location,
            "input_authorized":false}));
    }
    Ok(Lines {
        total: entries.len(),
        rows,
        unsupported,
        building_count,
        unavailable_buildings,
        anomalous,
        locations,
        known,
        members: entries,
    })
}
/// the building template of `key` in the game's building database (the object the construction view's
/// click hands to the add-construction command; the in-process module checks its exact class again) and whether the
/// game places it on a province: its province count (+0x26c) is above 0, the test the game's own reference
/// constructors make (1.20 0x100db7dc0 / 0x100db7f30), so a mod's own province buildings route the same way.
pub(crate) fn template_placement(r: &Reader<'_>, base: u64, key: &str) -> Result<(u64, bool)> {
    let address = catalog::observe(r, base)?.required(key)?.address;
    Ok((address, r.i32(address + 0x26c)? > 0))
}

/// one own construction line as the construction view's move reads it (1.20 0x10204cc20, the same code
/// on 1.19.4.1): the line's kind (the game's own numbers: 1 a building, 2 a railway), its level count, the byte the
/// move stores (+0x70: placed by hand), its building template, whether that template is a real one (+0x18), whether
/// the line is active (+0x80 > 0: the building line's own "can be grouped" virtual reads it; a railway never groups).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InprocLine {
    pub(crate) address: u64,
    pub(crate) amount: i32,
    pub(crate) kind: u8,
    pub(crate) placed: bool,
    pub(crate) template: Option<u64>,
    pub(crate) real: bool,
    pub(crate) active: bool,
}

/// the own construction queue in queue order for the in-process module. A queue with a line of a kind
/// this reader does not know is refused (the view's rule needs every neighbour's kind).
pub(crate) fn inproc_queue(r: &Reader<'_>, base: u64) -> Result<Vec<InprocLine>> {
    let (_, production) = economy::own_production(r, base)?;
    let lines = lines_in(r, base, production, 0, false)?;
    if !lines.unsupported.is_empty() {
        return Err(invalid("The queue holds a line of an unknown kind"));
    }
    let mut out = Vec::with_capacity(lines.known.len());
    for q in &lines.known {
        let template = q.building_identity.map(|(_, template, _)| template);
        let real = match template {
            Some(t) => boolean(r, t + 0x18)?,
            None => false,
        };
        out.push(InprocLine {
            address: q.address,
            amount: q.amount,
            kind: if q.building { 1 } else { 2 },
            placed: boolean(r, q.address + 0x70)?,
            template,
            real,
            active: q.building && r.i32(q.address + 0x80)? > 0,
        });
    }
    Ok(out)
}

/// one queued railway line of the own construction queue: its province path in the order it was laid and
/// the levels it raises that path from and to.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RailwayLine {
    pub(crate) address: u64,
    pub(crate) path: Vec<i32>,
    pub(crate) from_level: i32,
    pub(crate) to_level: i32,
}

/// the railway lines of the own construction queue, in queue order (the railway command's read-back and
/// its duplicate guard). Fails with `read_bound` on a build whose railway line is not mapped.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn railway_lines(r: &Reader<'_>, base: u64) -> Result<Vec<RailwayLine>> {
    let l = layout(r);
    let (_, production) = economy::own_production(r, base)?;
    let lines = lines_in(r, base, production, 0, false)?;
    let mut out = Vec::new();
    for q in lines.known.iter().filter(|q| !q.building) {
        let (_, data, count) = r.array_header(q.address + l.railway_path)?;
        let path = if count == 0 {
            Vec::new()
        } else {
            r.read(data, 4 * count)?
                .chunks_exact(4)
                .map(|c| i32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect()
        };
        out.push(RailwayLine {
            address: q.address,
            path,
            from_level: r.i32(q.address + l.railway_levels)?,
            to_level: r.i32(q.address + l.railway_levels + 4)?,
        });
    }
    Ok(out)
}

/// the "placed by hand" byte the construction view computes for a move of line `from` to index `to`
/// (1.20 0x10204cc20; 1.19.4.1 0x102049bd0): false when the line lands next to a line it groups with (an active line of
/// the same building that is not placed by hand), else true; a line that cannot group (a railway, an inactive line)
/// gets false, and a line moved onto its own place keeps its byte.
pub(crate) fn placement_byte(lines: &[InprocLine], from: usize, to: usize) -> bool {
    let Some(line) = lines.get(from) else {
        return false;
    };
    // the line's own "can be grouped" virtual (railway: never; building: active)
    if !(line.kind == 1 && line.active) {
        return false;
    }
    if from == to {
        return line.placed;
    }
    let groupable = |x: &InprocLine| {
        x.active
            && !x.placed
            && match x.kind {
                3 => true,
                1 => x.real,
                _ => false,
            }
    };
    let index = to + usize::from(from < to);
    let above = index.checked_sub(1).and_then(|i| lines.get(i));
    let below = lines.get(index);
    if let Some(a) = above {
        if groupable(a)
            && a.kind == line.kind
            && (a.kind == 3 || (a.kind == 1 && a.template == line.template))
        {
            return false;
        }
    }
    if let Some(b) = below {
        if groupable(b) && b.kind == line.kind {
            return match b.kind {
                3 => false,
                1 => b.template != line.template,
                _ => true,
            };
        }
    }
    true
}

/// Queued amount of one canonical building in one own state versus elsewhere.
/// Complete only when every line of that building has a proven own location.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct QueueSummary {
    pub(crate) in_state: i64,
    pub(crate) elsewhere: i64,
    pub(crate) complete: bool,
}
/// Buildings that take a shared state building slot while they are queued.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) const SHARED_SLOT_BUILDINGS: [&str; 7] = [
    "arms_factory",
    "industrial_complex",
    "dockyard",
    "synthetic_refinery",
    "fuel_silo",
    "rocket_site",
    "nuclear_reactor",
];
/// Queued amount of shared-slot buildings per own state (state id -> amount). A queued
/// project holds its slot, so the slots a state can still take are `free - queued`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn queued_shared_by_state(
    r: &Reader<'_>,
    base: u64,
) -> Result<std::collections::BTreeMap<i32, i64>> {
    let (country, production) = economy::own_production(r, base)?;
    let own_tag = r.i32(country + 8)?;
    let lines = lines_in(r, base, production, own_tag, true)?;
    let mut out = std::collections::BTreeMap::new();
    for row in &lines.known {
        let (Some(key), Some(location)) = (row.key.as_deref(), row.location.as_ref()) else {
            continue;
        };
        if row.building
            && SHARED_SLOT_BUILDINGS.contains(&key)
            && (0..=COUNTER_LIMIT).contains(&row.amount)
        {
            *out.entry(location.state_id).or_insert(0) += i64::from(row.amount);
        }
    }
    Ok(out)
}
pub(crate) fn queue_summary(lines: &Lines, building: &str, state_id: i32) -> QueueSummary {
    let mut summary = QueueSummary {
        in_state: 0,
        elsewhere: 0,
        complete: lines.unsupported.is_empty()
            && lines.anomalous == 0
            && lines.unavailable_buildings == 0,
    };
    for row in &lines.known {
        if !row.building || row.key.as_deref() != Some(building) {
            continue;
        }
        let amount = i64::from(row.amount);
        if !(0..=COUNTER_LIMIT).contains(&row.amount) || row.location.is_none() {
            summary.complete = false;
            continue;
        }
        if row
            .location
            .as_ref()
            .is_some_and(|location| location.state_id == state_id)
        {
            summary.in_state += amount;
        } else {
            summary.elsewhere += amount;
        }
    }
    summary
}
pub fn snapshot(process: &dyn Process) -> Result<Value> {
    page(process, 0, 32)
}
pub fn page(process: &dyn Process, offset: usize, limit: usize) -> Result<Value> {
    page_with_location(process, offset, limit, false)
}
pub fn page_with_location(
    process: &dyn Process,
    offset: usize,
    limit: usize,
    include_location: bool,
) -> Result<Value> {
    page_with_options(process, offset, limit, include_location, false)
}
/// Optional UI rows require the same snapshot's own territorial location joins.
pub fn page_with_options(
    process: &dyn Process,
    offset: usize,
    limit: usize,
    include_location: bool,
    include_ui: bool,
) -> Result<Value> {
    let include_location = include_location || include_ui;
    if offset > LINE_LIMIT || !(1..=PAGE_LIMIT).contains(&limit) {
        return Err(Error::new(
            "invalid_arguments",
            "Construction page exceeds bounds",
        ));
    }
    if include_ui {
        require_linux_ui(process.string_abi())?;
    }
    let start = Instant::now();
    process.begin_snapshot()?;
    let witnesses = Witnesses::new(process);
    let r = Reader::new(&witnesses);
    let base = process.image_base();
    let (country, production) = economy::own_production(&r, base)?;
    let own_tag = if include_location {
        r.i32(country + 8)?
    } else {
        0
    };
    let context = game::context_from_reader(&r, base)?;
    let Lines {
        rows: mut_rows,
        unsupported: mut_unsupported,
        total,
        building_count,
        unavailable_buildings,
        anomalous,
        locations,
        ..
    } = lines_in(&r, base, production, own_tag, include_location)?;
    let mut rows = mut_rows;
    let mut unsupported = mut_unsupported;
    let mut ui = if include_ui {
        ui::observe(&r, base, &rows)?
    } else {
        json!({"requested":false,"input_authorized":false})
    };
    let (end_calls, end_bytes) = witnesses.finish()?;
    process.check()?;
    let known = rows.len();
    let unknown = unsupported.len();
    let end = total.min(offset + limit);
    if let Some(ui_rows) = ui.get_mut("rows").and_then(Value::as_array_mut) {
        ui_rows.retain(|row| {
            row["entry_index"]
                .as_u64()
                .is_some_and(|i| (offset as u64..end as u64).contains(&i))
        });
    }
    // Full collection validation/witnesses precede pagination, even an empty page.
    for list in [&mut rows, &mut unsupported] {
        list.retain(|row| {
            row["entry_index"]
                .as_u64()
                .is_some_and(|i| (offset as u64..end as u64).contains(&i))
        });
    }
    Ok(
        json!({"source":"native own construction queue","build_id":game::layout(&r).build_id,
        "scope":"own_production_construction_collection_only","player":context.player,
        "handle_scope":{"kind":"own_current_snapshot_collection","player":context.player,
            "playthrough_id":context.playthrough_id,"date_raw":context.date_raw,
            "process_epoch":process.identity().map(|id|json!({"pid":id.pid,"start_ticks":id.start_ticks,"uid":id.uid})),
            "cross_load_identity_available":false},
        "total_count":total,"supported_count":known,"unsupported_count":unknown,
        "complete_catalog":unknown==0,"catalog_coverage":"types_in_own_construction_collection",
        "building_count":building_count,"building_id_unavailable_count":unavailable_buildings,
        "anomalous_numeric_count":anomalous,"numeric_data_complete":unknown==0&&anomalous==0,
        "offset":offset,"limit":limit,"page_count":rows.len()+unsupported.len(),
        "next_offset":if end<total {Some(end)} else {None},"page_index_scope":"fresh_snapshot_collection_only",
        "lines":rows,"unsupported_type_metadata":unsupported,"ui":ui,
        "numeric_encoding":{"signed_64_bit_fields":"decimal_strings","cost_units_per_point":100000,
            "speed_time_unit_available":false,"fraction":"produced/cost; unclamped; not ETA or completion proof"},
        "policy":{"maximum_collection_capacity":LINE_LIMIT,"maximum_raw_scalar":RAW_LIMIT,
            "maximum_counter":COUNTER_LIMIT,"nonzero_unique_handles_required":true,
            "building_handle_kind":59,"railway_handle_kind":"dynamic","engine_invariant_claimed":false},
        "location_available":locations>0,"location_requested":include_location,
        "location_available_count":locations,"location_coverage":"full_own_collection; available means at least one proven own territorial location",
        "railway_path_available":false,"idle_builders_available":false,
        "allocation_available":false,"eligibility_available":false,"input_authorized":false,
        "live_validation":"pending","observation_paused_game":false,
        "freshness":{"observed_unix_ms":SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis(),
            "elapsed_ms":start.elapsed().as_secs_f64()*1000.0,"read_calls_kind":"logical_read_requests",
            "read_calls":r.calls.get()+end_calls as u64,"read_bytes":r.bytes.get()+end_bytes}}),
    )
}

#[cfg(test)]
mod queue_summary_tests {
    use super::*;
    fn line(key: Option<&str>, state: Option<i32>, amount: i32) -> QueueLine {
        QueueLine {
            address: 0x10000,
            handle: 0x10000003b,
            building: true,
            key: key.map(str::to_owned),
            building_identity: Some((1, 2, 3)),
            location: state.map(|state_id| location::Identity {
                state: 4,
                state_id,
                province: None,
                status: 5,
            }),
            amount,
        }
    }
    fn lines(known: Vec<QueueLine>) -> Lines {
        Lines {
            total: known.len(),
            rows: Vec::new(),
            unsupported: Vec::new(),
            building_count: known.len(),
            unavailable_buildings: known.iter().filter(|x| x.key.is_none()).count(),
            anomalous: 0,
            locations: 0,
            members: Vec::new(),
            known,
        }
    }
    #[test]
    fn sums_only_requested_typed_building_and_requires_every_location() {
        let l = lines(vec![
            line(Some("arms_factory"), Some(64), 2),
            line(Some("arms_factory"), Some(64), 1),
            line(Some("arms_factory"), Some(65), 4),
            line(Some("dockyard"), None, 7),
        ]);
        assert_eq!(
            queue_summary(&l, "arms_factory", 64),
            QueueSummary {
                in_state: 3,
                elsewhere: 4,
                complete: true
            }
        );
        assert!(!queue_summary(&l, "dockyard", 64).complete);
        let l = lines(vec![line(Some("arms_factory"), Some(64), -1)]);
        assert!(!queue_summary(&l, "arms_factory", 64).complete);
    }
    #[test]
    fn unknown_buildings_cannot_prove_absent_or_complete_target_amounts() {
        let mut l = lines(vec![line(None, None, 1)]);
        assert!(!queue_summary(&l, "arms_factory", 64).complete);
        l.unavailable_buildings = 0;
        l.unsupported.push(json!({"entry_index":1}));
        assert!(!queue_summary(&l, "arms_factory", 64).complete);
        l.unsupported.clear();
        l.anomalous = 1;
        assert!(!queue_summary(&l, "arms_factory", 64).complete);
    }
    #[test]
    fn provincial_lines_count_toward_proven_own_state_and_ignore_unrelated_locations() {
        let mut naval = line(Some("naval_base"), Some(63), 1);
        naval.location.as_mut().unwrap().province = Some((0x20000, 9361));
        let mut l = lines(vec![
            line(Some("dockyard"), Some(63), 1),
            line(Some("dockyard"), Some(62), 2),
            naval,
        ]);
        assert_eq!(
            queue_summary(&l, "dockyard", 63),
            QueueSummary {
                in_state: 1,
                elsewhere: 2,
                complete: true
            }
        );
        assert_eq!(
            queue_summary(&l, "naval_base", 63),
            QueueSummary {
                in_state: 1,
                elsewhere: 0,
                complete: true
            }
        );
        l.known[2].location = None;
        assert!(queue_summary(&l, "dockyard", 63).complete);
        assert!(!queue_summary(&l, "naval_base", 63).complete);
    }
}
