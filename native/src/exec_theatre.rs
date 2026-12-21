//! THEATRES INCLUDE THE SEA: every enemy at war gets a decision row, with how it can be reached.
//!
//! The land lanes decide over the enemies a land border touches; an enemy across the sea (an
//! island, a coast beyond a strait the map does not bridge) had no decision path at all: no
//! operation, no air axis, no landing. This lane lists every enemy at war with its reach:
//! - land: the hostile border states the wars read shows (none when the read lists it under
//!   `no_land_front`);
//! - sea: the enemy holds a port state (its states read) or a plan landing targets it; the sea
//!   regions between are the landing's route (the plan row's), with our side's dominance in each;
//! - air: the strategic regions of its states an own air base reaches with the longest-ranged
//!   wing (the air read's full-cover range per region).
//!
//! A sea-reachable enemy with no land front gets the invasion launch rule's assessment
//! (`plan_invasion_assess`, stage execute) every game day over its landing target (the plan's
//! landing row against it; none: the port state with the most victory points as the proposal):
//! what is short (dominance per route region, air over the zone, landing divisions, defenders seen,
//! the target's worth) and which lane closes each shortfall. The memory row `theatre:enemies`
//! carries the geography the air and naval decisions use without a land front (the enemy's
//! regions, its port regions, the landing zone's regions and route).
use crate::exec_air::{geo_of, wings_of, Geo};
use crate::exec_core::{Decision, Lane, Memory, MemoryWrite, Outcome, Picture};
use crate::plan_run::plan_military::assess;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

type GameHour = i64;
const DAY: GameHour = 24;
/// The memory row other lanes read.
pub const THEATRE_ROW: &str = "theatre:enemies";
const STATES: &str = "hoi4_states";
const REGIONS: &str = "hoi4_air_regions";

/// How one enemy at war can be reached, and the landing it is assessed for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Theatre {
    pub tag: String,
    /// hostile border states of the enemy touching ours
    pub land: usize,
    /// the enemy holds a port state, or a plan landing targets it
    pub sea: bool,
    /// strategic regions of its states (where its industry and ports lie)
    pub regions: Vec<i64>,
    /// per region with its ports: the port state with the most victory points
    pub port_regions: Vec<(i64, i64)>,
    /// regions of its states an own base reaches with the longest-ranged wing
    pub air_reach: Vec<i64>,
    pub landing: Option<Landing>,
}

/// The landing a sea-reachable enemy is assessed for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Landing {
    /// the plan row's id, or `proposed:<tag>` when no plan row targets the enemy
    pub id: String,
    pub target: i64,
    pub route: Vec<Value>,
    pub air_regions: Vec<i64>,
    pub armies: Vec<String>,
    pub prior_when: Value,
    pub planned: bool,
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(str::to_string))
        .collect()
}

fn ints(v: &Value) -> Vec<i64> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .collect()
}

fn holder(g: &Geo) -> &str {
    if g.controller.is_empty() {
        &g.owner
    } else {
        &g.controller
    }
}

/// Port states of an enemy's states read: (state, victory points), the most first.
pub fn ports_of(states: &Value, tag: &str) -> Vec<(i64, f64)> {
    let mut out: Vec<(i64, f64)> = states["states"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["controller"].as_str().or(s["owner"].as_str()) == Some(tag))
        .filter_map(|s| {
            let id = s["state_id"].as_i64()?;
            assess::worth(states, id)
                .filter(|(_, port)| *port)
                .map(|(vp, _)| (id, vp))
        })
        .collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    out
}

