//! EXPECTED AIR SHARE BEFORE CONTACT. The share of the air over a region cannot be read before
//! anyone flies there (the region window shows its bar only once our or the enemy's power is
//! over it), so a decision taken in peace would read it UNKNOWN and charge it at its worst. This
//! estimates it from what a fair player knows in peace, and says what each part rests on:
//!
//! - ours: the fighter planes whose base reaches the region in full (`exec_air::Base::full_km`
//!   against the wing's range), those our plan names for the operation, and those that could
//!   rebase into the free room of a base that reaches it (the hoi4_air read);
//! - theirs: the planes the intelligence ledger shows (no reader yet: absent), else a prior in
//!   proportion to the army the ledger shows (their divisions times our own fighters per
//!   division), else parity; the spread of our air intelligence towards them (the ledger's own
//!   level, 1 = full) widens the band, never moves the estimate;
//! - the observed share, once the region window shows one, replaces the estimate, and
//!   [`compare_row`] records how far the estimate was from it.
//!
//! Planes count alike on both sides (model and readiness are not weighed: the enemy's are not
//! read); this is named in the row's assumptions. Pure: no game read, no order.
use crate::exec_air::{Base, Wing};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// What the decision knows of one input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Read,
    Estimated,
    Absent,
}

impl Status {
    fn name(self) -> &'static str {
        match self {
            Status::Read => "read",
            Status::Estimated => "estimated",
            Status::Absent => "absent",
        }
    }
}

/// Where the number came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// the region window's own share (at war, or wherever either side flies)
    Observed,
    /// our planes in reach against the enemy's planes as the ledger shows them
    Ledger,
    /// our planes in reach against a prior from the enemy's army as the ledger shows it
    IndustryPrior,
    /// nothing read of the enemy: parity, the band the whole range
    Parity,
}

impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Source::Observed => "observed",
            Source::Ledger => "ledger_planes",
            Source::IndustryPrior => "industry_prior",
            Source::Parity => "parity",
        }
    }
}

/// Our side over the region, from the hoi4_air read.
pub struct OwnAir<'a> {
    pub wings: &'a [Wing],
    pub bases: &'a [Base],
    /// wings the plan names for the operation over this region (they fly it wherever they stand)
    pub planned: &'a BTreeSet<String>,
}

/// The enemy as the intelligence ledger shows it (never hidden state).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EnemyIntel {
    pub tag: String,
    /// fighter planes the ledger's air view shows (None: no reader)
    pub planes: Option<f64>,
    /// our air intelligence level towards it, 0..1 (the ledger's own; None: not read)
    pub air_intel: Option<f64>,
    /// its divisions as the ledger estimates them (low, high)
    pub divisions: Option<(f64, f64)>,
    /// its military factories over ours, as the state map shows them (None: not read)
    pub industry_ratio: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AirEstimate {
    pub region: i64,
    pub estimate: f64,
    pub band: (f64, f64),
    pub source: Source,
    /// the decision row: inputs with their status, the assumptions
    pub row: Value,
}

fn fighter(w: &Wing) -> bool {
    w.role == Some("air_superiority")
}

/// Our fighter planes over `region`: (in reach from where they stand, planned beyond that, able
/// to rebase into free room of a base that reaches it).
fn own_planes(region: i64, own: &OwnAir) -> (f64, f64, f64) {
    let reaching: Vec<&Base> = own
        .bases
        .iter()
        .filter(|b| b.full_km.contains_key(&region))
        .collect();
    let reaches = |w: &Wing, b: &Base| b.full_km.get(&region).is_some_and(|km| *km <= w.range_km);
    let at = |w: &Wing| own.bases.iter().find(|b| b.state == w.base_state);
    let mut in_reach = 0.0;
    let mut planned = 0.0;
    let mut out: Vec<&Wing> = Vec::new();
    for w in own.wings.iter().filter(|w| fighter(w)) {
        if at(w).is_some_and(|b| reaches(w, b)) {
            in_reach += w.planes as f64;
        } else if own.planned.contains(&w.name) {
            planned += w.planes as f64;
        } else {
            out.push(w);
        }
    }
    let mut room: f64 = reaching.iter().map(|b| b.free.max(0) as f64).sum();
    let mut rebase = 0.0;
    for w in out {
        if room <= 0.0 {
            break;
        }
        if reaching.iter().any(|b| reaches(w, b)) {
            let n = (w.planes as f64).min(room);
            rebase += n;
            room -= n;
        }
    }
    (in_reach, planned, rebase)
}

