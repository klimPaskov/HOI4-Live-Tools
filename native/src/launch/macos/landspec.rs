//! Seat T3 (10 Dec): land specials and strategic weapons, one read tool (`hoi4_land_specials`) over what the player
//! can see. First section: the paradrop pre-flight, everything the game's own paradrop checks ask, read before any
//! order is drawn (1.20.1 binary-read, seat T STATE-T item 2):
//!
//! * transports: the game counts the wings at the departure air base whose equipment allows the paradrop mission
//!   (`allow_mission_type = { paradrop }` in `common/units/equipment`, inherited from the archetype), that fly no
//!   mission, are not transferring and are not attached to an army; their planes must reach
//!   NDefines.NAir.MIN_PLANE_COUNT_PARADROP for the base to be a valid source at all (1.20.1 0x100905f90). A wing on
//!   air supply or training does not count: freeing it is the remedy.
//! * range: the drop province must lie within the longest range of those idle transports, measured centre to centre
//!   on the flat map (the game's own distance, province positions at NGame.MAP_SCALE_PIXEL_TO_KM; 0x1009060e0).
//! * air superiority: at execution every strategic region crossed between the base and the drop that shows air
//!   activity must give us at least NCountry.PARADROP_AIR_SUPERIORITY_RATIO (0x1009131b0). The regions crossed are
//!   estimated here along the straight line (nearest land province of each sample); the share is the player's own
//!   region bar (airread::superiority, the region window's value).
//! * divisions: the planes the drop needs are counted from the divisions standing AT the base province (0x100905ad0;
//!   the per-division plane count is the game's and is not computed here); divisions elsewhere march there while the
//!   order prepares.
//! * preparation: the order's preparation must reach the required days before it drops (the game's, after the order
//!   is drawn; hoi4_paradrop's receipt and hoi4_armies show the order).
//!
//! Nothing names a country, an equipment key or a map: the running game's files and defines decide (mods alike).
use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::airread::{Base, Wing};
use crate::error::{Error, Result};
use crate::script::{self, Block, Entry, Val};
use serde_json::{json, Map, Value};

pub(super) const TOOL: &str = "hoi4_land_specials";

/// Equipment keys whose own block or archetype allows the `mission` air mission (`allow_mission_type`).
pub(super) fn equipment_allowing(entries: &[Entry], mission: &str) -> BTreeSet<String> {
    let mut own: HashMap<String, (bool, Option<String>)> = HashMap::new();
    for top in entries.iter().filter(|e| e.key == "equipments") {
        for eq in top.val.block() {
            let Val::Block(body) = &eq.val else { continue };
            let allows = match body.find_val("allow_mission_type") {
                Some(Val::Scalar(s)) => Some(s == mission),
                Some(Val::Block(_)) => Some(body.words("allow_mission_type").iter().any(|w| w == mission)),
                None => None,
            };
            let arche = body.text("archetype").map(str::to_string);
            own.insert(eq.key.clone(), (allows.unwrap_or(false), if allows.is_some() { None } else { arche }));
        }
    }
    let mut out = BTreeSet::new();
    for key in own.keys() {
        let mut k = key.clone();
        for _ in 0..8 {
            match own.get(&k) {
                Some((true, _)) => {
                    out.insert(key.clone());
                    break;
                }
                Some((false, Some(a))) => k = a.clone(),
                _ => break,
            }
        }
    }
    out
}

/// One define number from the running game's define texts (a later file wins).
/// Both forms count: `NAME = 50,` inside its table and a mod's `NDefines.NAir.NAME = 20`; comments are skipped.
pub(super) fn define(texts: &[String], name: &str) -> Option<f64> {
    let mut found = None;
    for t in texts {
        for line in t.lines() {
            let code = line.split("--").next().unwrap_or_default();
            let mut rest = code;
            while let Some(at) = rest.find(name) {
                let before = rest[..at].chars().next_back();
                let after = &rest[at + name.len()..];
                rest = after;
                if before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
                    continue;
                }
                let Some(v) = after.trim_start().strip_prefix('=') else { continue };
                let num: String = v.trim_start().chars().take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-').collect();
                if let Ok(n) = num.parse::<f64>() {
                    found = Some(n);
                }
            }
        }
    }
    found
}

