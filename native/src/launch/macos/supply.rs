//! `hoi4_supply`: per own division and per state/province where the army
//! stands: the supply status the game shows (received over needed), the
//! division's supply need, the supply the province receives against the
//! demand of the units in it (with the flows from the supply nodes), the
//! state's local supply, hub and railway level of the province, plus hit
//! points, manpower and equipment against the template and the state's
//! infrastructure. Pure memory read: no lease, no input, no cursor, no pause.
//!
//! The supply machinery lives in `CSupplySystem` / `CRailwayManager`
//! (reached from the game state) and in three fields of every division;
//! offsets, evidence and the formula behind the state value are in
//! `supplymem`. Not mapped (typed null, never guessed): hub and railway
//! throughput, trucks and trains in stock, the stored supply buffer, attrition
//! and the supply a province would get after new construction. The division
//! supply fields are consistent (received = need x ratio on every division,
//! the only divisions below 100 percent stand in the one province whose
//! demand exceeds its supply) but could not be compared with an on-screen
//! reading, so they stay `validated:false`.
use super::supplymem::{self, Node, NodeKind, ProvinceRail, ProvinceSupply};
use super::units::{self, round};
use crate::{error::Result, platform::Process};
use serde_json::{json, Value};
use std::collections::{btree_map::Entry, BTreeMap, BTreeSet};

pub(super) fn tool() -> Value {
    json!({"name":"hoi4_supply","description":"Own divisions, the provinces and states they stand in and the supply system, read from game memory (no input, no lease, no pause). Division rows come with summary absent or false (summary:true drops them). Per division: id (as hoi4_armies), army, template, state_id/province_id, hit points and percent of the template maximum, manpower against need, equipment held against need per archetype, organisation (current organisation points), organisation_max_template (the template's maximum from the unit definitions, without doctrine or technology bonuses) and organisation_ratio (organisation / that maximum, 0..1, above 1 when bonuses raise the real maximum; hoi4_army_state gives the game's exact [current, maximum]), hp_percent (0..1 despite its name), plus supply: supply_percent (the 'Supply status' of the army tooltip, 100 = fully supplied), supply_need and supply_received per day, supply_band (full|ok|low|very_low) and the supply and demand of its province. `provinces` lists each province where own divisions stand: supply the province receives, demand placed by the units there, headroom (negative = overdrawn, the divisions there lose supply), flows from the supply nodes (node id, node province and kind when the node is own), supply hub present, railway level and naval base level. `states` gives the state's local supply and infrastructure. `supply_nodes` lists own hubs and ports with province, railway and naval base level. `below_70`/`below_50` list divisions under those supply percentages, `shortages` those with missing equipment or below `strength_below` (default 0.7) hit points, `overdrawn_provinces` the stacks that draw more than the province receives (spread them out, or build a hub or rail). Supply fields are validated:false (internally consistent, not yet compared with an on-screen reading); hub and rail throughput, trucks and trains, stored buffer and attrition are listed under `unavailable` as null. A read that catches the game rebuilding its supply map (every reached province at zero for a moment) carries no supply figures: `supply_available` false with `supply_error.code` supply_settling; read again.","inputSchema":{"type":"object","properties":{"summary":{"type":"boolean","description":"true: per-army rows, totals and the first 10 of each short list, NO division rows (a few KB). Absent or false: every division row, each with moving_to (the province it marches on, null when standing), plan_order (the battle-plan order holding it, 0 none, null unread) and in_combat"},"army":{"type":"string","maxLength":128,"description":"only this army's divisions"},"strength_below":{"type":"number","minimum":0,"maximum":1}},"additionalProperties":false}})
}

/// Fill rows `(archetype, have, need, ratio)` for one division. Archetypes the
/// division holds beyond its need are ignored; a missing archetype is held 0.
pub(super) fn fill(
    need: &BTreeMap<String, f64>,
    held: &BTreeMap<String, f64>,
) -> Vec<(String, f64, f64, f64)> {
    need.iter()
        .filter(|(_, n)| **n > 0.0)
        .map(|(k, n)| {
            let have = held.get(k).copied().unwrap_or(0.0);
            (k.clone(), have, *n, (have / n).clamp(0.0, 1.0))
        })
        .collect()
}
/// Archetypes whose fill is below 100 percent.
pub(super) fn short(rows: &[(String, f64, f64, f64)]) -> Vec<&str> {
    rows.iter()
        .filter(|(_, have, need, _)| have + 1e-6 < *need)
        .map(|(k, ..)| k.as_str())
        .collect()
}

