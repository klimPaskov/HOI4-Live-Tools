//! The odds of an attack and of a defence on one front segment.
//!
//! Two routes, the same answer type:
//! - [`closed_form`] (every hour, every segment, microseconds). The formula, stated:
//!   - a division's effective value  e = c × s × (0.25 + 0.75 × min(o, 1)) × (0.5 + 0.5 × u)
//!     with c its template's attack (or defence) relative to line infantry (hoi4_sim or plan
//!     rows; 1 when unknown), s strength share, o organisation share, u supply share. The org
//!     term keeps a quarter for a division at 0 organisation because it still holds width; the
//!     supply term halves an unsupplied division (attrition, no reinforcement, org regain off).
//!     Both are modelling choices, named here, to be fitted against hoi4_sim.
//!   - engaged divisions per side are capped by the battle width over the segment's frontage
//!     (`width_per_province / division width` per contact province), the strongest first.
//!   - attack multiplier  m = (1 + terrain) × (1 + river) × (1 + fort_penalty × forts)
//!     × (1 + planning) × (1 + air) × (1 + weather): terrain attack modifier, river crossing
//!     penalty and fort penalty per level are game facts (common/terrain, NMilitary
//!     RIVER_CROSSING_PENALTY(_LARGE), BASE_FORT_PENALTY; [`GroundRules::from_defines`]);
//!     planning from the army's read, air from the superiority share (ENEMY_AIR_SUPERIORITY
//!     factor), weather from hoi4_weather's expected army attack factor.
//!   - ratio r = A / D, A = Σ engaged attacker e × m, D = Σ engaged defender e × (1 + entrench);
//!     odds p = r^k / (1 + r^k) with sharpness k (2: a 2:1 ratio gives 0.8, 1:1 gives 0.5).
//! - [`sim_odds`] (operation sizing, cached by the caller): hoi4_sim's expected-value hourly
//!   battle (`sim::combat::run`) over the same divisions and multipliers, its winner and end hour
//!   mapped to the same p.

use crate::sim::combat;
use crate::sim::defines::Defines;
use serde_json::{json, Value};

/// The NMilitary defines [`GroundRules::from_read`] takes from a `hoi4_defines` answer.
pub const GROUND_DEFINES: [&str; 4] = ["BASE_FORT_PENALTY", "RIVER_CROSSING_PENALTY", "RIVER_CROSSING_PENALTY_LARGE", "ENEMY_AIR_SUPERIORITY_IMPACT"];

/// Game facts of the ground, from the defines when the game files are loaded.
#[derive(Clone, Debug, PartialEq)]
pub struct GroundRules {
    /// BASE_FORT_PENALTY per fort level (negative)
    pub fort_penalty: f64,
    /// RIVER_CROSSING_PENALTY / _LARGE (negative)
    pub river_small: f64,
    pub river_large: f64,
    /// the attack reduction at full enemy air superiority (negative): ENEMY_AIR_SUPERIORITY_IMPACT
    /// (ENEMY_AIR_SUPERIORITY_DEFENSE is the anti-air cap on cancelling it, not the penalty)
    pub air_full: f64,
    /// the base combat width of a province and the extra per attacking direction
    pub width_per_province: f64,
    pub width_extra_direction: f64,
    /// odds sharpness k
    pub sharpness: f64,
    /// a defender's entrenchment bonus on a front that stood still (a modelling choice)
    pub entrench: f64,
}

impl GroundRules {
    /// Vanilla 1.20 values (00_defines.lua; the same numbers hoi4_sim's tests carry). Used only
    /// when no game files are loaded; [`GroundRules::from_defines`] reads them otherwise.
    pub fn vanilla() -> GroundRules {
        GroundRules {
            fort_penalty: -0.15,
            river_small: -0.3,
            river_large: -0.6,
            air_full: -0.35,
            width_per_province: 70.0,
            width_extra_direction: 35.0,
            sharpness: 2.0,
            entrench: 0.1,
        }
    }

