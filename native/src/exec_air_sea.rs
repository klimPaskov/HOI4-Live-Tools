//! AIR WITHOUT A LAND FRONT (pure): missions the wings fly where no land operation needs them.
//!
//! An enemy across the sea left every wing standing by ("no axis") through a whole war: the axis
//! came from land operations alone. The candidates here come from the theatre row
//! (`exec_theatre`) and the reads, each with a value:
//! - air superiority over a sea enemy's landing zone (`landing`), while the landing is assessed;
//! - air superiority over an own region where the enemy holds the air (`defend`: the air
//!   regions read, our share below `contest_pct`);
//! - naval strike in a sea region where the enemy's fleets hold dominance (`naval`, times its
//!   share);
//! - port strike over an enemy port region in reach (`port`);
//! - strategic bombing over an enemy region in reach (`strategic`, its states counted).
//!
//! Every bomber mission is escorted: its region also becomes a fighter candidate at the same
//! value, and the bombers fly only when fighters are given that region or our share there is at
//! least `escort_min_pct`. The planes of each kind are split over the land axis (its value:
//! contact states and attacking divisions, times `land_weight`) and the candidates by value, at
//! most `max_regions` candidates a kind, so a wing goes where its value is highest and none
//! idles while a mission of positive value exists. Weights are the plan's `air.sea_axis` keys.
use super::{family, Geo, PlanRow, Wing};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// The plan's weights (`air.sea_axis`).
#[derive(Clone, Debug, PartialEq)]
pub struct Weights {
    pub landing: f64,
    pub defend: f64,
    pub naval: f64,
    pub port: f64,
    pub strategic: f64,
    pub land_weight: f64,
    pub contest_pct: f64,
    pub escort_min_pct: f64,
    pub max_regions: usize,
}

impl Weights {
    pub fn from_plan(plan: &Value) -> Self {
        let k = &plan["air"]["sea_axis"];
        let f = |name: &str, d: f64| k[name].as_f64().unwrap_or(d).max(0.0);
        Weights {
            landing: f("landing", 3.0),
            defend: f("defend", 2.0),
            naval: f("naval", 2.0),
            port: f("port", 1.0),
            strategic: f("strategic", 1.0),
            land_weight: f("land_weight", 1.0),
            contest_pct: f("contest_pct", 50.0),
            escort_min_pct: f("escort_min_pct", 40.0),
            max_regions: k["max_regions"].as_u64().unwrap_or(3).max(1) as usize,
        }
    }
}

/// One candidate mission.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub mission: &'static str,
    pub region: i64,
    pub value: f64,
    /// a state in or by the region (the range estimate)
    pub near: Option<i64>,
    pub why: String,
}

/// The kind of planes a mission takes: fighters, or bombers (naval, tactical, strategic).
pub fn kind_of(mission: &str) -> &'static str {
    match mission {
        "air_superiority" | "interception" => "fighter",
        _ => "bomber",
    }
}

/// Whether a wing flies a candidate's mission: fighters cover; a naval bomber strikes ships and
/// ports; a tactical bomber or close support strikes ports and bombs; a strategic bomber bombs.
pub fn flies(w: &Wing, mission: &str) -> bool {
    let k = family(&w.kind);
    let naval = w.kind.contains("naval_bomber");
    let tactical = w.role == Some("cas");
    let strat = w.role == Some("strategic_bombing");
    match mission {
        "air_superiority" | "interception" => w.role == Some("air_superiority"),
        "naval_strike" => naval,
        "port_strike" => naval || tactical,
        "strategic_bombing" => {
            strat || (tactical && (k.starts_with("medium_plane") || k.contains("tac_bomber")))
        }
        _ => false,
    }
}

/// The inputs: the theatre row, the reads and own regions.
pub struct Inputs<'a> {
    pub theatre: Option<&'a Value>,
    /// hoi4_air_regions
    pub air_regions: Option<&'a Value>,
    /// hoi4_fleets
    pub fleets: Option<&'a Value>,
    pub geo: &'a BTreeMap<i64, Geo>,
    pub own: &'a BTreeSet<i64>,
    /// our share per region (0..100)
    pub sup: &'a BTreeMap<i64, f64>,
}