fn share(ours: f64, theirs: f64) -> f64 {
    if ours + theirs <= 0.0 {
        0.5
    } else {
        (ours / (ours + theirs)).clamp(0.0, 1.0)
    }
}

/// The expected share of the air over `region`. `observed`: the region window's share when it
/// shows one (0..1); it replaces the estimate. The band widens with poor intelligence (the
/// spread is 1 - the ledger's air level; an unread level spreads it whole); the estimate stays
/// the middle reading.
pub fn expected_air_share(
    region: i64,
    own: &OwnAir,
    enemy: &EnemyIntel,
    observed: Option<f64>,
) -> AirEstimate {
    let (in_reach, planned, rebase) = own_planes(region, own);
    let ours = in_reach + planned + rebase;
    let fighters: f64 = own
        .wings
        .iter()
        .filter(|w| fighter(w))
        .map(|w| w.planes as f64)
        .sum();
    let spread = 1.0 - enemy.air_intel.unwrap_or(0.0).clamp(0.0, 1.0);
    let (source, theirs, lo_hi) = if let Some(o) = observed {
        (Source::Observed, None, (o, o))
    } else if let Some(p) = enemy.planes {
        let (lo, hi) = (p * (1.0 - spread), p * (1.0 + spread));
        (Source::Ledger, Some(p), (share(ours, hi), share(ours, lo)))
    } else if let Some(k) = enemy.industry_ratio.filter(|k| *k >= 0.0) {
        // a country builds planes in proportion to its arms industry: our fighters scaled by its
        // military factories over ours; without air intelligence the band runs from none to twice
        let p = fighters * k;
        let (lo, hi) = (p * (1.0 - spread), p * (1.0 + spread));
        (
            Source::IndustryPrior,
            Some(p),
            (share(ours, hi), share(ours, lo)),
        )
    } else {
        (
            Source::Parity,
            None,
            (0.0, if ours > 0.0 { 1.0 } else { 0.5 }),
        )
    };
    let estimate = match (observed, theirs) {
        (Some(o), _) => o.clamp(0.0, 1.0),
        (None, Some(t)) => share(ours, t),
        (None, None) if ours > 0.0 => 0.5,
        (None, None) => 0.0,
    };
    let st = |s: Status, v: Value, why: &str| json!({"status": s.name(), "value": v, "why": why});
    let enemy_planes = match (enemy.planes, theirs) {
        (Some(p), _) => st(Status::Read, json!(p), "the intelligence ledger's air view"),
        (None, Some(t)) => st(
            Status::Estimated,
            json!(t),
            "no reader of the ledger's air view: our fighters times its military factories over ours (the state map)",
        ),
        (None, None) => st(
            Status::Absent,
            Value::Null,
            "no reader of the ledger's air view and no factories read to scale from",
        ),
    };
    let row = json!({
        "kind": "air_estimate", "region": region, "enemy": enemy.tag,
        "estimate": estimate, "band": [lo_hi.0, lo_hi.1], "source": source.name(),
        "inputs": {
            "own_fighters_in_reach": st(Status::Read, json!(in_reach), "hoi4_air wings whose base reaches the region in full"),
            "own_fighters_planned": st(Status::Read, json!(planned), "wings the plan names for the operation"),
            "own_fighters_rebase": st(Status::Read, json!(rebase), "fighters that fit the free room of a base that reaches it"),
            "industry_ratio": match enemy.industry_ratio { Some(k) => st(Status::Read, json!(k), "military factories, theirs over ours (hoi4_states)"), None => st(Status::Absent, Value::Null, "factories not read") },
            "enemy_planes": enemy_planes,
            "enemy_divisions": match enemy.divisions { Some((l, h)) => st(Status::Read, json!([l, h]), "the ledger's army estimate"), None => st(Status::Absent, Value::Null, "no ledger army estimate") },
            "air_intel": match enemy.air_intel { Some(a) => st(Status::Read, json!(a), "the ledger's air intelligence level"), None => st(Status::Absent, Value::Null, "not read: the band spreads whole") },
            "enemy_bases": st(Status::Absent, Value::Null, "no reader of the enemy's air bases"),
            "observed": match observed { Some(o) => st(Status::Read, json!(o), "the region window's share"), None => st(Status::Absent, Value::Null, "nobody flies over the region yet") },
        },
        "assumptions": ["planes count alike on both sides (model and readiness of the enemy are not read)", "only fighters make the share"],
    });
    AirEstimate {
        region,
        estimate,
        band: lo_hi,
        source,
        row,
    }
}