    /// The ground rules from a `hoi4_defines` answer (`{values: {NAME: value or null}}`, a flat
    /// `{NAME: value}` too): a mod's own numbers; a define the answer leaves null, or no answer,
    /// keeps the vanilla value. Returns the rules and, per define, which was used.
    pub fn from_read(body: Option<&Value>) -> (GroundRules, Value) {
        let v = GroundRules::vanilla();
        let mut used = serde_json::Map::new();
        let mut take = |name: &str, vanilla: f64| -> f64 {
            let x = body.and_then(|b| b.get(name).or_else(|| b["values"].get(name)).or_else(|| b["defines"].get(name)))
                .and_then(|x| x.as_f64().or_else(|| x["value"].as_f64()))
                .filter(|x| x.is_finite());
            match x {
                Some(x) => {
                    used.insert(name.into(), json!({"used": "read", "value": x}));
                    x
                }
                None => {
                    let why = if body.is_some() { "the defines read answered null" } else { "no defines read answered" };
                    used.insert(name.into(), json!({"used": "vanilla", "value": vanilla, "why": why}));
                    vanilla
                }
            }
        };
        let r = GroundRules {
            fort_penalty: take(GROUND_DEFINES[0], v.fort_penalty),
            river_small: take(GROUND_DEFINES[1], v.river_small),
            river_large: take(GROUND_DEFINES[2], v.river_large),
            air_full: -take(GROUND_DEFINES[3], -v.air_full).abs(),
            ..v
        };
        (r, Value::Object(used))
    }

    pub fn from_defines(d: &Defines) -> GroundRules {
        let v = GroundRules::vanilla();
        GroundRules {
            fort_penalty: d.num("NMilitary.BASE_FORT_PENALTY").unwrap_or(v.fort_penalty),
            river_small: d.num("NMilitary.RIVER_CROSSING_PENALTY").unwrap_or(v.river_small),
            river_large: d.num("NMilitary.RIVER_CROSSING_PENALTY_LARGE").unwrap_or(v.river_large),
            air_full: d
                .num("NMilitary.ENEMY_AIR_SUPERIORITY_IMPACT")
                .map(|x| -x.abs())
                .unwrap_or(v.air_full),
            ..v
        }
    }
}

/// One division as the odds see it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fighter {
    /// relative attack or defence of its template (1 = line infantry)
    pub class: f64,
    pub strength: f64,
    pub org: f64,
    pub supply: f64,
    pub width: f64,
}

impl Fighter {
    pub fn infantry() -> Fighter {
        Fighter {
            class: 1.0,
            strength: 1.0,
            org: 1.0,
            supply: 1.0,
            width: 20.0,
        }
    }
    pub fn value(&self) -> f64 {
        self.class.max(0.0)
            * self.strength.clamp(0.0, 1.5)
            * (0.25 + 0.75 * self.org.clamp(0.0, 1.0))
            * (0.5 + 0.5 * self.supply.clamp(0.0, 1.0))
    }
}

/// The modifiers of one attack.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Ground {
    /// terrain attack modifier of the attacked provinces (negative = harder)
    pub terrain: f64,
    /// river crossing penalty (negative), 0 none
    pub river: f64,
    pub forts: f64,
    pub planning: f64,
    /// attacker's air superiority share 0..1 (0.5 = contested, no modifier)
    pub air_share: Option<f64>,
    /// weather expected army attack factor (negative)
    pub weather: f64,
    /// contact provinces (frontage)
    pub frontage: f64,
    /// the defender stood still (entrenched)
    pub entrenched: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Odds {
    /// 0..1: the chance-like share that the attacker wins (attack odds) or that the defender
    /// holds (defence odds)
    pub p: f64,
    pub ratio: f64,
    pub route: &'static str,
}

impl Odds {
    pub fn none() -> Odds {
        Odds {
            p: 0.0,
            ratio: 0.0,
            route: "none",
        }
    }
}

