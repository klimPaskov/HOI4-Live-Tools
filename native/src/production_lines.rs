//! Own equipment-line observations for the verified Linux build only.
//! Independently recovered constructors/save/handle/keyword witnesses:
//! production-lines-v1, ELF a4971c9e8ac9a6f2487dea109e01f9839ee59db7.
//! Base equipment type joins only; no design payload, allocation or input authority.
pub mod control_snapshot;
pub(crate) mod controls;
mod equipment;
pub(crate) mod output;
use crate::{
    economy,
    error::{Error, Result},
    game,
    memory::Reader,
    platform::Process,
    research_ui::{primary_type_encoding, Witnesses},
};
use serde_json::{json, Value};
/// Production-line and equipment layout of one inspected build.
#[derive(Debug)]
pub(crate) struct Layout {
    /// The equipment type's key string.
    type_key: u64,
    /// The line's active and damaged factories, two i32: MSVC does not pack them into the base class's padding.
    line_counts: u64,
    military_line_vtable: u64,
    naval_line_vtable: u64,
    equipment_db_global: u64,
    equipment_db_vtable: u64,
    equipment_catalog: u64,
    variant_vtable: u64,
    variant_type: u64,
    /// The variant's intern key of its base type. 1.20.3.0 put eight bytes in front of the variant's handle.
    variant_intern: u64,
    equipment_type_vtable: u64,
}
/// Linux ELF a4971c9e (libstdc++).
const LINUX: Layout = Layout {
    type_key: 0x10,
    line_counts: 0x14,
    military_line_vtable: 0x46b8ea0,
    naval_line_vtable: 0x46b9020,
    equipment_db_global: 0x4779d50,
    equipment_db_vtable: 0x45bfeb0,
    equipment_catalog: 0x60,
    variant_vtable: 0x45c2d80,
    variant_type: 0x408,
    variant_intern: 0x1c,
    equipment_type_vtable: 0x45c13f0,
};
/// macOS Mach-O 089EA519 (libc++), mapped live on 18 October 2026: vtables by
/// RTTI name, database by its sole global, catalog from the shared accessors.
const MACOS: Layout = Layout {
    type_key: 0x10,
    line_counts: 0x14,
    military_line_vtable: 0x358ca80,
    naval_line_vtable: 0x358cc00,
    equipment_db_global: 0x36e0210,
    equipment_db_vtable: 0x357a240,
    equipment_catalog: 0x50,
    variant_vtable: 0x357d1b8,
    variant_type: 0x3e0,
    variant_intern: 0x14,
    equipment_type_vtable: 0x357bad8,
};
/// Windows PE hoi4.exe 1.20.3.0 (MSVC): see `game::WINDOWS`.
const WINDOWS: Layout = Layout {
    type_key: 0x18,
    line_counts: 0x18,
    military_line_vtable: 0x2b20980,
    naval_line_vtable: 0x2b20b00,
    equipment_db_global: 0x356daf8,
    equipment_db_vtable: 0x2addfd0,
    equipment_catalog: 0x68,
    variant_vtable: 0x2af6480,
    variant_type: 0x408,
    variant_intern: 0x20,
    equipment_type_vtable: 0x2addeb0,
};
/// Where a production or construction line keeps its active and damaged factories.
pub(crate) fn line_counts(r: &Reader<'_>) -> u64 {
    layout(r).line_counts
}
/// One own equipment line as the input adapters see it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OwnLine {
    /// The line object's address (the in-process backend names it; the module re-checks it with the game's resolver).
    pub address: u64,
    pub handle: u64,
    pub naval: bool,
    pub key: Option<String>,
    pub requested: i32,
}
/// Own military/naval equipment lines in collection order, with base equipment
/// keys where the variant has an exact base type. Caller owns the read bracket.
pub(crate) fn own_lines(r: &Reader<'_>, base: u64) -> Result<Vec<OwnLine>> {
    let l = layout(r);
    let (_, production) = economy::own_production(r, base)?;
    let (_, data, count) = r.array_header(production + 0x58)?;
    if count > LINE_LIMIT {
        return Err(Error::new(
            "invalid_production_array",
            "Line collection exceeds bound",
        ));
    }
    let mut out = Vec::new();
    for index in 0..count as u64 {
        let line = r.u64(data + index * 8)?;
        let primary = r.u64(line)?;
        let naval = primary == base + l.naval_line_vtable;
        if !naval && primary != base + l.military_line_vtable {
            continue;
        }
        if r.u64(line + 0x20)? != production {
            return Err(Error::new("invalid_production_owner", "Own line required"));
        }
        let variant = r.u64(line + 0x88)?;
        let key = if variant != 0 && r.u64(variant)? == base + l.variant_vtable {
            let kind = r.u64(variant + variant_type(r, l)?)?;
            if kind != 0 && r.u64(kind)? == base + l.equipment_type_vtable {
                Some(r.string_bounded(kind + l.type_key, 128)?)
            } else {
                None
            }
        } else {
            None
        };
        out.push(OwnLine {
            address: line,
            handle: r.u64(line + 8)?,
            naval,
            key,
            requested: r.i32(line + 0xe8)?,
        });
    }
    Ok(out)
}
/// The variant's equipment-type field for this build: on macOS through the build's field table (1.20.2 moved it
/// to +0x3e8; JV1i naval lines read no equipment through the fixed +0x3e0), elsewhere the layout's own offset.
pub(crate) fn variant_type(r: &Reader<'_>, l: &Layout) -> Result<u64> {
    match r.string_abi() {
        crate::memory::StringAbi::LibCxx => crate::xlayout::fld(
            r.string_abi(),
            &crate::xlayout::Class::new("CEquipmentVariant", 0x357d1b8),
            l.variant_type,
        ),
        _ => Ok(l.variant_type),
    }
}
pub(crate) fn layout(r: &Reader<'_>) -> &'static Layout {
    match r.string_abi() {
        crate::memory::StringAbi::LibStdCxx => &LINUX,
        crate::memory::StringAbi::LibCxx => &MACOS,
        crate::memory::StringAbi::Msvc => &WINDOWS,
    }
}
use std::{
    collections::BTreeSet,
    time::{Instant, SystemTime, UNIX_EPOCH},
};
const LINE_LIMIT: usize = 2048;
const PAGE_LIMIT: usize = 128;
const COUNTER_LIMIT: i32 = 1_000_000;
#[derive(Clone, Debug, PartialEq, Eq)]
#[doc(hidden)]
pub struct ProductionContext {
    pub campaign: game::ClockContext,
    pub own: [u64; 2],
    /// Collection members only; unsupported subtype owner layouts are unproved.
    pub entries: Vec<u64>,
}
pub fn snapshot(process: &dyn Process) -> Result<Value> {
    page(process, 0, 32)
}
pub fn page(process: &dyn Process, offset: usize, limit: usize) -> Result<Value> {
    Ok(observe(process, offset, limit)?.0)
}
/// Fresh own status/collection context, not a cross-load line identity proof.
#[doc(hidden)]
pub fn owned_snapshot(process: &dyn Process) -> Result<(Value, ProductionContext)> {
    observe(process, 0, 32)
}
fn observe(
    process: &dyn Process,
    offset: usize,
    limit: usize,
) -> Result<(Value, ProductionContext)> {
    if offset > LINE_LIMIT || !(1..=PAGE_LIMIT).contains(&limit) {
        return Err(Error::new(
            "invalid_arguments",
            "Equipment-line page exceeds bounds",
        ));
    }
    let start = Instant::now();
    process.begin_snapshot()?;
    let witnesses = Witnesses::new(process);
    let reader = Reader::new(&witnesses);
    let base = process.image_base();
    let (country, production) = economy::own_production(&reader, base)?;
    let campaign = game::context_from_reader(&reader, base)?;
    let Collection {
        entries,
        mut lines,
        mut unsupported,
        anomalous,
        equipment_unavailable,
        ..
    } = collection(&reader, base, production)?;
    let count = entries.len();
    let (end_calls, end_bytes) = witnesses.finish()?;
    process.check()?;
    let supported_count = lines.len();
    let unsupported_count = unsupported.len();
    let end = count.min(offset + limit);
    // Page indices refer only to this fresh collection. Validate and witness the
    // entire collection above before exposing any subset, including metadata.
    for rows in [&mut lines, &mut unsupported] {
        rows.retain(|row| {
            row["entry_index"]
                .as_u64()
                .is_some_and(|index| (offset as u64..end as u64).contains(&index))
        });
    }
    let context = ProductionContext {
        campaign,
        own: [country, production],
        entries,
    };
    let mut value = json!({"source":"native own equipment production lines","build_id":game::layout(&reader).build_id,
        "scope":"own_equipment_line_collection_only","owned":true,"player":context.campaign.player,
        "handle_scope":{"kind":"own_current_snapshot_collection","player":context.campaign.player,
            "playthrough_id":context.campaign.playthrough_id,"date_raw":context.campaign.date_raw,
            "process_epoch":process.identity().map(|id|json!({"pid":id.pid,"start_ticks":id.start_ticks,"uid":id.uid})),
            "cross_load_identity_available":false},
        "collection_count":count,"total_count":count,"known_line_count":supported_count,"supported_count":supported_count,
        "unsupported_count":unsupported_count,"complete_catalog":unsupported_count==0,
        "catalog_coverage":"all_types_in_scoped_equipment_line_collection",
        "offset":offset,"limit":limit,"page_count":lines.len()+unsupported.len(),
        "next_offset":if end<count {Some(end)} else {None},
        "page_index_scope":"fresh_snapshot_collection_only",
        "anomalous_counter_count":anomalous,"counter_data_complete":unsupported_count==0&&anomalous==0,
        "counter_policy":{"minimum":0,"maximum":COUNTER_LIMIT,"engine_invariant_claimed":false},
        "lines":lines,"unsupported_type_metadata":unsupported,
        "collection_policy":{"maximum_capacity":LINE_LIMIT,"engine_invariant_claimed":false},
        "general_production_collection_available":false,
        "equipment_ids_available":unsupported_count==0 && equipment_unavailable==0,
        "ui_allocation_available":false,"idle_capacity_available":false,"eligibility_available":false,
        "cross_load_identity_available":false,"input_authorized":false,"observation_paused_game":false,
        "freshness":{"observed_unix_ms":SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis(),
            "elapsed_ms":start.elapsed().as_secs_f64()*1000.0,"read_calls_kind":"logical_read_requests",
            "read_calls":reader.calls.get()+end_calls as u64,"read_bytes":reader.bytes.get()+end_bytes}});
    value["equipment_id_kind"] = json!("base_equipment_type_key");
    value["equipment_id_unavailable_count"] = json!(unsupported_count + equipment_unavailable);
    value["equipment_catalog_scope"] = json!("reviewed_base_equipment_types_only");
    value["custom_variant_identity_available"] = json!(false);
    Ok((value, context))
}

/// Same-witness own line identity for the Linux UI adapter. Never a caller address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TargetLine {
    pub(super) address: u64,
    pub(super) handle: u64,
    pub(super) naval: bool,
    pub(super) equipment_id: String,
    pub(super) requested: i32,
}
struct KnownLine {
    address: u64,
    handle: u64,
    naval: bool,
    equipment_id: Option<String>,
    equipment_identity: Option<[u64; 2]>,
    requested: i32,
    counters_valid: bool,
}
struct Collection {
    entries: Vec<u64>,
    lines: Vec<Value>,
    unsupported: Vec<Value>,
    anomalous: usize,
    equipment_unavailable: usize,
    known: Vec<KnownLine>,
}
/// Shared complete collection validation; callers own the encompassing witnesses.
fn collection(reader: &Reader<'_>, base: u64, production: u64) -> Result<Collection> {
    let l = layout(reader);
    let (header, data, count) = reader.array_header(production + 0x58)?;
    let capacity = i32::from_le_bytes(header[8..12].try_into().unwrap()) as usize;
    if capacity > LINE_LIMIT || (count > 0 && data % 8 != 0) {
        return Err(Error::new(
            "invalid_production_array",
            "Bounded aligned equipment-line array required",
        ));
    }
    let payload = if count == 0 {
        Vec::new()
    } else {
        reader.read(data, count * 8)?
    };
    let entries: Vec<u64> = payload
        .chunks_exact(8)
        .map(|bytes| u64::from_le_bytes(bytes.try_into().unwrap()))
        .collect();
    let mut pointers = BTreeSet::new();
    for &line in &entries {
        if !(0x10000..=0x7fff_ffff_0000).contains(&line) || line % 8 != 0 || !pointers.insert(line)
        {
            return Err(Error::new(
                "invalid_production_array",
                "Unique bounded aligned equipment-line pointers required",
            ));
        }
    }
    let mut lines = Vec::new();
    let mut known = Vec::new();
    let mut unsupported = Vec::new();
    let mut handles = BTreeSet::new();
    let mut anomalous = 0;
    let mut equipment_catalog = None;
    // Country-wide efficiency inputs (cap and start); the owner join is the one own_production checks.
    let efficiency = reader
        .u64(production + game::layout(reader).production(0x290))
        .and_then(|country| output::efficiency_inputs(reader, base, country))
        .ok();
    let mut equipment_unavailable = 0;
    for (index, &line) in entries.iter().enumerate() {
        let primary = reader.u64(line)?;
        let (kind, expected_word) = if primary == base + l.military_line_vtable {
            ("military", 0x38u32)
        } else if primary == base + l.naval_line_vtable {
            ("naval", 0x39u32)
        } else {
            let metadata = match primary_type_encoding(reader, base, primary) {
                Ok(name) => Some(name),
                Err(error) if error.code == "invalid_gui_type" => None,
                Err(error) => return Err(error),
            };
            unsupported.push(json!({"entry_index":index,"type_encoding":metadata,"ownership_verified":false,
                    "field_layout_available":false,"owner_layout_available":false,"input_authorized":false}));
            continue;
        };
        // The constructor/loader and reciprocal serializer prove status20.
        // Never read handle, counters or equipment before this owner guard.
        if reader.u64(line + 0x20)? != production {
            return Err(Error::new(
                "invalid_production_owner",
                "Equipment line must belong to own production status",
            ));
        }
        let handle = reader.u64(line + 8)?;
        if handle == 0 || handle as u32 != expected_word || !handles.insert(handle) {
            return Err(Error::new(
                "invalid_production_handle",
                "Unique full typed equipment-line handle required",
            ));
        }
        let active = reader.i32(line + l.line_counts)?;
        let damaged = reader.i32(line + l.line_counts + 4)?;
        let requested = reader.i32(line + 0xe8)?;
        let within_policy = [active, damaged, requested]
            .iter()
            .all(|n| (0..=COUNTER_LIMIT).contains(n));
        if !within_policy {
            anomalous += 1;
        }
        let equipment = equipment::observe(reader, base, line, &mut equipment_catalog)?;
        equipment_unavailable += usize::from(equipment.key.is_none());
        known.push(KnownLine {
            address: line,
            handle,
            naval: kind == "naval",
            equipment_id: equipment.key.clone(),
            equipment_identity: equipment.identity,
            requested,
            counters_valid: within_policy,
        });
        lines.push(json!({"entry_index":index,"line_kind":kind,
            "line_handle":format!("0x{handle:016x}"),
            "handle_scope":"own_current_snapshot_collection",
            "equipment_id":equipment.key,"equipment_unavailable_reason":equipment.unavailable,
            "factory_counters":{"active_factories_raw_signed":active,"damaged_factories_raw_signed":damaged,
                "requested_factories_raw_signed":requested,"available_under_reviewed_policy":within_policy,
                "unavailable_reason":if within_policy {Value::Null} else {json!("anomalous_counter_policy")}},
            "output":output::observe(reader, line, kind == "naval", efficiency.as_ref()),
            "input_authorized":false}));
    }
    Ok(Collection {
        entries,
        lines,
        unsupported,
        anomalous,
        equipment_unavailable,
        known,
    })
}
