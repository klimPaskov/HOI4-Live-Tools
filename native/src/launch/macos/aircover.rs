//! Air range against strategic regions, from the map files: what share of a region a wing reaches
//! from its air base, and air base overstacking.
//!
//! The game shows a wing's mission efficiency per region and, under it, "Coverage in this region":
//! the part of the region within the plane's air range of its base. Here it is the share of the
//! region's land provinces whose unit position (map/unitstacks.txt) lies within the range of the
//! base province's position, at NDefines.NGame.MAP_SCALE_PIXEL_TO_KM km per map pixel (read from
//! common/defines; 7.114 in vanilla). The range is the variant's air_range as the variant carries it
//! (design stats; whether country bonuses such as an MIO range trait are already in it is a live
//! check, LIVE_VALIDATION_QUEUE air-coverage). Nothing names a country or a map: any mod's map works.
//!
//! The game's own rule (1.20.1, binary-read; coordinator 9, 05:58): the mission's region check
//! (CStratAirEnableMissionCommand valid 0x100a22f90) asks 0x10002a000 / 0x100027840 -> 0x100da2070(region, wing),
//! which takes the wing's base province (0x10004cde0) and its range (0x100050270: the wing's range at +0x4c0 over
//! MAP_SCALE_PIXEL_TO_KM, times 1 + range modifiers) and counts the region's provinces whose squared flat-map pixel
//! distance from the base province (province positions +0x120/+0x124 against +0xb0/+0xb4; 0x10129a7e0) is within
//! the range squared, stopping at the first (0x100da20c0, limit 1): a region is in range when ANY of its provinces is,
//! measured centre to centre on the flat map, not as the crow flies on the globe (Pomerania to Memel reads ~800 km
//! where the globe has ~450). Assumed, not read: the unitstacks position stands for the province position (a few
//! pixels), the efficiency share counts provinces as here, and which modifiers raise the range.
//!
//! An air base holds 200 aircraft per level; more stationed than that is overstacking, which the
//! game punishes with mission efficiency (the read reports the excess; the penalty's size is the
//! game's and is not computed here).

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{json, Value};

/// Vanilla NDefines.NGame.MAP_SCALE_PIXEL_TO_KM (used when the define is unreadable).
pub(super) const DEFAULT_KM_PER_PIXEL: f64 = 7.114;

/// The land provinces' positions of every strategic region and the map scale, per install.
pub(super) struct RegionGeometry {
    pub km_per_pixel: f64,
    pub land: HashMap<i32, Vec<(f64, f64)>>,
    pub province: Arc<HashMap<i32, (f64, f64)>>,
}

/// Region geometry from the game files (cached per content folder); None when the map is unreadable.
pub(super) fn geometry(dir: &Path) -> Option<Arc<RegionGeometry>> {
    static CACHE: OnceLock<Mutex<HashMap<std::path::PathBuf, Arc<RegionGeometry>>>> =
        OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(found) = cache.lock().unwrap().get(dir) {
        return Some(found.clone());
    }
    let positions = super::mapdata::positions(dir).ok()?;
    let regions = super::mapdata::province_regions(dir).ok()?;
    let water = super::mapdata::water_provinces(dir);
    let km = std::fs::read_to_string(dir.join("common/defines/00_defines.lua"))
        .ok()
        .and_then(|t| super::leader_act::define(&t, "MAP_SCALE_PIXEL_TO_KM"))
        .filter(|k| *k > 0.0)
        .unwrap_or(DEFAULT_KM_PER_PIXEL);
    let out = Arc::new(build(&positions, &regions, &water, km));
    cache.lock().unwrap().insert(dir.to_path_buf(), out.clone());
    Some(out)
}

pub(super) fn build(
    positions: &Arc<HashMap<i32, (f64, f64)>>,
    regions: &HashMap<i32, i32>,
    water: &std::collections::HashSet<i32>,
    km_per_pixel: f64,
) -> RegionGeometry {
    let mut land: HashMap<i32, Vec<(f64, f64)>> = HashMap::new();
    let mut ids: Vec<(&i32, &i32)> = regions.iter().collect();
    ids.sort();
    for (p, r) in ids {
        if water.contains(p) {
            continue;
        }
        if let Some(xy) = positions.get(p) {
            land.entry(*r).or_default().push(*xy);
        }
    }
    RegionGeometry {
        km_per_pixel,
        land,
        province: positions.clone(),
    }
}

impl RegionGeometry {
    fn km(&self, a: (f64, f64), b: (f64, f64)) -> f64 {
        ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt() * self.km_per_pixel
    }

