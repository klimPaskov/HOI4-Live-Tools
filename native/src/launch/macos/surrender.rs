//! A country's surrender progress (0..1), the bar under its flag in the war overview, from the fields the game's own
//! CCountry::GetSurrenderProgress reads (macOS 1.19.4.1 0x10123c370, 1.20.x 0x10123f8a0; the `surrender_progress`
//! trigger calls it through CSurrenderProgressTrigger's value slot). All values are 1/100000 fixed point in the game.
//!
//! progress = clamp((1 - held / total) / limit, 0, 1), where (held, total) are the country's victory points of its
//! cores (+0x10c0 / +0x10c8), or of all its land when it has no cores (+0x10c4 / +0x10cc); a country whose +0x3f4 is 0
//! or whose limit is not above 0 reads 1. The limit (1.19.4.1 0x1012604b0, 1.20.x 0x1012639e0):
//!   cap   = max(1 - max_surrender_limit_offset, MIN_SURRENDER_LIMIT)
//!   l     = BASE_SURRENDER_LIMIT + surrender_limit (+ collaboration x SURRENDER_LIMIT_REDUCTION_PER_COLLABORATION),
//!           x SURRENDER_LIMIT_MULT_FOR_COUNTRIES_WITH_NO_CORES without core victory points
//!   limit = clamp((l < MIN_SURRENDER_LIMIT ? MIN_SURRENDER_LIMIT : min(cap, l)) + forced_surrender_limit, 0, 1)
//! The three modifiers come from the country's modifier table (ids 0x92 surrender_limit, 0x93 forced_surrender_limit,
//! 0x94 max_surrender_limit_offset in both builds), the defines from the install's common/defines. The collaboration
//! term (a hash map of the country keyed by its own tag) is not read yet: a country with collaboration has a lower
//! limit, so its real progress can be higher than this value; the reply says so.
use crate::{
    error::{Error, Result},
    memory::Reader,
    platform::Process,
    production_lines::output::country_modifier,
    xlayout::{self, fld},
};
use serde_json::{json, Value};
use std::path::Path;

const COUNTRY: xlayout::Class = xlayout::Class::new("CCountry", 0x357e388);
const ALIVE: u64 = 0x3f4;
const HELD_CORE: u64 = 0x10c0;
const HELD_ALL: u64 = 0x10c4;
const TOTAL_CORE: u64 = 0x10c8;
const TOTAL_ALL: u64 = 0x10cc;
const MOD_SURRENDER_LIMIT: i32 = 0x92;
const MOD_FORCED_SURRENDER_LIMIT: i32 = 0x93;
const MOD_MAX_SURRENDER_LIMIT_OFFSET: i32 = 0x94;

/// What the field basis leaves out, carried in every reply that shows a value.
pub(super) const BASIS: &str = "the game's own surrender formula over the country's victory points held, its surrender modifiers and the defines; collaboration is not read yet (a country with collaboration has a lower limit: its real progress can be higher)";

/// The three defines of the limit, from the install's common/defines (None when one is missing).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Defines {
    pub base: f64,
    pub min: f64,
    pub no_cores_mult: f64,
}

/// The fields of one country the formula reads.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Inputs {
    pub alive: i32,
    pub held_core: i32,
    pub total_core: i32,
    pub held_all: i32,
    pub total_all: i32,
    pub surrender_limit: f64,
    pub forced_surrender_limit: f64,
    pub max_surrender_limit_offset: f64,
}

/// The country's surrender limit (0..1). Pure.
pub(super) fn limit(i: &Inputs, d: &Defines) -> f64 {
    let cap = (1.0 - i.max_surrender_limit_offset).max(d.min);
    let mut l = d.base + i.surrender_limit;
    if i.total_core == 0 {
        l *= d.no_cores_mult;
    }
    let held = if l < d.min { d.min } else { cap.min(l) };
    (held + i.forced_surrender_limit).clamp(0.0, 1.0)
}