/// Once the region window shows a share, how far the estimate taken before contact was from it:
/// the row that checks the estimate against reality.
pub fn compare_row(prior: &AirEstimate, observed: f64) -> Value {
    json!({"kind": "air_estimate_check", "region": prior.region, "source": prior.source.name(),
           "estimate": prior.estimate, "band": [prior.band.0, prior.band.1], "observed": observed,
           "error": observed - prior.estimate, "within_band": observed >= prior.band.0 - 1e-9 && observed <= prior.band.1 + 1e-9})
}

/// The extra reads of one tool in the picture, whatever their arguments.
fn extras<'a>(pic: &'a crate::exec_core::Picture, tool: &str) -> impl Iterator<Item = &'a Value> {
    let prefix = format!("{tool} ");
    pic.extra
        .iter()
        .filter(move |(k, _)| k.starts_with(&prefix))
        .map(|(_, v)| v.as_ref())
}

/// The ledger's view of one country in a hoi4_intel_ledger body (`countries[]`: tag,
/// army_estimate {has_intel, divisions_low, divisions_high}, intel {air}).
pub fn intel_of(ledger: Option<&Value>, tag: &str) -> EnemyIntel {
    let row = ledger
        .and_then(|l| l["countries"].as_array())
        .and_then(|c| c.iter().find(|r| r["tag"].as_str() == Some(tag)));
    let est = row
        .map(|r| &r["army_estimate"])
        .filter(|e| e["has_intel"] == json!(true));
    EnemyIntel {
        tag: tag.to_string(),
        planes: None,
        air_intel: row.and_then(|r| r["intel"]["air"].as_f64()),
        divisions: est
            .and_then(|e| Some((e["divisions_low"].as_f64()?, e["divisions_high"].as_f64()?))),
        industry_ratio: None,
    }
}