/// The reach of every enemy at war (pure). `states`: each enemy's states read; `geo`: every state
/// read (own and enemy); `reach_km`: per region the shortest full-cover range from an own base;
/// `range`: the longest own wing range.
pub fn theatres(
    wars: &Value,
    plan: &Value,
    states: &BTreeMap<String, Value>,
    geo: &BTreeMap<i64, Geo>,
    reach_km: &BTreeMap<i64, f64>,
    range: f64,
) -> Vec<Theatre> {
    let no_land = strs(&wars["wars"]["no_land_front"]);
    let mut out = Vec::new();
    for tag in strs(&wars["wars"]["enemies"]) {
        let land = if no_land.contains(&tag) {
            0
        } else {
            wars["borders"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|b| {
                    b["hostile"] == json!(true) && b["neighbour_tag"].as_str() == Some(tag.as_str())
                })
                .map(|b| ints(&b["neighbour_states"]).len())
                .sum()
        };
        let mine: Vec<(i64, &Geo)> = geo
            .iter()
            .filter(|(_, g)| holder(g) == tag)
            .map(|(id, g)| (*id, g))
            .collect();
        let mut regions: Vec<i64> = mine.iter().filter_map(|(_, g)| g.region).collect();
        regions.sort_unstable();
        regions.dedup();
        let ports = states
            .get(&tag)
            .map(|s| ports_of(s, &tag))
            .unwrap_or_default();
        let mut port_regions: Vec<(i64, i64)> = Vec::new();
        for (st, _) in &ports {
            if let Some(r) = geo.get(st).and_then(|g| g.region) {
                if !port_regions.iter().any(|(x, _)| *x == r) {
                    port_regions.push((r, *st));
                }
            }
        }
        let air_reach: Vec<i64> = regions
            .iter()
            .copied()
            .filter(|r| reach_km.get(r).is_some_and(|km| *km <= range))
            .collect();
        // the plan's landing against it: a row whose target state it holds (or names it)
        let planned = plan["invasions"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|r| {
                r["target_tag"].as_str() == Some(tag.as_str())
                    || r["target_state"]
                        .as_i64()
                        .and_then(|t| geo.get(&t))
                        .is_some_and(|g| holder(g) == tag)
            });
        let landing = match planned {
            Some(r) => Some(Landing {
                id: r["id"].as_str().unwrap_or("").to_string(),
                target: r["target_state"].as_i64().unwrap_or(0),
                route: r["route_regions"].as_array().cloned().unwrap_or_default(),
                air_regions: ints(&r["air_regions"]),
                armies: strs(&r["armies"]),
                prior_when: r["prior_when"].clone(),
                planned: true,
            }),
            None => ports.first().map(|(st, _)| Landing {
                id: format!("proposed:{tag}"),
                target: *st,
                air_regions: geo.get(st).and_then(|g| g.region).into_iter().collect(),
                ..Landing::default()
            }),
        };
        let sea = land == 0 && (landing.is_some() || !ports.is_empty());
        out.push(Theatre {
            tag,
            land,
            sea,
            regions,
            port_regions,
            air_reach,
            landing: if land == 0 { landing } else { None },
        });
    }
    out
}

/// The launch rule's inputs for a theatre's landing from the picture (pure): the seen defenders
/// (wars read), the divisions of the landing's armies (else of every army whose plan does not
/// execute), the route's dominance (fleets read), the air over the zone (air regions read), the
/// worth (the enemy's states read) and the prior (the row's prior_when over the picture).
pub(crate) fn inputs(
    l: &Landing,
    wars: &Value,
    armies: Option<&Value>,
    fleets: Option<&Value>,
    air: Option<&Value>,
    states: Option<&Value>,
    prior: Option<bool>,
) -> assess::Inputs {
    let defenders_seen = if wars["enemy_divisions_by_province"].is_object() {
        Ok(assess::defenders_seen(wars, l.target))
    } else {
        Err("hoi4_wars reads no seen enemy divisions".to_string())
    };
    let mut on_front = Vec::new();
    let mut landable = 0;
    let rows: Vec<&Value> = armies
        .and_then(|a| a["armies"].as_array())
        .into_iter()
        .flatten()
        .collect();
    let named: Vec<&&Value> = rows
        .iter()
        .filter(|a| {
            l.armies
                .iter()
                .any(|n| a["army"].as_str() == Some(n.as_str()))
        })
        .collect();
    let pool: Vec<&Value> = if named.is_empty() {
        rows.clone()
    } else {
        named.into_iter().copied().collect()
    };
    for a in pool {
        if a["plan_executing"] == json!(true) {
            on_front.push(a["army"].as_str().unwrap_or("").to_string());
            continue;
        }
        landable += a["division_count"].as_i64().unwrap_or(0);
    }
    let dominance = if l.route.is_empty() {
        vec![(
            "route".to_string(),
            Err("no sea route named: no plan landing row against this enemy".to_string()),
        )]
    } else {
        l.route
            .iter()
            .map(|r| (assess::region_label(r), assess::dominance_of(fleets, r)))
            .collect()
    };
    let air = match (air, l.air_regions.is_empty()) {
        (_, true) => Err("no air region of the landing zone known".to_string()),
        (None, _) => Err("hoi4_air_regions not read yet".to_string()),
        (Some(read), _) => l
            .air_regions
            .iter()
            .map(|r| crate::plan_predicate::air_superiority_of(read, *r))
            .try_fold(1.0f64, |m, v| v.map(|x| m.min(x))),
    };
    let prior = match (l.prior_when.is_null(), prior) {
        (true, _) | (false, Some(true)) => crate::plan_predicate::Truth::True,
        (false, Some(false)) => crate::plan_predicate::Truth::False,
        (false, None) => crate::plan_predicate::Truth::Unknown,
    };
    assess::Inputs {
        defenders_seen,
        landable,
        on_front,
        dominance,
        air,
        convoys: None,
        worth: states.and_then(|s| assess::worth(s, l.target)),
        prior,
    }
}