/// Every candidate with its value (pure), escort rows included.
pub fn candidates(i: &Inputs, w: &Weights) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = Vec::new();
    let enemies: Vec<&Value> = i
        .theatre
        .and_then(|t| t["enemies"].as_array())
        .into_iter()
        .flatten()
        .collect();
    for e in enemies.iter().filter(|e| e["sea"] == json!(true)) {
        let tag = e["tag"].as_str().unwrap_or("");
        let l = &e["landing"];
        let target = l["target"].as_i64();
        for r in l["air_regions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_i64)
        {
            out.push(Candidate {
                mission: "air_superiority",
                region: r,
                value: w.landing,
                near: target,
                why: format!(
                    "the air over the landing zone against {tag} ({})",
                    l["id"].as_str().unwrap_or("")
                ),
            });
        }
        let reach: Vec<i64> = e["air_reach"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_i64)
            .collect();
        for p in e["ports"].as_array().into_iter().flatten() {
            let (Some(r), Some(st)) = (p[0].as_i64(), p[1].as_i64()) else {
                continue;
            };
            if reach.contains(&r) {
                out.push(Candidate {
                    mission: "port_strike",
                    region: r,
                    value: w.port,
                    near: Some(st),
                    why: format!("{tag}'s port in state {st}: its fleet's base"),
                });
            }
        }
        for r in &reach {
            let states = i
                .geo
                .iter()
                .filter(|(_, g)| {
                    g.region == Some(*r)
                        && (g.controller == tag || (g.controller.is_empty() && g.owner == tag))
                })
                .count();
            let near = i
                .geo
                .iter()
                .find(|(_, g)| g.region == Some(*r))
                .map(|(id, _)| *id);
            out.push(Candidate {
                mission: "strategic_bombing",
                region: *r,
                value: w.strategic * states.max(1) as f64,
                near,
                why: format!("{tag}'s industry in region {r} ({states} states)"),
            });
        }
    }
    // the enemy holds the air over our own regions
    let own_regions: BTreeSet<i64> = i
        .own
        .iter()
        .filter_map(|s| i.geo.get(s).and_then(|g| g.region))
        .collect();
    for row in i
        .air_regions
        .and_then(|a| a["air_superiority"].as_array())
        .into_iter()
        .flatten()
        .filter(|r| r["shown"] == json!(true))
    {
        let (Some(r), Some(pct)) = (row["region_id"].as_i64(), row["superiority_pct"].as_f64())
        else {
            continue;
        };
        if own_regions.contains(&r)
            && pct < w.contest_pct
            && row["enemy_air_power"].as_f64().unwrap_or(0.0) > 0.0
        {
            let near = i
                .own
                .iter()
                .copied()
                .find(|s| i.geo.get(s).and_then(|g| g.region) == Some(r));
            out.push(Candidate {
                mission: "air_superiority",
                region: r,
                value: w.defend * (1.0 - pct / 100.0).max(0.1) * 2.0,
                near,
                why: format!("the enemy holds the air over our region {r} ({pct:.0}% ours)"),
            });
        }
    }
    // enemy fleets seen at sea: dominance on their side
    if !enemies.is_empty() {
        for s in i
            .fleets
            .and_then(|f| f["sea_regions"].as_array())
            .into_iter()
            .flatten()
        {
            let Some(r) = s["region_id"].as_i64() else {
                continue;
            };
            // the enemy's share of the dominance: the tooltip's control ratio (own_dominance,
            // 0..1) turned round; enemy_side_dominance is the side's absolute dominance, never a
            // share (read as one, a live 1939 war bed valued one sea region at 50 times the land
            // war and sent 1,189 fighter planes to sea escorts)
            let theirs = match s["own_dominance"].as_f64() {
                Some(own) if s["enemy_side_dominance"].as_f64().unwrap_or(0.0) > 0.0 => {
                    (1.0 - own).clamp(0.0, 1.0)
                }
                _ => 0.0,
            };
            if theirs > 0.0 {
                out.push(Candidate {
                    mission: "naval_strike",
                    region: r,
                    value: w.naval * theirs,
                    near: None,
                    why: format!(
                        "enemy fleets hold {:.0}% of the dominance in sea region {r}",
                        theirs * 100.0
                    ),
                });
            }
        }
    }
    // escort: every bomber region is a fighter region too, unless our share there already covers it
    let escorts: Vec<Candidate> = out
        .iter()
        .filter(|c| {
            kind_of(c.mission) == "bomber"
                && i.sup.get(&c.region).is_none_or(|p| *p < w.escort_min_pct)
        })
        .map(|c| Candidate {
            mission: "air_superiority",
            region: c.region,
            value: c.value,
            near: c.near,
            why: format!("escort for {} over region {}", c.mission, c.region),
        })
        .collect();
    out.extend(escorts);
    // one candidate per (mission, region): the highest value
    out.sort_by(|a, b| {
        b.value
            .total_cmp(&a.value)
            .then(a.region.cmp(&b.region))
            .then(a.mission.cmp(b.mission))
    });
    let mut seen = BTreeSet::new();
    out.retain(|c| seen.insert((c.mission, c.region)));
    out
}