/// THE ONE CALL: the expected share over the region of every state held by another country, from
/// the picture a lane already has (`air`: hoi4_air; extras hoi4_states, hoi4_air_regions,
/// hoi4_intel_ledger), keyed by state. `planned`: wings the plan names for an operation;
/// A state with no region read gets none (its air stays unread). The industry ratio counts the
/// military factories the states reads show per owner (a fair read: the state map shows them).
pub fn by_state(
    pic: &crate::exec_core::Picture,
    planned: &BTreeSet<String>,
) -> BTreeMap<i64, AirEstimate> {
    let Some(air) = pic.get("air") else {
        return BTreeMap::new();
    };
    let player = pic
        .get("clock")
        .and_then(|c| c["player"].as_str().or(c["tag"].as_str()))
        .unwrap_or("")
        .to_string();
    let wings = crate::exec_air::wings_of(air);
    let bases = crate::exec_air::bases_of(air, &BTreeSet::new());
    let geo: BTreeMap<i64, crate::exec_air::Geo> = extras(pic, "hoi4_states")
        .flat_map(crate::exec_air::geo_of)
        .collect();
    let shown: BTreeMap<i64, f64> = extras(pic, "hoi4_air_regions")
        .flat_map(crate::exec_air::superiority_of)
        .collect();
    let ledger = extras(pic, "hoi4_intel_ledger").next();
    let own = OwnAir {
        wings: &wings,
        bases: &bases,
        planned,
    };
    let mut mil: BTreeMap<String, f64> = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for b in extras(pic, "hoi4_states") {
        for r in b["states"].as_array().into_iter().flatten() {
            if let (Some(id), Some(o), Some(f)) = (
                r["state_id"].as_i64(),
                r["owner"].as_str(),
                r["factories"]["military"].as_f64(),
            ) {
                if seen.insert(id) {
                    *mil.entry(o.to_string()).or_default() += f;
                }
            }
        }
    }
    let ours_mil = mil.get(&player).copied().filter(|m| *m > 0.0);
    let mut per: BTreeMap<(i64, String), AirEstimate> = BTreeMap::new();
    let mut out = BTreeMap::new();
    for (state, g) in &geo {
        let holder = if g.controller.is_empty() {
            &g.owner
        } else {
            &g.controller
        };
        let Some(region) = g.region.filter(|_| !holder.is_empty() && *holder != player) else {
            continue;
        };
        let e = per.entry((region, holder.clone())).or_insert_with(|| {
            let mut intel = intel_of(ledger, holder);
            intel.industry_ratio = ours_mil.and_then(|o| mil.get(holder).map(|t| t / o));
            expected_air_share(region, &own, &intel, shown.get(&region).map(|p| p / 100.0))
        });
        out.insert(*state, e.clone());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wing(name: &str, planes: i64, base: i64, range: f64) -> Wing {
        Wing {
            name: name.into(),
            kind: "fighter_equipment_1".into(),
            role: Some("air_superiority"),
            planes,
            base_id: base,
            base_state: base,
            range_km: range,
            region: None,
            missions: vec!["training".into()],
            standing_by: false,
            attached: false,
            transferring: false,
        }
    }

    fn base(state: i64, free: i64, reach: &[(i64, f64)]) -> Base {
        Base {
            state,
            free,
            full_km: reach.iter().copied().collect::<BTreeMap<_, _>>(),
        }
    }

    /// Before contact the share is estimated from our fighters in reach against the enemy's
    /// arms industry as the state map shows it; poorer air intelligence widens the band, never moves the
    /// estimate; the decision row names each input read, estimated or absent.
    #[test]
    fn the_air_before_contact_is_estimated_and_its_band_widens_with_poor_intelligence() {
        let wings = [
            wing("JG 1", 100, 1, 1000.0),
            wing("JG 2", 100, 2, 1000.0),
            wing("JG 3", 100, 3, 300.0),
        ];
        let bases = [
            base(1, 0, &[(7, 600.0)]),
            base(2, 50, &[(7, 900.0)]),
            base(3, 0, &[]),
        ];
        let planned = BTreeSet::new();
        let own = OwnAir {
            wings: &wings,
            bases: &bases,
            planned: &planned,
        };
        // 300 fighters; the enemy has 0.4 of our military factories -> 120 planes
        let good = EnemyIntel {
            tag: "POL".into(),
            planes: None,
            air_intel: Some(0.8),
            divisions: Some((40.0, 40.0)),
            industry_ratio: Some(0.4),
        };
        let poor = EnemyIntel {
            air_intel: Some(0.1),
            ..good.clone()
        };
        let g = expected_air_share(7, &own, &good, None);
        let p = expected_air_share(7, &own, &poor, None);
        // in reach: JG 1 and JG 2 (200); JG 3 (range 300) reaches no base's full range: none rebase
        assert_eq!(
            g.row["inputs"]["own_fighters_in_reach"]["value"],
            json!(200.0)
        );
        assert_eq!(g.source, Source::IndustryPrior);
        assert!((g.estimate - 200.0 / 320.0).abs() < 1e-9, "{}", g.estimate);
        assert_eq!(g.estimate, p.estimate, "the estimate stays the estimate");
        assert!(
            p.band.0 < g.band.0 && p.band.1 > g.band.1,
            "{:?} {:?}",
            p.band,
            g.band
        );
        assert!(g.band.0 <= g.estimate && g.estimate <= g.band.1);
        assert_eq!(
            g.row["inputs"]["enemy_planes"]["status"],
            json!("estimated")
        );
        assert_eq!(g.row["inputs"]["enemy_bases"]["status"], json!("absent"));
        assert_eq!(g.row["inputs"]["enemy_divisions"]["status"], json!("read"));
        // a wing the plan names counts; one that can rebase into free room counts up to the room
        let planned: BTreeSet<String> = ["JG 3".to_string()].into();
        let own2 = OwnAir {
            planned: &planned,
            ..own
        };
        assert_eq!(
            expected_air_share(7, &own2, &good, None).row["inputs"]["own_fighters_planned"]
                ["value"],
            json!(100.0)
        );
        let wings3 = [wing("JG 1", 100, 1, 1000.0), wing("JG 4", 100, 3, 1000.0)];
        let own3 = OwnAir {
            wings: &wings3,
            bases: &bases,
            planned: &BTreeSet::new(),
        };
        assert_eq!(
            expected_air_share(7, &own3, &good, None).row["inputs"]["own_fighters_rebase"]["value"],
            json!(50.0)
        );
    }

    /// Nothing read of the enemy: parity with the whole range as its band (never the worst
    /// bound); once the window shows a share it replaces the estimate and the check row compares.
    #[test]
    fn an_unread_enemy_is_parity_and_the_observed_share_replaces_the_estimate() {
        let wings = [wing("JG 1", 100, 1, 1000.0)];
        let bases = [base(1, 0, &[(7, 600.0)])];
        let planned = BTreeSet::new();
        let own = OwnAir {
            wings: &wings,
            bases: &bases,
            planned: &planned,
        };
        let none = EnemyIntel {
            tag: "FRA".into(),
            ..Default::default()
        };
        let e = expected_air_share(7, &own, &none, None);
        assert_eq!(
            (e.source, e.estimate, e.band),
            (Source::Parity, 0.5, (0.0, 1.0))
        );
        assert_eq!(e.row["inputs"]["enemy_planes"]["status"], json!("absent"));
        let ledger = EnemyIntel {
            planes: Some(100.0),
            air_intel: Some(1.0),
            ..none
        };
        let l = expected_air_share(7, &own, &ledger, None);
        assert_eq!(
            (l.source, l.estimate, l.band),
            (Source::Ledger, 0.5, (0.5, 0.5))
        );
        let o = expected_air_share(7, &own, &ledger, Some(0.8));
        assert_eq!((o.source, o.estimate), (Source::Observed, 0.8));
        let c = compare_row(&l, 0.8);
        assert_eq!(c["within_band"], json!(false));
        assert!((c["error"].as_f64().unwrap() - 0.3).abs() < 1e-9);
    }

    /// The ledger row gives the army and the air intelligence; a country without intel gives none.
    #[test]
    fn the_ledger_gives_the_enemy_army_and_air_intelligence() {
        let l = json!({"countries": [{"tag": "POL", "army_estimate": {"has_intel": true, "divisions_low": 30, "divisions_high": 40}, "intel": {"air": 0.25}},
                                     {"tag": "FRA", "army_estimate": {"has_intel": false}, "intel": {"air": null}}]});
        let p = intel_of(Some(&l), "POL");
        assert_eq!(
            (p.divisions, p.air_intel, p.planes),
            (Some((30.0, 40.0)), Some(0.25), None)
        );
        let f = intel_of(Some(&l), "FRA");
        assert_eq!((f.divisions, f.air_intel), (None, None));
    }

    /// The one call over a picture: every state held by another country gets its region's
    /// estimate against its holder; our own states and a picture without the air read get none.
    #[test]
    fn the_picture_gives_each_enemy_state_its_regions_estimate() {
        use crate::exec_core::{extra_key, Picture, Section};
        use std::sync::Arc;
        let mut pic = Picture::default();
        assert!(
            by_state(&pic, &BTreeSet::new()).is_empty(),
            "no air read: the air stays unread"
        );
        let air = json!({"wings": [{"wing": "JG 1", "aircraft_type": "fighter_equipment_1", "aircraft": 100, "air_base": {"base_id": 1, "state_id": 1}, "air_range_km": 1000.0, "missions": []}],
                         "air_bases": [{"state_id": 1, "free": 0, "reach_full_km": [{"region_id": 7, "range_for_full_km": 500.0}]}]});
        let sec = |b: Value| Section {
            counter: 1,
            body: Arc::new(b),
            hour: 0,
            error: None,
        };
        pic.sections.insert("air".into(), sec(air));
        pic.sections
            .insert("clock".into(), sec(json!({"player": "GER"})));
        let states = json!({"states": [{"state_id": 1, "x": 0.0, "z": 0.0, "region": 7, "owner": "GER", "controller": "GER", "factories": {"military": 20}},
                                       {"state_id": 2, "x": 1.0, "z": 0.0, "region": 7, "owner": "POL", "controller": "POL", "factories": {"military": 20}}]});
        pic.extra
            .insert(extra_key("hoi4_states", &json!({})), Arc::new(states));
        pic.extra.insert(extra_key("hoi4_intel_ledger", &json!({})), Arc::new(json!({"countries": [{"tag": "POL", "army_estimate": {"has_intel": true, "divisions_low": 10, "divisions_high": 10}, "intel": {"air": 0.5}}]})));
        let e = by_state(&pic, &BTreeSet::new());
        assert_eq!(e.keys().copied().collect::<Vec<_>>(), vec![2]);
        // 100 fighters; equal military factories -> 100 planes: parity
        assert!(
            (e[&2].estimate - 0.5).abs() < 1e-9 && e[&2].source == Source::IndustryPrior,
            "{:?}",
            e[&2].row
        );
    }
}