/// The work a shortfall gives each lane, from the verdict's kinds; a proposed landing (no plan
/// row) also gives the plan its row to write.
pub(crate) fn work(t: &Theatre, v: &assess::Verdict) -> Vec<Value> {
    let mut out: Vec<Value> = v
        .acts
        .iter()
        .map(|(k, lane)| json!({"kind": k, "lane": lane}))
        .collect();
    if let Some(l) = t.landing.as_ref().filter(|l| !l.planned) {
        out.push(json!({"kind": "plan", "lane": "plan: a landing row (route_regions, air_regions, armies) against this enemy",
            "proposed_target": l.target}));
    }
    out
}

/// The lane: reads, the daily rows, the memory row.
#[derive(Default)]
pub struct TheatreLane {
    states: BTreeMap<String, (GameHour, Value)>,
    geo: BTreeMap<i64, Geo>,
    own: BTreeSet<i64>,
    air_regions: Option<Value>,
    regions_hour: Option<GameHour>,
    decided: Option<GameHour>,
    told: BTreeMap<String, (GameHour, String)>,
}

fn player(pic: &Picture) -> String {
    pic.get("wars")
        .and_then(|w| w["player"].as_str())
        .unwrap_or("")
        .to_string()
}

impl TheatreLane {
    fn take_reads(&mut self, pic: &Picture) {
        for (k, v) in &pic.extra {
            if let Some(rest) = k.strip_prefix(STATES) {
                let args: Value = serde_json::from_str(rest.trim()).unwrap_or(Value::Null);
                let own = args["owned_only"] == json!(true);
                for (id, g) in geo_of(v) {
                    if own {
                        self.own.insert(id);
                    }
                    self.geo.insert(id, g);
                }
                if let (Some(q), false) = (args["query"].as_str(), own) {
                    self.states.insert(q.to_string(), (pic.hour, (**v).clone()));
                }
            } else if k.starts_with(REGIONS) {
                self.air_regions = Some((**v).clone());
                self.regions_hour = Some(pic.hour);
            }
        }
    }
}