/// Everything read from the supply system for the divisions' provinces.
#[derive(Default)]
struct SupplyRead {
    divisions: BTreeMap<String, supplymem::DivisionSupply>,
    provinces: BTreeMap<i32, ProvinceSupply>,
    rails: BTreeMap<i32, Option<ProvinceRail>>,
    states: BTreeMap<i32, f64>,
    nodes: Vec<Node>,
    /// Why the hub/port list is empty when its read failed (never a silent empty list).
    nodes_error: Option<(String, String)>,
    /// 1.20: nodes of the graph that are neither a hub nor a port (railway junctions).
    rail_nodes: usize,
}
type Soft<T> = std::result::Result<T, (String, String)>;
/// Errors that a fresh bracket may cure are passed on; everything else turns
/// the supply part into typed nulls with a reason.
fn soft<T>(result: Result<T>) -> Result<Soft<T>> {
    match result {
        Ok(v) => Ok(Ok(v)),
        Err(e)
            if matches!(
                e.code,
                "torn_read" | "short_read" | "invalid_gui" | "invalid_array"
            ) =>
        {
            Err(e)
        }
        Err(e) => Ok(Err((e.code.to_string(), e.message.to_string()))),
    }
}
fn collect(
    r: &crate::memory::Reader<'_>,
    image: u64,
    divisions: &[units::DivisionRead],
) -> Result<SupplyRead> {
    let gs = supplymem::game_state(r, image)?;
    let sys = supplymem::systems(r, image, gs)?;
    let mut out = SupplyRead::default();
    for d in divisions {
        out.divisions
            .insert(d.id.clone(), supplymem::division_supply(r, d.address)?);
        if let Some(p) = d.province {
            if let Entry::Vacant(v) = out.provinces.entry(p) {
                v.insert(supplymem::province_supply(r, &sys, p)?);
                out.rails
                    .insert(p, supplymem::province_rail(r, image, &sys, p)?);
            }
        }
        if let Some(s) = d.state {
            if let Entry::Vacant(v) = out.states.entry(s) {
                v.insert(supplymem::state_supply(r, &sys, s)?);
            }
        }
    }
    // A read that catches the game rebuilding its supply map is no supply read: the division
    // percentages of that moment sent armies to rest (live: 7% in every theatre at
    // once, 100% two days later). The supply part is null with this reason; the next read has it.
    if supplymem::settling(&out.provinces) {
        return Err(crate::error::Error::new(
            "supply_settling",
            "The game is rebuilding its supply map (every reached province reads zero): no supply figures in this read, read again",
        ));
    }
    let country = units::own_country(r, image)?;
    let index = supplymem::own_country_index(r, image)?;
    // The hub/port list is optional: its pool shape did not match on a 1936 Italy game
    // (colonial hubs); division supply does not depend on it.
    // round 31: a failed node read says why (live w28r2 on 1.20.1 showed [] with no reason for a week).
    match supplymem::country_nodes(r, image, &sys, country, index) {
        Ok(nodes) => out.nodes = nodes,
        Err(e) => out.nodes_error = Some((e.code.to_string(), e.message)),
    }
    for n in &out.nodes {
        if let Entry::Vacant(v) = out.rails.entry(n.province) {
            v.insert(supplymem::province_rail(r, image, &sys, n.province)?);
        }
    }
    if supplymem::node_layout_120() {
        out.rail_nodes = supplymem::keep_hubs_with_buildings(&mut out.nodes, &out.rails);
    }
    if let Some(p) = supplymem::nodes_disagree(&out.nodes, &out.rails) {
        out.nodes.clear();
        out.nodes_error = Some((
            "layout_mismatch".into(),
            format!("supply node at province {p} has no matching supply hub or naval base: the node layout is not the mapped one, the list is withheld"),
        ));
    }
    Ok(out)
}

fn rail_json(rail: &Option<ProvinceRail>) -> serde_json::Map<String, Value> {
    let (hub, level, naval) = rail.as_ref().map_or((false, 0, 0), |x| {
        (x.supply_hub, x.rail_level, x.naval_base_level)
    });
    let mut m = serde_json::Map::new();
    m.insert("supply_hub".into(), json!(hub));
    m.insert("railway_level".into(), json!(level));
    m.insert("naval_base_level".into(), json!(naval));
    m
}
fn kind_name(k: NodeKind) -> &'static str {
    match k {
        NodeKind::Hub => "hub",
        NodeKind::Port => "port",
    }
}
fn lowest(values: impl Iterator<Item = f64>) -> Option<f64> {
    values.fold(None, |m: Option<f64>, v| Some(m.map_or(v, |m| m.min(v))))
}

/// The supply defines the executor sizes trucks and hubs by, read as the running game loads
/// them: `common/defines/*.lua` in name order (00_defines.lua first, a mod's later
/// `NDefines.NSupply.X = v` wins; the folder is the mod-layered content folder). A define the
/// files do not carry is left out, never guessed.
pub(super) const SUPPLY_DEFINES: [&str; 4] = [
    // NMilitary: the supply status under which a unit is low on supply (its penalties grow):
    // the line a supply recovery closes at
    "LOW_SUPPLY",
    "SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST",
    "SUPPLY_HUB_FULL_MOTORIZATION_BONUS",
    "SUPPLY_HUB_MOTORIZATION_MARGINAL_EFFECT_DECAY",
];

/// `SUPPLY_DEFINES` from a content folder (see there).
pub(super) fn defines_in(dir: &std::path::Path) -> Value {
    let mut out = serde_json::Map::new();
    for name in SUPPLY_DEFINES {
        if let Some(v) = define_in(dir, name) {
            out.insert(name.to_string(), json!(v));
        }
    }
    Value::Object(out)
}

