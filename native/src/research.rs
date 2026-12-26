// Primary types, canonical joins and raw field widths are independently recovered.
use crate::{
    error::{Error, Result},
    game,
    memory::Reader,
    platform::Process,
    research_ui::Witnesses,
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

/// Technology/research layout of one inspected build; image values are
/// relative to the verified image base, the rest are object field offsets.
#[derive(Debug)]
pub(crate) struct Layout {
    /// The template's key string: after the base class, which MSVC does not pack.
    pub(crate) template_key: u64,
    pub(crate) database_vtable: u64,
    pub(crate) template_vtable: u64,
    pub(crate) database_templates: u64,
    pub(crate) template_index: u64,
    template_threshold: u64,
    technology_vtable: u64,
    pub(crate) status_vtable: u64,
    pub(crate) slot_vtable: u64,
}
/// Linux ELF a4971c9e (libstdc++).
const LINUX: Layout = Layout {
    template_key: 8,
    database_vtable: 0x45d9df0,
    template_vtable: 0x45d9d60,
    database_templates: 0x48,
    template_index: 0x30,
    template_threshold: 0x3cc,
    technology_vtable: 0x45d9480,
    status_vtable: 0x45d9580,
    slot_vtable: 0x45d9520,
};
/// macOS Mach-O 089EA519 (libc++), mapped live on 18 October 2026: vtables by
/// RTTI name, template index/array moved by the 24-byte key string, threshold
/// from the level comparison shared by both builds' code.
const MACOS: Layout = Layout {
    template_key: 8,
    database_vtable: 0x35a7d10,
    template_vtable: 0x35a7c80,
    database_templates: 0x40,
    template_index: 0x28,
    template_threshold: 0x39c,
    technology_vtable: 0x35a7158,
    status_vtable: 0x35a7258,
    slot_vtable: 0x35a71f8,
};
/// Windows PE hoi4.exe 1.20.3.0 (MSVC): see `game::WINDOWS`.
const WINDOWS: Layout = Layout {
    template_key: 0x10,
    database_vtable: 0x2d9daf0,
    template_vtable: 0x2d74ef0,
    database_templates: 0x48,
    template_index: 0x38,
    template_threshold: 0x3dc,
    technology_vtable: 0x2d9d0e8,
    status_vtable: 0x2d9d028,
    slot_vtable: 0x2d9d078,
};
pub(crate) fn layout(r: &Reader<'_>) -> &'static Layout {
    match r.string_abi() {
        crate::memory::StringAbi::LibStdCxx => &LINUX,
        crate::memory::StringAbi::LibCxx => &MACOS,
        crate::memory::StringAbi::Msvc => &WINDOWS,
    }
}

#[derive(PartialEq, Eq)]
struct Array {
    header: Vec<u8>,
    pointers: Vec<u64>,
}
fn array(r: &Reader<'_>, address: u64, bound: usize) -> Result<Array> {
    let (header, data, count) = r.array_header(address)?;
    let capacity = i32::from_le_bytes(header[8..12].try_into().unwrap()) as usize;
    if capacity > bound || (count > 0 && data % 8 != 0) {
        return Err(Error::new(
            "invalid_array",
            "Research array exceeds bound/alignment",
        ));
    }
    let bytes = if count == 0 {
        Vec::new()
    } else {
        r.read(data, count * 8)?
    };
    if r.read(address, 16)? != header {
        return Err(Error::new("torn_read", "Research array header changed"));
    }
    Ok(Array {
        header,
        pointers: bytes
            .chunks_exact(8)
            .map(|v| u64::from_le_bytes(v.try_into().unwrap()))
            .collect(),
    })
}

/// A technology counts as completed by its own level when it has a positive threshold and reached it (pure).
fn is_completed_by_level(level: i32, threshold: i32) -> bool {
    threshold > 0 && level >= threshold
}

/// The completed rows sorted by id, one page of them, the total and the next offset (None at the end) (pure).
fn completed_page(
    mut rows: Vec<Value>,
    offset: usize,
    limit: usize,
) -> (Vec<Value>, usize, Option<usize>) {
    rows.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    let count = rows.len();
    let page: Vec<Value> = rows.into_iter().skip(offset).take(limit).collect();
    let next = offset.saturating_add(page.len());
    (page, count, (next < count).then_some(next))
}

#[derive(PartialEq, Eq)]
struct Selected {
    header: Vec<u8>,
    value: Vec<u8>,
}
fn selected(r: &Reader<'_>, address: u64, index: usize, stride: usize) -> Result<Selected> {
    let (header, data, count) = r.array_header(address)?;
    if index >= count {
        return Err(Error::new(
            "player_unavailable",
            "Own country index unavailable",
        ));
    }
    let value = r.read(data + index as u64 * stride as u64, stride)?;
    if r.read(address, 16)? != header {
        return Err(Error::new("torn_read", "Own country array changed"));
    }
    Ok(Selected { header, value })
}
fn exact(r: &Reader<'_>, object: u64, vptr: u64) -> Result<()> {
    if object % 8 != 0 || r.u64(object)? != vptr {
        return Err(Error::new(
            "invalid_type",
            "Exact primary research object required",
        ));
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
struct Technology {
    id: usize,
    template: u64,
    key: String,
    level: i32,
    threshold: i32,
    progress: i64,
}
/// An own technology's validated numbers before its key string is followed (the key is read only for a
/// technology that is reported).
#[derive(Clone, Copy, PartialEq, Eq)]
struct Head {
    id: usize,
    template: u64,
    level: i32,
    threshold: i32,
    progress: i64,
}
impl Technology {
    fn head(&self) -> Head {
        Head {
            id: self.id,
            template: self.template,
            level: self.level,
            threshold: self.threshold,
            progress: self.progress,
        }
    }
}
struct Model<'a, 'b> {
    r: &'a Reader<'b>,
    base: u64,
    status: u64,
    templates: &'a Array,
    own: &'a Array,
}
impl Model<'_, '_> {
    fn technology(&self, pointer: u64) -> Result<Technology> {
        let head = self.head(pointer)?;
        self.keyed(head)
    }
    /// Every check of an own technology (its class, owner, template and canonical join) and its numbers, without
    /// following the template's key payload.
    fn head(&self, pointer: u64) -> Result<Head> {
        let r = self.r;
        let l = layout(r);
        exact(r, pointer, self.base + l.technology_vtable)?;
        if r.u64(pointer + 0x158)? != self.status {
            return Err(Error::new(
                "invalid_research_owner",
                "Own technology status required",
            ));
        }
        let template = r.u64(pointer + 0x160)?;
        exact(r, template, self.base + l.template_vtable)?;
        let id = r.i32(template + l.template_index)?;
        if id <= 0
            || self.templates.pointers.get(id as usize) != Some(&template)
            || self.own.pointers.get(id as usize - 1) != Some(&pointer)
        {
            return Err(Error::new(
                "invalid_research_join",
                "Canonical own technology join required",
            ));
        }
        // The serialized progress field (tag 0x2e5c) follows the technology's date.
        let progress = if r.string_abi() == crate::memory::StringAbi::LibCxx {
            crate::xlayout::mac_field(&crate::xlayout::Class::new("CTechnology", 0), 0x198)?
        } else {
            0x198
        };
        Ok(Head {
            id: id as usize,
            template,
            level: r.i32(pointer + 0x174)?,
            threshold: r.i32(template + l.template_threshold)?,
            progress: i64::from_le_bytes(r.read(pointer + progress, 8)?.try_into().unwrap()),
        })
    }
    fn keyed(&self, head: Head) -> Result<Technology> {
        let key = self
            .r
            .string_bounded(head.template + layout(self.r).template_key, 256)?;
        if key.is_empty() || key.chars().any(char::is_control) {
            return Err(Error::new(
                "invalid_research_id",
                "Bounded public technology key required",
            ));
        }
        Ok(Technology {
            id: head.id,
            template: head.template,
            key,
            level: head.level,
            threshold: head.threshold,
            progress: head.progress,
        })
    }
}

/// Fresh own-country completed membership and active raw counters. No foreign
/// tags, eligibility calls, progress normalization or cached definitions.
pub fn snapshot(process: &dyn Process) -> Result<Value> {
    page(process, 0, 100)
}
/// Internal ownership evidence; never serialize these process-local addresses
/// as public action IDs. The owner must compare this context with its binding.
#[doc(hidden)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResearchContext {
    pub campaign: game::ClockContext,
    pub own: [u64; 2],
    pub slots: Vec<u64>,
}
/// Canonical own slots and campaign evidence from one witnessed process bracket.
/// All completed membership is validated; its returned page is bounded to one.
#[doc(hidden)]
pub fn owned_snapshot(process: &dyn Process) -> Result<(Value, ResearchContext)> {
    let (value, context) = observe(process, 0, 1, true)?;
    Ok((
        value,
        context.ok_or_else(|| Error::new("research_unavailable", "Owned context missing"))?,
    ))
}
pub fn page(process: &dyn Process, offset: usize, limit: usize) -> Result<Value> {
    Ok(observe(process, offset, limit, false)?.0)
}
fn observe(
    process: &dyn Process,
    offset: usize,
    limit: usize,
    include_context: bool,
) -> Result<(Value, Option<ResearchContext>)> {
    if offset > 8192 || !(1..=100).contains(&limit) {
        return Err(Error::new(
            "invalid_arguments",
            "Research pagination exceeds bounds",
        ));
    }
    let start = Instant::now();
    process.begin_snapshot()?;
    // The public page keeps its existing direct reader/readbacks. Only the
    // internal owner path brackets context and body with production witnesses.
    let observed = include_context.then(|| Witnesses::new(process));
    let r = match observed.as_ref() {
        Some(witnesses) => Reader::new(witnesses),
        None => Reader::new(process),
    };
    let base = process.image_base();
    // The read-only clients join bounded pages. Stamp each live page with the
    // game hour only if that hour held throughout the membership scan.
    let page_hour = (!include_context
        && r.string_abi() != crate::memory::StringAbi::LibCxx
        && process.identity().is_some())
    .then(|| game::date_raw(process))
    .transpose()?;
    let (mut value, context) = observe_from_reader(&r, base, offset, limit, include_context)?;
    if let Some(raw) = page_hour {
        if game::date_raw(process)? != raw {
            return Err(Error::new(
                "torn_read",
                "The game hour changed during the research read.",
            ));
        }
        value["date"] = json!(crate::calendar::decode(raw)?);
    }
    let (end_calls, end_bytes) = observed
        .as_ref()
        .map(Witnesses::finish)
        .transpose()?
        .unwrap_or((0, 0));
    process.check()?;
    value["freshness"] = json!({"observed_unix_ms":SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis(),"elapsed_ms":start.elapsed().as_secs_f64()*1000.0,"read_calls":r.calls.get()+end_calls as u64,"read_bytes":r.bytes.get()+end_bytes});
    Ok((value, context))
}
/// the technology TEMPLATE of `key` in the game's technology database: the object the research view hands
/// to the research command (the in-process module checks its exact class again). Checked by its exact vtable and its
/// own database index.
pub(crate) fn template_address(r: &Reader<'_>, base: u64, key: &str) -> Result<u64> {
    let g = game::layout(r);
    let l = layout(r);
    let db = r.u64(base + g.technology_db_global)?;
    exact(r, db, base + l.database_vtable)?;
    let templates = array(r, db + l.database_templates, 8192)?;
    for (index, t) in templates.pointers.iter().copied().enumerate() {
        if t == 0 || r.u64(t).ok() != Some(base + l.template_vtable) {
            continue;
        }
        if r.i32(t + l.template_index).ok() != i32::try_from(index).ok() {
            continue;
        }
        if r.string_bounded(t + l.template_key, 256).ok().as_deref() == Some(key) {
            return Ok(t);
        }
    }
    Err(Error::new(
        "invalid_target",
        format!("No technology {key} in the game's technology database"),
    ))
}

/// Own slot assignments (technology key per slot) and the complete researched
/// set, validated page by page from one reader. Caller owns the process bracket.
pub(crate) fn assignments(
    r: &Reader<'_>,
    base: u64,
) -> Result<(Vec<Option<String>>, BTreeSet<String>)> {
    let mut completed = BTreeSet::new();
    let mut slots = Vec::new();
    let mut offset = 0;
    loop {
        let (value, _) = observe_from_reader(r, base, offset, 100, false)?;
        if offset == 0 {
            slots = value["slots"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|s| s["researching"].as_str().map(String::from))
                .collect();
        }
        for done in value["researched"].as_array().into_iter().flatten() {
            if let Some(id) = done["id"].as_str() {
                completed.insert(id.to_string());
            }
        }
        match value["next_offset"].as_u64() {
            Some(next) if next as usize > offset => offset = next as usize,
            _ => return Ok((slots, completed)),
        }
    }
}
/// Unchanged canonical validation core; caller owns witnesses/process bracket.
pub(crate) fn observe_from_reader(
    r: &Reader<'_>,
    base: u64,
    offset: usize,
    limit: usize,
    include_context: bool,
) -> Result<(Value, Option<ResearchContext>)> {
    let observed = observe_model_from_reader(r, base, offset, limit, include_context)?;
    Ok((observed.body, observed.context))
}

/// Typed canonical Research facts for an enclosing retained navigation witness.
/// This does not parse public JSON or authorize any ordinary action.
pub(crate) fn navigation_from_reader(
    r: &Reader<'_>,
    base: u64,
) -> Result<(ResearchContext, Vec<Option<String>>)> {
    let observed = observe_model_from_reader(r, base, 0, 1, true)?;
    let context = observed.context.ok_or_else(|| {
        Error::new(
            "research_unavailable",
            "Typed own Research context unavailable",
        )
    })?;
    Ok((context, observed.researching))
}

struct ObservedResearch {
    body: Value,
    context: Option<ResearchContext>,
    researching: Vec<Option<String>>,
}
fn observe_model_from_reader(
    r: &Reader<'_>,
    base: u64,
    offset: usize,
    limit: usize,
    include_context: bool,
) -> Result<ObservedResearch> {
    let g = game::layout(r);
    let l = layout(r);
    let gs = r.u64(base + g.gs_global)?;
    let idler = r.u64(base + g.idler_global)?;
    exact(r, gs, base + g.gs_vtable)?;
    exact(r, idler, base + g.idler_vtable)?;
    let tag = r.i32(gs + g.player_tag)?;
    if !(1..4096).contains(&tag) {
        return Err(Error::new(
            "player_unavailable",
            "Positive own country tag required",
        ));
    }
    let index_witness = selected(r, gs + g.tag_country_index, tag as usize, 4)?;
    let index = i32::from_le_bytes(index_witness.value[..].try_into().unwrap());
    if index < 0 {
        return Err(Error::new("player_unavailable", "Own country index absent"));
    }
    let country_witness = selected(r, gs + g.countries, index as usize, 8)?;
    let country = u64::from_le_bytes(country_witness.value[..].try_into().unwrap());
    r.object_type(country, "CCountry")?;
    let country_vptr = r.u64(country)?;
    let status = r.u64(country + g.country_technology_status)?;
    exact(r, status, base + l.status_vtable)?;
    if r.u64(status + 0x130)? != country || r.i32(status + 0x138)? != tag {
        return Err(Error::new(
            "invalid_research_owner",
            "Own country status link required",
        ));
    }
    let db = r.u64(base + g.technology_db_global)?;
    exact(r, db, base + l.database_vtable)?;
    let templates = array(r, db + l.database_templates, 8192)?;
    let own = array(r, status + 0x88, 8192)?;
    let completed = array(r, status + 0x40, 8192)?;
    let slots = array(r, status + 0xa0, 32)?;
    if templates.pointers.is_empty() || own.pointers.len() != templates.pointers.len() - 1 {
        return Err(Error::new(
            "research_unavailable",
            "Fully initialized own technology list required",
        ));
    }
    let model = Model {
        r,
        base,
        status,
        templates: &templates,
        own: &own,
    };
    let mut witnesses = BTreeMap::new();
    let mut ids = BTreeSet::new();
    let mut completed_output = Vec::new();
    for pointer in &completed.pointers {
        let tech = model.technology(*pointer)?;
        if !ids.insert(tech.id) || tech.level < tech.threshold {
            return Err(Error::new(
                "invalid_completed_research",
                "Duplicate or inconsistent completed membership",
            ));
        }
        completed_output.push(json!({"id":tech.key, "level_raw":tech.level, "completion_threshold_raw":tech.threshold}));
        witnesses.insert(*pointer, tech);
    }
    // live F71 (francebed 1940.5.1): the membership array held 100 techs while the history-set `transport` was
    // missing. Every own technology (+0x88, one per template) whose level reached its threshold is completed too;
    // those not in the membership array are added and counted (completed_by_level).
    let mut by_level = 0usize;
    // the technologies scanned for their level and not reported: an active one read again in its slot must agree
    let mut scanned = BTreeMap::new();
    for pointer in &own.pointers {
        if *pointer == 0 || witnesses.contains_key(pointer) {
            continue;
        }
        let head = model.head(*pointer)?;
        if is_completed_by_level(head.level, head.threshold) && ids.insert(head.id) {
            let tech = model.keyed(head)?;
            completed_output.push(json!({"id":tech.key, "level_raw":tech.level,
                "completion_threshold_raw":tech.threshold, "by_level":true}));
            by_level += 1;
            witnesses.insert(*pointer, tech);
        } else {
            scanned.insert(*pointer, head);
        }
    }
    let mut slot_output = Vec::new();
    let mut researching = Vec::new();
    let mut slot_witnesses = Vec::new();
    let mut slot_ids = BTreeSet::new();
    let mut slot_pointers = BTreeSet::new();
    for (index, slot) in slots.pointers.iter().copied().enumerate() {
        exact(r, slot, base + l.slot_vtable)?;
        if !slot_pointers.insert(slot) || r.u64(slot + 0x10)? != status {
            return Err(Error::new(
                "invalid_research_owner",
                "Unique own research slot required",
            ));
        }
        let current = r.u64(slot + 0x18)?;
        slot_witnesses.push((slot, current));
        if current == 0 {
            researching.push(None);
            slot_output.push(json!({"slot":index,"researching":null,"progress_raw":null,"progress":null,"days_remaining":null}));
        } else {
            let tech = model.technology(current)?;
            if !slot_ids.insert(tech.id) {
                return Err(Error::new(
                    "invalid_research_join",
                    "Duplicate active technology",
                ));
            }
            researching.push(Some(tech.key.clone()));
            slot_output.push(json!({"slot":index,"researching":tech.key,"progress_raw":tech.progress,"progress":null,"days_remaining":null}));
            let changed = match (witnesses.get(&current), scanned.get(&current)) {
                (Some(prior), _) => prior != &tech,
                (None, Some(head)) => *head != tech.head(),
                (None, None) => false,
            };
            if changed {
                return Err(Error::new(
                    "torn_read",
                    "Technology changed across membership/slot reads",
                ));
            }
            witnesses.insert(current, tech);
        }
    }
    let mut keys = BTreeSet::new();
    for (pointer, before) in &witnesses {
        if !keys.insert(&before.key) {
            return Err(Error::new(
                "invalid_research_id",
                "Duplicate public technology key",
            ));
        }
        if model.technology(*pointer)? != *before {
            return Err(Error::new("torn_read", "Own technology fields changed"));
        }
    }
    for (slot, current) in slot_witnesses {
        exact(r, slot, base + l.slot_vtable)?;
        if r.u64(slot + 0x10)? != status || r.u64(slot + 0x18)? != current {
            return Err(Error::new("torn_read", "Own research slot changed"));
        }
    }
    if r.u64(base + g.gs_global)? != gs
        || r.u64(base + g.idler_global)? != idler
        || r.u64(base + g.technology_db_global)? != db
        || r.u64(gs)? != base + g.gs_vtable
        || r.u64(idler)? != base + g.idler_vtable
        || r.i32(gs + g.player_tag)? != tag
        || selected(r, gs + g.tag_country_index, tag as usize, 4)? != index_witness
        || selected(r, gs + g.countries, index as usize, 8)? != country_witness
        || r.u64(country)? != country_vptr
        || r.u64(country + g.country_technology_status)? != status
        || r.u64(status)? != base + l.status_vtable
        || r.u64(status + 0x130)? != country
        || r.i32(status + 0x138)? != tag
        || r.u64(db)? != base + l.database_vtable
        || array(r, db + l.database_templates, 8192)? != templates
        || array(r, status + 0x88, 8192)? != own
        || array(r, status + 0x40, 8192)? != completed
        || array(r, status + 0xa0, 32)? != slots
    {
        return Err(Error::new(
            "torn_read",
            "Own research model anchors changed",
        ));
    }
    // Validate the entire canonical own body before the broader context reader
    // can traverse active technology/template strings. Shared witnesses also
    // refuse changed slot/owner/header bytes before a new payload is followed.
    let campaign = include_context
        .then(|| game::context_from_reader(r, base))
        .transpose()?;
    if campaign
        .as_ref()
        .is_some_and(|c| c.anchors != [gs, idler, db])
    {
        return Err(Error::new(
            "torn_read",
            "Research body and campaign roots differ",
        ));
    }
    let context = campaign.map(|campaign| ResearchContext {
        campaign,
        own: [country, status],
        slots: slots.pointers,
    });
    let (page, count, next) = completed_page(completed_output, offset, limit);
    Ok(ObservedResearch {
        body: json!({
            "source":"native own research","build_id":g.build_id,"owned":true,
            "researched":page,"researched_count":count,"offset":offset,
            "next_offset":next,"completed_by_level":by_level,"slots":slot_output,
            "completion_meaning":"engine completed-membership array",
            "progress_raw_units":"unverified; signed engine counter",
            "eligibility":"unavailable","observation_paused_game":false,
        }),
        context,
        researching,
    })
}

#[cfg(test)]
mod f71_tests {
    use super::*;

    #[test]
    fn more_than_a_hundred_completed_techs_page_to_the_end() {
        // F71: 125 completed, pages of 100: the second page holds the last 25 (transport among them)
        let mut rows: Vec<Value> = (0..124)
            .map(|i| json!({"id": format!("t{i:03}")}))
            .collect();
        rows.push(json!({"id": "transport", "by_level": true}));
        let (p1, count, next) = completed_page(rows.clone(), 0, 100);
        assert_eq!((p1.len(), count, next), (100, 125, Some(100)));
        let (p2, _, end) = completed_page(rows, 100, 100);
        assert_eq!((p2.len(), end), (25, None));
        assert!(p2.iter().any(|r| r["id"] == "transport"));
    }

    #[test]
    fn only_a_reached_positive_threshold_counts() {
        assert!(is_completed_by_level(1, 1));
        assert!(!is_completed_by_level(0, 1));
        assert!(!is_completed_by_level(0, 0));
    }
}