impl Lane for TheatreLane {
    fn name(&self) -> &'static str {
        "theatre"
    }

    fn sections(&self) -> &[&'static str] {
        &["wars", "fleets", "air", "armies"]
    }

    fn extra_reads(&self, pic: &Picture, _mem: &dyn Memory) -> Vec<(String, Value)> {
        let mut out = Vec::new();
        let Some(w) = pic
            .get("wars")
            .filter(|w| w["wars"]["at_war"] == json!(true))
        else {
            return out;
        };
        let me = player(pic);
        if !me.is_empty() && self.own.is_empty() {
            out.push((
                STATES.to_string(),
                json!({"query": me, "owned_only": true, "limit": 1000}),
            ));
        }
        // every enemy's states once a game day (the air lane reads the land-front ones with the same arguments)
        for t in strs(&w["wars"]["enemies"]) {
            if self.states.get(&t).is_none_or(|(h, _)| pic.hour - h >= DAY) {
                out.push((STATES.to_string(), json!({"query": t, "limit": 300})));
            }
        }
        if self.regions_hour.is_none_or(|h| pic.hour - h >= DAY) {
            out.push((REGIONS.to_string(), json!({})));
        }
        out
    }

    fn due(&self, pic: &Picture, _mem: &dyn Memory) -> bool {
        self.decided.is_none_or(|d| pic.hour - d >= DAY) || pic.changed.contains("wars")
    }

    fn decide(
        &mut self,
        pic: &Picture,
        _mem: &dyn Memory,
        plan: &Value,
        _outcomes: &[Outcome],
        _broken: &[crate::exec_core::Assumption],
    ) -> Decision {
        let mut d = Decision::default();
        let hour = pic.hour;
        self.take_reads(pic);
        let Some(wars) = pic.get("wars") else {
            return d;
        };
        self.decided = Some(hour);
        if wars["wars"]["at_war"] != json!(true) {
            return d;
        }
        // per region the shortest full-cover range from an own base, and the longest wing range
        let air = pic.get("air");
        let mut reach_km: BTreeMap<i64, f64> = BTreeMap::new();
        for b in air
            .and_then(|a| a["air_bases"].as_array())
            .into_iter()
            .flatten()
        {
            if !b["state_id"]
                .as_i64()
                .is_some_and(|s| self.own.contains(&s))
            {
                continue;
            }
            for r in b["reach_full_km"].as_array().into_iter().flatten() {
                if let (Some(id), Some(km)) =
                    (r["region_id"].as_i64(), r["range_for_full_km"].as_f64())
                {
                    let e = reach_km.entry(id).or_insert(km);
                    *e = e.min(km);
                }
            }
        }
        let range = air
            .map(wings_of)
            .unwrap_or_default()
            .iter()
            .map(|w| w.range_km)
            .fold(0.0, f64::max);
        let states: BTreeMap<String, Value> = self
            .states
            .iter()
            .map(|(t, (_, v))| (t.clone(), v.clone()))
            .collect();
        let list = theatres(wars, plan, &states, &self.geo, &reach_km, range);
        let me = player(pic);
        let thresholds = assess::Thresholds::from_plan(plan);
        let mut mem_rows = Vec::new();
        for t in &list {
            let mut row = json!({"kind": "theatre", "by": "lane:theatre", "enemy": t.tag,
                "reach": {"land": t.land, "sea": t.sea, "air": t.air_reach, "regions": t.regions,
                    "ports": t.port_regions.iter().map(|(r, s)| json!({"region": r, "state": s})).collect::<Vec<_>>()}});
            let mut shortfall_kinds: Vec<&str> = Vec::new();
            let mut decision = if t.land > 0 {
                "land front: the land lanes decide"
            } else if t.sea {
                "sea"
            } else {
                "unreachable: no land front, no port read, no plan landing"
            };
            if let (Some(l), true) = (t.landing.as_ref(), t.sea) {
                let prior = if l.prior_when.is_null() {
                    Some(true)
                } else {
                    crate::exec_air::when_holds(&l.prior_when, wars, &self.geo, &me, hour)
                };
                let i = inputs(
                    l,
                    wars,
                    pic.get("armies"),
                    pic.get("fleets"),
                    self.air_regions.as_ref(),
                    states.get(&t.tag),
                    prior,
                );
                let v = assess::assess(&i, &thresholds, assess::Stage::Execute);
                shortfall_kinds = v.acts.iter().map(|(k, _)| *k).collect();
                decision = if v.go {
                    "go: the landing's conditions hold"
                } else {
                    "not yet"
                };
                row["assessment"] = assess::row(&l.id, l.target, &i, &v, assess::Stage::Execute);
                row["work"] = json!(work(t, &v));
                row["planned"] = json!(l.planned);
            }
            row["decision"] = json!(decision);
            mem_rows.push(json!({"tag": t.tag, "land": t.land, "sea": t.sea, "regions": t.regions, "air_reach": t.air_reach,
                "ports": t.port_regions.iter().map(|(r, s)| json!([r, s])).collect::<Vec<_>>(),
                "landing": t.landing.as_ref().map(|l| json!({"id": l.id, "target": l.target, "route": l.route, "air_regions": l.air_regions, "planned": l.planned})),
                "short": shortfall_kinds}));
            // once a game day per enemy, and at once when its decision or shortfall changes
            let sig = format!("{decision}|{}", row["assessment"]["shortfall"]);
            if self
                .told
                .get(&t.tag)
                .is_none_or(|(h, s)| hour - h >= DAY || *s != sig)
            {
                self.told.insert(t.tag.clone(), (hour, sig));
                // the launch rule's own row too, from the hourly core (the tick's invasion lane
                // writes it to the feed only on its turns and only on a change)
                if row["assessment"].is_object() {
                    let mut a = row["assessment"].clone();
                    a["kind"] = json!("invasion_assessment");
                    a["by"] = json!("lane:theatre");
                    a["enemy"] = json!(t.tag);
                    a["planned"] = row["planned"].clone();
                    d.records.push(a);
                }
                d.records.push(row);
            }
        }
        d.writes.push(MemoryWrite {
            key: THEATRE_ROW.to_string(),
            value: json!({"hour": hour, "enemies": mem_rows}),
        });
        d
    }
}

#[cfg(test)]
#[path = "exec_theatre_tests.rs"]
mod tests;