    /// Share (0..1) of `region`'s land provinces within `range_km` of province `base`; None when the
    /// base or the region has no position.
    pub(super) fn coverage(&self, region: i32, base: i32, range_km: f64) -> Option<f64> {
        let from = *self.province.get(&base)?;
        let pts = self.land.get(&region).filter(|p| !p.is_empty())?;
        let hit = pts
            .iter()
            .filter(|p| self.km(from, **p) <= range_km)
            .count();
        Some((hit as f64 / pts.len() as f64 * 1000.0).round() / 1000.0)
    }

    /// The least range (km) that reaches `share` of `region` from province `base`.
    pub(super) fn range_for(&self, region: i32, base: i32, share: f64) -> Option<f64> {
        let from = *self.province.get(&base)?;
        let pts = self.land.get(&region).filter(|p| !p.is_empty())?;
        let mut d: Vec<f64> = pts.iter().map(|p| self.km(from, *p)).collect();
        d.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let k = ((share * d.len() as f64).ceil() as usize).clamp(1, d.len()) - 1;
        Some(d[k].round())
    }
}

/// The coverage row a wing carries: {region_id, share, range_km, range_for_full_km}; Null when
/// the wing has no region, no range or no position.
pub(super) fn wing_row(
    g: &RegionGeometry,
    region: i32,
    base_province: i32,
    range_km: Option<f64>,
) -> Value {
    let Some(range) = range_km.filter(|r| *r > 0.0) else {
        return Value::Null;
    };
    if region <= 0 {
        return Value::Null;
    }
    match g.coverage(region, base_province, range) {
        Some(share) => json!({"region_id":region,"share":share,"range_km":range,
            "range_for_full_km":g.range_for(region, base_province, 1.0)}),
        None => Value::Null,
    }
}

/// A wing within this factor of its design range of a region counts as reaching it (range bonuses are not read).
pub(super) const RANGE_SLACK: f64 = 1.1;

/// review 1210 S2-6, coordinator 9 (10 Dec): the bound on range bonuses the reach does not read. The game's own rule
/// (1.20.1, binary-read: the wing range 0x100050270): range = the wing's range (+0x4c0) x (1 + the country's modifier
/// 5, air_range_factor + the commander's modifier 5 when it has one, and then the country's modifier 0x72 too) / the map
/// scale. The modifier store (country +0x560, CPdxModifier::GetValue) has no reader here yet, so the factor itself is
/// not read. This bound is its stated ceiling: in the vanilla 1.20.1 files every air_range_factor source is one entry
/// of 0.03-0.25 (aces, country leaders, doctrines, ideas, focuses, dynamic modifiers), so a stack of the few a country
/// holds stays under +0.5. Beyond RANGE_SLACK but within this factor the mission is posted and the game's own region
/// check answers; beyond it the refusal stands. Replace by the read factor once the modifier store is read.
pub(super) const RANGE_BONUS_BOUND: f64 = 1.5;

/// One wing as the mission reach sees it: name, its base province, its air range (km).
pub(super) struct ReachWing<'a> {
    pub name: &'a str,
    pub base_state: Option<i32>,
    pub base_province: Option<i32>,
    pub range_km: Option<f64>,
    /// Aircraft in the wing (a base must have this many free slots to take it).
    pub planes: i32,
}

/// One own air base: state, province, level, free capacity.
pub(super) struct ReachBase {
    pub state: Option<i32>,
    pub province: i32,
    pub level: i32,
    pub free: i32,
}