/// The land axis against the candidates: its value to fighters (contact states and attacking
/// divisions) and to bombers (only the regions where close support pays: our attacks fight there
/// under air we hold), and whether the enemy holds the air over a region our attacks fight in
/// (`first`: no fighter leaves the land axis for a candidate then). With a land war on and both
/// sides' power read, `fighter_need` is the fighter planes the land axis takes first (the planes
/// that bring our share over the fought regions to `hold`, by `per_power`, our planes per unit of
/// our power over the axis): the candidates share only the fighters beyond it, each up to the
/// planes its own region's enemy power asks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Land {
    pub fighters: f64,
    pub bombers: f64,
    pub first: bool,
    pub fighter_need: Option<i64>,
    pub per_power: Option<f64>,
    pub hold: f64,
}

impl Land {
    /// The same value to both kinds, no fought region lost, no power read.
    pub fn flat(v: f64) -> Self {
        Land {
            fighters: v,
            bombers: v,
            ..Land::default()
        }
    }

    /// The fighter planes that bring our share over a region whose enemy power is `enemy` to
    /// `hold` (None: no power per plane read).
    pub fn planes_for(&self, enemy: f64) -> Option<i64> {
        let h = self.hold.clamp(0.5, 0.95);
        self.per_power
            .map(|k| (enemy.max(0.0) * h / (1.0 - h) * k).ceil() as i64)
    }
}

/// The air read beyond the candidates: our share per region, both sides' power per region, and
/// the (mission, region) rows whose orders are out and not judged yet (kept ahead of the others:
/// a row whose order has not reached the game is not swapped for the next best).
pub struct AirRead<'a> {
    pub sup: &'a BTreeMap<i64, f64>,
    pub power: &'a BTreeMap<i64, (f64, f64)>,
    pub keep: &'a BTreeSet<(String, i64)>,
}

