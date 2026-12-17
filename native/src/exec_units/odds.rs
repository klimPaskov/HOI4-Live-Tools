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
//!   - ratio r = A / D × (depth_A / depth_D)^j × exp((g - 1) × planning), A = Σ engaged attacker
//!     e × m, D = Σ engaged defender e × a (a the defender's advantage), depth = Σ all e / Σ engaged e (the
//!     divisions behind the width that rotate in as the first line loses organisation: a battle
//!     is won over hours by organisation and reinforcement, not by the first line alone);
//!     odds p = r^k / (1 + r^k) with sharpness k.
//!   - the side: the attacker of [`closed_form`] and the defender of [`defence`] are OUR divisions
//!     (every caller: an attack we size, a hold we size); the other side's value is multiplied by
//!     the foe value q (below), its read class times what a foe's division has been worth against ours.
//!   - k, j, g, a and q are fitted ([`FIT_SOURCE`]) by logistic regression on 6,988 ended battles the
//!     beds read (hoi4_battles: each battle's first read against who was winning at its last read;
//!     battles we attack AND battles we defend, five enemies; fit on one half of the runs, scored on
//!     the other): k 2.2, j 0.62, g 3.33 per unit of planning, the defender's advantage a 1.26
//!     (10-90% by run bootstrap 1.17-1.34) and q 1/1.4. Held-out Brier 0.089 against 0.115 for the
//!     earlier fit (k 1.25, j 1.6, g 4.8, a 1.1, q 1), which had no side term: it under-rated our
//!     attacks (predicted 0.76, won 0.92 against Poland) and over-rated the enemy's (0.28 predicted,
//!     0.05 won), so a hold asked 19 of ours for 15 attackers. With a free side term the defender's
//!     advantage is real (the engine below agrees in direction: equal line infantry in the open
//!     needs 2.2:1 without planning, 1.5:1 with full planning); without it the pooled fit puts the
//!     advantage at 1.0, because our side's quality hides it. The side gap measured per enemy:
//!     3.8 Poland, 3.3 Belgium, 3.2 Netherlands, 2.2 France, 1.4 the Soviet Union; q takes the
//!     smallest (the strongest enemy on record), so no front is rated above its worst recorded case.
//!     A caller that has read the foe's templates passes their class; the gap beyond templates
//!     (technology, doctrine, air, leaders) is what q stands for until a war's own battles refine it.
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
    /// odds sharpness k (fitted)
    pub sharpness: f64,
    /// exponent j on the attacker's depth over the defender's (fitted): divisions behind the
    /// battle width count through it
    pub depth_exponent: f64,
    /// planning's total weight in log-ratio per unit of planning (fitted); the attack
    /// multiplier's 1 + planning is part of it
    pub planning_gain: f64,
    /// the defender's advantage a: the defender's value is multiplied by it (fitted, [`FIT_SOURCE`])
    pub defender_advantage: f64,
    /// q: a foe division's value against one of ours of the same class (fitted, [`FIT_SOURCE`])
    pub foe_value: f64,
}

/// Where the fitted constants of [`GroundRules::vanilla`] come from (the decision rows carry it).
pub const FIT_SOURCE: &str = "odds2 fit: 6,988 ended hoi4_battles reads, battles we attack and defend, POL/FRA/SOV/BEL/HOL; logistic with a per-enemy side term; held-out by run halves Brier 0.089 (earlier 0.115); defender's advantage 1.26 (1.17-1.34); foe value 1/1.4 = the smallest side gap on record";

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
            sharpness: 2.2,
            depth_exponent: 0.62,
            planning_gain: 3.33,
            defender_advantage: 1.26,
            foe_value: 1.0 / 1.4,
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

/// The attacker's depth over the defender's: each side's whole value over its engaged value.
fn depth(att: &[Fighter], ae: f64, def: &[Fighter], de: f64) -> f64 {
    if ae <= 0.0 || de <= 0.0 {
        return 1.0;
    }
    let total = |s: &[Fighter]| s.iter().map(Fighter::value).sum::<f64>();
    (total(att) / ae) / (total(def) / de)
}

pub fn p_of_ratio(ratio: f64, k: f64) -> f64 {
    if ratio <= 0.0 {
        return 0.0;
    }
    let x = ratio.powf(k);
    x / (1.0 + x)
}