/// The attack multiplier of the stated formula.
pub fn attack_mult(g: &Ground, r: &GroundRules) -> f64 {
    let air = match g.air_share {
        // above half the attacker gains up to the defined bonus, below it loses up to it
        Some(s) => (s.clamp(0.0, 1.0) - 0.5) * 2.0 * -r.air_full,
        None => 0.0,
    };
    ((1.0 + g.terrain) * (1.0 + g.river) * (1.0 + r.fort_penalty * g.forts) * (1.0 + g.planning) * (1.0 + air)
        * (1.0 + g.weather))
        .max(0.05)
}

/// Sum of the strongest divisions that fit the width of `frontage` contact provinces.
fn engaged(side: &[Fighter], frontage: f64, r: &GroundRules) -> f64 {
    if side.is_empty() {
        return 0.0;
    }
    let cap_width = frontage.max(1.0) * (r.width_per_province + r.width_extra_direction);
    let mut v: Vec<(f64, f64)> = side.iter().map(|f| (f.value(), f.width.max(1.0))).collect();
    v.sort_by(|a, b| b.0.total_cmp(&a.0));
    let (mut used, mut sum) = (0.0, 0.0);
    for (val, w) in v {
        if used >= cap_width {
            break;
        }
        used += w;
        sum += val;
    }
    sum
}

pub fn p_of_ratio(ratio: f64, k: f64) -> f64 {
    if ratio <= 0.0 {
        return 0.0;
    }
    let x = ratio.powf(k);
    x / (1.0 + x)
}

/// The attack odds of `att` into `def` over ground `g`.
pub fn closed_form(att: &[Fighter], def: &[Fighter], g: &Ground, r: &GroundRules) -> Odds {
    let a = engaged(att, g.frontage, r) * attack_mult(g, r);
    let d = engaged(def, g.frontage, r) * if g.entrenched { 1.0 + r.entrench } else { 1.0 };
    if a <= 0.0 {
        return Odds::none();
    }
    if d <= 0.0 {
        return Odds {
            p: 1.0,
            ratio: f64::INFINITY,
            route: "closed_form",
        };
    }
    let ratio = a / d;
    Odds {
        p: p_of_ratio(ratio, r.sharpness),
        ratio,
        route: "closed_form",
    }
}

/// The odds that `def` holds when `att` attacks it: 1 - attack odds.
pub fn defence(att: &[Fighter], def: &[Fighter], g: &Ground, r: &GroundRules) -> Odds {
    let o = closed_form(att, def, g, r);
    if o.route == "none" {
        return Odds {
            p: 1.0,
            ratio: 0.0,
            route: "closed_form",
        };
    }
    Odds {
        p: 1.0 - o.p,
        ratio: o.ratio,
        route: o.route,
    }
}

/// The fewest defenders of kind `one` for which `defence` odds reach `confidence`, up to `max`.
pub fn defenders_needed(att: &[Fighter], one: Fighter, g: &Ground, r: &GroundRules, confidence: f64, max: usize) -> usize {
    if att.is_empty() {
        return 0;
    }
    let mut def = Vec::new();
    let mut prev = 0.0;
    for n in 1..=max {
        def.push(one);
        let p = defence(att, &def, g, r).p;
        if p >= confidence {
            return n;
        }
        // past the width the frontage takes, another defender adds nothing: the segment cannot
        // be held at the confidence; the need is what still helps (the allocation's shortfall
        // and the fallback line answer the rest)
        if n > 1 && p - prev < 1e-3 {
            return n - 1;
        }
        prev = p;
    }
    max
}

/// The fewest attackers of kind `one` for which the attack odds reach `confidence`, up to `max`.
pub fn attackers_needed(def: &[Fighter], one: Fighter, g: &Ground, r: &GroundRules, confidence: f64, max: usize) -> usize {
    let mut att = Vec::new();
    for n in 1..=max {
        att.push(one);
        if closed_form(&att, def, g, r).p >= confidence {
            return n;
        }
    }
    max + 1
}