/// The rows the wings fly (pure): per kind the planes of the wings that fly a candidate, split
/// between the land axis (`land_value`) and the best `max_regions` candidates by value; a bomber
/// row only where fighters fly too or our share covers it. Returns the rows and a record of the
/// choice (candidates taken and left, with values).
pub fn rows(
    cands: &[Candidate],
    wings: &[Wing],
    taken: &[PlanRow],
    land: Land,
    air: &AirRead,
    w: &Weights,
) -> (Vec<PlanRow>, Value) {
    let sup = air.sup;
    let busy: BTreeSet<(&str, i64)> = taken.iter().map(|r| (r.mission, r.region)).collect();
    let mut out: Vec<PlanRow> = Vec::new();
    let mut chosen = Vec::new();
    let mut left = Vec::new();
    for kind in ["fighter", "bomber"] {
        let mut mine: Vec<&Candidate> = cands
            .iter()
            .filter(|c| kind_of(c.mission) == kind && !busy.contains(&(c.mission, c.region)))
            .filter(|c| wings.iter().any(|x| !x.attached && flies(x, c.mission)))
            .collect();
        // a row whose order is out keeps its place (a live 1939 war bed: one wing's row flipped
        // between sea regions 1, 8, 2 and 3 every decision while none of its orders posted)
        mine.sort_by_key(|c| !air.keep.contains(&(c.mission.to_string(), c.region)));
        // the air over our attacks first: while the enemy holds it, no fighter flies elsewhere
        if kind == "fighter" && land.first {
            for c in &mine {
                left.push(json!({"mission": c.mission, "region": c.region, "value": c.value, "why": "the enemy holds the air over a region our attacks fight in: the fighters fly the land axis first"}));
            }
            continue;
        }
        let land_value = if kind == "fighter" {
            land.fighters
        } else {
            land.bombers
        };
        let (best, rest) = mine.split_at(mine.len().min(w.max_regions));
        for c in rest {
            left.push(json!({"mission": c.mission, "region": c.region, "value": c.value, "why": "below the best candidates of its kind"}));
        }
        // fighters with a land war on and the power read: the land axis takes its need first,
        // the candidates share the rest by value, each up to the planes its region's enemy power
        // asks (a live 1939 war bed: weights sent about 320 fighter planes to defend a sea region
        // while the land axis fought under the enemy's air)
        let need = if kind == "fighter" {
            land.fighter_need
        } else {
            None
        };
        let total: f64 = best.iter().map(|c| c.value).sum::<f64>()
            + if need.is_some() {
                0.0
            } else {
                land_value * w.land_weight
            };
        let kind_planes: i64 = wings
            .iter()
            .filter(|x| {
                !x.attached
                    && cands
                        .iter()
                        .any(|c| kind_of(c.mission) == kind && flies(x, c.mission))
            })
            .map(|x| x.planes.max(1))
            .sum();
        let beyond = need.map(|n| (kind_planes - n).max(0));
        let mut pool = beyond;
        for c in best {
            if kind == "bomber" {
                let covered = sup.get(&c.region).is_some_and(|p| *p >= w.escort_min_pct)
                    || busy.contains(&("air_superiority", c.region))
                    || out
                        .iter()
                        .any(|r| r.mission == "air_superiority" && r.region == c.region);
                if !covered {
                    left.push(json!({"mission": c.mission, "region": c.region, "value": c.value, "why": "unescorted: no fighters over it and our share is short"}));
                    continue;
                }
            }
            let planes: i64 = wings
                .iter()
                .filter(|x| !x.attached && flies(x, c.mission))
                .map(|x| x.planes.max(1))
                .sum();
            let share = if total > 0.0 { c.value / total } else { 0.0 };
            let asks = air
                .power
                .get(&c.region)
                .and_then(|(_, e)| land.planes_for(*e))
                .map(|p| p.max(1));
            let n = match pool {
                Some(room) => {
                    let n = ((beyond.unwrap_or(0) as f64 * share).ceil() as i64)
                        .min(asks.unwrap_or(i64::MAX))
                        .min(room);
                    pool = Some(room - n.max(0));
                    n
                }
                None => (planes as f64 * share).ceil() as i64,
            };
            if n <= 0 {
                left.push(json!({"mission": c.mission, "region": c.region, "value": c.value, "why": "no planes left beyond the land axis's need"}));
                continue;
            }
            chosen.push(json!({"mission": c.mission, "region": c.region, "value": c.value, "planes": n, "asks": asks, "why": c.why}));
            out.push(PlanRow {
                id: format!("sea_axis {} {}", c.mission, c.region),
                mission: c.mission,
                region: c.region,
                base_state: None,
                airframe: None,
                planes: n,
                near: c.near,
            });
        }
    }
    (
        out,
        json!({"chosen": chosen, "left": left, "land_value": land.fighters, "land_value_bombers": land.bombers, "land_first": land.first,
            "land_fighter_need": land.fighter_need, "per_power": land.per_power}),
    )
}

#[cfg(test)]
mod tests {
    use super::super::{plan_wings, Phase, Situation};
    use super::*;

    fn wing(name: &str, kind: &str, planes: i64) -> Wing {
        Wing {
            name: name.into(),
            kind: kind.into(),
            role: crate::plan_run::war_mission(kind),
            planes,
            base_id: 1,
            base_state: 51,
            range_km: 800.0,
            region: None,
            missions: vec![],
            standing_by: true,
            attached: false,
            transferring: false,
        }
    }

    fn geo(id: i64, tag: &str, region: i64) -> (i64, Geo) {
        (
            id,
            Geo {
                x: id as f64,
                z: 0.0,
                region: Some(region),
                owner: tag.into(),
                controller: tag.into(),
            },
        )
    }

