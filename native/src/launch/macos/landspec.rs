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
                Some(Val::Block(_)) => Some(
                    body.words("allow_mission_type")
                        .iter()
                        .any(|w| w == mission),
                ),
                None => None,
            };
            let arche = body.text("archetype").map(str::to_string);
            own.insert(
                eq.key.clone(),
                (
                    allows.unwrap_or(false),
                    if allows.is_some() { None } else { arche },
                ),
            );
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
                let Some(v) = after.trim_start().strip_prefix('=') else {
                    continue;
                };
                let num: String = v
                    .trim_start()
                    .chars()
                    .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
                    .collect();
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
    let base = p
        .bases
        .iter()
        .find(|b| b.state == Some(p.from_state) && b.province > 0);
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
    let at_base: Vec<&Wing> = p
        .wings
        .iter()
        .filter(|w| w.base_id == base.id && p.capable.contains(&w.equipment))
        .collect();
    let idle =
        |w: &&&Wing| w.mission_mask == 0 && w.transfer_base_id == 0 && w.attached_army.is_none();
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
    let enough = min
        .filter(|_| !p.capable.is_empty())
        .map(|m| f64::from(planes) >= m);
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
    let dist = from
        .zip(to)
        .map(|(a, b)| round1(((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt() * p.km_per_pixel));
    let reach = idle_w
        .iter()
        .filter_map(|w| w.range_km)
        .fold(None, |m: Option<f64>, r| Some(m.map_or(r, |m| m.max(r))));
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
    let sup_ok = if crossed.is_empty() {
        None
    } else if low.is_empty() {
        Some(true)
    } else {
        Some(false)
    };
    if sup_ok == Some(false) {
        blocking.push("air_superiority_low");
    }
    checks.push(json!({"check":"air_superiority","ok":sup_ok,"need_pct":ratio,"regions":rows,
        "source":"NCountry.PARADROP_AIR_SUPERIORITY_RATIO; regions crossed estimated along the straight line",
        "remedy": (!low.is_empty()).then(|| format!("win the air over regions {low:?} (fighters on air superiority there) before executing"))}));
    // divisions
    let at: Vec<&String> = p
        .divisions
        .iter()
        .filter(|(_, pr)| *pr == Some(base.province))
        .map(|(id, _)| id)
        .collect();
    let div_ok = if p.divisions.is_empty() {
        Some(false)
    } else {
        Some(at.len() == p.divisions.len())
    };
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
pub(super) fn status(
    orders: &[(i32, i32, bool, usize)],
    divisions: &[(String, Option<i32>)],
    base: Option<i32>,
    target: Option<i32>,
) -> Value {
    let count =
        |p: Option<i32>| p.map(|p| divisions.iter().filter(|(_, at)| *at == Some(p)).count());
    let moving = divisions.iter().filter(|(_, at)| at.is_none()).count();
    json!({"paradrop_orders": orders.iter().filter(|o| o.0 == 4)
            .map(|o| json!({"id": o.1, "executing": o.2, "divisions": o.3})).collect::<Vec<_>>(),
        "divisions": divisions.len(), "at_base": count(base), "landed": count(target), "in_transit_or_air": moving})
}

/// Gather the pre-flight's input from the game (own army, own bases and wings, own air bars) and the files.
/// The army's top orders (kind, id, executing, divisions) for the read-back.
pub(super) fn army_orders(
    process: &dyn crate::platform::Process,
    army: &str,
) -> Result<Vec<(i32, i32, bool, usize)>> {
    super::ui::read(process, |r, i| {
        let group = super::armies::group_address(r, i, army)?;
        Ok(super::armies::orders::group_orders(r, i, group)?
            .into_iter()
            .map(|(_, n)| (n.kind, n.id, n.executing, n.divisions))
            .collect())
    })
}

pub(super) fn gather(
    process: &dyn crate::platform::Process,
    army: &str,
    from_state: i32,
    target: i32,
) -> Result<Pre> {
    use super::ui::read;
    let dir = super::mgmt::game_dir(process)?;
    let (bases, wings) = super::airact::own(process)?;
    let texts = super::volunteers::define_texts(&dir);
    let capable = script::cached(
        &dir.join("common/units/equipment"),
        "landspec_paradrop_equipment",
        |d| equipment_allowing(&script::parse_dir(d), "paradrop"),
    );
    let geo = super::aircover::geometry(&dir);
    let regions = super::mapdata::province_regions(&dir)
        .map(|m| (*m).clone())
        .unwrap_or_default();
    let water = super::mapdata::water_provinces(&dir);
    let regions: HashMap<i32, i32> = regions
        .into_iter()
        .filter(|(p, _)| !water.contains(p))
        .collect();
    let superiority: BTreeMap<i32, f64> = read(process, |r, image| {
        let own = super::fleetmem::own_strategic(
            r,
            image,
            super::fleetmem::GS_AIR_MANAGER,
            super::fleetmem::AIR_BY_COUNTRY,
        )?;
        super::airread::superiority(r, image, own)
    })
    .map(|rows| {
        rows.iter()
            .filter_map(|v| {
                Some((
                    v["region_id"].as_i64()? as i32,
                    v["superiority_pct"].as_f64()?,
                ))
            })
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
    let target_controller = read(process, |r, i| {
        super::states::province_controllers(r, i, &[target])
    })
    .ok()
    .and_then(|v| v.into_iter().next().map(|(_, t)| t));
    let enemies = super::diplomacy_state::player_wars(process)
        .ok()
        .map(|w| w.enemies);
    Ok(Pre {
        from_state,
        target_province: target,
        bases,
        wings,
        capable: (*capable).clone(),
        min_planes: define(&texts, "MIN_PLANE_COUNT_PARADROP"),
        ratio: define(&texts, "PARADROP_AIR_SUPERIORITY_RATIO"),
        km_per_pixel: geo
            .as_ref()
            .map_or(super::aircover::DEFAULT_KM_PER_PIXEL, |g| g.km_per_pixel),
        positions: geo
            .as_ref()
            .map(|g| (*g.province).clone())
            .unwrap_or_default(),
        regions,
        superiority,
        divisions,
        target_controller,
        enemies,
    })
}

// ---- the typed_land family (module core/landspec.c): scorched earth and preferred tactics --------------------------

pub(super) const ACT: &str = "hoi4_land_special";
const ACTIONS: [&str; 6] = [
    "scorched_earth",
    "tactic",
    "general_tactic",
    "redeploy",
    "railway_gun_order",
    "railway_gun_assign",
];

fn hex(v: u64) -> String {
    format!("0x{v:x}")
}
fn parse_hex(s: &str) -> Option<u64> {
    u64::from_str_radix(s.trim().trim_start_matches("0x"), 16)
        .ok()
        .filter(|v| *v != 0)
}

/// The module channel when it proves the typed_land read-backs on this build.
fn land_channel() -> Option<super::inproc::Channel> {
    if super::inproc::os_unavailable().is_some() {
        return None;
    }
    let ch = super::inproc::Channel::connect()?;
    ch.hello
        .get("land_reads")
        .is_some_and(Value::is_object)
        .then_some(ch)
}

fn land_read(ch: &mut super::inproc::Channel, cmd: &str, objs: &[u64]) -> Result<Vec<Value>> {
    let o: Vec<String> = objs.iter().map(|a| hex(*a)).collect();
    let r = ch.call_raw(json!({"op":"land_read","cmd":cmd,"objs":o.join(",")}))?;
    if let Some(why) = r["reason"].as_str() {
        return Err(Error::new(
            "in_process_unavailable",
            format!("{cmd}: {why}"),
        ));
    }
    Ok(r["values"].as_array().cloned().unwrap_or_default())
}

/// The country's running commander abilities as (ability, the object its entry names), read by the module from the
/// list the trigger's own start appends to (typed_land.abilities). None where the module does not prove it.
pub(super) fn running_abilities(leaders: &[u64]) -> Option<Vec<(u64, u64)>> {
    let mut ch = land_channel()?;
    // an optional hello key (absent on a module without it): read with get, never as a required path
    if ch
        .hello
        .get("land_reads")
        .and_then(|r| r.get("typed_land.abilities"))
        != Some(&json!(true))
    {
        return None;
    }
    let o: Vec<String> = leaders.iter().map(|a| hex(*a)).collect();
    let r = ch
        .call_raw(json!({"op":"land_read","cmd":"typed_land.abilities","objs":o.join(",")}))
        .ok()?;
    if r.get("reason").is_some() {
        return None;
    }
    Some(
        r["running"]
            .as_array()?
            .iter()
            .filter_map(|e| Some((parse_hex(e[0].as_str()?)?, parse_hex(e[1].as_str()?)?)))
            .collect(),
    )
}

/// abilities (pure): the entries that started between the two reads; Reached when one names a leader of the order, or
/// (where an entry names the leader by another object) when the order's leaders all started one, by count.
pub(super) fn abilities_started(
    before: &[(u64, u64)],
    after: &[(u64, u64)],
    leaders: &[u64],
) -> Option<Value> {
    let new: Vec<&(u64, u64)> = after.iter().filter(|e| !before.contains(e)).collect();
    let named = new.iter().filter(|e| leaders.contains(&e.1)).count();
    (named > 0 || (!leaders.is_empty() && new.len() >= leaders.len()))
        .then(|| json!({"started": new.len(), "naming_the_leaders": named, "running": after.len()}))
}

/// A state's object by its id (the game state's state array; the class checked), for the module's exact-class check.
fn state_address(r: &crate::memory::Reader<'_>, image: u64, id: i32) -> Result<u64> {
    let g = crate::game::layout(r);
    let l = crate::construction::layout(r);
    let gs = r.u64(image + g.gs_global)?;
    let raw = r.array_entry(gs + l.gs_states, id as usize, 8)?;
    let state = u64::from_le_bytes(
        raw.try_into()
            .map_err(|_| Error::new("short_read", "state entry"))?,
    );
    if state == 0 || r.u64(state)? != image + l.state_vtable || r.i32(state + l.state_id)? != id {
        return Err(Error::new(
            "target_unknown",
            format!("state {id} is not in the game's state list"),
        ));
    }
    Ok(state)
}

/// The tactics the running game defines (module: the game's own tactic database) as (name, address), and the name of
/// the game's null tactic (no preferred tactic: what clears the country's) where the module marks it.
type TacticRows = (Vec<(String, u64)>, Option<String>);

fn tactic_rows(ch: &mut super::inproc::Channel) -> Result<TacticRows> {
    let rows = land_read(ch, "typed_land.tactics", &[])?;
    let none = rows
        .iter()
        .find(|v| v["none"] == json!(true))
        .and_then(|v| v["name"].as_str().map(str::to_string));
    let all = rows
        .iter()
        .filter_map(|v| {
            Some((
                v["name"].as_str()?.to_string(),
                parse_hex(v["addr"].as_str()?)?,
            ))
        })
        .collect();
    Ok((all, none))
}

/// What one act call asks, checked before anything is posted (pure).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Ask {
    pub action: &'static str,
    pub op: &'static str,
    /// the objects, one command each (a redeployment: one per division, as the game's own right click posts them)
    pub objs: Vec<u64>,
    /// redeploy: the divisions' ids, in the order of `objs`
    pub ids: Vec<String>,
    pub obj2: Option<u64>,
    pub vals: Vec<i64>,
    /// the read-back that proves it: scorched 1/0, or the tactic's name
    pub want: Value,
}

/// Everything `ask` judges by (pure input): the state's object, the tactic catalog, the general's object, now's value.
#[derive(Clone, Debug, Default)]
pub(super) struct ActCtx {
    pub state: Option<u64>,
    pub tactics: Vec<(String, u64)>,
    pub general: Option<u64>,
    /// redeploy: the own divisions named (id, address)
    pub divisions: Vec<(String, u64)>,
    /// railway guns: the own guns named (id, address), and the army named (its orders group)
    pub guns: Vec<(String, u64)>,
    pub army: Option<(u64, String)>,
    /// the game's null tactic ("no preferred tactic"), by the name the game gives it
    pub none_tactic: Option<String>,
}

pub(super) fn ask(
    args: &Map<String, Value>,
    c: &ActCtx,
    now: &dyn Fn(&Ask) -> Option<Value>,
) -> Result<Ask> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let tactic = |c: &ActCtx| -> Result<(String, u64)> {
        let name = args
            .get("tactic")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
            .ok_or_else(|| {
                Error::new(
                    "invalid_arguments",
                    "tactic: a combat tactic's key (hoi4_land_specials section tactics lists them)",
                )
            })?;
        if c.tactics.is_empty() {
            return Err(Error::new(
                "definition_unavailable",
                "the game's tactic list was not read; nothing was sent",
            ));
        }
        c.tactics
            .iter()
            .find(|(n, _)| n == name)
            .cloned()
            .ok_or_else(|| {
                Error::new(
                    "target_unknown",
                    format!(
                        "{name:?} is no tactic of the running game ({}); nothing was sent",
                        c.tactics
                            .iter()
                            .take(24)
                            .map(|t| t.0.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                )
            })
    };
    let a = match action {
        "scorched_earth" => {
            let on = args.get("on").and_then(Value::as_bool).ok_or_else(|| {
                Error::new(
                    "invalid_arguments",
                    "on: true scorches the state, false lifts it",
                )
            })?;
            let obj = c.state.ok_or_else(|| {
                Error::new("invalid_arguments", "state: an own (controlled) state id")
            })?;
            Ask {
                action: "scorched_earth",
                op: "typed_land.scorched",
                objs: vec![obj],
                ids: vec![],
                obj2: None,
                vals: vec![i64::from(on)],
                want: json!(i64::from(on)),
            }
        }
        "tactic" => {
            let (name, t) = tactic(c)?;
            Ask {
                action: "tactic",
                op: "typed_land.tactic",
                objs: vec![t],
                ids: vec![],
                obj2: None,
                vals: vec![],
                want: json!(name),
            }
        }
        "general_tactic" => {
            let (name, t) = tactic(c)?;
            // the game's own check (1.20.1 0x1002234b0 -> 0x101955c20): the new tactic is a real one, and the general
            // has none yet (a general chooses once), skill at the defines' PREFERRED_TACTIC_CHARACTER_SKILL_LEVEL_REQUIRED
            if c.none_tactic.as_deref() == Some(name.as_str()) {
                return Err(Error::new(
                    "invalid_arguments",
                    format!("{name} is no choice for a general: the game keeps a general's preferred tactic once chosen and takes no \"none\"; nothing was sent"),
                ));
            }
            let g = c
                .general
                .ok_or_else(|| Error::new("invalid_arguments", "general: an own general's name"))?;
            let a = Ask {
                action: "general_tactic",
                op: "typed_land.leader_tactic",
                objs: vec![g],
                ids: vec![],
                obj2: Some(t),
                vals: vec![],
                want: json!(name),
            };
            if let (Some(held), Some(none)) = (now(&a), c.none_tactic.as_deref()) {
                if held != json!(none) && held != a.want {
                    return Err(Error::new(
                        "action_disabled",
                        format!("this general already chose {held}; the game lets a general choose a preferred tactic once (only while he has none); nothing was sent"),
                    ));
                }
            }
            a
        }
        "redeploy" => {
            let p = args
                .get("province")
                .and_then(Value::as_i64)
                .filter(|p| (1..=100_000).contains(p))
                .ok_or_else(|| {
                    Error::new("invalid_arguments", "province: the destination province id")
                })?;
            if c.divisions.is_empty() || c.divisions.len() > 32 {
                return Err(Error::new(
                    "invalid_arguments",
                    "divisions: 1..32 own division ids (hoi4_armies lists them)",
                ));
            }
            Ask {
                action: "redeploy",
                op: "typed_land.redeploy",
                objs: c.divisions.iter().map(|d| d.1).collect(),
                ids: c.divisions.iter().map(|d| d.0.clone()).collect(),
                obj2: None,
                vals: vec![p, 0, 2],
                want: json!(p),
            }
        }
        "railway_gun_order" | "railway_gun_assign" => {
            if c.guns.is_empty() || c.guns.len() > 32 {
                return Err(Error::new("invalid_arguments", "guns: 1..32 own railway gun ids (hoi4_land_specials section railway_guns lists them)"));
            }
            let objs = c.guns.iter().map(|g| g.1).collect();
            let ids = c.guns.iter().map(|g| g.0.clone()).collect();
            if action == "railway_gun_order" {
                let p = args
                    .get("province")
                    .and_then(Value::as_i64)
                    .filter(|p| (1..=100_000).contains(p))
                    .ok_or_else(|| {
                        Error::new(
                            "invalid_arguments",
                            "province: the province the guns move to",
                        )
                    })?;
                Ask {
                    action: "railway_gun_order",
                    op: "typed_land.railgun_order",
                    objs,
                    ids,
                    obj2: None,
                    vals: vec![p],
                    want: json!(p),
                }
            } else {
                let (g, name) = c
                    .army
                    .clone()
                    .ok_or_else(|| Error::new("invalid_arguments", "army: an own army's name"))?;
                Ask {
                    action: "railway_gun_assign",
                    op: "typed_land.railgun_assign",
                    objs,
                    ids,
                    obj2: Some(g),
                    vals: vec![],
                    want: json!(name),
                }
            }
        }
        _ => {
            return Err(Error::new(
                "invalid_arguments",
                format!("action: one of {}", ACTIONS.join(", ")),
            ))
        }
    };
    if now(&a).as_ref() == Some(&a.want) {
        return Err(Error::new(
            "nothing_to_change",
            format!("{} already reads {}; nothing was sent", a.action, a.want),
        ));
    }
    Ok(a)
}

/// The read-back after the post (pure).
pub(super) fn settled(a: &Ask, now: Option<Value>) -> super::journal::Outcome {
    use super::journal::Outcome;
    let row = json!({"action": a.action, "read": now, "want": a.want});
    match now {
        Some(v) if v == a.want => Outcome::Reached(row),
        Some(_) => Outcome::Unknown,
        None => Outcome::TargetAbsent(row),
    }
}

/// redeploy (pure): the destination when every division stands there or moves there (its path's end, else its march
/// target), else each division's (stands, moving_to); a division not read is null.
pub(super) fn redeploy_value(
    ids: &[String],
    province: i64,
    at: &BTreeMap<String, Option<i32>>,
    heading: &BTreeMap<String, i32>,
    ends: &BTreeMap<String, i32>,
) -> Value {
    let to = |id: &String| {
        ends.get(id)
            .or_else(|| heading.get(id))
            .copied()
            .filter(|p| *p > 0)
    };
    let there = |id: &String| {
        at.get(id).copied().flatten().map(i64::from) == Some(province)
            || to(id).map(i64::from) == Some(province)
    };
    if !ids.is_empty() && ids.iter().all(there) {
        return json!(province);
    }
    json!(ids.iter().map(|id| json!({"division": id, "stands": at.get(id).copied().flatten(), "moving_to": to(id)})).collect::<Vec<_>>())
}

fn redeploy_now(process: &dyn crate::platform::Process, a: &Ask) -> Result<Option<Value>> {
    let p = a.want.as_i64().unwrap_or_default();
    let (at, heading, ends) = super::ui::read(process, |r, i| {
        Ok((
            super::armies::division_provinces(r, i)?,
            super::armies::division_headings(r, i)?,
            super::armies::division_path_ends(r, i).unwrap_or_default(),
        ))
    })?;
    if !a.ids.iter().all(|id| at.contains_key(id)) {
        return Ok(None);
    }
    Ok(Some(redeploy_value(&a.ids, p, &at, &heading, &ends)))
}

/// railway guns (pure): the target (province or army name) when every gun reads it, else each gun's row.
pub(super) fn railgun_value(ids: &[String], want: &Value, rows: &BTreeMap<String, Value>) -> Value {
    let hit = |id: &String| {
        rows.get(id).is_some_and(|r| {
            if want.is_i64() {
                r["stands"] == *want || r["moving_to"] == *want
            } else {
                r["army"] == *want
            }
        })
    };
    if !ids.is_empty() && ids.iter().all(hit) {
        return want.clone();
    }
    json!(ids
        .iter()
        .map(|id| rows
            .get(id)
            .cloned()
            .unwrap_or(json!({"gun": id, "found": false})))
        .collect::<Vec<_>>())
}

/// Every own railway gun as a row {gun, stands, moving_to, army}, by id.
fn railgun_rows(process: &dyn crate::platform::Process) -> Result<BTreeMap<String, Value>> {
    super::ui::read(process, |r, i| {
        let guns = super::armies::railway_guns(r, i)?;
        let armies = super::armies::railgun_armies(r, i).unwrap_or_default();
        Ok(guns
            .into_iter()
            .map(|(_, id, at, end, list)| {
                let army = match list {
                    0 => Value::Null,
                    l => armies
                        .get(&l)
                        .map(|a| json!(a.1))
                        .unwrap_or(json!("(not an own army)")),
                };
                (
                    id.clone(),
                    json!({"gun": id, "stands": at, "moving_to": end, "army": army}),
                )
            })
            .collect())
    })
}

/// The game's own value for the asked target now (None: not read).
fn read_now(
    process: &dyn crate::platform::Process,
    ch: Option<&mut super::inproc::Channel>,
    a: &Ask,
) -> Result<Option<Value>> {
    if a.op == "typed_land.redeploy" {
        return redeploy_now(process, a);
    }
    if a.op.starts_with("typed_land.railgun") {
        let rows = railgun_rows(process)?;
        if !a.ids.iter().all(|id| rows.contains_key(id)) {
            return Ok(None);
        }
        return Ok(Some(railgun_value(&a.ids, &a.want, &rows)));
    }
    let ch =
        ch.ok_or_else(|| Error::new("in_process_unavailable", "the typed_land read is gone"))?;
    let vals = match a.op {
        "typed_land.tactic" => land_read(ch, a.op, &[])?,
        _ => land_read(ch, a.op, &a.objs)?,
    };
    Ok(vals.first().and_then(|v| {
        if a.op == "typed_land.scorched" {
            v.as_i64().map(|x| json!(x))
        } else {
            v["name"].as_str().map(|n| json!(n))
        }
    }))
}

fn general_address(process: &dyn crate::platform::Process, name: &str) -> Result<u64> {
    super::units::snapshot(process, |r, i| super::units::leader_address(r, i, name))
}

pub(super) fn act(
    args: &Map<String, Value>,
    process: &(dyn crate::platform::Process + Send + Sync),
    guard: &mut super::Guard,
    authority: &super::InputAuthority,
    actions: &mut super::journal::GameJournal,
) -> Result<Value> {
    super::allowed(
        args,
        &[
            "action",
            "state",
            "on",
            "tactic",
            "general",
            "divisions",
            "province",
            "guns",
            "army",
            "request_id",
            "lease_token",
        ],
    )?;
    let mut rd = land_channel().ok_or_else(|| Error::new("not_yet_built", "hoi4_land_special needs the in-process module with its typed_land read-backs (there is no mouse path); nothing was sent"))?;
    let mut c = ActCtx::default();
    if let Some(id) = args.get("state").and_then(Value::as_i64) {
        let id = i32::try_from(id)
            .ok()
            .filter(|v| (1..4096).contains(v))
            .ok_or_else(|| Error::new("invalid_arguments", "state: a state id 1..4095"))?;
        c.state = Some(super::ui::read(process, |r, i| state_address(r, i, id))?);
    }
    if args.contains_key("tactic") {
        if let Ok((t, none)) = tactic_rows(&mut rd) {
            c.tactics = t;
            c.none_tactic = none;
        }
    }
    if let Some(g) = args.get("general").and_then(Value::as_str) {
        c.general = Some(general_address(process, g)?);
    }
    if let Some(list) = args.get("divisions").and_then(Value::as_array) {
        let ids: Vec<String> = list
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect();
        if ids.len() != list.len() || ids.is_empty() || ids.len() > 32 {
            return Err(Error::new(
                "invalid_arguments",
                "divisions: 1..32 own division ids (hoi4_armies lists them)",
            ));
        }
        let ptrs = super::ui::read(process, |r, i| super::armies::division_ptrs(r, i, &ids))
            .map_err(|e| {
                Error::new("target_unknown", format!("{}; nothing was sent", e.message))
            })?;
        c.divisions = ids.into_iter().zip(ptrs).collect();
    }
    if let Some(list) = args.get("guns").and_then(Value::as_array) {
        let ids: Vec<String> = list
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect();
        let found = super::ui::read(process, super::armies::railway_guns)?;
        let mut guns = Vec::new();
        for id in &ids {
            let g = found.iter().find(|g| &g.1 == id).ok_or_else(|| {
                Error::new(
                    "target_unknown",
                    format!(
                        "{id} is none of our railway guns ({}); nothing was sent",
                        found
                            .iter()
                            .map(|g| g.1.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                )
            })?;
            guns.push((id.clone(), g.0));
        }
        c.guns = guns;
    }
    if let Some(name) = args.get("army").and_then(Value::as_str) {
        let g = super::ui::read(process, |r, i| super::armies::group_address(r, i, name)).map_err(
            |e| Error::new("target_unknown", format!("{}; nothing was sent", e.message)),
        )?;
        c.army = Some((g, name.to_string()));
    }
    let cell = std::cell::RefCell::new(&mut rd);
    let a = ask(args, &c, &|a| {
        read_now(process, Some(&mut **cell.borrow_mut()), a)
            .ok()
            .flatten()
    })?;
    let Some(mut ch) = super::inproc::route("typed_land") else {
        return Err(Error::new("not_yet_built", "hoi4_land_special posts only through the in-process module's typed_land family (HOI4_BACKEND=inprocess with typed_land opted in, until S-TYPED passes); nothing was sent"));
    };
    let req = super::inproc_units::request(a.op, &a.objs, &[], &a.vals, a.obj2)?;
    let id = super::string(args, "request_id")?;
    let token = super::string(args, "lease_token")?;
    let epoch = guard.observe(process)?.epoch;
    authority.authorize(token, &epoch)?;
    let what = json!({"kind":"land_special","action":a.action,"state":args.get("state"),"on":args.get("on"),
        "tactic":args.get("tactic"),"general":args.get("general"),"divisions":args.get("divisions"),"province":args.get("province"),"guns":args.get("guns"),"army":args.get("army")});
    let mut reply = Value::Null;
    let refused = std::cell::Cell::new(false);
    let ask2 = a.clone();
    let mut settle = || -> Result<super::journal::Outcome> {
        if refused.get() {
            return Ok(super::journal::Outcome::Unchanged(
                json!({"refused_by_game_check": true}),
            ));
        }
        let mut c = land_channel();
        Ok(settled(&ask2, read_now(process, c.as_mut(), &ask2)?))
    };
    let mut dispatch = || {
        authority.authorize(token, &epoch)?;
        let body = ch.post_raw(req.clone())?;
        match super::inproc_units::routed(body, "this now (the game's own check)") {
            super::inproc::Routed::Done(body) => {
                reply = body;
                Ok(())
            }
            super::inproc::Routed::Refused(what) => {
                refused.set(true);
                Err(super::inproc::refused_error(&what))
            }
            super::inproc::Routed::Gui => Err(Error::new("in_process_unavailable", "the module did not post it (see its log); there is no mouse path, so nothing was sent")),
        }
    };
    let receipt = actions.execute(id, &epoch, what, &mut settle, &mut dispatch)?;
    Ok(json!({"receipt": receipt, "in_process": reply}))
}

/// The scorched-earth section: each asked state, whether the player has scorched it (module read), and the cost define.
fn scorched_section(process: &dyn crate::platform::Process, states: &[i32]) -> Result<Value> {
    let dir = super::mgmt::game_dir(process)?;
    let cost = define(
        &super::volunteers::define_texts(&dir),
        "SCORCHED_EARTH_STATE_COST",
    );
    let mut out =
        json!({"cost_political_power": cost, "source": "NPolitics.SCORCHED_EARTH_STATE_COST"});
    let Some(mut ch) = land_channel() else {
        out["unavailable"] = json!(
            "the in-process module is not loaded or has no typed_land read-backs on this build"
        );
        return Ok(out);
    };
    let addrs: Vec<(i32, Result<u64>)> = states
        .iter()
        .map(|s| (*s, super::ui::read(process, |r, i| state_address(r, i, *s))))
        .collect();
    let ok: Vec<u64> = addrs
        .iter()
        .filter_map(|(_, a)| a.as_ref().ok().copied())
        .collect();
    let vals = if ok.is_empty() {
        Ok(Vec::new())
    } else {
        land_read(&mut ch, "typed_land.scorched", &ok)
    };
    match vals {
        Ok(v) => {
            let mut k = 0;
            out["states"] = json!(addrs.iter().map(|(s, a)| match a {
                Ok(_) => { let r = json!({"state": s, "scorched": v.get(k).and_then(Value::as_i64).map(|x| x == 1)}); k += 1; r }
                Err(e) => json!({"state": s, "scorched": null, "why": e.message}),
            }).collect::<Vec<_>>());
        }
        Err(e) => out["unavailable"] = json!(e.message),
    }
    Ok(out)
}

/// The tactics section: the running game's tactics, the country's preferred one and each named general's.
fn tactics_section(process: &dyn crate::platform::Process, generals: &[String]) -> Result<Value> {
    let Some(mut ch) = land_channel() else {
        return Ok(
            json!({"unavailable": "the in-process module is not loaded or has no typed_land read-backs on this build"}),
        );
    };
    let mut out = json!({});
    out["tactics"] = match tactic_rows(&mut ch) {
        Ok((t, none)) => {
            out["none_tactic"] = json!(none);
            json!(t.iter().map(|x| x.0.clone()).collect::<Vec<_>>())
        }
        Err(e) => json!({"unavailable": e.message}),
    };
    // the game's rule for a general's choice (0x101955c20): skill at least this define, and no tactic chosen yet
    out["general_skill_required"] =
        json!(super::mgmt::game_dir(process).ok().and_then(|d| define(
            &super::volunteers::define_texts(&d),
            "PREFERRED_TACTIC_CHARACTER_SKILL_LEVEL_REQUIRED"
        )));
    out["country_tactic"] = match land_read(&mut ch, "typed_land.tactic", &[]) {
        Ok(v) => v.first().map(|x| x["name"].clone()).unwrap_or(Value::Null),
        Err(e) => json!({"unavailable": e.message}),
    };
    let mut rows = Vec::new();
    for g in generals {
        let row = match general_address(process, g)
            .and_then(|a| land_read(&mut ch, "typed_land.leader_tactic", &[a]))
        {
            Ok(v) => {
                json!({"general": g, "tactic": v.first().map(|x| x["name"].clone()).unwrap_or(Value::Null)})
            }
            Err(e) => json!({"general": g, "tactic": null, "why": e.message}),
        };
        rows.push(row);
    }
    if !generals.is_empty() {
        out["generals"] = json!(rows);
    }
    Ok(out)
}

fn int(args: &Map<String, Value>, key: &str, lo: i64, hi: i64) -> Result<i32> {
    args.get(key)
        .and_then(Value::as_i64)
        .filter(|v| (lo..=hi).contains(v))
        .map(|v| v as i32)
        .ok_or_else(|| Error::new("invalid_arguments", format!("{key}: an integer {lo}..{hi}")))
}

pub(super) fn call(
    process: &dyn crate::platform::Process,
    args: &Map<String, Value>,
) -> Result<Value> {
    super::allowed(
        args,
        &[
            "section",
            "army",
            "from_state",
            "target_province",
            "states",
            "generals",
        ],
    )?;
    match args
        .get("section")
        .and_then(Value::as_str)
        .unwrap_or("paradrop")
    {
        "paradrop" => {
            let army = args
                .get("army")
                .and_then(Value::as_str)
                .filter(|a| !a.is_empty() && a.len() <= 128)
                .ok_or_else(|| {
                    Error::new(
                        "invalid_arguments",
                        "army: the own army whose paratroopers drop",
                    )
                })?;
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
        "scorched_earth" => {
            let states: Vec<i32> = args
                .get("states")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_i64)
                        .filter(|v| (1..4096).contains(v))
                        .map(|v| v as i32)
                        .collect()
                })
                .unwrap_or_default();
            if states.is_empty() || states.len() > 32 {
                return Err(Error::new("invalid_arguments", "states: 1..32 state ids"));
            }
            Ok(json!({"scorched_earth": scorched_section(process, &states)?}))
        }
        "tactics" => {
            let generals: Vec<String> = args
                .get("generals")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .filter(|g| !g.is_empty() && g.len() <= 128)
                        .map(String::from)
                        .collect()
                })
                .unwrap_or_default();
            if generals.len() > 16 {
                return Err(Error::new(
                    "invalid_arguments",
                    "generals: at most 16 names",
                ));
            }
            Ok(json!({"tactics": tactics_section(process, &generals)?}))
        }
        "railway_guns" => {
            Ok(json!({"railway_guns": railgun_rows(process)?.into_values().collect::<Vec<_>>()}))
        }
        s => Err(Error::new(
            "invalid_arguments",
            format!("section {s:?}: one of paradrop, scorched_earth, tactics, railway_guns"),
        )),
    }
}

pub(super) fn tools() -> Vec<Value> {
    vec![
        json!({"name": TOOL, "description": "Read-only: land specials and strategic weapons as the player sees them. section paradrop (army, from_state = the departure air base's state, target_province): the paradrop pre-flight, every check the game's own paradrop asks, before any order is drawn: transports (idle wings at the base whose equipment allows the paradrop mission, from common/units/equipment; planes against NAir.MIN_PLANE_COUNT_PARADROP; busy transports listed with their missions), range (flat-map distance of the drop against the longest idle transport range), air_superiority (the player's own region bar in each strategic region crossed, estimated along the straight line, against NCountry.PARADROP_AIR_SUPERIORITY_RATIO; a region without air activity is not judged), divisions_at_base (only divisions standing at the base province count; the order marches the rest there), drop_province_enemy_held, preparation (the game's, after the order). status is the drop's read-back: the army's paradrop orders (id, executing, divisions), divisions at_base, landed (standing in the drop province) and in_transit_or_air. Each check carries ok/have/need and a remedy; blocking lists what stops the drop now, order_blocking what hoi4_paradrop refuses before posting; ready_to_drop when nothing blocks. section scorched_earth (states: 1..32 state ids): whether we have scorched each (the game's own list, in-process module), and the political power each costs (NPolitics.SCORCHED_EARTH_STATE_COST). section tactics (generals: optional names): the combat tactics the running game defines (its own tactic database, mods alike), the country's preferred tactic and each named general's; none_tactic names the game's null tactic (no preferred tactic: action tactic with it clears the country's), general_skill_required the define a general's skill must reach to choose. section railway_guns: every own railway gun (id, the province it stands in, where it moves, its army). Pure read; no lease.",
        "inputSchema": {"type":"object","properties":{"section":{"type":"string","enum":["paradrop","scorched_earth","tactics","railway_guns"]},"army":{"type":"string","maxLength":128},
            "from_state":{"type":"integer","minimum":1,"maximum":4095},"target_province":{"type":"integer","minimum":1,"maximum":100000},
            "states":{"type":"array","items":{"type":"integer","minimum":1,"maximum":4095},"maxItems":32},
            "generals":{"type":"array","items":{"type":"string","maxLength":128},"maxItems":16}},
            "additionalProperties":false}}),
        json!({"name": ACT, "description": "Act on a land special with the game's own command (the button's), through the in-process module's typed_land family (HOI4_BACKEND=inprocess with typed_land opted in until S-TYPED passes; there is no mouse path, otherwise not_yet_built and nothing is sent). action scorched_earth (state, on): the state view's scorched-earth toggle on an own controlled state (costs political power when set). action tactic (tactic): the country's preferred combat tactic. action general_tactic (general, tactic): one own general's preferred tactic; the game lets a general choose once (only while he has none, skill at general_skill_required), so a general who already chose is refused action_disabled and none_tactic is refused for a general. action redeploy (divisions: 1..32 own division ids as hoi4_armies lists them, province): strategic redeployment, the unit card's redeploy mode and a right click on the province, one command per division as the game posts it; verified when every division marches there (its movement path ends there) or stands there. action railway_gun_order (guns: own railway gun ids from section railway_guns, province): the guns move there, ONE command as with the guns selected; verified the same way. action railway_gun_assign (guns, army): the guns join an own army (the army card's railway-gun assignment); verified when each gun reads that army. Tactic keys come from the running game's own tactic list (hoi4_land_specials section tactics). Typed refusals before any post: target_unknown (lists the tactics), definition_unavailable, nothing_to_change (the game already reads it), action_disabled, invalid_arguments; the game's own check decides the rest (refused_by_game_check: e.g. not enough political power, a state we do not control). Journalled; verified from the game's own value after the command (the scorched list, the stored tactic).",
            "inputSchema": {"type":"object","properties":{"action":{"type":"string","enum":ACTIONS},"state":{"type":"integer","minimum":1,"maximum":4095},
                "on":{"type":"boolean"},"tactic":{"type":"string","maxLength":96},"general":{"type":"string","maxLength":128},
                "divisions":{"type":"array","items":{"type":"string","maxLength":64},"minItems":1,"maxItems":32},"province":{"type":"integer","minimum":1,"maximum":100000},
                "guns":{"type":"array","items":{"type":"string","maxLength":64},"minItems":1,"maxItems":32},"army":{"type":"string","maxLength":128},
                "request_id":{"type":"string"},"lease_token":{"type":"string"}},
                "required":["action","request_id","lease_token"],"additionalProperties":false}}),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(id: i32, state: i32, province: i32) -> Base {
        Base {
            id,
            state: Some(state),
            province,
            capacity: 400,
            region_id: Some(7),
            address: 0,
            region_address: 0,
        }
    }
    fn wing(name: &str, eq: &str, base: i32, planes: i32, mission: i32, range: f64) -> Wing {
        Wing {
            name: name.into(),
            equipment: eq.into(),
            base_id: base,
            planes,
            mission_mask: mission,
            range_km: Some(range),
            ..Wing::default()
        }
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
            wings: vec![
                wing("T1", "transport_plane_equipment_1", 3, 50, 0, 700.0),
                wing("T2", "transport_plane_equipment_1", 3, 50, 4, 700.0),
                wing("F1", "fighter_equipment_1", 3, 100, 0, 1000.0),
            ],
            capable: ["transport_plane_equipment_1".to_string()]
                .into_iter()
                .collect(),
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
        v["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["check"] == name)
            .unwrap()
    }

    #[test]
    fn the_paradrop_equipment_comes_from_the_files_through_the_archetype() {
        let t = "equipments = { transport_plane_equipment = { allow_mission_type = { paradrop air_supply } is_archetype = yes }
            transport_plane_equipment_1 = { archetype = transport_plane_equipment }
            fighter_equipment = { allow_mission_type = { air_superiority } } fighter_equipment_1 = { archetype = fighter_equipment }
            mothership = { allow_mission_type = training } }";
        let s = equipment_allowing(&script::parse(t), "paradrop");
        assert!(
            s.contains("transport_plane_equipment_1") && s.contains("transport_plane_equipment")
        );
        assert!(!s.contains("fighter_equipment_1") && !s.contains("mothership"));
        assert!(equipment_allowing(&script::parse(t), "training").contains("mothership"));
    }

    #[test]
    fn a_ready_drop_passes_every_check() {
        let v = preflight(&pre());
        assert_eq!(
            check(&v, "transports")["have"],
            50,
            "the wing on a mission and the fighter do not count"
        );
        assert_eq!(check(&v, "transports")["busy_wings"][0]["wing"], "T2");
        assert_eq!(v["distance_km"], 490.0);
        assert_eq!(check(&v, "range")["ok"], true);
        assert_eq!(
            check(&v, "air_superiority")["regions"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            check(&v, "air_superiority")["ok"],
            true,
            "region 7 has no bar, region 8 75% >= 70%"
        );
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
        assert_eq!(
            v["order_blocking"],
            json!(["transports_short", "out_of_range"])
        );
        assert_eq!(
            v["blocking"],
            json!([
                "transports_short",
                "out_of_range",
                "air_superiority_low",
                "divisions_not_at_base",
                "target_not_enemy"
            ])
        );
        assert!(check(&v, "transports")["remedy"]
            .as_str()
            .unwrap()
            .contains("free the busy"));
        assert!(check(&v, "air_superiority")["remedy"]
            .as_str()
            .unwrap()
            .contains("[8]"));
        assert_eq!(v["ready_to_drop"], false);
        let mut p = pre();
        p.capable.clear();
        assert_eq!(
            check(&preflight(&p), "transports")["ok"],
            Value::Null,
            "unread files never refuse"
        );
        let mut p = pre();
        p.from_state = 9;
        assert_eq!(preflight(&p)["order_blocking"], json!(["air_base_unknown"]));
    }

    #[test]
    fn the_status_reads_the_order_and_where_the_divisions_stand() {
        let d = vec![
            ("a".to_string(), Some(9)),
            ("b".to_string(), None),
            ("c".to_string(), Some(2)),
        ];
        let v = status(&[(2, 5, true, 3), (4, 162, true, 2)], &d, Some(2), Some(9));
        assert_eq!(
            v["paradrop_orders"],
            json!([{"id":162,"executing":true,"divisions":2}])
        );
        assert_eq!(
            (
                v["at_base"].clone(),
                v["landed"].clone(),
                v["in_transit_or_air"].clone()
            ),
            (json!(1), json!(1), json!(1))
        );
    }

    fn actx() -> ActCtx {
        ActCtx {
            state: Some(0x5000),
            tactics: vec![("blitz".into(), 9000), ("ambush".into(), 9100)],
            general: Some(0x7000),
            divisions: vec![("a:1".into(), 0x6000), ("a:2".into(), 0x6100)],
            guns: vec![("g:1".into(), 0x8000)],
            army: Some((0x8800, "Army A".into())),
            none_tactic: None,
        }
    }
    fn a(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    /// live J3 (10 Dec): the country's tactic could not go back to "none" (the game's null tactic was not in the list),
    /// and a general's tactic was posted where the game's own rule refuses it (a general chooses once; none is no choice)
    #[test]
    fn the_null_tactic_clears_the_country_and_a_general_chooses_once() {
        let c = ActCtx {
            tactics: vec![
                ("blitz".into(), 9000),
                ("ambush".into(), 9100),
                ("nullT".into(), 9200),
            ],
            none_tactic: Some("nullT".into()),
            ..actx()
        };
        let none = |_: &Ask| None;
        let back = ask(&a(json!({"action":"tactic","tactic":"nullT"})), &c, &none).unwrap();
        assert_eq!(
            (back.objs.clone(), back.want.clone()),
            (vec![9200], json!("nullT"))
        );
        let g = ask(
            &a(json!({"action":"general_tactic","general":"Rommel","tactic":"nullT"})),
            &c,
            &none,
        );
        assert_eq!(g.unwrap_err().code, "invalid_arguments");
        let chosen = |_: &Ask| Some(json!("ambush"));
        let g = ask(
            &a(json!({"action":"general_tactic","general":"Rommel","tactic":"blitz"})),
            &c,
            &chosen,
        );
        assert_eq!(g.unwrap_err().code, "action_disabled");
        let unset = |_: &Ask| Some(json!("nullT"));
        assert!(ask(
            &a(json!({"action":"general_tactic","general":"Rommel","tactic":"blitz"})),
            &c,
            &unset
        )
        .is_ok());
    }

    #[test]
    fn every_land_special_is_validated_before_anything_is_sent() {
        let none = |_: &Ask| None;
        let s = ask(
            &a(json!({"action":"scorched_earth","state":64,"on":true})),
            &actx(),
            &none,
        )
        .unwrap();
        assert_eq!(
            (s.op, s.objs.clone(), s.vals.clone(), s.want.clone()),
            ("typed_land.scorched", vec![0x5000], vec![1], json!(1))
        );
        let t = ask(
            &a(json!({"action":"tactic","tactic":"ambush"})),
            &actx(),
            &none,
        )
        .unwrap();
        assert_eq!(
            (t.op, t.objs.clone(), t.want.clone()),
            ("typed_land.tactic", vec![9100], json!("ambush"))
        );
        let g = ask(
            &a(json!({"action":"general_tactic","general":"Rommel","tactic":"blitz"})),
            &actx(),
            &none,
        )
        .unwrap();
        assert_eq!(
            (g.op, g.objs.clone(), g.obj2),
            ("typed_land.leader_tactic", vec![0x7000], Some(9000))
        );
        assert_eq!(
            ask(
                &a(json!({"action":"tactic","tactic":"charge"})),
                &actx(),
                &none
            )
            .unwrap_err()
            .code,
            "target_unknown"
        );
        let empty = ActCtx {
            tactics: vec![],
            ..actx()
        };
        assert_eq!(
            ask(
                &a(json!({"action":"tactic","tactic":"blitz"})),
                &empty,
                &none
            )
            .unwrap_err()
            .code,
            "definition_unavailable"
        );
        assert_eq!(
            ask(
                &a(json!({"action":"scorched_earth","state":64})),
                &actx(),
                &none
            )
            .unwrap_err()
            .code,
            "invalid_arguments"
        );
        assert_eq!(
            ask(&a(json!({"action":"nuke"})), &actx(), &none)
                .unwrap_err()
                .code,
            "invalid_arguments"
        );
        let same = |_: &Ask| Some(json!("blitz"));
        assert_eq!(
            ask(
                &a(json!({"action":"tactic","tactic":"blitz"})),
                &actx(),
                &same
            )
            .unwrap_err()
            .code,
            "nothing_to_change"
        );
    }

    #[test]
    fn a_redeployment_names_own_divisions_and_a_province_and_reads_their_march() {
        let none = |_: &Ask| None;
        let r = ask(
            &a(json!({"action":"redeploy","divisions":["a:1","a:2"],"province":3000})),
            &actx(),
            &none,
        )
        .unwrap();
        assert_eq!(
            (r.op, r.objs.clone(), r.ids.clone(), r.vals.clone()),
            (
                "typed_land.redeploy",
                vec![0x6000, 0x6100],
                vec!["a:1".to_string(), "a:2".to_string()],
                vec![3000, 0, 2]
            )
        );
        assert_eq!(
            ask(
                &a(json!({"action":"redeploy","divisions":["a:1"]})),
                &actx(),
                &none
            )
            .unwrap_err()
            .code,
            "invalid_arguments"
        );
        let nodiv = ActCtx {
            divisions: vec![],
            ..actx()
        };
        assert_eq!(
            ask(
                &a(json!({"action":"redeploy","province":3000})),
                &nodiv,
                &none
            )
            .unwrap_err()
            .code,
            "invalid_arguments"
        );
        let ids = r.ids.clone();
        let at: BTreeMap<String, Option<i32>> =
            [("a:1".to_string(), Some(10)), ("a:2".to_string(), None)].into();
        let heading: BTreeMap<String, i32> =
            [("a:1".to_string(), 3000), ("a:2".to_string(), 0)].into();
        let mut ends: BTreeMap<String, i32> = BTreeMap::new();
        let v = redeploy_value(&ids, 3000, &at, &heading, &ends);
        assert_eq!(v[1]["moving_to"], Value::Null, "{v}");
        ends.insert("a:2".into(), 3000);
        assert_eq!(
            redeploy_value(&ids, 3000, &at, &heading, &ends),
            json!(3000)
        );
        let arrived: BTreeMap<String, Option<i32>> = [
            ("a:1".to_string(), Some(3000)),
            ("a:2".to_string(), Some(3000)),
        ]
        .into();
        assert_eq!(
            redeploy_value(&ids, 3000, &arrived, &BTreeMap::new(), &BTreeMap::new()),
            json!(3000)
        );
        let same = |_: &Ask| Some(json!(3000));
        assert_eq!(
            ask(
                &a(json!({"action":"redeploy","divisions":["a:1","a:2"],"province":3000})),
                &actx(),
                &same
            )
            .unwrap_err()
            .code,
            "nothing_to_change"
        );
    }

    #[test]
    fn an_ability_counts_as_started_only_when_a_new_entry_appears() {
        let before = vec![(0xa1, 0x10)];
        assert_eq!(abilities_started(&before, &before, &[0x20]), None);
        let after = vec![(0xa1, 0x10), (0xa2, 0x20)];
        assert_eq!(
            abilities_started(&before, &after, &[0x20]).unwrap()["naming_the_leaders"],
            json!(1)
        );
        let other = vec![(0xa1, 0x10), (0xa2, 0x99)];
        assert_eq!(
            abilities_started(&before, &other, &[0x20]).unwrap()["started"],
            json!(1)
        );
        assert_eq!(abilities_started(&before, &other, &[0x20, 0x30]), None);
    }

    #[test]
    fn railway_guns_move_and_join_an_army_read_back_per_gun() {
        let none = |_: &Ask| None;
        let o = ask(
            &a(json!({"action":"railway_gun_order","guns":["g:1"],"province":700})),
            &actx(),
            &none,
        )
        .unwrap();
        assert_eq!(
            (o.op, o.objs.clone(), o.vals.clone(), o.want.clone()),
            (
                "typed_land.railgun_order",
                vec![0x8000],
                vec![700],
                json!(700)
            )
        );
        let s = ask(
            &a(json!({"action":"railway_gun_assign","guns":["g:1"],"army":"Army A"})),
            &actx(),
            &none,
        )
        .unwrap();
        assert_eq!(
            (s.op, s.obj2, s.want.clone()),
            ("typed_land.railgun_assign", Some(0x8800), json!("Army A"))
        );
        let noguns = ActCtx {
            guns: vec![],
            ..actx()
        };
        assert_eq!(
            ask(
                &a(json!({"action":"railway_gun_order","province":700})),
                &noguns,
                &none
            )
            .unwrap_err()
            .code,
            "invalid_arguments"
        );
        let ids = vec!["g:1".to_string()];
        let mut rows: BTreeMap<String, Value> = [(
            "g:1".to_string(),
            json!({"gun":"g:1","stands":5,"moving_to":null,"army":null}),
        )]
        .into();
        assert_eq!(
            railgun_value(&ids, &json!(700), &rows)[0]["stands"],
            json!(5)
        );
        rows.insert(
            "g:1".into(),
            json!({"gun":"g:1","stands":5,"moving_to":700,"army":"Army A"}),
        );
        assert_eq!(railgun_value(&ids, &json!(700), &rows), json!(700));
        assert_eq!(
            railgun_value(&ids, &json!("Army A"), &rows),
            json!("Army A")
        );
        assert_eq!(
            railgun_value(&ids, &json!("Army B"), &rows)[0]["army"],
            json!("Army A")
        );
    }

    #[test]
    fn the_read_back_proves_the_land_special() {
        use super::super::journal::Outcome;
        let s = ask(
            &a(json!({"action":"scorched_earth","state":64,"on":false})),
            &actx(),
            &|_| None,
        )
        .unwrap();
        assert!(matches!(settled(&s, Some(json!(0))), Outcome::Reached(_)));
        assert!(matches!(settled(&s, Some(json!(1))), Outcome::Unknown));
        assert!(matches!(settled(&s, None), Outcome::TargetAbsent(_)));
        assert_eq!(
            tools()[1]["inputSchema"]["properties"]["action"]["enum"],
            json!(ACTIONS)
        );
    }

    #[test]
    fn defines_come_from_the_texts_and_a_later_file_wins() {
        let t = vec!["NAir = { MIN_PLANE_COUNT_PARADROP = 50, -- MIN_PLANE_COUNT_PARADROP = 9\n X_MIN_PLANE_COUNT_PARADROP = 7 }".to_string(), "NDefines.NAir.MIN_PLANE_COUNT_PARADROP = 20".to_string()];
        assert_eq!(define(&t, "MIN_PLANE_COUNT_PARADROP"), Some(20.0));
        assert_eq!(define(&t[..1], "MIN_PLANE_COUNT_PARADROP"), Some(50.0));
    }
}