/// hoi4_sim's battle over the same sides: winner and end hour mapped to p. `hours` is the
/// horizon (an attack that neither side wins inside it is judged by the organisation left).
pub fn sim_odds(
    rules: &combat::Rules,
    att: Vec<combat::Unit>,
    def: Vec<combat::Unit>,
    g: &Ground,
    r: &GroundRules,
    hours: usize,
) -> Odds {
    if att.is_empty() {
        return Odds::none();
    }
    let setup = combat::Setup {
        width: r.width_per_province + r.width_extra_direction * (g.frontage.max(1.0) - 1.0).max(0.0),
        directions: g.frontage.max(1.0) as usize,
        hours,
    };
    let a = combat::Side {
        units: att,
        attack_mult: attack_mult(g, r),
        defence_mult: 1.0,
    };
    let d = combat::Side {
        units: def,
        attack_mult: 1.0,
        defence_mult: if g.entrenched { 1.0 + r.entrench } else { 1.0 },
    };
    let out = combat::run(rules, &setup, &a, &d);
    let left = |s: usize| -> f64 {
        let u = &out.units[s];
        let max: f64 = u.iter().map(|x| x.org_max).sum();
        if max <= 0.0 {
            0.0
        } else {
            u.iter().map(|x| x.org.max(0.0)).sum::<f64>() / max
        }
    };
    let h = hours.max(1) as f64;
    let p = match (out.winner, out.end_hour) {
        // a quick win is near certain, a win at the horizon's end is just above even
        (Some(0), Some(e)) => 0.5 + 0.5 * (1.0 - e as f64 / h).clamp(0.0, 1.0),
        (Some(1), Some(e)) => 0.5 * (e as f64 / h).clamp(0.0, 1.0),
        _ => {
            let (la, ld) = (left(0), left(1));
            if la + ld <= 0.0 {
                0.5
            } else {
                la / (la + ld)
            }
        }
    };
    Odds {
        p,
        ratio: left(0) / left(1).max(1e-6),
        route: "hoi4_sim",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g(frontage: f64) -> Ground {
        Ground {
            frontage,
            ..Default::default()
        }
    }

    #[test]
    fn ground_rules_take_a_mods_defines_and_fall_back_per_define() {
        let body = json!({"values": {"BASE_FORT_PENALTY": -0.2, "RIVER_CROSSING_PENALTY": null}});
        let (r, used) = GroundRules::from_read(Some(&body));
        let v = GroundRules::vanilla();
        assert_eq!(r.fort_penalty, -0.2);
        assert_eq!(r.river_small, v.river_small);
        assert_eq!(used["BASE_FORT_PENALTY"]["used"], "read");
        assert_eq!(used["RIVER_CROSSING_PENALTY"]["used"], "vanilla");
        let (none, u) = GroundRules::from_read(None);
        assert_eq!(none, v);
        assert_eq!(u["BASE_FORT_PENALTY"]["why"], "no defines read answered");
    }

    #[test]
    fn even_sides_on_open_ground_are_even() {
        let r = GroundRules::vanilla();
        let s = vec![Fighter::infantry(); 4];
        let o = closed_form(&s, &s, &g(2.0), &r);
        assert!((o.p - 0.5).abs() < 1e-9, "{o:?}");
    }

    #[test]
    fn two_to_one_gives_four_fifths() {
        let r = GroundRules::vanilla();
        let o = closed_form(&[Fighter::infantry(); 4], &[Fighter::infantry(); 2], &g(3.0), &r);
        assert!((o.p - 0.8).abs() < 1e-9, "{o:?}");
    }

    #[test]
    fn rivers_forts_and_mud_cut_the_odds() {
        let r = GroundRules::vanilla();
        let a = vec![Fighter::infantry(); 4];
        let d = vec![Fighter::infantry(); 2];
        let open = closed_form(&a, &d, &g(3.0), &r).p;
        let river = closed_form(&a, &d, &Ground { river: r.river_large, ..g(3.0) }, &r).p;
        let fort = closed_form(&a, &d, &Ground { forts: 3.0, ..g(3.0) }, &r).p;
        let mud = closed_form(&a, &d, &Ground { weather: -0.4, ..g(3.0) }, &r).p;
        assert!(river < open && fort < open && mud < open, "{open} {river} {fort} {mud}");
    }

    #[test]
    fn width_caps_the_engaged_attackers() {
        let r = GroundRules::vanilla();
        let d = vec![Fighter::infantry(); 1];
        // one contact province holds about 5 divisions of width 20 (105 / 20)
        let five = closed_form(&vec![Fighter::infantry(); 6], &d, &g(1.0), &r);
        let fifty = closed_form(&vec![Fighter::infantry(); 50], &d, &g(1.0), &r);
        assert_eq!(five.ratio, fifty.ratio);
    }

    #[test]
    fn worn_out_unsupplied_divisions_count_less() {
        let tired = Fighter {
            org: 0.1,
            supply: 0.2,
            ..Fighter::infantry()
        };
        assert!(tired.value() < 0.25 * Fighter::infantry().value() + 0.1);
    }

    #[test]
    fn defenders_needed_grows_with_the_threat() {
        let r = GroundRules::vanilla();
        let few = defenders_needed(&[Fighter::infantry(); 2], Fighter::infantry(), &g(3.0), &r, 0.6, 30);
        let many = defenders_needed(&vec![Fighter::infantry(); 8], Fighter::infantry(), &g(3.0), &r, 0.6, 30);
        assert!(few < many, "{few} {many}");
        assert_eq!(defenders_needed(&[], Fighter::infantry(), &g(3.0), &r, 0.6, 30), 0);
    }

    fn rules() -> combat::Rules {
        combat::Rules {
            org_dice: 4.0,
            str_dice: 2.0,
            org_dice_aos: 6.0,
            str_dice_aos: 2.0,
            org_mod: 0.053,
            str_mod: 0.06,
            hit_def: 0.1,
            hit_no_def: 0.4,
            thresholds: vec![1.0, 0.75, 0.5, 0.0],
            values: vec![1.0, 0.8, 0.5, 0.1],
            split_first: 0.35,
            soft_targeting: 1.0,
            hard_targeting: 1.2,
            min_hours: 4.0,
            over_width: -1.0,
            over_width_max: -0.33,
            stack_start: 5.0,
            stack_extra: 3.0,
            stack_penalty: -0.02,
            equipment_loss: 0.7,
        }
    }

    fn unit(soft: f64, def: f64, bt: f64) -> combat::Unit {
        combat::Unit {
            name: "u".into(),
            soft,
            hard: 2.0,
            defense: def,
            breakthrough: bt,
            armor: 0.0,
            piercing: 5.0,
            hardness: 0.0,
            width: 20.0,
            hp: 200.0,
            org_max: 60.0,
            strength: 200.0,
            org: 60.0,
        }
    }

    #[test]
    fn an_unholdable_segment_needs_only_what_still_helps() {
        let r = GroundRules::vanilla();
        let g = Ground { frontage: 1.0, entrenched: true, ..Ground::default() };
        let att = vec![Fighter::infantry(); 200];
        let n = defenders_needed(&att, Fighter::infantry(), &g, &r, 0.6, 96);
        assert!(n < 20, "{n}");
    }

    #[test]
    fn the_sim_route_agrees_in_direction_with_the_closed_form() {
        let r = GroundRules::vanilla();
        let strong = sim_odds(&rules(), vec![unit(60.0, 40.0, 20.0); 4], vec![unit(20.0, 200.0, 10.0); 1], &g(2.0), &r, 168);
        let weak = sim_odds(&rules(), vec![unit(20.0, 200.0, 10.0); 1], vec![unit(60.0, 300.0, 20.0); 4], &g(2.0), &r, 168);
        assert_eq!(strong.route, "hoi4_sim");
        assert!(strong.p > 0.5 && weak.p < 0.5, "{strong:?} {weak:?}");
    }
}