/// The attack odds of OUR divisions `att` into the foe's `def` over ground `g`.
pub fn closed_form(att: &[Fighter], def: &[Fighter], g: &Ground, r: &GroundRules) -> Odds {
    sided(att, def, g, r, [1.0, r.foe_value])
}

/// The attack odds with each side's value scaled ([attacker, defender]): the side term.
fn sided(att: &[Fighter], def: &[Fighter], g: &Ground, r: &GroundRules, side: [f64; 2]) -> Odds {
    let (ae, de) = (engaged(att, g.frontage, r), engaged(def, g.frontage, r));
    // the planning weight beyond the multiplier's 1 + planning
    let planning = (r.planning_gain * g.planning.max(0.0)).exp() / (1.0 + g.planning.max(0.0));
    let a = side[0] * ae * attack_mult(g, r) * planning * depth(att, ae, def, de).powf(r.depth_exponent);
    let d = side[1] * de * if g.entrenched { r.defender_advantage } else { 1.0 };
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

/// The odds of the same attack (closed form) had its attacker `to` planning instead of `from`:
/// planning enters the ratio as exp(planning_gain x planning) in all (the multiplier's 1 +
/// planning and the weight beyond it), so only that term moves and the rest of the read stands.
pub fn at_planning(o: &Odds, from: f64, to: f64, r: &GroundRules) -> Odds {
    if o.route == "none" || !o.ratio.is_finite() || o.ratio <= 0.0 {
        return *o;
    }
    let ratio = o.ratio * (r.planning_gain * (to.max(0.0) - from.max(0.0))).exp();
    Odds { p: p_of_ratio(ratio, r.sharpness), ratio, route: o.route }
}

/// The odds that OUR divisions `def` hold when the foe's `att` attacks them: 1 - attack odds.
pub fn defence(att: &[Fighter], def: &[Fighter], g: &Ground, r: &GroundRules) -> Odds {
    let o = sided(att, def, g, r, [r.foe_value, 1.0]);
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
        // past the width the frontage takes, another defender only stands behind the line: a
        // hold is sized on its first line (depth behind it is the reserve's work, and the
        // allocation's shortfall and the fallback line answer the rest)
        let line = engaged(&def, g.frontage, r);
        if n > 1 && line - prev < 1e-9 {
            return n - 1;
        }
        prev = line;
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
        // the engine's defence pool against the attacker's breakthrough carries the defender's
        // advantage itself; `defender_advantage` is the closed form's measure of the same thing
        defence_mult: 1.0,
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
    fn even_sides_differ_by_the_side_term_and_the_defenders_advantage() {
        let r = GroundRules::vanilla();
        let s = vec![Fighter::infantry(); 4];
        let o = closed_form(&s, &s, &g(2.0), &r);
        assert!((o.ratio - 1.0 / r.foe_value).abs() < 1e-9, "{o:?}");
        let dug = closed_form(&s, &s, &Ground { entrenched: true, ..g(2.0) }, &r);
        assert!((dug.ratio - 1.0 / r.foe_value / r.defender_advantage).abs() < 1e-9, "{dug:?}");
        // the foe attacking us meets the same terms the other way round
        let held = defence(&s, &s, &Ground { entrenched: true, ..g(2.0) }, &r);
        assert!((held.ratio - r.foe_value / r.defender_advantage).abs() < 1e-9, "{held:?}");
    }

    #[test]
    fn two_to_one_follows_the_fitted_sharpness() {
        let r = GroundRules::vanilla();
        let o = closed_form(&[Fighter::infantry(); 4], &[Fighter::infantry(); 2], &g(3.0), &r);
        assert!((o.p - p_of_ratio(2.0 / r.foe_value, r.sharpness)).abs() < 1e-9, "{o:?}");
        assert!(o.p > 0.85 && o.p < 0.95, "{o:?}");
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
    fn width_caps_the_first_line_and_depth_counts_behind_it() {
        let r = GroundRules::vanilla();
        // one contact province holds about 6 divisions of width 20 (105 / 20)
        let d = vec![Fighter::infantry(); 6];
        let six = closed_form(&vec![Fighter::infantry(); 6], &d, &g(1.0), &r);
        let twelve = closed_form(&vec![Fighter::infantry(); 12], &d, &g(1.0), &r);
        assert!((six.p - p_of_ratio(1.0 / r.foe_value, r.sharpness)).abs() < 1e-9, "{six:?}");
        // a full line against a full line: the attacker with a second line behind it wins over
        // time (it rotates in as the first loses organisation), which the width-capped first
        // line alone could never show
        assert!(twelve.p > six.p + 0.1, "{twelve:?}");
        // the same depth on both sides cancels
        let both = closed_form(&vec![Fighter::infantry(); 12], &vec![Fighter::infantry(); 12], &g(1.0), &r);
        assert!((both.p - six.p).abs() < 0.05, "{both:?}");
    }

    /// Battles the beds read (hoi4_battles; every 18th of 1,078, both sides' attacks): attacker
    /// divisions, engaged, strength share, organisation share; the same for the defender; the
    /// attacker's planning; 1 when the attacker was winning at the battle's last read.
    const RECORDED: &[(usize, usize, f64, f64, usize, usize, f64, f64, f64, u8)] = &[
        (5, 5, 0.88, 0.91, 2, 2, 0.78, 0.74, 0.26, 1),
        (12, 4, 0.93, 1.00, 3, 1, 0.98, 0.34, 0.00, 0),
        (1, 1, 0.98, 0.94, 2, 2, 0.65, 0.67, 0.24, 1),
        (2, 2, 0.99, 0.92, 2, 2, 0.31, 0.61, 0.27, 1),
        (1, 1, 0.99, 0.70, 1, 1, 0.98, 1.00, 0.00, 1),
        (3, 2, 0.98, 0.76, 7, 6, 0.66, 0.21, 0.01, 0),
        (2, 2, 0.92, 0.44, 7, 5, 0.91, 0.74, 0.16, 0),
        (1, 1, 0.95, 0.36, 1, 1, 0.41, 0.43, 0.00, 0),
        (3, 3, 0.65, 0.66, 2, 1, 0.44, 0.15, 0.00, 0),
        (1, 1, 0.96, 0.87, 2, 2, 0.23, 0.19, 0.00, 1),
        (4, 4, 0.99, 0.70, 1, 1, 0.97, 1.00, 0.00, 1),
        (1, 1, 0.98, 0.91, 1, 1, 0.83, 0.40, 0.13, 1),
        (2, 2, 1.02, 0.79, 2, 2, 0.85, 0.14, 0.06, 1),
        (1, 1, 0.83, 0.24, 13, 4, 0.98, 0.72, 0.00, 0),
        (2, 1, 0.93, 0.51, 2, 2, 0.57, 0.22, 0.11, 1),
        (1, 1, 0.99, 1.00, 2, 2, 0.82, 0.72, 0.07, 1),
        (1, 1, 0.98, 0.67, 2, 2, 0.92, 0.67, 0.00, 0),
        (2, 2, 0.98, 0.84, 2, 1, 0.96, 0.48, 0.00, 1),
        (2, 1, 0.43, 0.49, 3, 3, 0.64, 0.25, 0.20, 1),
        (6, 6, 0.64, 0.59, 2, 2, 1.08, 0.91, 0.00, 0),
        (3, 2, 0.94, 0.74, 1, 1, 0.97, 0.66, 0.11, 1),
        (4, 4, 0.80, 0.65, 1, 1, 0.96, 0.89, 0.00, 1),
        (1, 1, 0.99, 0.98, 1, 1, 0.33, 0.68, 0.30, 1),
        (2, 2, 0.82, 0.06, 1, 1, 0.43, 0.44, 0.00, 0),
        (4, 3, 0.99, 0.90, 1, 1, 0.30, 0.58, 0.19, 1),
        (3, 3, 0.98, 1.00, 1, 1, 0.95, 0.54, 0.24, 1),
        (1, 1, 0.92, 0.42, 1, 1, 0.98, 0.61, 0.00, 0),
        (2, 1, 0.98, 0.81, 3, 3, 0.72, 0.52, 0.31, 1),
        (1, 1, 0.99, 1.00, 1, 1, 0.99, 0.69, 0.29, 1),
        (2, 1, 1.09, 0.74, 3, 3, 0.55, 0.25, 0.16, 1),
        (1, 1, 0.44, 0.56, 2, 2, 0.60, 0.46, 0.28, 1),
        (4, 4, 0.97, 0.53, 2, 2, 0.70, 0.73, 0.00, 0),
        (1, 1, 0.36, 0.55, 1, 1, 0.22, 0.24, 0.34, 1),
        (1, 1, 0.44, 0.56, 2, 2, 0.60, 0.46, 0.28, 1),
        (1, 1, 0.93, 0.45, 1, 1, 0.98, 0.99, 0.00, 0),
        (2, 2, 1.03, 0.87, 1, 1, 0.98, 0.65, 0.35, 1),
        (3, 1, 0.98, 0.80, 3, 3, 0.35, 0.25, 0.30, 1),
        (1, 1, 0.99, 1.00, 6, 6, 0.58, 0.24, 0.00, 1),
        (2, 2, 1.04, 0.97, 2, 2, 0.81, 0.69, 0.36, 1),
        (3, 3, 0.84, 0.75, 3, 2, 0.75, 0.31, 0.31, 1),
        (3, 3, 0.99, 0.94, 3, 3, 0.42, 0.63, 0.28, 1),
        (2, 1, 0.98, 0.91, 5, 4, 0.43, 0.22, 0.15, 0),
        (1, 1, 0.44, 0.40, 2, 2, 0.65, 0.67, 0.06, 1),
        (5, 5, 0.83, 0.48, 8, 8, 0.96, 0.74, 0.00, 0),
        (1, 1, 0.96, 0.74, 5, 4, 0.59, 0.32, 0.20, 1),
        (3, 3, 0.99, 0.96, 2, 2, 0.25, 0.44, 0.28, 1),
        (3, 1, 0.99, 0.81, 2, 1, 0.55, 0.20, 0.08, 1),
        (3, 1, 0.44, 0.55, 3, 3, 0.55, 0.49, 0.30, 1),
        (4, 2, 0.75, 0.72, 2, 2, 0.95, 0.33, 0.10, 1),
        (2, 2, 0.61, 0.38, 1, 1, 0.51, 0.63, 0.00, 0),
        (1, 1, 0.98, 0.99, 2, 2, 0.91, 0.14, 0.08, 0),
        (2, 1, 0.99, 0.61, 1, 1, 0.53, 0.31, 0.27, 1),
        (1, 1, 0.99, 1.00, 5, 4, 0.88, 0.42, 0.25, 1),
        (1, 1, 0.99, 1.00, 2, 2, 0.93, 0.43, 0.40, 1),
        (2, 2, 0.69, 0.58, 8, 4, 0.99, 0.61, 0.14, 0),
        (3, 3, 0.99, 1.00, 2, 2, 0.63, 0.56, 0.25, 1),
        (1, 1, 0.64, 0.58, 3, 2, 0.75, 0.50, 0.00, 0),
        (4, 1, 0.98, 0.83, 5, 3, 0.43, 0.19, 0.26, 1),
        (3, 3, 1.02, 1.00, 3, 3, 0.42, 0.64, 0.29, 1),
        (2, 2, 0.98, 0.80, 1, 1, 0.63, 0.49, 0.19, 1),
    ];

    fn brier(r: &GroundRules) -> f64 {
        let mut sum = 0.0;
        for &(ad, ae, ast, ao, dd, de, dst, dor, pl, won) in RECORDED {
            let side = |n: usize, st: f64, o: f64| vec![Fighter { strength: st, org: o, ..Fighter::infantry() }; n];
            // the frontage whose width holds the larger engaged line; the rest stand behind it
            let fr = (ae.max(de) as f64 * 20.0 / (r.width_per_province + r.width_extra_direction)).max(1.0);
            let ground = Ground { frontage: fr, planning: pl, ..Default::default() };
            let p = closed_form(&side(ad, ast, ao), &side(dd, dst, dor), &ground, r).p;
            sum += (p - won as f64).powi(2);
        }
        sum / RECORDED.len() as f64
    }

    #[test]
    fn the_fitted_odds_predict_recorded_battles_better_than_the_first_line_alone() {
        let fitted = GroundRules::vanilla();
        let first_line = GroundRules { sharpness: 2.0, depth_exponent: 0.0, planning_gain: 1.0, ..fitted.clone() };
        let (bf, bl) = (brier(&fitted), brier(&first_line));
        assert!(bf < bl, "fitted {bf:.3} first line only {bl:.3}");
        assert!(bf < 0.2, "fitted {bf:.3}");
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

    /// The recorded answer to "how many of ours hold 15 average attackers": 19 under the earlier
    /// fit (no side term, advantage 1.1), 11 under the fitted one (open ground, no planning, 4
    /// provinces of frontage so the width does not cap), within the run-bootstrap band of a.
    #[test]
    fn fifteen_average_attackers_are_held_by_the_fitted_number() {
        let r = GroundRules::vanilla();
        let g = Ground { frontage: 4.0, entrenched: true, ..Ground::default() };
        let foes = vec![Fighter::infantry(); 15];
        let n = defenders_needed(&foes, Fighter::infantry(), &g, &r, 0.6, 96);
        assert!((10..=12).contains(&n), "{n}");
        // the same question under the earlier fit asked 19 or more
        let old = GroundRules { sharpness: 1.25, depth_exponent: 1.6, planning_gain: 4.8, defender_advantage: 1.1, foe_value: 1.0, ..r.clone() };
        assert!(defenders_needed(&foes, Fighter::infantry(), &g, &old, 0.6, 96) >= 19);
        // a planned enemy attack (planning 0.2) asks more, but far below the earlier fit's 50
        let planned = Ground { planning: 0.2, ..g };
        let p = defenders_needed(&foes, Fighter::infantry(), &planned, &r, 0.6, 96);
        assert!(n < p && p <= 21, "{p}");
    }

    /// Guard both ways: the defender's advantage rises (1.1 -> 1.26) and yet our attack at equal
    /// numbers is rated higher than before (the side term: under-rated, won 0.92 at 0.76 against
    /// Poland), and the enemy's attack on us lower; the strongest recorded enemy stays the bound.
    #[test]
    fn a_larger_defender_advantage_does_not_lower_our_attack_odds() {
        let r = GroundRules::vanilla();
        let old = GroundRules { sharpness: 1.25, depth_exponent: 1.6, planning_gain: 4.8, defender_advantage: 1.1, foe_value: 1.0, ..r.clone() };
        assert!(r.defender_advantage > old.defender_advantage);
        let g = Ground { frontage: 2.0, planning: 0.2, entrenched: true, ..Ground::default() };
        let six = vec![Fighter::infantry(); 6];
        let ours_new = closed_form(&six, &six, &g, &r).p;
        let ours_old = closed_form(&six, &six, &g, &old).p;
        assert!(ours_new >= ours_old, "{ours_new} {ours_old}");
        let theirs_new = 1.0 - defence(&six, &six, &g, &r).p;
        let theirs_old = 1.0 - defence(&six, &six, &g, &old).p;
        assert!(theirs_new < theirs_old, "{theirs_new} {theirs_old}");
        // the side term is the weakest recorded gap: at equal value without planning our attack is
        // still below even (the advantage outweighs it), so no unread front is called easy
        let flat = Ground { planning: 0.0, ..g };
        assert!(closed_form(&six, &six, &flat, &r).p < 0.6);
        assert!(FIT_SOURCE.contains("1.26"));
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

/// The engine's table behind [`FIT_SOURCE`]'s direction check: for our recorded line infantry, the
/// enemy's (both from sim/testdata/odds_observed.jsonl) and a constructed armour division (file
/// magnitudes, not a recorded template), the attacker share that wins in open ground, forest and
/// over a river, with and without planning and dig-in. Run with `-- --ignored --nocapture`.
#[cfg(test)]
mod probe_engine {
    use crate::sim::combat::{self, Rules, Unit};
    use crate::sim::defines::Defines;

    fn rules() -> Rules {
        let text = "NDefines = {\nNMilitary = {\n\tLAND_COMBAT_ORG_DICE_SIZE = 4,\n\tLAND_COMBAT_STR_DICE_SIZE = 2,\n\
            \tLAND_COMBAT_ORG_ARMOR_ON_SOFT_DICE_SIZE = 6,\n\tLAND_COMBAT_STR_ARMOR_ON_SOFT_DICE_SIZE = 2,\n\
            \tLAND_COMBAT_ORG_DAMAGE_MODIFIER = 0.053,\n\tLAND_COMBAT_STR_DAMAGE_MODIFIER = 0.060,\n\
            \tBASE_CHANCE_TO_AVOID_HIT = 90,\n\tCHANCE_TO_AVOID_HIT_AT_NO_DEF = 60,\n\
            \tPIERCING_THRESHOLDS = {\n\t\t1.00,\n\t\t0.75,\n\t\t0.50,\n\t\t0.00,\n\t},\n\
            \tPIERCING_THRESHOLD_DAMAGE_VALUES = {\n\t\t1.00,\n\t\t0.80,\n\t\t0.65,\n\t\t0.50,\n\t},\n\
            \tDAMAGE_SPLIT_ON_FIRST_TARGET = 0.35,\n\tSOFT_ATTACK_TARGETING_FACTOR = 1,\n\tHARD_ATTACK_TARGETING_FACTOR = 1,\n\
            \tCOMBAT_MINIMUM_TIME = 4,\n\tCOMBAT_OVER_WIDTH_PENALTY = -1,\n\tCOMBAT_OVER_WIDTH_PENALTY_MAX = -0.33,\n\
            \tCOMBAT_STACKING_START = 5,\n\tCOMBAT_STACKING_EXTRA = 3,\n\tCOMBAT_STACKING_PENALTY = -0.02,\n\
            \tEQUIPMENT_COMBAT_LOSS_FACTOR = 0.70,\n},\n}\n";
        Rules::from_defines(&Defines::read([("common/defines/00_defines.lua", text)])).unwrap()
    }
    /// [soft, hard, defence, breakthrough, armour, piercing, hardness, width, organisation, hp]
    fn u(v: [f64; 10]) -> Unit {
        Unit { name: String::new(), soft: v[0], hard: v[1], defense: v[2], breakthrough: v[3], armor: v[4], piercing: v[5], hardness: v[6], width: v[7], hp: v[9], org_max: v[8], strength: v[9], org: v[8] }
    }
    // recorded (odds_observed.jsonl): our line infantry (read), the enemy's (estimated from files)
    fn ours() -> Unit { u([154.4, 16.5, 309.4, 87.2, 0.0, 4.5, 0.0, 24.0, 41.9, 232.2]) }
    fn theirs() -> Unit { u([110.1, 16.5, 315.5, 48.5, 0.0, 5.9, 0.0, 18.0, 50.9, 227.2]) }
    fn armour() -> Unit { u([250.0, 120.0, 200.0, 450.0, 15.0, 20.0, 0.6, 20.0, 30.0, 120.0]) }

    /// attacker wins? (winner 0) and end hour
    fn fight(a: &Unit, na: usize, d: &Unit, nd: usize, amult: f64, dmult: f64, width: f64) -> (Option<usize>, Option<usize>) {
        let o = combat::run(&rules(), &combat::Setup { width, directions: 1, hours: 2000 },
            &combat::Side { units: vec![a.clone(); na], attack_mult: amult, defence_mult: 1.0 },
            &combat::Side { units: vec![d.clone(); nd], attack_mult: 1.0, defence_mult: dmult });
        (o.winner, o.end_hour)
    }

    #[test]
    #[ignore]
    fn table() {
        let cases: [(&str, f64, f64); 7] = [("open", 1.0, 1.0), ("open+plan", 1.3, 1.0), ("open+dig", 1.0, 1.1), ("forest", 0.85, 1.0), ("forest+plan", 0.85 * 1.3, 1.0), ("river", 0.7, 1.0), ("river+plan", 0.7 * 1.3, 1.0)];
        let pairs: [(&str, Unit, Unit); 5] = [("ours->theirs", ours(), theirs()), ("theirs->ours", theirs(), ours()), ("ours->ours", ours(), ours()), ("armour->theirs", armour(), theirs()), ("theirs->theirs", theirs(), theirs())];
        for (pn, a, d) in pairs.iter() {
            for (cn, am, dm) in cases.iter() {
                let mut row = format!("{pn:15} {cn:12}");
                // per defender count nd, the fewest attackers (x nd) that win
                for nd in [3usize, 6, 12] {
                    let mut need = None;
                    for na in 1..=(nd * 8) {
                        if fight(a, na, d, nd, *am, *dm, 105.0).0 == Some(0) { need = Some(na); break; }
                    }
                    let r = need.map(|n| n as f64 / nd as f64);
                    row += &format!(" | nd{nd}: {}", r.map_or("-".into(), |x| format!("{x:.2}")));
                }
                for ratio in [1.0f64, 1.5, 2.0, 3.0] {
                    let (w, h) = fight(a, (6.0 * ratio).round() as usize, d, 6, *am, *dm, 105.0);
                    row += &format!(" | {ratio}:1 {}@{}", match w { Some(0) => "A", Some(1) => "D", _ => "-" }, h.map_or(0, |x| x));
                }
                println!("{row}");
            }
        }
    }
}
