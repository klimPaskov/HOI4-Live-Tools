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
use std::collections::BTreeSet;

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
    ArmyPrior,
    /// nothing read of the enemy: parity, the band the whole range
    Parity,
}

impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Source::Observed => "observed",
            Source::Ledger => "ledger_planes",
            Source::ArmyPrior => "army_prior",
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
    /// our divisions (the yardstick of the army prior); None: not read
    pub divisions: Option<f64>,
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
    let reaching: Vec<&Base> = own.bases.iter().filter(|b| b.full_km.contains_key(&region)).collect();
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
pub fn expected_air_share(region: i64, own: &OwnAir, enemy: &EnemyIntel, observed: Option<f64>) -> AirEstimate {
    let (in_reach, planned, rebase) = own_planes(region, own);
    let ours = in_reach + planned + rebase;
    let fighters: f64 = own.wings.iter().filter(|w| fighter(w)).map(|w| w.planes as f64).sum();
    let spread = 1.0 - enemy.air_intel.unwrap_or(0.0).clamp(0.0, 1.0);
    let per_div = own.divisions.filter(|d| *d > 0.0).map(|d| fighters / d);
    let (source, theirs, lo_hi) = if let Some(o) = observed {
        (Source::Observed, None, (o, o))
    } else if let Some(p) = enemy.planes {
        let (lo, hi) = (p * (1.0 - spread), p * (1.0 + spread));
        (Source::Ledger, Some(p), (share(ours, hi), share(ours, lo)))
    } else if let (Some((dl, dh)), Some(k)) = (enemy.divisions, per_div) {
        let p = (dl + dh) / 2.0 * k;
        // the prior is a guess at their air arm: its band is at least the army's own spread, and
        // never narrower than no air at all up to twice the guess without air intelligence
        let (lo, hi) = (dl * k * (1.0 - spread), dh * k * (1.0 + spread));
        (Source::ArmyPrior, Some(p), (share(ours, hi), share(ours, lo)))
    } else {
        (Source::Parity, None, (0.0, if ours > 0.0 { 1.0 } else { 0.5 }))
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
        (None, Some(t)) => st(Status::Estimated, json!(t), "no reader of the ledger's air view: their divisions as the ledger shows them times our own fighters per division"),
        (None, None) => st(Status::Absent, Value::Null, "no reader of the ledger's air view and no army estimate to scale from"),
    };
    let row = json!({
        "kind": "air_estimate", "region": region, "enemy": enemy.tag,
        "estimate": estimate, "band": [lo_hi.0, lo_hi.1], "source": source.name(),
        "inputs": {
            "own_fighters_in_reach": st(Status::Read, json!(in_reach), "hoi4_air wings whose base reaches the region in full"),
            "own_fighters_planned": st(Status::Read, json!(planned), "wings the plan names for the operation"),
            "own_fighters_rebase": st(Status::Read, json!(rebase), "fighters that fit the free room of a base that reaches it"),
            "own_divisions": match own.divisions { Some(d) => st(Status::Read, json!(d), "own army"), None => st(Status::Absent, Value::Null, "not read") },
            "enemy_planes": enemy_planes,
            "enemy_divisions": match enemy.divisions { Some((l, h)) => st(Status::Read, json!([l, h]), "the ledger's army estimate"), None => st(Status::Absent, Value::Null, "no ledger army estimate") },
            "air_intel": match enemy.air_intel { Some(a) => st(Status::Read, json!(a), "the ledger's air intelligence level"), None => st(Status::Absent, Value::Null, "not read: the band spreads whole") },
            "enemy_bases": st(Status::Absent, Value::Null, "no reader of the enemy's air bases"),
            "observed": match observed { Some(o) => st(Status::Read, json!(o), "the region window's share"), None => st(Status::Absent, Value::Null, "nobody flies over the region yet") },
        },
        "assumptions": ["planes count alike on both sides (model and readiness of the enemy are not read)", "only fighters make the share"],
    });
    AirEstimate { region, estimate, band: lo_hi, source, row }
}

