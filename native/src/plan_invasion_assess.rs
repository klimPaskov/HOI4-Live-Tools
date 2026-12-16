//! Whether a sea invasion is advantageous now (pure): the launch rule of the invasion lane.
//!
//! A player launches a landing when the beach is weak against what can be landed and kept supplied,
//! not on a date. The inputs are what the player sees: the enemy divisions seen in the target state
//! (none seen: the plan's cautious per-state assumption), the divisions the landing can carry from
//! armies that hold no front, the player's side's naval dominance in each sea region of the route,
//! air superiority over the landing zone, free convoys, and the target's worth (victory points, a
//! port to reinforce through). Thresholds are the plan's `manage.invasion_assess` keys; the plan's
//! historical gates are a prior (`prior_when`): a landing the prior does not expect needs the
//! `prior_margin` more force, never a date.
//!
//! Two stages: START (the force is committed: armies taken off the war step, the order drawn, the
//! fleet sent to the route) needs only the force and the worth; EXECUTE (the landing sails) needs the
//! route's dominance, the air and the convoys too. The shortfall of a "not yet" names what the
//! other lanes work on (fleet missions on the route, air over the zone, convoy production).
use crate::plan_predicate::Truth;
use serde_json::{json, Value};

/// The plan's thresholds (`manage.invasion_assess`); the defaults are the schema's.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Thresholds {
    /// divisions landed per defending division seen (an amphibious attack fights at a penalty)
    pub landable_per_defender: f64,
    /// defending divisions assumed per state when none are seen (no vision is no empty beach)
    pub unseen_defenders: f64,
    /// the player's side's share of naval dominance each route region needs
    pub min_dominance: f64,
    /// air superiority over the landing zone the execution needs
    pub min_air: f64,
    /// the target's worth (victory points, plus `port_value` for a port) a landing needs
    pub min_value: f64,
    /// worth of a port in the target state (reinforcement and supply through it)
    pub port_value: f64,
    /// the force factor when the plan's prior (`prior_when`) does not hold
    pub prior_margin: f64,
}

impl Thresholds {
    pub fn from_plan(plan: &Value) -> Self {
        let m = &plan["manage"]["invasion_assess"];
        let f = |k: &str, d: f64| {
            m[k].as_f64()
                .filter(|v| v.is_finite() && *v >= 0.0)
                .unwrap_or(d)
        };
        Thresholds {
            landable_per_defender: f("landable_per_defender", 1.5),
            unseen_defenders: f("unseen_defenders", 3.0),
            min_dominance: f("min_dominance", 0.6),
            min_air: f("min_air", 0.6),
            min_value: f("min_value", 1.0),
            port_value: f("port_value", 3.0),
            prior_margin: f("prior_margin", 1.5).max(1.0),
        }
    }
}