/// The country's surrender progress (0..1), rounded to 4 decimals. Pure.
pub(super) fn progress(i: &Inputs, d: &Defines) -> f64 {
    if i.alive == 0 {
        return 1.0;
    }
    let l = limit(i, d);
    if l <= 0.0 {
        return 1.0;
    }
    let (held, total) = if i.total_core > 0 {
        (i.held_core, i.total_core)
    } else if i.total_all > 0 {
        (i.held_all, i.total_all)
    } else {
        return 0.0;
    };
    let ratio = f64::from(held) / f64::from(total);
    let lost = if ratio > 1.0 { 0.0 } else { 1.0 - ratio };
    ((lost / l).clamp(0.0, 1.0) * 10_000.0).round() / 10_000.0
}

/// The fields of `country` (a live CCountry pointer).
pub(super) fn inputs(r: &Reader<'_>, country: u64) -> Result<Inputs> {
    let abi = r.string_abi();
    let at = |off: u64| -> Result<i32> { r.i32(country + fld(abi, &COUNTRY, off)?) };
    let i = Inputs {
        alive: at(ALIVE)?,
        held_core: at(HELD_CORE)?,
        total_core: at(TOTAL_CORE)?,
        held_all: at(HELD_ALL)?,
        total_all: at(TOTAL_ALL)?,
        surrender_limit: country_modifier(r, country, MOD_SURRENDER_LIMIT)?,
        forced_surrender_limit: country_modifier(r, country, MOD_FORCED_SURRENDER_LIMIT)?,
        max_surrender_limit_offset: country_modifier(r, country, MOD_MAX_SURRENDER_LIMIT_OFFSET)?,
    };
    // victory points are never negative and never more than a few thousand: anything else is a moved field
    let sane = |v: i32| (0..=1_000_000).contains(&v);
    if ![i.held_core, i.total_core, i.held_all, i.total_all]
        .into_iter()
        .all(sane)
    {
        return Err(Error::new(
            "invalid_value",
            "Surrender fields out of range (the layout moved?)",
        ));
    }
    Ok(i)
}

/// The war row's value and its reason/basis keys for `country`: {"<key>": progress | null, "<key>_reason" or
/// "<key>_basis", "<key>_limit"}.
pub(super) fn value(r: &Reader<'_>, country: Option<u64>, d: Option<&Defines>, key: &str) -> Value {
    let reason = |why: String| json!({ key: null, format!("{key}_reason"): why });
    let Some(country) = country else {
        return reason("not_read: the country is not in the tag table".into());
    };
    let Some(d) = d else {
        return reason("not_read: BASE_SURRENDER_LIMIT, MIN_SURRENDER_LIMIT or SURRENDER_LIMIT_MULT_FOR_COUNTRIES_WITH_NO_CORES is missing from common/defines".into());
    };
    match inputs(r, country) {
        Ok(i) => json!({
            key: progress(&i, d),
            format!("{key}_limit"): (limit(&i, d) * 10_000.0).round() / 10_000.0,
            format!("{key}_basis"): BASIS,
        }),
        Err(e) => reason(format!("not_read: {}: {}", e.code, e.message)),
    }
}

/// The last assignment of `name` in a defines text (`NAME = 0.8,` inside its block), comments cut.
fn define(text: &str, name: &str) -> Option<f64> {
    let dotted = format!(".{name}");
    text.lines()
        .filter_map(|l| {
            let l = l.split("--").next()?.trim();
            let (lhs, rhs) = l.split_once('=')?;
            let lhs = lhs.trim();
            if lhs != name && !lhs.ends_with(&dotted) {
                return None;
            }
            rhs.trim().trim_end_matches([',', ';']).trim().parse().ok()
        })
        .next_back()
}

/// The defines from the texts of common/defines in load order (a later file overrides). Pure.
pub(super) fn defines_from(texts: &[String]) -> Option<Defines> {
    let last = |name: &str| texts.iter().filter_map(|t| define(t, name)).next_back();
    Some(Defines {
        base: last("BASE_SURRENDER_LIMIT")?,
        min: last("MIN_SURRENDER_LIMIT")?,
        no_cores_mult: last("SURRENDER_LIMIT_MULT_FOR_COUNTRIES_WITH_NO_CORES")?,
    })
}