/// Everything the paradrop pre-flight judges, read before it runs (pure input).
#[derive(Clone, Debug, Default)]
pub(super) struct Pre {
    pub from_state: i32,
    pub target_province: i32,
    pub bases: Vec<Base>,
    pub wings: Vec<Wing>,
    pub capable: BTreeSet<String>,
    pub min_planes: Option<f64>,
    pub ratio: Option<f64>,
    pub km_per_pixel: f64,
    pub positions: HashMap<i32, (f64, f64)>,
    /// land province -> strategic region file id
    pub regions: HashMap<i32, i32>,
    /// strategic region id -> our share of the region bar (percent), only where the bar shows (air activity)
    pub superiority: BTreeMap<i32, f64>,
    /// the army's divisions: (id, province where it stands)
    pub divisions: Vec<(String, Option<i32>)>,
    pub target_controller: Option<String>,
    pub enemies: Option<BTreeSet<String>>,
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// The strategic regions the straight line from `a` to `b` crosses, in order (nearest land province of each sample
/// point every two map pixels; an estimate of the game's own path).
pub(super) fn regions_along(
    a: (f64, f64),
    b: (f64, f64),
    positions: &HashMap<i32, (f64, f64)>,
    regions: &HashMap<i32, i32>,
) -> Vec<i32> {
    let land: Vec<((f64, f64), i32)> = regions
        .iter()
        .filter_map(|(p, r)| positions.get(p).map(|xy| (*xy, *r)))
        .collect();
    let len = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
    let steps = ((len / 2.0).ceil() as usize).clamp(1, 2000);
    let mut out: Vec<i32> = Vec::new();
    for i in 0..=steps {
        let t = i as f64 / steps as f64;
        let p = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
        let near = land
            .iter()
            .min_by(|x, y| {
                let dx = (x.0 .0 - p.0).powi(2) + (x.0 .1 - p.1).powi(2);
                let dy = (y.0 .0 - p.0).powi(2) + (y.0 .1 - p.1).powi(2);
                dx.partial_cmp(&dy).unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|x| x.1);
        if let Some(r) = near {
            if out.last() != Some(&r) && !out.contains(&r) {
                out.push(r);
            }
        }
    }
    out
}

/// The pre-flight (pure): one row per check {check, ok, have, need, remedy}, `blocking` the codes that stop the drop
/// now, `order_blocking` the codes that make the order itself pointless (refused by hoi4_paradrop before any post).
pub(super) fn preflight(p: &Pre) -> Value {
    let mut checks: Vec<Value> = Vec::new();
    let mut blocking: Vec<&str> = Vec::new();
    let mut order_blocking: Vec<&str> = Vec::new();
    let base = p.bases.iter().find(|b| b.state == Some(p.from_state) && b.province > 0);
    let Some(base) = base else {
        let mut own: Vec<i32> = p.bases.iter().filter_map(|b| b.state).collect();
        own.sort_unstable();
        own.dedup();
        return json!({"ready_to_order": false, "ready_to_drop": false, "blocking": ["air_base_unknown"],
            "order_blocking": ["air_base_unknown"],
            "checks": [{"check":"air_base","ok":false,"have":null,"need":format!("an own air base in state {}", p.from_state),
                "remedy": format!("depart from a state with an own air base: {own:?}")}]});
    };
    // transports
    let at_base: Vec<&Wing> = p.wings.iter().filter(|w| w.base_id == base.id && p.capable.contains(&w.equipment)).collect();
    let idle = |w: &&&Wing| w.mission_mask == 0 && w.transfer_base_id == 0 && w.attached_army.is_none();
    let idle_w: Vec<&&Wing> = at_base.iter().filter(idle).collect();
    let busy: Vec<Value> = at_base
        .iter()
        .filter(|w| !idle(w))
        .map(|w| json!({"wing": w.name, "planes": w.planes, "missions": super::airread::missions_in(w.mission_mask),
            "transferring": w.transfer_base_id != 0, "attached_army": w.attached_army}))
        .collect();
    let planes: i32 = idle_w.iter().map(|w| w.planes).sum();
    let min = p.min_planes;
    // no equipment allowing the mission read from the files: unknown, never a refusal
    let enough = min.filter(|_| !p.capable.is_empty()).map(|m| f64::from(planes) >= m);
    let mut remedy = Vec::new();
    if enough != Some(true) {
        if !busy.is_empty() {
            remedy.push("free the busy transport wings at this base (their mission off: hoi4_air_mission hold / detach from the army)".to_string());
        }
        remedy.push("rebase or produce transport planes (equipment allowing the paradrop mission) to this base".to_string());
    }
    if enough == Some(false) {
        blocking.push("transports_short");
        order_blocking.push("transports_short");
    }
    checks.push(json!({"check":"transports","ok":enough,"have":planes,"need":min,
        "idle_wings": idle_w.iter().map(|w| json!({"wing":w.name,"equipment":w.equipment,"planes":w.planes,"range_km":w.range_km})).collect::<Vec<_>>(),
        "busy_wings": busy, "source":"NAir.MIN_PLANE_COUNT_PARADROP; equipment allow_mission_type paradrop",
        "remedy": if remedy.is_empty() { Value::Null } else { json!(remedy.join("; ")) }}));
    // range
    let from = p.positions.get(&base.province).copied();
    let to = p.positions.get(&p.target_province).copied();
    let dist = from.zip(to).map(|(a, b)| round1(((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt() * p.km_per_pixel));
    let reach = idle_w.iter().filter_map(|w| w.range_km).fold(None, |m: Option<f64>, r| Some(m.map_or(r, |m| m.max(r))));
    let in_range = dist.zip(reach).map(|(d, r)| d <= r);
    if in_range == Some(false) {
        blocking.push("out_of_range");
        order_blocking.push("out_of_range");
    }
    checks.push(json!({"check":"range","ok":in_range,"have":reach,"need":dist,
        "remedy": (in_range == Some(false)).then_some("depart from an air base nearer the drop, or use transports with a longer air range"),
        "why_unknown": in_range.is_none().then(|| if dist.is_none() { "province position unread" } else { "no idle transport with a read range" })}));
    // air superiority along the line
    let ratio = p.ratio.map(|r| r * 100.0);
    let crossed = match (from, to) {
        (Some(a), Some(b)) => regions_along(a, b, &p.positions, &p.regions),
        _ => Vec::new(),
    };
    let mut low = Vec::new();
    let rows: Vec<Value> = crossed
        .iter()
        .map(|r| {
            let have = p.superiority.get(r).copied();
            let ok = match (have, ratio) {
                (None, _) => Some(true), // no bar: no air activity there, the game does not judge it
                (Some(h), Some(n)) => Some(h >= n),
                (Some(_), None) => None,
            };
            if ok == Some(false) {
                low.push(*r);
            }
            json!({"region_id": r, "superiority_pct": have, "air_activity": have.is_some(), "ok": ok})
        })
        .collect();
    let sup_ok = if crossed.is_empty() { None } else if low.is_empty() { Some(true) } else { Some(false) };
    if sup_ok == Some(false) {
        blocking.push("air_superiority_low");
    }
    checks.push(json!({"check":"air_superiority","ok":sup_ok,"need_pct":ratio,"regions":rows,
        "source":"NCountry.PARADROP_AIR_SUPERIORITY_RATIO; regions crossed estimated along the straight line",
        "remedy": (!low.is_empty()).then(|| format!("win the air over regions {low:?} (fighters on air superiority there) before executing"))}));
    // divisions
    let at: Vec<&String> = p.divisions.iter().filter(|(_, pr)| *pr == Some(base.province)).map(|(id, _)| id).collect();
    let div_ok = if p.divisions.is_empty() { Some(false) } else { Some(at.len() == p.divisions.len()) };
    if p.divisions.is_empty() {
        order_blocking.push("no_divisions");
        blocking.push("no_divisions");
    } else if at.is_empty() {
        blocking.push("divisions_not_at_base");
    }
    checks.push(json!({"check":"divisions_at_base","ok":div_ok,"have":at.len(),"need":p.divisions.len(),
        "base_province": base.province,
        "remedy": (div_ok == Some(false)).then_some("the order marches them to the base while it prepares; only divisions standing at the base province count for the planes and drop")}));
    // controller of the drop province
    let hostile = match (&p.target_controller, &p.enemies) {
        (Some(c), Some(e)) => Some(e.contains(c)),
        _ => None,
    };
    checks.push(json!({"check":"drop_province_enemy_held","ok":hostile,"have":p.target_controller,
        "remedy": (hostile == Some(false)).then_some("a drop behind enemy lines needs a province an enemy at war with us controls")}));
    if hostile == Some(false) {
        blocking.push("target_not_enemy");
    }
    checks.push(json!({"check":"preparation","ok":null,
        "remedy":"after the order is drawn the game prepares it (planning days); the drop leaves when preparation is full"}));
    json!({"air_base": {"state": base.state, "province": base.province, "region_id": base.region_id},
        "target_province": p.target_province, "distance_km": dist,
        "ready_to_order": order_blocking.is_empty(), "ready_to_drop": blocking.is_empty() && enough == Some(true) && in_range == Some(true),
        "blocking": blocking, "order_blocking": order_blocking, "checks": checks})
}

/// The drop's read-back (pure): the army's paradrop orders (kind 4: id, executing, divisions assigned) and where its
/// divisions stand against the base and the drop province. `landed` counts divisions standing in the drop province: a
/// real drop is read from the game when they stand there and the order is gone or still executing.
pub(super) fn status(orders: &[(i32, i32, bool, usize)], divisions: &[(String, Option<i32>)], base: Option<i32>, target: Option<i32>) -> Value {
    let count = |p: Option<i32>| p.map(|p| divisions.iter().filter(|(_, at)| *at == Some(p)).count());
    let moving = divisions.iter().filter(|(_, at)| at.is_none()).count();
    json!({"paradrop_orders": orders.iter().filter(|o| o.0 == 4)
            .map(|o| json!({"id": o.1, "executing": o.2, "divisions": o.3})).collect::<Vec<_>>(),
        "divisions": divisions.len(), "at_base": count(base), "landed": count(target), "in_transit_or_air": moving})
}

/// Gather the pre-flight's input from the game (own army, own bases and wings, own air bars) and the files.
/// The army's top orders (kind, id, executing, divisions) for the read-back.
pub(super) fn army_orders(process: &dyn crate::platform::Process, army: &str) -> Result<Vec<(i32, i32, bool, usize)>> {
    super::ui::read(process, |r, i| {
        let group = super::armies::group_address(r, i, army)?;
        Ok(super::armies::orders::group_orders(r, i, group)?
            .into_iter()
            .map(|(_, n)| (n.kind, n.id, n.executing, n.divisions))
            .collect())
    })
}

pub(super) fn gather(process: &dyn crate::platform::Process, army: &str, from_state: i32, target: i32) -> Result<Pre> {
    use super::ui::read;
    let dir = super::mgmt::game_dir(process)?;
    let (bases, wings) = super::airact::own(process)?;
    let texts = super::volunteers::define_texts(&dir);
    let capable = script::cached(&dir.join("common/units/equipment"), "landspec_paradrop_equipment", |d| {
        equipment_allowing(&script::parse_dir(d), "paradrop")
    });
    let geo = super::aircover::geometry(&dir);
    let regions = super::mapdata::province_regions(&dir).map(|m| (*m).clone()).unwrap_or_default();
    let water = super::mapdata::water_provinces(&dir);
    let regions: HashMap<i32, i32> = regions.into_iter().filter(|(p, _)| !water.contains(p)).collect();
    let superiority: BTreeMap<i32, f64> = read(process, |r, image| {
        let own = super::fleetmem::own_strategic(r, image, super::fleetmem::GS_AIR_MANAGER, super::fleetmem::AIR_BY_COUNTRY)?;
        super::airread::superiority(r, image, own)
    })
    .map(|rows| {
        rows.iter()
            .filter_map(|v| Some((v["region_id"].as_i64()? as i32, v["superiority_pct"].as_f64()?)))
            .collect()
    })
    .unwrap_or_default();
    let divisions: Vec<(String, Option<i32>)> = read(process, |r, i| {
        let group = super::armies::group_address(r, i, army)?;
        let ptrs = super::armies::group_division_ptrs(r, i, group)?;
        let at = super::armies::division_provinces(r, i)?;
        ptrs.iter()
            .map(|p| {
                let id = super::armies::division_id_of(r, *p)?;
                let prov = at.get(&id).copied().flatten();
                Ok((id, prov))
            })
            .collect()
    })?;
    let target_controller = read(process, |r, i| super::states::province_controllers(r, i, &[target]))
        .ok()
        .and_then(|v| v.into_iter().next().map(|(_, t)| t));
    let enemies = super::diplomacy_state::player_wars(process).ok().map(|w| w.enemies);
    Ok(Pre {
        from_state,
        target_province: target,
        bases,
        wings,
        capable: (*capable).clone(),
        min_planes: define(&texts, "MIN_PLANE_COUNT_PARADROP"),
        ratio: define(&texts, "PARADROP_AIR_SUPERIORITY_RATIO"),
        km_per_pixel: geo.as_ref().map_or(super::aircover::DEFAULT_KM_PER_PIXEL, |g| g.km_per_pixel),
        positions: geo.as_ref().map(|g| (*g.province).clone()).unwrap_or_default(),
        regions,
        superiority,
        divisions,
        target_controller,
        enemies,
    })
}

fn int(args: &Map<String, Value>, key: &str, lo: i64, hi: i64) -> Result<i32> {
    args.get(key)
        .and_then(Value::as_i64)
        .filter(|v| (lo..=hi).contains(v))
        .map(|v| v as i32)
        .ok_or_else(|| Error::new("invalid_arguments", format!("{key}: an integer {lo}..{hi}")))
}

pub(super) fn call(process: &dyn crate::platform::Process, args: &Map<String, Value>) -> Result<Value> {
    super::allowed(args, &["section", "army", "from_state", "target_province"])?;
    match args.get("section").and_then(Value::as_str).unwrap_or("paradrop") {
        "paradrop" => {
            let army = args.get("army").and_then(Value::as_str).filter(|a| !a.is_empty() && a.len() <= 128)
                .ok_or_else(|| Error::new("invalid_arguments", "army: the own army whose paratroopers drop"))?;
            let from = int(args, "from_state", 1, 4095)?;
            let target = int(args, "target_province", 1, 100_000)?;
            let pre = gather(process, army, from, target)?;
            let mut out = preflight(&pre);
            out["army"] = json!(army);
            let base = out["air_base"]["province"].as_i64().map(|p| p as i32);
            out["status"] = match army_orders(process, army) {
                Ok(o) => status(&o, &pre.divisions, base, Some(target)),
                Err(e) => json!({"unavailable": e.message}),
            };
            Ok(json!({"paradrop": out}))
        }
        s => Err(Error::new("invalid_arguments", format!("section {s:?}: one of paradrop"))),
    }
}

pub(super) fn tools() -> Vec<Value> {
    vec![json!({"name": TOOL, "description": "Read-only: land specials and strategic weapons as the player sees them. section paradrop (army, from_state = the departure air base's state, target_province): the paradrop pre-flight, every check the game's own paradrop asks, before any order is drawn: transports (idle wings at the base whose equipment allows the paradrop mission, from common/units/equipment; planes against NAir.MIN_PLANE_COUNT_PARADROP; busy transports listed with their missions), range (flat-map distance of the drop against the longest idle transport range), air_superiority (the player's own region bar in each strategic region crossed, estimated along the straight line, against NCountry.PARADROP_AIR_SUPERIORITY_RATIO; a region without air activity is not judged), divisions_at_base (only divisions standing at the base province count; the order marches the rest there), drop_province_enemy_held, preparation (the game's, after the order). status is the drop's read-back: the army's paradrop orders (id, executing, divisions), divisions at_base, landed (standing in the drop province) and in_transit_or_air. Each check carries ok/have/need and a remedy; blocking lists what stops the drop now, order_blocking what hoi4_paradrop refuses before posting; ready_to_drop when nothing blocks. Pure read; no lease.",
        "inputSchema": {"type":"object","properties":{"section":{"type":"string","enum":["paradrop"]},"army":{"type":"string","maxLength":128},
            "from_state":{"type":"integer","minimum":1,"maximum":4095},"target_province":{"type":"integer","minimum":1,"maximum":100000}},
            "additionalProperties":false}})]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(id: i32, state: i32, province: i32) -> Base {
        Base { id, state: Some(state), province, capacity: 400, region_id: Some(7), address: 0, region_address: 0 }
    }
    fn wing(name: &str, eq: &str, base: i32, planes: i32, mission: i32, range: f64) -> Wing {
        Wing { name: name.into(), equipment: eq.into(), base_id: base, planes, mission_mask: mission, range_km: Some(range), ..Wing::default() }
    }
    fn pre() -> Pre {
        let mut positions = HashMap::new();
        let mut regions = HashMap::new();
        // a row of provinces 1..=10 along x, 10 px apart; provinces 1..=5 in region 7, 6..=10 in region 8
        for p in 1..=10 {
            positions.insert(p, (f64::from(p) * 10.0, 0.0));
            regions.insert(p, if p <= 5 { 7 } else { 8 });
        }
        Pre {
            from_state: 64,
            target_province: 9,
            bases: vec![base(3, 64, 2)],
            wings: vec![wing("T1", "transport_plane_equipment_1", 3, 50, 0, 700.0), wing("T2", "transport_plane_equipment_1", 3, 50, 4, 700.0),
                        wing("F1", "fighter_equipment_1", 3, 100, 0, 1000.0)],
            capable: ["transport_plane_equipment_1".to_string()].into_iter().collect(),
            min_planes: Some(50.0),
            ratio: Some(0.7),
            km_per_pixel: 7.0,
            positions,
            regions,
            superiority: [(8, 75.0)].into_iter().collect(),
            divisions: vec![("a".into(), Some(2)), ("b".into(), Some(4))],
            target_controller: Some("HOL".into()),
            enemies: Some(["HOL".to_string()].into_iter().collect()),
        }
    }
    fn check<'a>(v: &'a Value, name: &str) -> &'a Value {
        v["checks"].as_array().unwrap().iter().find(|c| c["check"] == name).unwrap()
    }

    #[test]
    fn the_paradrop_equipment_comes_from_the_files_through_the_archetype() {
        let t = "equipments = { transport_plane_equipment = { allow_mission_type = { paradrop air_supply } is_archetype = yes }
            transport_plane_equipment_1 = { archetype = transport_plane_equipment }
            fighter_equipment = { allow_mission_type = { air_superiority } } fighter_equipment_1 = { archetype = fighter_equipment }
            mothership = { allow_mission_type = training } }";
        let s = equipment_allowing(&script::parse(t), "paradrop");
        assert!(s.contains("transport_plane_equipment_1") && s.contains("transport_plane_equipment"));
        assert!(!s.contains("fighter_equipment_1") && !s.contains("mothership"));
        assert!(equipment_allowing(&script::parse(t), "training").contains("mothership"));
    }

    #[test]
    fn a_ready_drop_passes_every_check() {
        let v = preflight(&pre());
        assert_eq!(check(&v, "transports")["have"], 50, "the wing on a mission and the fighter do not count");
        assert_eq!(check(&v, "transports")["busy_wings"][0]["wing"], "T2");
        assert_eq!(v["distance_km"], 490.0);
        assert_eq!(check(&v, "range")["ok"], true);
        assert_eq!(check(&v, "air_superiority")["regions"].as_array().unwrap().len(), 2);
        assert_eq!(check(&v, "air_superiority")["ok"], true, "region 7 has no bar, region 8 75% >= 70%");
        assert_eq!(check(&v, "divisions_at_base")["have"], 1);
        assert_eq!(v["blocking"], json!([]));
        assert_eq!(v["ready_to_drop"], true);
    }

    #[test]
    fn each_shortfall_is_named_with_its_remedy() {
        let mut p = pre();
        p.wings[0].planes = 30;
        p.superiority.insert(8, 40.0);
        p.wings[0].range_km = Some(300.0);
        p.divisions = vec![("a".into(), Some(5))];
        p.target_controller = Some("GER".into());
        let v = preflight(&p);
        assert_eq!(v["order_blocking"], json!(["transports_short", "out_of_range"]));
        assert_eq!(v["blocking"], json!(["transports_short", "out_of_range", "air_superiority_low", "divisions_not_at_base", "target_not_enemy"]));
        assert!(check(&v, "transports")["remedy"].as_str().unwrap().contains("free the busy"));
        assert!(check(&v, "air_superiority")["remedy"].as_str().unwrap().contains("[8]"));
        assert_eq!(v["ready_to_drop"], false);
        let mut p = pre();
        p.capable.clear();
        assert_eq!(check(&preflight(&p), "transports")["ok"], Value::Null, "unread files never refuse");
        let mut p = pre();
        p.from_state = 9;
        assert_eq!(preflight(&p)["order_blocking"], json!(["air_base_unknown"]));
    }

    #[test]
    fn the_status_reads_the_order_and_where_the_divisions_stand() {
        let d = vec![("a".to_string(), Some(9)), ("b".to_string(), None), ("c".to_string(), Some(2))];
        let v = status(&[(2, 5, true, 3), (4, 162, true, 2)], &d, Some(2), Some(9));
        assert_eq!(v["paradrop_orders"], json!([{"id":162,"executing":true,"divisions":2}]));
        assert_eq!((v["at_base"].clone(), v["landed"].clone(), v["in_transit_or_air"].clone()), (json!(1), json!(1), json!(1)));
    }

    #[test]
    fn defines_come_from_the_texts_and_a_later_file_wins() {
        let t = vec!["NAir = { MIN_PLANE_COUNT_PARADROP = 50, -- MIN_PLANE_COUNT_PARADROP = 9\n X_MIN_PLANE_COUNT_PARADROP = 7 }".to_string(), "NDefines.NAir.MIN_PLANE_COUNT_PARADROP = 20".to_string()];
        assert_eq!(define(&t, "MIN_PLANE_COUNT_PARADROP"), Some(20.0));
        assert_eq!(define(&t[..1], "MIN_PLANE_COUNT_PARADROP"), Some(50.0));
    }
}