/// live F40 (10 Dec, w20b1: missions over 188 refused by the game's region check, nothing said why) (pure): which
/// wings reach `region` from where they are based (coverage share > 0: some of the region within range, as the game
/// needs to accept the region), the nearest and the full-cover distance, and when some do not, the own air bases
/// from which they would (nearest full cover first). A wing without a range or a placed base is `unknown`.
pub(super) fn mission_reach(
    g: &RegionGeometry,
    region: i32,
    wings: &[ReachWing<'_>],
    bases: &[ReachBase],
) -> Value {
    let mut in_range = Vec::new();
    let mut out = Vec::new();
    let mut unknown = Vec::new();
    let mut maybe = Vec::new();
    let rows: Vec<Value> = wings
        .iter()
        .map(|w| {
            let share = w.base_province.zip(w.range_km).and_then(|(b, r)| g.coverage(region, b, r));
            let nearest = w.base_province.and_then(|b| g.range_for(region, b, 0.0));
            let full = w.base_province.and_then(|b| g.range_for(region, b, 1.0));
            // the range is the design's (a range bonus is not read): a wing within 10 % of the region counts as in
            // range, so the read never refuses what the game would accept
            match (nearest, w.range_km) {
                (Some(d), Some(r)) if d <= r * RANGE_SLACK => in_range.push(w.name),
                (Some(d), Some(r)) => {
                    if d <= r * RANGE_BONUS_BOUND {
                        maybe.push(w.name);
                    }
                    out.push(w)
                }
                _ => unknown.push(w.name),
            }
            json!({"wing": w.name, "base_state": w.base_state, "range_km": w.range_km, "coverage": share,
                   "nearest_km": nearest, "full_cover_km": full})
        })
        .collect();
    // live F44 (w21: rebase_to [] over 188, nothing said why): bases in range with room, bases in range without
    // room, and the nearest own bases whatever their range, so "none in range" / "in range but full" / "unread" differ
    let mut rebase: Vec<(f64, Value)> = Vec::new();
    let mut full_bases: Vec<(f64, Value)> = Vec::new();
    let mut nearest: Vec<(f64, Value)> = Vec::new();
    for b in bases.iter().filter(|b| b.level > 0) {
        let Some(d) = g.range_for(region, b.province, 0.0) else {
            continue;
        };
        let full_km = g.range_for(region, b.province, 1.0);
        let row = |covers: Vec<&str>| {
            json!({"state_id": b.state, "province": b.province, "level": b.level, "free": b.free,
                   "nearest_km": d, "full_cover_km": full_km, "covers": covers})
        };
        nearest.push((d, row(Vec::new())));
        let reach: Vec<&&ReachWing<'_>> = out
            .iter()
            .filter(|w| w.range_km.is_some_and(|r| d <= r * RANGE_SLACK))
            .collect();
        let room: Vec<&str> = reach
            .iter()
            .filter(|w| w.planes <= b.free)
            .map(|w| w.name)
            .collect();
        if !room.is_empty() {
            rebase.push((full_km.unwrap_or(d), row(room)));
        } else if !reach.is_empty() {
            full_bases.push((d, row(reach.iter().map(|w| w.name).collect())));
        }
    }
    for list in [&mut rebase, &mut full_bases, &mut nearest] {
        list.sort_by(|a, b| a.0.total_cmp(&b.0));
    }
    let none_why = if out.is_empty() || !rebase.is_empty() {
        Value::Null
    } else if bases.is_empty() {
        json!("bases_unread")
    } else if !full_bases.is_empty() {
        json!("bases_in_range_full")
    } else {
        json!("no_base_in_range")
    };
    json!({
        "region_id": region,
        "wings": rows,
        "in_range": in_range,
        "out_of_range": out.iter().map(|w| w.name).collect::<Vec<_>>(),
        "range_unknown": unknown,
        "within_bonus_bound": maybe,
        "rebase_to": rebase.into_iter().map(|r| r.1).take(5).collect::<Vec<_>>(),
        "rebase_full": full_bases.into_iter().map(|r| r.1).take(5).collect::<Vec<_>>(),
        "rebase_none": none_why,
        "bases_read": bases.len(),
        "nearest_bases": nearest.into_iter().map(|r| r.1).take(5).collect::<Vec<_>>(),
    })
}

/// Aircraft above the base's capacity (0 when it fits).
pub(super) fn over_capacity(capacity: i32, stationed: i32) -> i32 {
    (stationed - capacity).max(0)
}

pub(super) const METHOD: &str = "coverage: share of the region's land provinces (map/unitstacks.txt positions) within the variant's air_range of the base province, at MAP_SCALE_PIXEL_TO_KM km per pixel; the game's own 'Coverage in this region' is the reference (live check: LIVE_VALIDATION_QUEUE air-coverage)";

#[cfg(test)]
mod tests {
    use super::*;

    fn geo() -> RegionGeometry {
        // region 1: provinces 1..10 at x = 10..100 on a line; province 50 (water) in region 1; base province 99 at 0
        let mut pos = HashMap::new();
        let mut regions = HashMap::new();
        for i in 1..=10 {
            pos.insert(i, (f64::from(i) * 10.0, 0.0));
            regions.insert(i, 1);
        }
        pos.insert(50, (0.0, 0.0));
        regions.insert(50, 1);
        pos.insert(99, (0.0, 0.0));
        regions.insert(99, 2);
        let water = [50].into_iter().collect();
        build(&Arc::new(pos), &regions, &water, 1.0)
    }

    #[test]
    fn coverage_counts_land_within_range() {
        let g = geo();
        assert_eq!(g.coverage(1, 99, 50.0), Some(0.5));
        assert_eq!(g.coverage(1, 99, 1000.0), Some(1.0));
        assert_eq!(g.coverage(1, 99, 5.0), Some(0.0));
        assert_eq!(g.coverage(3, 99, 50.0), None);
        assert_eq!(g.coverage(1, 12345, 50.0), None);
        assert_eq!(g.range_for(1, 99, 0.9), Some(90.0));
        assert_eq!(g.range_for(1, 99, 1.0), Some(100.0));
    }

    #[test]
    fn wing_row_and_overstack() {
        let g = geo();
        let row = wing_row(&g, 1, 99, Some(50.0));
        assert_eq!(row["share"], 0.5);
        assert_eq!(row["range_for_full_km"], 100.0);
        assert!(wing_row(&g, 0, 99, Some(50.0)).is_null());
        assert!(wing_row(&g, 1, 99, None).is_null());
        assert_eq!(over_capacity(200, 250), 50);
        assert_eq!(over_capacity(200, 150), 0);
    }
}

#[cfg(test)]
mod reach_tests {
    use super::*;

    #[test]
    fn a_mission_says_which_wings_reach_the_region_and_where_to_rebase_the_others() {
        // region 37: two provinces at x = 1000 and 1010 (km = pixels here)
        let positions: Arc<HashMap<i32, (f64, f64)>> = Arc::new(
            [
                (1, (1000.0, 0.0)),
                (2, (1010.0, 0.0)),
                (10, (0.0, 0.0)),
                (11, (900.0, 0.0)),
            ]
            .into_iter()
            .collect(),
        );
        let regions: HashMap<i32, i32> = [(1, 37), (2, 37), (10, 5), (11, 6)].into_iter().collect();
        let g = build(&positions, &regions, &Default::default(), 1.0);
        let wings = [
            ReachWing {
                name: "near",
                base_state: Some(6),
                base_province: Some(11),
                range_km: Some(300.0),
                planes: 50,
            },
            ReachWing {
                name: "far",
                base_state: Some(5),
                base_province: Some(10),
                range_km: Some(300.0),
                planes: 50,
            },
            ReachWing {
                name: "blind",
                base_state: None,
                base_province: None,
                range_km: None,
                planes: 50,
            },
        ];
        let bases = [
            ReachBase {
                state: Some(5),
                province: 10,
                level: 5,
                free: 100,
            },
            ReachBase {
                state: Some(6),
                province: 11,
                level: 3,
                free: 50,
            },
        ];
        let v = mission_reach(&g, 37, &wings, &bases);
        assert_eq!(v["in_range"], json!(["near"]));
        assert_eq!(v["out_of_range"], json!(["far"]));
        assert_eq!(v["range_unknown"], json!(["blind"]));
        // review 1210 S2-6: 1000 km against 300 is beyond any bonus bound: no "may reach"
        assert_eq!(v["within_bonus_bound"], json!([]));
        assert_eq!(v["wings"][1]["nearest_km"], json!(1000.0));
        assert_eq!(v["rebase_to"][0]["state_id"], json!(6));
        assert_eq!(v["rebase_to"][0]["covers"], json!(["far"]));
        assert_eq!(v["rebase_to"].as_array().unwrap().len(), 1);
        assert_eq!(v["rebase_none"], Value::Null);
        assert_eq!(v["bases_read"], json!(2));
        assert_eq!(v["nearest_bases"][0]["state_id"], json!(6));
        // live F44 (w21): the three empty cases are told apart
        let full = [
            ReachBase {
                state: Some(5),
                province: 10,
                level: 5,
                free: 100,
            },
            ReachBase {
                state: Some(6),
                province: 11,
                level: 3,
                free: 10,
            },
        ];
        let v = mission_reach(&g, 37, &wings[1..2], &full);
        assert_eq!(v["rebase_to"], json!([]));
        assert_eq!(v["rebase_none"], "bases_in_range_full");
        assert_eq!(v["rebase_full"][0]["state_id"], json!(6));
        let v = mission_reach(&g, 37, &wings[1..2], &full[..1]);
        assert_eq!(v["rebase_none"], "no_base_in_range");
        assert_eq!(v["nearest_bases"][0]["nearest_km"], json!(1000.0));
        let v = mission_reach(&g, 37, &wings[1..2], &[]);
        assert_eq!(v["rebase_none"], "bases_unread");
    }
}