    /// An island enemy, no land front: every kind of wing gets a mission of value; bombers fly
    /// only where fighters cover them; nothing is left with "no axis".
    #[test]
    fn a_sea_enemy_gives_every_wing_kind_a_mission_and_bombers_go_escorted() {
        let theatre = json!({"enemies": [{"tag": "ENG", "sea": true, "land": 0, "air_reach": [1, 2], "ports": [[1, 127]],
            "landing": {"id": "inv", "target": 127, "air_regions": [1]}}]});
        let g: BTreeMap<i64, Geo> = [
            geo(127, "ENG", 1),
            geo(130, "ENG", 2),
            geo(131, "ENG", 2),
            geo(51, "GER", 9),
        ]
        .into();
        let own: BTreeSet<i64> = [51].into();
        let sup: BTreeMap<i64, f64> = [(1, 30.0)].into();
        let fleets = json!({"sea_regions": [{"region_id": 7, "own_dominance": 0.4, "enemy_side_dominance": 12.5}]});
        let air = json!({"air_superiority": [{"region_id": 9, "shown": true, "superiority_pct": 20.0, "enemy_air_power": 3.0}]});
        let i = Inputs {
            theatre: Some(&theatre),
            air_regions: Some(&air),
            fleets: Some(&fleets),
            geo: &g,
            own: &own,
            sup: &sup,
        };
        let w = Weights::from_plan(&json!({}));
        let cands = candidates(&i, &w);
        let has = |m: &str, r: i64| cands.iter().any(|c| c.mission == m && c.region == r);
        assert!(
            has("air_superiority", 1)
                && has("air_superiority", 9)
                && has("port_strike", 1)
                && has("naval_strike", 7)
        );
        assert!(
            has("strategic_bombing", 2) && has("air_superiority", 2),
            "the bombing region is an escort region: {cands:?}"
        );
        let wings = vec![
            wing("JG 1", "small_plane_airframe_1", 100),
            wing("KG 1", "medium_plane_airframe_1", 40),
            wing("KFG 1", "small_plane_naval_bomber_airframe_1", 30),
        ];
        let (power, keep) = (BTreeMap::new(), BTreeSet::new());
        let air = AirRead {
            sup: &sup,
            power: &power,
            keep: &keep,
        };
        let (rows, rec) = rows(&cands, &wings, &[], Land::flat(0.0), &air, &w);
        assert!(rows.iter().any(|r| r.mission == "air_superiority"), "{rec}");
        for r in rows.iter().filter(|r| kind_of(r.mission) == "bomber") {
            assert!(
                rows.iter()
                    .any(|f| f.mission == "air_superiority" && f.region == r.region)
                    || sup.get(&r.region).is_some_and(|p| *p >= 40.0),
                "{r:?} unescorted"
            );
        }
        assert!(
            rows.iter()
                .any(|r| r.mission == "port_strike" || r.mission == "strategic_bombing"),
            "{rec}"
        );
        let none = BTreeSet::new();
        let s = Situation {
            phase: Phase::War,
            axis: &[],
            geo: &g,
            km_per_unit: None,
            pending: &none,
            refused: &BTreeSet::new(),
            base_refused: &BTreeSet::new(),
            fuel_ok: true,
            rows: &rows,
            hold_share: 0.6,
            bound: &BTreeMap::new(),
        };
        let planned = plan_wings(&s, &wings, &[]);
        assert!(
            planned
                .faults
                .iter()
                .all(|f| !f["reason"].as_str().unwrap_or("").starts_with("no axis")),
            "{:?}",
            planned.faults
        );
        for name in ["JG 1", "KG 1", "KFG 1"] {
            assert!(
                planned
                    .wants
                    .iter()
                    .any(|x| x.wings.iter().any(|n| n == name)),
                "{name} idle: {:?}",
                planned.wants
            );
        }
    }

    /// A land axis of high value keeps most fighters: the sea rows take their value's share.
    #[test]
    fn the_land_axis_value_keeps_its_share() {
        let c = vec![Candidate {
            mission: "air_superiority",
            region: 1,
            value: 1.0,
            near: None,
            why: String::new(),
        }];
        let wings = vec![wing("JG 1", "small_plane_airframe_1", 100)];
        let (rows, _) = rows(
            &c,
            &wings,
            &[],
            Land::flat(9.0),
            &AirRead {
                sup: &BTreeMap::new(),
                power: &BTreeMap::new(),
                keep: &BTreeSet::new(),
            },
            &Weights::from_plan(&json!({})),
        );
        assert_eq!(rows[0].planes, 10);
    }
}