/// One define as the running game loads it from a content folder (see `SUPPLY_DEFINES`): the
/// last assignment over `common/defines/*.lua` in name order; None when no file carries it.
pub(super) fn define_in(dir: &std::path::Path, name: &str) -> Option<f64> {
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(dir.join("common/defines"))
        .map(|r| {
            r.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|e| e == "lua"))
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files
        .iter()
        .filter_map(|f| define_value(&std::fs::read_to_string(f).ok()?, name))
        .next_back()
}

/// The last assignment of `name` in a defines file (`NAME = 60.0,` inside its block, or
/// `NDefines.NSupply.NAME = 50`), comments cut.
fn define_value(text: &str, name: &str) -> Option<f64> {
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

pub(super) fn report(process: &dyn Process, strength_below: f64) -> Result<Value> {
    units::snapshot(process, |r, image| {
        let templates = units::templates(r, image)?;
        let totals: BTreeMap<u64, (String, units::Totals)> = templates
            .iter()
            .map(|t| {
                (
                    t.address,
                    (t.name.clone(), units::totals(&t.subunits, &t.support_units)),
                )
            })
            .collect();
        let divisions = units::divisions(r, image)?;
        let states: BTreeSet<i32> = divisions.iter().filter_map(|d| d.state).collect();
        let buildings = units::state_buildings(r, image, &states)?;
        let (sup, supply_error) = match soft(collect(r, image, &divisions))? {
            Ok(s) => (Some(s), None),
            Err(e) => (None, Some(e)),
        };
        // Where each division marches (its movement target), for the rows' `heading_province`.
        let mut headings = super::armies::division_headings(r, image).unwrap_or_default();
        // F67: a battle-plan march shows in the movement path, not the order target
        headings.extend(super::armies::division_path_ends(r, image).unwrap_or_default());
        let mut out = assemble(&Facts {
            divisions: &divisions,
            totals: &totals,
            buildings: &buildings,
            sup: sup.as_ref(),
            supply_error,
            headings: &headings,
            strength_below,
        });
        // the statistics each fielded template has with the equipment one of its divisions holds: what the executor
        // classes division roles by on every hour (no sim call, no name)
        let mut stats = serde_json::Map::new();
        for t in &templates {
            // the variants of the template's design as its divisions hold them: the union over several of its
            // divisions, so one short of tanks (new, worn) does not hide the tank battalions' statistics
            let mut variants: Option<BTreeMap<String, units::Variant>> = None;
            for d in divisions
                .iter()
                .filter(|d| d.template == t.address && d.held.is_some())
                .take(8)
            {
                if let Ok(v) = units::sample_variants(r, image, d.address) {
                    let all = variants.get_or_insert_with(BTreeMap::new);
                    for (k, x) in v {
                        all.entry(k).or_insert(x);
                    }
                }
            }
            if divisions.iter().any(|d| d.template == t.address) {
                stats.insert(
                    t.name.clone(),
                    template_role_stats(&t.subunits, &t.support_units, variants.as_ref()),
                );
            }
        }
        out["template_stats"] = Value::Object(stats);
        Ok(out)
    })
}

/// A template's role statistics from its definitions and the equipment variants one of its divisions holds
/// (`validated:false`, not modifier-exact): `width` and `battalions` from the definitions; `speed` the slowest
/// combat battalion's main equipment speed, 0 when any combat battalion marches on foot (its equipment carries
/// no speed: the speed is the sub-unit's own, not read); `hardness` the combat battalions' mean main-equipment
/// hardness (both over the battalions whose variant was read; null when none was); `breakthrough`, `soft_attack`, `hard_attack`, `defense`, `armor` (the highest armour) summed over
/// battalions and companies (equipment plus the sub-unit's own values). `variants_read` false: equipment unread,
/// only the definition sums.
pub(super) fn template_role_stats(
    subunits: &[units::SubUnit],
    support: &[units::SubUnit],
    variants: Option<&BTreeMap<String, units::Variant>>,
) -> Value {
    let main =
        |u: &units::SubUnit| -> Option<&units::Variant> { variants?.get(&u.need.first()?.0) };
    let stat =
        |u: &units::SubUnit, k: &str| main(u).and_then(|v| v.stats.get(k).copied()).unwrap_or(0.0);
    let all: Vec<&units::SubUnit> = subunits.iter().chain(support.iter()).collect();
    let sum = |k: &str| {
        all.iter()
            .map(|u| stat(u, k) + u.unit_stats.get(k).copied().unwrap_or(0.0))
            .sum::<f64>()
    };
    // only the battalions whose main equipment variant was read count: a battalion none of the divisions holds
    // equipment for is unread, never foot (a tank battalion short of tanks stays a tank battalion)
    let read: Vec<&units::SubUnit> = subunits.iter().filter(|u| main(u).is_some()).collect();
    let speeds: Vec<f64> = read.iter().map(|u| stat(u, "maximum_speed")).collect();
    let speed = if speeds.is_empty() {
        None
    } else if speeds.iter().all(|s| *s > 0.0) {
        Some(speeds.iter().copied().fold(f64::INFINITY, f64::min))
    } else {
        Some(0.0)
    };
    let hardness = (!read.is_empty())
        .then(|| read.iter().map(|u| stat(u, "hardness")).sum::<f64>() / read.len() as f64);
    let armor = all
        .iter()
        .map(|u| stat(u, "armor_value") + u.unit_stats.get("armor_value").copied().unwrap_or(0.0))
        .fold(0.0, f64::max);
    json!({
        "width": round(subunits.iter().chain(support.iter()).map(|u| u.width).sum::<f64>(), 2),
        "battalions": subunits.len(),
        "speed": speed.map(|v| round(v, 2)), "hardness": hardness.map(|v| round(v, 3)), "armor": round(armor, 2),
        "breakthrough": round(sum("breakthrough"), 2), "soft_attack": round(sum("soft_attack"), 2),
        "hard_attack": round(sum("hard_attack"), 2), "defense": round(sum("defense"), 2),
        "variants_read": !read.is_empty(), "battalions_read": read.len(), "validated": false,
    })
}

/// D14 READ-SHAPE: `hoi4_supply` through `assemble` from fixed reads: two divisions of Armee Nord in one overdrawn
/// province with a hub and rail, the second without a readable equipment pool. `supply`: false = the supply read
/// failed (supply_available false, supply_error, every supply field null).
pub(super) fn shape_sample(supply: bool) -> Value {
    let need: BTreeMap<String, f64> = [
        ("infantry_equipment".to_string(), 1000.0),
        ("artillery_equipment".to_string(), 36.0),
    ]
    .into_iter()
    .collect();
    let t = units::Totals {
        width: 18.0,
        hp: 214.0,
        org: 41.5,
        manpower: 10500.0,
        supply_use: 1.6,
        weight: 0.5,
        training_days: 90.0,
        battalions: 6,
        support_companies: 1,
        need,
    };
    let totals: BTreeMap<u64, (String, units::Totals)> =
        [(0x10, ("Infanterie-Division".to_string(), t))]
            .into_iter()
            .collect();
    let div = |id: &str, held: Option<BTreeMap<String, f64>>, hp: f64| units::DivisionRead {
        id: id.into(),
        address: 0,
        template: 0x10,
        army: Some("Armee Nord".into()),
        province: Some(6402),
        state: Some(5),
        hp,
        org: 30.0,
        manpower: 9800.0,
        held,
        variants: vec![("Gewehr 98".into(), 900.0)],
    };
    let held: BTreeMap<String, f64> = [
        ("infantry_equipment".to_string(), 900.0),
        ("artillery_equipment".to_string(), 36.0),
    ]
    .into_iter()
    .collect();
    let divisions = vec![div("33:17", Some(held), 140.0), div("33:18", None, 210.0)];
    let buildings: BTreeMap<i32, BTreeMap<String, u32>> =
        [(5, [("infrastructure".to_string(), 3)].into_iter().collect())]
            .into_iter()
            .collect();
    let mut read = SupplyRead::default();
    for (id, ratio) in [("33:17", 0.45), ("33:18", 0.65)] {
        read.divisions.insert(
            id.into(),
            supplymem::DivisionSupply {
                need: 1.6,
                ratio,
                received: 1.6 * ratio,
                covered: 0.0,
            },
        );
    }
    read.provinces.insert(
        6402,
        ProvinceSupply {
            demand: 3.2,
            supply: 1.8,
            flows: vec![supplymem::Flow { node: 3, flow: 1.8 }],
        },
    );
    read.rails.insert(
        6402,
        Some(ProvinceRail {
            rail_level: 2,
            supply_hub: true,
            naval_base_level: 0,
        }),
    );
    read.states.insert(5, 2.1);
    read.nodes.push(Node {
        id: 3,
        province: 6402,
        kind: NodeKind::Hub,
    });
    let headings: BTreeMap<String, i32> = [("33:17".to_string(), 6332)].into_iter().collect();
    assemble(&Facts {
        divisions: &divisions,
        totals: &totals,
        buildings: &buildings,
        sup: supply.then_some(&read),
        supply_error: (!supply).then(|| {
            (
                "supply_settling".to_string(),
                "every reached province read zero".to_string(),
            )
        }),
        headings: &headings,
        strength_below: 0.7,
    })
}

/// D14: what `report` read, for the pure assembly of its answer.
pub(super) struct Facts<'a> {
    pub divisions: &'a [units::DivisionRead],
    pub totals: &'a BTreeMap<u64, (String, units::Totals)>,
    pub buildings: &'a BTreeMap<i32, BTreeMap<String, u32>>,
    sup: Option<&'a SupplyRead>,
    pub supply_error: Option<(String, String)>,
    pub headings: &'a BTreeMap<String, i32>,
    pub strength_below: f64,
}