/// What the player sees for one landing.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Inputs {
    /// enemy divisions seen in the target state (Ok(None): the map read shows none there; Err: unread)
    pub defenders_seen: Result<Option<f64>, String>,
    /// divisions the landing can carry: per landing army min(its divisions, the plan cap), armies
    /// whose battle plan executes left out
    pub landable: i64,
    /// landing armies on a front: attacking (left out) or holding a line (they give divisions)
    pub on_front: Vec<String>,
    /// route sea region -> the player's side's dominance share (None: unread, with why)
    pub dominance: Vec<(String, Result<f64, String>)>,
    /// air superiority over the landing zone (min over its regions)
    pub air: Result<f64, String>,
    /// free convoys and the convoys the landing needs
    pub convoys: Option<(f64, f64)>,
    /// victory points of the target state and whether it has a port (None: the state read lacks them)
    pub worth: Option<(f64, bool)>,
    /// the plan's historical gates (`prior_when`)
    pub prior: Truth,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stage {
    Start,
    Execute,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Verdict {
    pub go: bool,
    /// what is short, in the words a lane acts on (empty when `go`)
    pub shortfall: Vec<String>,
    /// reads missing (not a shortfall: the lane's older proxies hold instead)
    pub unread: Vec<String>,
    /// divisions the beach needs
    pub needed: f64,
    /// per shortfall kind, the lane that works on it (the row says who acts, not only what lacks)
    pub acts: Vec<(&'static str, &'static str)>,
}

/// The lane that removes each kind of shortfall.
pub(crate) const ACTS: [(&str, &str); 5] = [
    ("landable", "units: free divisions or a landing force formed from the reserve; research: the invasion techs raise the plan cap"),
    ("value", "none: a target not worth a landing is left to the land war"),
    ("dominance", "invasion fleet: the task forces on the route regions (patrol, then naval superiority); dockyards"),
    ("air", "air: fighters on air_superiority over the row's air_regions"),
    ("convoys", "convoys: the reserve the invasion holds raises the convoy production floor"),
];

/// The defenders the landing plans against: seen, else the plan's assumption.
fn defenders(i: &Inputs, t: &Thresholds) -> (f64, &'static str) {
    match &i.defenders_seen {
        Ok(Some(n)) => (n.max(0.0), "seen"),
        Ok(None) => (t.unseen_defenders, "assumed (none seen)"),
        Err(_) => (0.0, "unread"),
    }
}

pub(crate) fn assess(i: &Inputs, t: &Thresholds, stage: Stage) -> Verdict {
    let mut short = Vec::new();
    let mut unread = Vec::new();
    let (def, basis) = defenders(i, t);
    if let Err(why) = &i.defenders_seen {
        unread.push(format!("defenders: {why}"));
    }
    let margin = if i.prior == Truth::True {
        1.0
    } else {
        t.prior_margin
    };
    // at least one division sails even against an empty beach
    let needed = (def * t.landable_per_defender * margin).max(1.0);
    if i.landable <= 0 {
        short.push(if i.on_front.is_empty() {
            "landable: no free division for the landing (transfer or train a landing force)"
                .to_string()
        } else {
            format!(
                "landable: the landing armies attack on land ({}): free divisions first",
                i.on_front.join(", ")
            )
        });
    } else if (i.landable as f64) < needed {
        short.push(format!(
            "landable {} < {:.1} needed against {:.1} defenders {basis}{}",
            i.landable,
            needed,
            def,
            if margin > 1.0 {
                " (outside the prior: margin)"
            } else {
                ""
            }
        ));
    }
    match i.worth {
        Some((vp, port)) => {
            let worth = vp + if port { t.port_value } else { 0.0 };
            if worth < t.min_value {
                short.push(format!("value {worth:.1} < {:.1}", t.min_value));
            }
        }
        None => unread.push("value: the target state's provinces are unread".into()),
    }
    if stage == Stage::Execute {
        for (region, d) in &i.dominance {
            match d {
                Ok(v) if *v < t.min_dominance => short.push(format!(
                    "dominance {region} {v:.2} < {:.2} (fleet missions on the route)",
                    t.min_dominance
                )),
                Ok(_) => {}
                Err(why) => unread.push(format!("dominance {region}: {why}")),
            }
        }
        match &i.air {
            Ok(v) if *v < t.min_air => short.push(format!(
                "air {v:.2} < {:.2} over the landing zone (fighters to it)",
                t.min_air
            )),
            Ok(_) => {}
            Err(why) => unread.push(format!("air: {why}")),
        }
        if let Some((free, need)) = i.convoys {
            if free < need {
                short.push(format!(
                    "convoys {free} free < {need} needed (convoy production)"
                ));
            }
        }
    }
    let acts = ACTS
        .iter()
        .filter(|(kind, _)| short.iter().any(|s| s.starts_with(kind)))
        .copied()
        .collect();
    Verdict {
        go: short.is_empty(),
        acts,
        shortfall: short,
        unread,
        needed,
    }
}

/// The feed row `invasion_assessment` (one per change of decision).
pub(crate) fn row(id: &str, target: i64, i: &Inputs, v: &Verdict, stage: Stage) -> Value {
    let dominance: serde_json::Map<String, Value> = i
        .dominance
        .iter()
        .map(|(r, d)| (r.clone(), d.as_ref().map_or(Value::Null, |x| json!(x))))
        .collect();
    json!({
        "invasion": id,
        "target": target,
        "stage": match stage { Stage::Start => "start", Stage::Execute => "execute" },
        "dominance": dominance,
        "air": i.air.as_ref().ok(),
        "landable": i.landable,
        "needed": (v.needed * 10.0).round() / 10.0,
        "defenders_seen": i.defenders_seen.as_ref().ok().cloned().flatten(),
        "value": i.worth.map(|(vp, port)| json!({"victory_points": vp, "port": port})),
        "convoys": i.convoys.map(|(f, n)| json!({"free": f, "needed": n})),
        "prior": i.prior.label(),
        "decision": if v.go { "go" } else { "not yet" },
        "shortfall": v.shortfall,
        "acts": v.acts.iter().map(|(k, lane)| json!({"kind": k, "lane": lane})).collect::<Vec<_>>(),
        "unread": v.unread,
    })
}

/// The read inputs from tool answers (pure): seen defenders from a hoi4_wars read, the worth from
/// the target's hoi4_states row, dominance per route region from a hoi4_fleets read.
pub(crate) fn defenders_seen(wars: &Value, target: i64) -> Option<f64> {
    let per = wars["enemy_divisions_by_province"][target.to_string()].as_object()?;
    Some(per.values().filter_map(Value::as_f64).sum())
}

pub(crate) fn worth(states: &Value, target: i64) -> Option<(f64, bool)> {
    let row = states["states"]
        .as_array()
        .and_then(|a| a.iter().find(|r| r["state_id"].as_i64() == Some(target)))?;
    let provinces = row["provinces"].as_array().cloned().unwrap_or_default();
    if !provinces.iter().any(|p| p.get("is_port").is_some()) {
        return None;
    }
    let vp: f64 = provinces
        .iter()
        .filter_map(|p| p["victory_points"].as_f64())
        .sum();
    let port = provinces.iter().any(|p| p["is_port"] == json!(true));
    Some((vp, port))
}

/// After a landing, the port of the target state another country still controls (the one with
/// the most victory points first): reinforcement and supply go through a port, so the landed
/// armies take it before they expand. None when the state has no port or every port is ours.
pub(crate) fn port_to_take(states: &Value, target: i64, me: &str) -> Option<i64> {
    let row = states["states"]
        .as_array()?
        .iter()
        .find(|r| r["state_id"].as_i64() == Some(target))?;
    row["provinces"]
        .as_array()?
        .iter()
        .filter(|p| p["is_port"] == json!(true) && p["controller"].as_str() != Some(me))
        .max_by(|a, b| {
            let vp = |p: &Value| p["victory_points"].as_f64().unwrap_or(0.0);
            vp(a)
                .total_cmp(&vp(b))
                .then_with(|| b["province"].as_i64().cmp(&a["province"].as_i64()))
        })
        .and_then(|p| p["province"].as_i64())
}

/// A route region as the plan names it (a name, an id, or {"region": ..}) -> its dominance share.
pub(crate) fn dominance_of(fleets: Option<&Value>, region: &Value) -> Result<f64, String> {
    let key = match region {
        Value::Object(o) => o.get("region").cloned().unwrap_or(Value::Null),
        v => v.clone(),
    };
    let Some(fleets) = fleets else {
        return Err("hoi4_fleets unreadable".into());
    };
    let Some(rows) = fleets["sea_regions"].as_array() else {
        return Err(format!(
            "no sea region dominance read ({})",
            fleets["sea_regions_reason"]
                .as_str()
                .unwrap_or("field missing")
        ));
    };
    let hit = rows.iter().find(|r| match &key {
        Value::Number(n) => r["region_id"].as_i64() == n.as_i64(),
        Value::String(s) => s.parse::<i64>().ok().map_or_else(
            || {
                r["name"]
                    .as_str()
                    .is_some_and(|x| x.eq_ignore_ascii_case(s))
            },
            |n| r["region_id"].as_i64() == Some(n),
        ),
        _ => false,
    });
    match hit.map(|r| &r["own_dominance"]) {
        Some(v) if v.is_number() => {
            let x = v.as_f64().unwrap_or(0.0);
            Ok(if x > 1.0 { x / 100.0 } else { x.max(0.0) })
        }
        Some(_) => Err("no dominance on either side yet".into()),
        None => Err("region not listed by hoi4_fleets".into()),
    }
}

/// The name a route region is reported under.
pub(crate) fn region_label(region: &Value) -> String {
    match region {
        Value::String(s) => s.clone(),
        Value::Object(o) => o
            .get("region")
            .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string))
            .unwrap_or_default(),
        v => v.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t() -> Thresholds {
        Thresholds::from_plan(&json!({}))
    }

    fn ready() -> Inputs {
        Inputs {
            defenders_seen: Ok(Some(2.0)),
            landable: 10,
            dominance: vec![("Eastern North Sea".into(), Ok(0.7))],
            air: Ok(0.8),
            convoys: Some((100.0, 60.0)),
            worth: Some((5.0, true)),
            prior: Truth::True,
            on_front: vec![],
        }
    }

    #[test]
    fn thresholds_come_from_the_plan_with_the_schema_defaults() {
        let p = json!({"manage": {"invasion_assess": {"min_dominance": 0.7, "prior_margin": 0.5}}});
        let x = Thresholds::from_plan(&p);
        assert_eq!(x.min_dominance, 0.7);
        assert_eq!(
            x.prior_margin, 1.0,
            "a margin below 1 would make the prior a discount"
        );
        assert_eq!(x.landable_per_defender, 1.5);
    }

    /// The Oslo landing of the Denmark/Norway bed: few defenders seen on the far coast, a 10-division
    /// cap, the route held: go, whatever the date.
    #[test]
    fn a_weak_beach_against_a_free_force_launches_with_no_date() {
        let v = assess(&ready(), &t(), Stage::Execute);
        assert!(v.go, "{:?}", v.shortfall);
        assert_eq!(v.needed, 3.0);
    }

    /// Britain after France: the prior (war with the USSR and the USA, the focus) does not hold;
    /// the landing still goes when the force beats the seen defence by the margin.
    #[test]
    fn outside_the_prior_the_force_needs_the_margin_not_a_date() {
        let mut i = ready();
        i.prior = Truth::False;
        i.defenders_seen = Ok(Some(4.0));
        i.landable = 8;
        let v = assess(&i, &t(), Stage::Start);
        assert!(!v.go);
        assert!(
            v.shortfall[0].contains("outside the prior"),
            "{:?}",
            v.shortfall
        );
        i.landable = 10;
        assert!(assess(&i, &t(), Stage::Start).go);
    }

    /// Nothing seen on the target coast is no empty beach: the plan's assumption stands in.
    #[test]
    fn unseen_defenders_are_assumed_not_zero() {
        let mut i = ready();
        i.defenders_seen = Ok(None);
        i.landable = 4;
        let v = assess(&i, &t(), Stage::Start);
        assert!(!v.go);
        assert!(v.shortfall[0].contains("assumed"), "{:?}", v.shortfall);
    }

    /// The Sea Lion bed: the force is free, the Channel is not held, the air is short: START goes
    /// (the fleet is sent to the route and the order drawn) and EXECUTE names both shortfalls.
    #[test]
    fn the_route_and_the_air_hold_the_execution_not_the_start() {
        let mut i = ready();
        i.dominance = vec![
            ("English Channel".into(), Ok(0.35)),
            ("Dover Strait".into(), Err("unread".into())),
        ];
        i.air = Ok(0.4);
        i.convoys = Some((20.0, 60.0));
        assert!(assess(&i, &t(), Stage::Start).go);
        let v = assess(&i, &t(), Stage::Execute);
        assert!(!v.go);
        let s = v.shortfall.join(" | ");
        assert!(s.contains("dominance English Channel 0.35"), "{s}");
        assert!(s.contains("air 0.40"), "{s}");
        assert!(s.contains("convoy production"), "{s}");
        assert_eq!(v.unread, vec!["dominance Dover Strait: unread".to_string()]);
        let kinds: Vec<&str> = v.acts.iter().map(|(k, _)| *k).collect();
        assert_eq!(
            kinds,
            vec!["dominance", "air", "convoys"],
            "every shortfall names its lane"
        );
    }

    /// The landing army attacked on land (its plan executing): no stripping an attack.
    #[test]
    fn armies_holding_a_front_are_not_landable() {
        let mut i = ready();
        i.landable = 0;
        i.on_front = vec!["Army 4".into()];
        let v = assess(&i, &t(), Stage::Start);
        assert!(!v.go);
        assert!(v.shortfall[0].contains("attack on land (Army 4)"));
    }

    #[test]
    fn a_worthless_beach_is_not_landed_on() {
        let mut i = ready();
        i.worth = Some((0.0, false));
        assert!(!assess(&i, &t(), Stage::Start).go);
        i.worth = Some((0.0, true));
        assert!(
            assess(&i, &t(), Stage::Start).go,
            "a port is worth a landing"
        );
    }

    /// The reads as the tools answer them (shapes from the DENNOR q81 bed's raw reads and the
    /// dominance module's rows).
    #[test]
    fn reads_give_the_inputs() {
        let wars = json!({"enemy_divisions_by_province": {"28": {"11502": 4, "3629": 3}}});
        assert_eq!(defenders_seen(&wars, 28), Some(7.0));
        assert_eq!(defenders_seen(&wars, 110), None);
        let states = json!({"states": [{"state_id": 110, "provinces": [
            {"province": 3171, "is_port": true, "victory_points": 10.0},
            {"province": 6115, "is_port": false}]}]});
        assert_eq!(worth(&states, 110), Some((10.0, true)));
        assert_eq!(worth(&states, 111), None);
        let bare = json!({"states": [{"state_id": 120, "provinces": [{"province": 3320}]}]});
        assert_eq!(
            worth(&bare, 120),
            None,
            "a read without port fields is unread, not worthless"
        );
        let fleets = json!({"sea_regions": [
            {"region_id": 7, "name": "Danish Belts", "own_dominance": 0.75},
            {"region_id": 8, "name": "Skagerrak", "own_dominance": null}]});
        assert_eq!(
            dominance_of(Some(&fleets), &json!("danish belts")),
            Ok(0.75)
        );
        assert_eq!(dominance_of(Some(&fleets), &json!(7)), Ok(0.75));
        assert_eq!(
            dominance_of(Some(&fleets), &json!({"region": "Danish Belts"})),
            Ok(0.75)
        );
        assert!(dominance_of(Some(&fleets), &json!("Skagerrak")).is_err());
        assert!(dominance_of(Some(&json!({})), &json!(7)).is_err());
        assert_eq!(
            region_label(&json!({"region": "Danish Belts"})),
            "Danish Belts"
        );
    }

    /// No hoi4_wars read: the force check falls back to one division and says the defence is unread.
    #[test]
    fn unread_defenders_are_named_not_assumed() {
        let mut i = ready();
        i.defenders_seen = Err("hoi4_wars unreadable".into());
        i.landable = 1;
        let v = assess(&i, &t(), Stage::Start);
        assert!(v.go);
        assert_eq!(
            v.unread,
            vec!["defenders: hoi4_wars unreadable".to_string()]
        );
    }

    #[test]
    fn the_landed_armies_take_the_port_first() {
        let states = json!({"states": [{"state_id": 110, "provinces": [
            {"province": 1, "is_port": true, "controller": "NOR"},
            {"province": 2, "is_port": true, "controller": "NOR", "victory_points": 5.0},
            {"province": 3, "is_port": true, "controller": "GER", "victory_points": 9.0},
            {"province": 4, "is_port": false, "controller": "NOR"}]}]});
        assert_eq!(port_to_take(&states, 110, "GER"), Some(2));
        assert_eq!(port_to_take(&states, 110, "NOR"), Some(3));
        assert_eq!(port_to_take(&states, 111, "GER"), None);
    }

    #[test]
    fn the_row_carries_the_decision_and_its_shortfall() {
        let mut i = ready();
        i.air = Err("no bar".into());
        let v = assess(&i, &t(), Stage::Execute);
        let r = row("inv_x", 110, &i, &v, Stage::Execute);
        assert_eq!(r["decision"], "go");
        assert_eq!(r["air"], Value::Null);
        assert_eq!(r["dominance"]["Eastern North Sea"], json!(0.7));
        assert_eq!(r["unread"][0], "air: no bar");
    }
}
