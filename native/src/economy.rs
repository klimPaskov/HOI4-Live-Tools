//! Own economy read semantics independently recovered from current Linux ELF.
use crate::{
    error::{Error, Result},
    game,
    memory::Reader,
    platform::Process,
    research_ui::Witnesses,
};
use serde_json::{json, Value};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
const FIXED: i64 = 100000;
const RAW_LIMIT: i64 = 100_000_000_000;
const COUNT_LIMIT: i64 = 1_000_000;
fn exact(r: &Reader<'_>, p: u64, table: u64) -> Result<()> {
    if p % 8 != 0 || r.u64(p)? != table {
        return Err(Error::new(
            "invalid_economy_type",
            "Exact own economy primary required",
        ));
    }
    Ok(())
}
fn raw(r: &Reader<'_>, a: u64, signed: bool) -> Result<i64> {
    let n = i64::from_le_bytes(r.read(a, 8)?.try_into().unwrap());
    if !(-RAW_LIMIT..=RAW_LIMIT).contains(&n) || (!signed && n < 0) {
        return Err(Error::new(
            "invalid_economy_value",
            "Fixed-point economy value exceeds policy",
        ));
    }
    Ok(n)
}
fn count(r: &Reader<'_>, a: u64) -> Result<i64> {
    let n = i64::from(r.i32(a)?);
    if !(0..=COUNT_LIMIT).contains(&n) {
        return Err(Error::new(
            "invalid_economy_value",
            "Economy adjustment exceeds policy",
        ));
    }
    Ok(n)
}
fn subtract(n: i64, a: i64, b: i64) -> Result<i64> {
    let v = n
        .checked_sub(a)
        .and_then(|v| v.checked_sub(b))
        .ok_or_else(|| Error::new("invalid_economy_value", "Economy arithmetic overflow"))?;
    if !(0..=COUNT_LIMIT).contains(&v) {
        return Err(Error::new(
            "invalid_economy_value",
            "Factory trigger count outside policy",
        ));
    }
    Ok(v)
}
fn own_entry(r: &Reader<'_>, a: u64, index: usize, stride: usize) -> Result<Vec<u8>> {
    let (h, data, _) = r.array_header(a)?;
    let cap = i32::from_le_bytes(h[8..12].try_into().unwrap());
    if cap > 4096 || data % (stride as u64) != 0 {
        return Err(Error::new(
            "invalid_array",
            "Own country map exceeds policy/alignment",
        ));
    }
    r.array_entry(a, index, stride)
}
/// Existing own tag/country/production join. Caller owns process brackets and
/// final witnesses; no aggregate-count or GUI semantics follow from this root.
pub(crate) fn own_production(r: &Reader<'_>, base: u64) -> Result<(u64, u64)> {
    let g = game::layout(r);
    let gs = r.u64(base + g.gs_global)?;
    exact(r, gs, base + g.gs_vtable)?;
    let idler = r.u64(base + g.idler_global)?;
    exact(r, idler, base + g.idler_vtable)?;
    let tag = r.i32(gs + g.player_tag)?;
    if !(1..4096).contains(&tag) {
        return Err(Error::new(
            "player_unavailable",
            "Positive own country tag required",
        ));
    }
    production_in(r, base, gs, tag, true)
}
/// the country and production status of any country by its tag index (the same join as the own one):
/// another country's design list is what the licence dialog shows of it. A side of a civil war (D01, original
/// tag SPR) does not hold its own tag in the country object, so there the game's index alone joins the two.
pub(crate) fn production_of(r: &Reader<'_>, base: u64, tag: i32) -> Result<(u64, u64)> {
    let g = game::layout(r);
    let gs = r.u64(base + g.gs_global)?;
    exact(r, gs, base + g.gs_vtable)?;
    production_in(r, base, gs, tag, false)
}
/// The join from a checked game state.
fn production_in(r: &Reader<'_>, base: u64, gs: u64, tag: i32, own: bool) -> Result<(u64, u64)> {
    let g = game::layout(r);
    if !(1..4096).contains(&tag) {
        return Err(Error::new(
            "player_unavailable",
            "Positive country tag required",
        ));
    }
    let index = i32::from_le_bytes(
        own_entry(r, gs + g.tag_country_index, tag as usize, 4)?
            .try_into()
            .unwrap(),
    );
    if index < 0 {
        return Err(Error::new("player_unavailable", "Own country index absent"));
    }
    let country = u64::from_le_bytes(
        own_entry(r, gs + g.countries, index as usize, 8)?
            .try_into()
            .unwrap(),
    );
    exact(r, country, base + g.country_vtable)?;
    if own && r.i32(country + 8)? != tag {
        return Err(Error::new(
            "invalid_economy_owner",
            "Own country tag join required",
        ));
    }
    let production = r.u64(country + g.country_production)?;
    exact(r, production, base + g.production_vtable)?;
    if r.u64(production + game::layout(r).production(0x290))? != country {
        return Err(Error::new(
            "invalid_economy_owner",
            "Own production country join required",
        ));
    }
    Ok((country, production))
}
/// A country's factories as its script triggers count them.
pub(crate) struct Counts {
    pub(crate) military: i64,
    pub(crate) naval: i64,
    pub(crate) civilian: i64,
    /// Civilian factories before the adjustments (the project capacity starts from it).
    civilian_levels: i64,
}
/// The trigger counts of a checked production status.
pub(crate) fn factory_counts(r: &Reader<'_>, production: u64) -> Result<Counts> {
    let g = game::layout(r);
    let mil = raw(r, production + g.production(0x2b8), false)? / FIXED;
    let naval = raw(r, production + g.production(0x318), false)? / FIXED;
    let civ = raw(r, production + g.production(0x378), false)? / FIXED;
    Ok(Counts {
        military: subtract(
            mil,
            count(r, production + g.production(0x2f8))?,
            count(r, production + g.production(0x300))?,
        )?,
        naval: subtract(naval, 0, 0)?,
        civilian: subtract(
            civ,
            count(r, production + g.production(0x3b8))?,
            count(r, production + g.production(0x3c0))?,
        )?,
        civilian_levels: civ,
    })
}
pub fn snapshot(process: &dyn Process) -> Result<Value> {
    let started = Instant::now();
    process.begin_snapshot()?;
    let w = Witnesses::new(process);
    let r = Reader::new(&w);
    let base = process.image_base();
    let (country, production) = own_production(&r, base)?;
    let g = game::layout(&r);
    let politics = r.u64(country + g.country_politics)?;
    exact(&r, politics, base + g.politics_vtable)?;
    const POLITICS: crate::xlayout::Class = crate::xlayout::Class::new("CPoliticalStatus", 0);
    let political_field = |offset| match r.string_abi() {
        crate::memory::StringAbi::LibCxx => crate::xlayout::mac_field(&POLITICS, offset),
        _ => Ok(offset),
    };
    if r.u64(politics + political_field(g.politics_owner)?)? != country {
        return Err(Error::new(
            "invalid_economy_owner",
            "Own politics country join required",
        ));
    }
    let context = game::context_from_reader(&r, base)?;
    let Counts {
        military,
        naval,
        civilian,
        civilian_levels: civ,
    } = factory_counts(&r, production)?;
    let project_cost = raw(&r, production + g.production(0x390), false)? / FIXED;
    let project_adjustment = count(&r, production + g.production(0x3b0))?;
    let project = civ
        .checked_sub(project_cost)
        .and_then(|v| v.checked_sub(project_adjustment))
        .ok_or_else(|| {
            Error::new(
                "invalid_economy_value",
                "Project arithmetic/policy unavailable",
            )
        })?
        .max(0);
    let project = subtract(project, 0, 0)?;
    // `project` is the construction POOL (civilian factories left after consumer goods and
    // trade), not spare capacity: the queue's lines already use part of it. Idle = pool minus
    // the factories working on queued projects (pool 22, all 22 on lines).
    // The Windows pool is independent of the unverified construction queue.
    let lines = if r.string_abi() == crate::memory::StringAbi::Msvc {
        None
    } else {
        r.i32(country + 8)
            .ok()
            .and_then(|tag| crate::construction::lines_in(&r, base, production, tag, false).ok())
    };
    // Projects in the queue (working or waiting): a queue deeper than the pool keeps the
    // factories busy the moment a project finishes.
    let projects_queued: Option<i64> = lines.as_ref().map(|l| l.rows.len() as i64);
    let on_construction: Option<i64> = lines.as_ref().map(|lines| {
        lines
            .rows
            .iter()
            .filter_map(|row| row["active_factories_raw_signed"].as_i64())
            .filter(|v| (0..=1_000).contains(v))
            .sum()
    });
    let idle = on_construction.map(|used| (project as i64 - used).max(0));
    let pp = raw(&r, politics + political_field(g.political_power)?, true)?;
    #[cfg(not(target_os = "macos"))]
    let shares = crate::launch::macos::topbar_shares(process);
    let (end_calls, end_bytes) = w.finish()?;
    process.check()?;
    let value = json!({"source":"native own economy trigger counts","build_id":g.build_id,"owned":true,"player":context.player,"date":crate::calendar::decode(context.date_raw)?,"factory_trigger_count":{"military":military,"naval":naval,"civilian":civilian},"civilian_factories_available_for_projects":project,"civilian_factories_on_construction":on_construction,"civilian_factories_idle":idle,"construction_projects_queued":projects_queued,"political_power":{"raw_signed":pp,"raw_units_per_point":FIXED,"exact_rational":{"numerator":pp,"denominator":FIXED},"integer_trigger_count":pp/FIXED},"unavailable":{"ui_factory_totals":true,"idle_builders":true,"stability":true,"war_support":true,"shortages":true},"freshness":{"observed_unix_ms":SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis(),"elapsed_ms":started.elapsed().as_secs_f64()*1000.0,"read_calls_kind":"logical_read_requests","read_calls":r.calls.get()+end_calls as u64,"read_bytes":r.bytes.get()+end_bytes},"observation_paused_game":false,"input_authorized":false});
    #[cfg(not(target_os = "macos"))]
    let value = {
        let mut value = value;
        if let Ok([stability, war_support]) = shares {
            for (name, share) in [("stability", stability), ("war_support", war_support)] {
                value[name] = json!(share);
                value["unavailable"][name] = json!(share.is_none());
            }
        }
        value
    };
    Ok(value)
}