fn load(dir: &Path) -> Option<Defines> {
    let mut files: Vec<_> = std::fs::read_dir(dir.join("common").join("defines"))
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "lua"))
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    let texts: Vec<String> = files
        .iter()
        .filter_map(|f| std::fs::read_to_string(f).ok())
        .collect();
    defines_from(&texts)
}

/// The running install's defines (cached per install); None when the install or a define is not found.
pub(super) fn defines(process: &dyn Process) -> Option<Defines> {
    let dir = super::mgmt::game_dir(process).ok()?;
    *crate::script::cached(&dir, "surrender_defines", load)
}

#[cfg(test)]
mod tests {
    use super::*;

    const VANILLA: Defines = Defines {
        base: 0.8,
        min: 0.2,
        no_cores_mult: 0.7,
    };

    fn country(held: i32, total: i32) -> Inputs {
        Inputs {
            alive: 1,
            held_core: held,
            total_core: total,
            held_all: held,
            total_all: total,
            ..Inputs::default()
        }
    }

    #[test]
    fn progress_is_the_lost_share_over_the_limit() {
        // 40 of 100 core victory points lost against the base limit 0.8: half way
        assert_eq!(progress(&country(60, 100), &VANILLA), 0.5);
        assert_eq!(progress(&country(100, 100), &VANILLA), 0.0);
        // more lost than the limit: capitulation level, never above 1
        assert_eq!(progress(&country(10, 100), &VANILLA), 1.0);
    }

    #[test]
    fn the_limit_follows_the_modifiers_and_the_floor() {
        let mut i = country(60, 100);
        i.surrender_limit = -0.2;
        assert!((limit(&i, &VANILLA) - 0.6).abs() < 1e-9);
        assert!((progress(&i, &VANILLA) - 0.6667).abs() < 1e-9);
        // a limit pushed under the minimum stands at the minimum
        i.surrender_limit = -0.7;
        assert!((limit(&i, &VANILLA) - 0.2).abs() < 1e-9);
        // the offset caps the limit from above; forced moves it after the floor
        let mut j = country(60, 100);
        j.surrender_limit = 0.3;
        j.max_surrender_limit_offset = 0.1;
        assert!((limit(&j, &VANILLA) - 0.9).abs() < 1e-9);
        j.forced_surrender_limit = -0.85;
        assert!((limit(&j, &VANILLA) - 0.05).abs() < 1e-9);
    }

    #[test]
    fn a_country_without_cores_uses_all_its_land_and_the_lower_limit() {
        let i = Inputs {
            alive: 1,
            held_all: 72,
            total_all: 100,
            ..Inputs::default()
        };
        assert!((limit(&i, &VANILLA) - 0.56).abs() < 1e-9);
        assert_eq!(progress(&i, &VANILLA), 0.5);
    }

    #[test]
    fn edge_cases_read_as_the_game_reads_them() {
        let mut gone = country(60, 100);
        gone.alive = 0;
        assert_eq!(progress(&gone, &VANILLA), 1.0);
        let none = Inputs {
            alive: 1,
            ..Inputs::default()
        };
        assert_eq!(progress(&none, &VANILLA), 0.0);
    }

    #[test]
    fn defines_come_from_the_texts_and_a_later_file_wins() {
        let vanilla = "NDefines = {\nNCountry = {\n\tBASE_SURRENDER_LIMIT = 0.8,\t\t-- Base level\n\tSURRENDER_LIMIT_MULT_FOR_COUNTRIES_WITH_NO_CORES = 0.7, -- x\n\tMIN_SURRENDER_LIMIT = 0.2,\n}}".to_string();
        let modded = "NDefines.NCountry.BASE_SURRENDER_LIMIT = 0.9".to_string();
        assert_eq!(defines_from(std::slice::from_ref(&vanilla)), Some(VANILLA));
        let both = defines_from(&[vanilla, modded]).unwrap();
        assert_eq!(both.base, 0.9);
        assert_eq!(defines_from(&["x = 1".to_string()]), None);
    }
}