/// D14 (pure): the `hoi4_supply` answer from its reads.
pub(super) fn assemble(f: &Facts<'_>) -> Value {
    let (divisions, totals, buildings, sup, headings, strength_below) = (
        f.divisions,
        f.totals,
        f.buildings,
        f.sup,
        f.headings,
        f.strength_below,
    );
    let supply_error = f.supply_error.clone();
    let mut rows = Vec::new();
    let mut shortages = Vec::new();
    let mut below_70 = Vec::new();
    let mut below_50 = Vec::new();
    let mut bands: BTreeMap<&str, usize> = BTreeMap::new();
    let mut weighted: Vec<(f64, f64)> = Vec::new();
    let mut per_state: BTreeMap<i32, (usize, usize)> = BTreeMap::new();
    let mut per_province: BTreeMap<i32, Vec<String>> = BTreeMap::new();
    for d in divisions {
        let t = totals.get(&d.template);
        let (hp_max, manpower_max) =
            t.map_or((None, None), |(_, t)| (Some(t.hp), Some(t.manpower)));
        let hp_pct = hp_max.filter(|m| *m > 0.0).map(|m| round(d.hp / m, 3));
        let equipment = match (&d.held, t) {
            (Some(held), Some((_, t))) => Some(fill(&t.need, held)),
            _ => None,
        };
        let short_types: Vec<&str> = equipment.as_ref().map(|e| short(e)).unwrap_or_default();
        let fill_min = equipment
            .as_ref()
            .and_then(|e| lowest(e.iter().map(|x| x.3)));
        let weak = hp_pct.is_some_and(|p| p < strength_below);
        let ds = sup.as_ref().and_then(|s| s.divisions.get(&d.id));
        let ps = sup
            .as_ref()
            .and_then(|s| d.province.and_then(|p| s.provinces.get(&p)));
        let low = ds.is_some_and(|s| s.ratio < 0.7);
        if let Some(s) = d.state {
            let e = per_state.entry(s).or_default();
            e.0 += 1;
            if !short_types.is_empty() || weak || low {
                e.1 += 1;
            }
        }
        if let Some(p) = d.province {
            per_province.entry(p).or_default().push(d.id.clone());
        }
        if !short_types.is_empty() || weak {
            shortages.push(json!({"id":d.id,"army":d.army,"state_id":d.state,
                "short_equipment":short_types,"hp_percent":hp_pct}));
        }
        if let Some(s) = ds {
            weighted.push((s.need, s.ratio));
            *bands.entry(supplymem::band(s.ratio)).or_default() += 1;
            let line = json!({"id":d.id,"army":d.army,"state_id":d.state,"province_id":d.province,
                "supply_percent":round(s.ratio * 100.0, 1)});
            if s.ratio < 0.5 {
                below_50.push(line.clone());
            }
            if s.ratio < 0.7 {
                below_70.push(line);
            }
        }
        rows.push(json!({
            "id":d.id,"army":d.army,"template":t.map(|(n, _)| n.as_str()),
            "state_id":d.state,"province_id":d.province,
            "heading_province":headings.get(&d.id).copied()
                .filter(|h| *h > 0 && Some(*h) != d.province),
            "hp":round(d.hp,2),"hp_max":hp_max,"hp_percent":hp_pct,
            "organisation":round(d.org,2),
            // live round 21: the executor picks strike divisions by organisation; the template's maximum is from the
            // definitions (doctrine and technology bonuses raise the game's own maximum: hoi4_army_state has it exact)
            "organisation_max_template":t.map(|(_, t)| round(t.org, 2)),
            "organisation_ratio":t.map(|(_, t)| t.org).filter(|m| *m > 0.0).map(|m| round(d.org / m, 3)),
            "manpower":d.manpower,"manpower_max":manpower_max,
            "equipment":equipment.as_ref().map(|e| e.iter().map(|(k,have,need,ratio)|
                json!({"archetype":k,"have":have,"need":need,"fill":round(*ratio,3)})).collect::<Vec<_>>()),
            "variants_held":d.variants.iter().map(|(n,c)| json!({"variant":n,"count":c})).collect::<Vec<_>>(),
            "equipment_fill_min":fill_min.map(|v| round(v,3)),
            "short_equipment":short_types,
            "equipment_readable":equipment.is_some(),
            "supply_percent":ds.map(|s| round(s.ratio * 100.0, 1)),
            "supply_ratio":ds.map(|s| round(s.ratio, 5)),
            "supply_need":ds.map(|s| round(s.need, 4)),
            "supply_received":ds.map(|s| round(s.received, 4)),
            "supply_band":ds.map(|s| supplymem::band(s.ratio)),
            "province_supply":ps.map(|p| round(p.supply, 3)),
            "province_demand":ps.map(|p| round(p.demand, 3)),
            "province_headroom":ps.map(|p| round(p.supply - p.demand, 3)),
            "infrastructure":d.state.and_then(|s| buildings.get(&s)).and_then(|b| b.get("infrastructure")),
        }));
    }
    // Per army: averages over its divisions (hit points as percent of the
    // template, organisation, lowest equipment fill, need-weighted supply)
    // and where it stands.
    let mut by_army: BTreeMap<String, Vec<&Value>> = BTreeMap::new();
    for row in &rows {
        if let Some(a) = row["army"].as_str() {
            by_army.entry(a.to_string()).or_default().push(row);
        }
    }
    let mean = |rows: &[&Value], key: &str| -> Value {
        let v: Vec<f64> = rows.iter().filter_map(|r| r[key].as_f64()).collect();
        if v.is_empty() {
            Value::Null
        } else {
            json!(round(v.iter().sum::<f64>() / v.len() as f64, 3))
        }
    };
    let army_rows: Vec<Value> = by_army
        .iter()
        .map(|(name, rs)| {
            let mut states: BTreeMap<i64, usize> = BTreeMap::new();
            for r in rs {
                if let Some(s) = r["state_id"].as_i64() {
                    *states.entry(s).or_default() += 1;
                }
            }
            let sw: Vec<(f64, f64)> = rs
                .iter()
                .filter_map(|r| Some((r["supply_need"].as_f64()?, r["supply_ratio"].as_f64()?)))
                .collect();
            let pct: Vec<f64> = rs.iter().filter_map(|r| r["supply_percent"].as_f64()).collect();
            let need: Vec<f64> = rs.iter().filter_map(|r| r["supply_need"].as_f64()).collect();
            json!({"army":name,"divisions":rs.len(),
                "below_50":pct.iter().filter(|p| **p < 50.0).count(),
                "below_70":pct.iter().filter(|p| **p < 70.0).count(),
                "supply_need_total":(!need.is_empty()).then(|| round(need.iter().sum::<f64>(), 3)),
                "supply_need_per_division":(!need.is_empty()).then(|| round(need.iter().sum::<f64>() / need.len() as f64, 3)),
                "hp_percent_mean":mean(rs,"hp_percent"),
                "organisation_mean":mean(rs,"organisation"),
                "equipment_fill_min":lowest(rs.iter().filter_map(|r| r["equipment_fill_min"].as_f64())),
                "states":states.iter().map(|(s,n)|(s.to_string(),json!(n))).collect::<serde_json::Map<_,_>>(),
                "supply_percent_mean":supplymem::weighted_mean(&sw).map(|m| round(m * 100.0, 1)),
                "supply_percent_lowest":lowest(rs.iter().filter_map(|r| r["supply_percent"].as_f64()))})
        })
        .collect();
    let state_rows: Vec<Value> = per_state
        .iter()
        .map(|(s, (n, bad))| {
            let provinces: BTreeSet<i32> = divisions
                .iter()
                .filter(|d| d.state == Some(*s))
                .filter_map(|d| d.province)
                .collect();
            let rail_max = sup.as_ref().and_then(|x| {
                provinces
                    .iter()
                    .filter_map(|p| x.rails.get(p))
                    .map(|r| r.as_ref().map_or(0, |r| r.rail_level))
                    .max()
            });
            json!({"state_id":s,"divisions":n,"divisions_with_problems":bad,
                "buildings":buildings.get(s),
                "infrastructure":buildings.get(s).and_then(|b| b.get("infrastructure")),
                "local_supply":sup.as_ref().and_then(|x| x.states.get(s)).map(|v| round(*v, 3)),
                "province_ids":provinces,
                "railway_level_max":rail_max})
        })
        .collect();
    let province_rows: Vec<Value> = sup.as_ref().map_or_else(Vec::new, |s| {
        per_province
            .iter()
            .filter_map(|(p, ids)| {
                let ps = s.provinces.get(p)?;
                let state = divisions
                    .iter()
                    .find(|d| d.province == Some(*p))
                    .and_then(|d| d.state);
                let flows: Vec<Value> = ps
                    .flows
                    .iter()
                    .map(|f| {
                        let node = s.nodes.iter().find(|n| n.id == u32::from(f.node));
                        json!({"node":f.node,"flow":round(f.flow, 3),
                            "node_province":node.map(|n| n.province),
                            "node_kind":node.map(|n| kind_name(n.kind))})
                    })
                    .collect();
                let mut row = json!({"province_id":p,"state_id":state,"divisions":ids.len(),
                    "division_ids":ids,
                    "supply":round(ps.supply, 3),"demand":round(ps.demand, 3),
                    "headroom":round(ps.supply - ps.demand, 3),"flows":flows});
                if let Some(o) = row.as_object_mut() {
                    o.extend(rail_json(s.rails.get(p).unwrap_or(&None)));
                }
                Some(row)
            })
            .collect()
    });
    let overdrawn: Vec<Value> = sup.as_ref().map_or_else(Vec::new, |s| {
        supplymem::overdrawn(&s.provinces)
            .into_iter()
            .map(|(p, shortfall)| {
                json!({"province_id":p,"shortfall":round(shortfall, 3),
                    "division_ids":per_province.get(&p).cloned().unwrap_or_default(),
                    "supply":round(s.provinces[&p].supply, 3),
                    "demand":round(s.provinces[&p].demand, 3)})
            })
            .collect()
    });
    let node_rows: Vec<Value> = sup.as_ref().map_or_else(Vec::new, |s| {
        s.nodes
            .iter()
            .map(|n| {
                let mut row =
                    json!({"node":n.id,"kind":kind_name(n.kind),"province_id":n.province});
                if let Some(o) = row.as_object_mut() {
                    o.extend(rail_json(s.rails.get(&n.province).unwrap_or(&None)));
                }
                row
            })
            .collect()
    });
    let summary = json!({
        "divisions":rows.len(),
        "supply_percent_mean":supplymem::weighted_mean(&weighted).map(|m| round(m * 100.0, 1)),
        "supply_percent_lowest":lowest(weighted.iter().map(|w| w.1)).map(|v| round(v * 100.0, 1)),
        "bands":bands,
        "overdrawn_provinces":overdrawn.len(),
    });
    json!({
        "divisions":rows,
        "armies":army_rows,
        "states":state_rows,
        "provinces":province_rows,
        "supply_nodes":node_rows,
        "railway_nodes":sup.as_ref().map(|s| s.rail_nodes),
        "supply_nodes_error":sup.as_ref().and_then(|s| s.nodes_error.as_ref()).map(|(code, message)| json!({"code":code,"message":message})),
        "overdrawn_provinces":overdrawn,
        "summary":summary,
        "shortages":shortages,
        "below_70":below_70,"below_50":below_50,
        "supply_available":sup.is_some(),
        "supply_error":supply_error.map(|(code, message)| json!({"code":code,"message":message})),
        "unavailable":{
            "fields":["hub_capacity","railway_throughput","trucks_and_trains_in_stock","stored_supply_buffer","attrition","supply_after_planned_construction"],
            "reason":"the throughput, stock and attrition structures of the supply system were not mapped; null, not guessed. Local state supply, province supply, demand and flows, hub and railway levels and the division supply status are read."
        },
        "strength_below":strength_below,
        "validated":false,
        "validated_fields":[
            "id","state_id","hp","manpower",
            "equipment have/need (matched the templates on every division)",
            "infrastructure (matched history/states for 4 of 5 buildings of state 64; infrastructure was one level higher, built in the run)",
            "local_supply (state): equals 0.3 x infrastructure + max(0.1, 0.18e-6 x manpower) + 0.2 x local_supplies + sum(0.2 + 0.05 x vp) for 700 of 1081 states within 0.001; the rest differ by multiples of 0.3 (infrastructure built since 1936)",
            "supply_nodes (31 pool records equal the used count; every hub province has a supply_node building, every port a naval_base)",
            "railway_level (province rail_way building: 2786 of 3213 equal the highest link level in map/railways.txt)"
        ],
        "unvalidated_fields":[
            "supply_percent/supply_ratio/supply_need/supply_received (consistent, no on-screen comparison)",
            "province_supply/province_demand/flows (the only division group below 100 percent stands in the one overdrawn province)"
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(key: &str, width: f64, equipment: &str) -> units::SubUnit {
        units::SubUnit {
            key: key.into(),
            width,
            need: vec![(equipment.into(), 10.0)],
            ..Default::default()
        }
    }
    fn variant(stats: &[(&'static str, f64)]) -> units::Variant {
        units::Variant {
            name: String::new(),
            stats: stats.iter().copied().collect(),
        }
    }

    #[test]
    fn template_role_stats_come_from_the_held_equipment_whatever_the_names() {
        // a mod's names: a tracked battalion and a lorried one, against a foot battalion
        let v: BTreeMap<String, units::Variant> = [
            (
                "zz_tracks".to_string(),
                variant(&[
                    ("maximum_speed", 10.0),
                    ("hardness", 0.9),
                    ("breakthrough", 30.0),
                    ("armor_value", 20.0),
                ]),
            ),
            (
                "zz_lorry".to_string(),
                variant(&[
                    ("maximum_speed", 12.0),
                    ("hardness", 0.1),
                    ("breakthrough", 3.0),
                ]),
            ),
            (
                "zz_rifles".to_string(),
                variant(&[("breakthrough", 3.0), ("defense", 20.0)]),
            ),
        ]
        .into_iter()
        .collect();
        let fast = template_role_stats(
            &[unit("a", 2.0, "zz_tracks"), unit("b", 2.0, "zz_lorry")],
            &[],
            Some(&v),
        );
        assert_eq!(fast["speed"], json!(10.0));
        assert_eq!(fast["hardness"], json!(0.5));
        assert_eq!(fast["armor"], json!(20.0));
        assert_eq!(fast["width"], json!(4.0));
        // one foot battalion: the division marches on foot
        let foot = template_role_stats(
            &[unit("a", 2.0, "zz_tracks"), unit("c", 2.0, "zz_rifles")],
            &[],
            Some(&v),
        );
        assert_eq!(foot["speed"], json!(0.0));
        let unread = template_role_stats(&[unit("c", 2.0, "zz_rifles")], &[], None);
        assert_eq!(unread["variants_read"], json!(false));
        assert_eq!(unread["speed"], Value::Null, "unread is not foot");
        // a tank template whose divisions hold no tanks yet, only the lorries: still on engines, not infantry
        let short = template_role_stats(
            &[
                unit("a", 2.0, "zz_tanks_none_held"),
                unit("b", 2.0, "zz_lorry"),
            ],
            &[],
            Some(&v),
        );
        assert_eq!(short["speed"], json!(12.0));
        assert_eq!(short["battalions_read"], json!(1));
        assert_eq!(unread["width"], json!(2.0));
    }

    #[test]
    fn the_supply_defines_are_read_as_the_game_loads_them_a_later_file_wins() {
        let dir = std::env::temp_dir().join(format!("supply_defines_{}", std::process::id()));
        let defines = dir.join("common/defines");
        std::fs::create_dir_all(&defines).unwrap();
        std::fs::write(
            defines.join("00_defines.lua"),
            "NDefines = { NSupply = {\n\t-- How many trucks\n\tSUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST = 60.0,\n\tSUPPLY_HUB_FULL_MOTORIZATION_BONUS = 2.2, -- range\n} }",
        )
        .unwrap();
        let read = defines_in(&dir);
        assert_eq!(read["SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST"], json!(60.0));
        assert_eq!(read["SUPPLY_HUB_FULL_MOTORIZATION_BONUS"], json!(2.2));
        assert!(read
            .get("SUPPLY_HUB_MOTORIZATION_MARGINAL_EFFECT_DECAY")
            .is_none());
        // a mod's file, loaded after the game's, sets its own cost
        std::fs::write(
            defines.join("zz_mod.lua"),
            "NDefines.NSupply.SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST = 45 -- cheaper\n",
        )
        .unwrap();
        let read = defines_in(&dir);
        assert_eq!(read["SUPPLY_HUB_FULL_MOTORIZATION_TRUCK_COST"], json!(45.0));
        std::fs::remove_dir_all(&dir).ok();
    }

    fn map(v: &[(&str, f64)]) -> BTreeMap<String, f64> {
        v.iter().map(|(k, a)| (k.to_string(), *a)).collect()
    }
    #[test]
    fn each_army_counts_its_divisions_under_half_and_under_seventy_percent_supply_and_their_need() {
        let v = shape_sample(true);
        let a = &v["armies"][0];
        let pct: Vec<f64> = v["divisions"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|d| d["supply_percent"].as_f64())
            .collect();
        assert_eq!(
            a["below_50"],
            json!(pct.iter().filter(|p| **p < 50.0).count())
        );
        assert_eq!(
            a["below_70"],
            json!(pct.iter().filter(|p| **p < 70.0).count())
        );
        assert!(
            a["supply_need_per_division"]
                .as_f64()
                .is_some_and(|n| n > 0.0),
            "{a}"
        );
        assert!(a["supply_need_total"].as_f64() >= a["supply_need_per_division"].as_f64());
        assert!(a.get("supply_percent_mean").is_some() && a.get("supply_percent_lowest").is_some());
    }

    #[test]
    fn full_equipment_has_no_shortage() {
        let need = map(&[("infantry_equipment", 910.0), ("support_equipment", 30.0)]);
        let rows = fill(&need, &need.clone());
        assert!(short(&rows).is_empty());
        assert!(rows.iter().all(|r| r.3 == 1.0));
    }
    #[test]
    fn missing_and_partial_archetypes_are_short() {
        let need = map(&[("infantry_equipment", 100.0), ("artillery_equipment", 12.0)]);
        let held = map(&[("infantry_equipment", 60.0)]);
        let rows = fill(&need, &held);
        assert_eq!(short(&rows), ["artillery_equipment", "infantry_equipment"]);
        let inf = rows.iter().find(|r| r.0 == "infantry_equipment").unwrap();
        assert_eq!(inf.3, 0.6);
        let art = rows.iter().find(|r| r.0 == "artillery_equipment").unwrap();
        assert_eq!(art.3, 0.0);
    }
    #[test]
    fn surplus_is_capped_and_zero_need_ignored() {
        let need = map(&[("a", 10.0), ("b", 0.0)]);
        let held = map(&[("a", 25.0)]);
        let rows = fill(&need, &held);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].3, 1.0);
        assert!(short(&rows).is_empty());
    }
    #[test]
    fn retryable_errors_pass_through_and_others_become_nulls() {
        use crate::error::Error;
        let torn: Result<u8> = Err(Error::new("torn_read", "x"));
        assert!(soft(torn).is_err());
        let wrong: Result<u8> = Err(Error::new("invalid_supply", "bad build"));
        let s = soft(wrong).unwrap().unwrap_err();
        assert_eq!(s.0, "invalid_supply");
        assert_eq!(soft(Ok(3u8)).unwrap().unwrap(), 3);
    }
    #[test]
    fn rail_json_has_typed_zeroes_without_a_record() {
        let none = rail_json(&None);
        assert_eq!(none["supply_hub"], json!(false));
        assert_eq!(none["railway_level"], json!(0));
        let some = rail_json(&Some(ProvinceRail {
            rail_level: 3,
            supply_hub: true,
            naval_base_level: 5,
        }));
        assert_eq!(some["railway_level"], json!(3));
        assert_eq!(some["naval_base_level"], json!(5));
    }
    #[test]
    fn lowest_of_nothing_is_none() {
        assert_eq!(lowest(std::iter::empty()), None);
        assert_eq!(lowest([0.9, 0.4, 1.0].into_iter()), Some(0.4));
    }
}