/// Once the region window shows a share, how far the estimate taken before contact was from it:
/// the row that checks the estimate against reality.
pub fn compare_row(prior: &AirEstimate, observed: f64) -> Value {
    json!({"kind": "air_estimate_check", "region": prior.region, "source": prior.source.name(),
           "estimate": prior.estimate, "band": [prior.band.0, prior.band.1], "observed": observed,
           "error": observed - prior.estimate, "within_band": observed >= prior.band.0 - 1e-9 && observed <= prior.band.1 + 1e-9})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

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
        Base { state, free, full_km: reach.iter().copied().collect::<BTreeMap<_, _>>() }
    }

    /// Before contact the share is estimated from our fighters in reach against the enemy's
    /// army as the ledger shows it; poorer air intelligence widens the band, never moves the
    /// estimate; the decision row names each input read, estimated or absent.
    #[test]
    fn the_air_before_contact_is_estimated_and_its_band_widens_with_poor_intelligence() {
        let wings = [wing("JG 1", 100, 1, 1000.0), wing("JG 2", 100, 2, 1000.0), wing("JG 3", 100, 3, 300.0)];
        let bases = [base(1, 0, &[(7, 600.0)]), base(2, 50, &[(7, 900.0)]), base(3, 0, &[])];
        let planned = BTreeSet::new();
        let own = OwnAir { wings: &wings, bases: &bases, planned: &planned, divisions: Some(100.0) };
        // 300 fighters for 100 divisions: 3 per division; the enemy shows 40 divisions -> 120 planes
        let good = EnemyIntel { tag: "POL".into(), planes: None, air_intel: Some(0.8), divisions: Some((40.0, 40.0)) };
        let poor = EnemyIntel { air_intel: Some(0.1), ..good.clone() };
        let g = expected_air_share(7, &own, &good, None);
        let p = expected_air_share(7, &own, &poor, None);
        // in reach: JG 1 and JG 2 (200); JG 3 (range 300) reaches no base's full range: none rebase
        assert_eq!(g.row["inputs"]["own_fighters_in_reach"]["value"], json!(200.0));
        assert_eq!(g.source, Source::ArmyPrior);
        assert!((g.estimate - 200.0 / 320.0).abs() < 1e-9, "{}", g.estimate);
        assert_eq!(g.estimate, p.estimate, "the estimate stays the estimate");
        assert!(p.band.0 < g.band.0 && p.band.1 > g.band.1, "{:?} {:?}", p.band, g.band);
        assert!(g.band.0 <= g.estimate && g.estimate <= g.band.1);
        assert_eq!(g.row["inputs"]["enemy_planes"]["status"], json!("estimated"));
        assert_eq!(g.row["inputs"]["enemy_bases"]["status"], json!("absent"));
        assert_eq!(g.row["inputs"]["enemy_divisions"]["status"], json!("read"));
        // a wing the plan names counts; one that can rebase into free room counts up to the room
        let planned: BTreeSet<String> = ["JG 3".to_string()].into();
        let own2 = OwnAir { planned: &planned, ..own };
        assert_eq!(expected_air_share(7, &own2, &good, None).row["inputs"]["own_fighters_planned"]["value"], json!(100.0));
        let wings3 = [wing("JG 1", 100, 1, 1000.0), wing("JG 4", 100, 3, 1000.0)];
        let own3 = OwnAir { wings: &wings3, bases: &bases, planned: &BTreeSet::new(), divisions: Some(100.0) };
        assert_eq!(expected_air_share(7, &own3, &good, None).row["inputs"]["own_fighters_rebase"]["value"], json!(50.0));
    }

    /// Nothing read of the enemy: parity with the whole range as its band (never the worst
    /// bound); once the window shows a share it replaces the estimate and the check row compares.
    #[test]
    fn an_unread_enemy_is_parity_and_the_observed_share_replaces_the_estimate() {
        let wings = [wing("JG 1", 100, 1, 1000.0)];
        let bases = [base(1, 0, &[(7, 600.0)])];
        let planned = BTreeSet::new();
        let own = OwnAir { wings: &wings, bases: &bases, planned: &planned, divisions: None };
        let none = EnemyIntel { tag: "FRA".into(), ..Default::default() };
        let e = expected_air_share(7, &own, &none, None);
        assert_eq!((e.source, e.estimate, e.band), (Source::Parity, 0.5, (0.0, 1.0)));
        assert_eq!(e.row["inputs"]["enemy_planes"]["status"], json!("absent"));
        let ledger = EnemyIntel { planes: Some(100.0), air_intel: Some(1.0), ..none };
        let l = expected_air_share(7, &own, &ledger, None);
        assert_eq!((l.source, l.estimate, l.band), (Source::Ledger, 0.5, (0.5, 0.5)));
        let o = expected_air_share(7, &own, &ledger, Some(0.8));
        assert_eq!((o.source, o.estimate), (Source::Observed, 0.8));
        let c = compare_row(&l, 0.8);
        assert_eq!(c["within_band"], json!(false));
        assert!((c["error"].as_f64().unwrap() - 0.3).abs() < 1e-9);
    }
}
